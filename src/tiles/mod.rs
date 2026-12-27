//! Tiles : publication, terrain, activation (A-01, P-04, H-06).
//!
//! Une tile s'active sur demande (message [`ActiverTile`]) : sa lecture et son
//! décodage partent en tâche de fond, et le résultat entre en service au tick
//! `demande + DELAI_ACTIVATION`, **que le tick attend** si le disque est lent.
//! Comme un commit à une hauteur de bloc fixée d'avance : le contenu du monde
//! à un tick donné ne dépend ni des threads, ni du disque, ni de la charge.
//!
//! Une tile active est une entité ([`TileActive`]) ; [`TilesActives`] les
//! range par `TileId`, pour tout parcours qui doit être déterministe.
//!
//! Le terrain d'une tile change quand une construction y est bâtie (B-05) : ses
//! cases perdent le passage ([`Bloquer`]), ou le gagnent sur l'eau sous un pont du génie, et le
//! retrouvent quand elle disparaît ([`Debloquer`]). Le terrain est remplacé par une copie modifiée ; les calculs en
//! cours dans les threads gardent l'instantané qu'ils ont pris, comme une lecture à une
//! version donnée d'une base de données. Les gravats d'un bâtiment effondré et les arbres abattus
//! ferment des cases par le même chemin, et sont retenus ici ([`gravats`]) ; les épaves des routes, semées à la
//! lecture de la tile, aussi, jusqu'à ce qu'on les dégage ([`epaves`]).
//!
//! **Marée** (A-11, G-02) : une fois par minute de jeu, à tick fixé, la mer de chaque
//! tile côtière active monte ou descend sur son estran ; une tile mise en service prend
//! la marée de la dernière minute. La hauteur ne dépend que du tick (heure réelle, marée
//! astronomique) : rien à sauvegarder, la reprise la retrouve.
//!
//! **Durée de vie** (A-01, P-04) : une demande d'activation vaut un bail. Chaque raison
//! d'être active (unités au sol, point d'action d'un aéronef, bombe ou plateforme en vol,
//! navire, feu) renouvelle sa demande chaque seconde ([`PERIODE_DEMANDE`]) ; une tile sans
//! demande depuis [`DELAI_DESACTIVATION`] (60 s) se désactive, comme un bail DHCP non
//! renouvelé. Une désactivation se fait en trois temps, dans la phase Tiles : la tile sort
//! de [`TilesActives`] ([`Expiration`], message [`TileDesactivee`]), chaque plugin qui garde
//! un état par tile active le range ([`Rangement`]), puis l'entité disparaît ([`Retrait`]).
//! Les zombies sont rangés par leur plugin ; constructions, corps et feu restent en mémoire,
//! dans l'état de leur plugin, et retrouvent la tile à sa prochaine activation.
//! Une unité garde donc ses tiles actives où qu'elle soit : elle est toujours simulée, sans
//! auto-résolution (A-03), sauf le combat à l'intérieur d'un bâtiment
//! ([`crate::zombies::batiments`], B-02).
//!
//! **Lire sans activer** ([`lecture`]) : le terrain autour d'un but lointain, pour le calcul de
//! l'itinéraire, ne demande pas d'y simuler quoi que ce soit.

pub mod epaves;
pub mod gravats;
pub mod greve;
pub mod lecture;
pub mod publication;
mod surcharges;
pub mod terrain;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task};

use beta1_common::catalogue::ReglesEpaves;
use beta1_common::codec::{Reader, Writer};
use beta1_common::geo::TileId;
use beta1_common::protocol::Depart;

use crate::app::{Phase, Tick, TickDeDepart};
use crate::etat::format::Sauver;
use crate::etat::{Inscrire, Rang, Section, lire};
use crate::meteo::Horloge;
pub use epaves::Epaves;
pub use gravats::Gravats;
pub use lecture::{FermerLu, LireTile, Terrains, TerrainsLus};
pub use publication::Publication;
pub use terrain::Terrain;

/// Ticks entre la demande d'activation et la mise en service : 0,5 s.
pub const DELAI_ACTIVATION: u64 = crate::app::fraction(1, 2);
/// Ticks sans demande au bout desquels une tile active se désactive : 60 s (A-01, P-04).
pub const DELAI_DESACTIVATION: u64 = 60 * beta1_common::protocol::TICKS_PER_SECOND as u64;
/// Période (ticks) à laquelle chaque raison d'être active renouvelle sa demande : 1 s.
pub const PERIODE_DEMANDE: u64 = beta1_common::protocol::TICKS_PER_SECOND as u64;
/// Désactivations au plus par tick : une tile range des milliers de zombies.
const DESACTIVATIONS_PAR_TICK: usize = 1;
/// Période de la marée (ticks) : une minute ; la mer monte d'un centimètre par minute au
/// plus vite (vives-eaux de 8 m), une case de 2 m de grève passe en quelques minutes.
pub const PERIODE_MAREE: u64 = 60 * beta1_common::protocol::TICKS_PER_SECOND as u64;

/// Mise en service des tiles : un plugin qui réagit à une nouvelle tile active se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MiseEnService;

/// Les cases des constructions déjà bâties se referment ([`Refermer`], phase Tiles) : elles l'annoncent avant, ce qui se
/// déploie se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Refermeture;

/// Choix des tiles à désactiver : elles sortent de [`TilesActives`], un [`TileDesactivee`] chacune.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Expiration;

/// Un plugin qui garde un état par tile active le range ici, à la lecture de [`TileDesactivee`],
/// pendant que l'entité de la tile existe encore.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Rangement;

/// Les entités des tiles désactivées disparaissent.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Retrait;

/// Demande d'activation d'une tile ; pour une tile déjà active, elle renouvelle son bail.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiverTile(pub TileId);

/// Tile désactivée à ce tick : sortie de [`TilesActives`], son entité existe jusqu'au [`Retrait`].
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileDesactivee {
    /// Tile.
    pub tile: TileId,
    /// Son entité.
    pub entite: Entity,
}

/// Cases d'une tile qu'une construction bâtie occupe (B-05), que couvrent les gravats d'un bâtiment
/// effondré (B-02), ou où il se dresse de nouveau : elles perdent le passage des piétons et des zombies,
/// sauf ceux qui franchissent l'obstacle (A-05), et coupent la vue s'il la coupe. Un pont du génie, lui, les
/// ouvre ([`Fermeture::Pont`]). Appliqué en phase Tiles du tick suivant.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct Bloquer {
    /// Tile.
    pub tile: TileId,
    /// Indices des cases de 2 m (`j * 500 + i`).
    pub cases: Vec<u32>,
    /// Ce qui les ferme, ou les ouvre.
    pub par: Fermeture,
}

/// Cases que ferment, sur une tile active, des constructions déjà bâties : la tile vient d'entrer en service, ou le scénario
/// les y pose. Appliqué au tick même ([`Refermeture`]), avant que quiconque s'y range. À part de [`Bloquer`], qui annonce
/// un changement du monde : ici, rien n'a changé.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct Refermer(pub Bloquer);

/// Ce qui ferme des cases, et ce qu'il y oppose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fermeture {
    /// Une construction bâtie.
    Construction(terrain::Obstacle),
    /// Des gravats.
    Gravats(terrain::Obstacle),
    /// Les murs d'un bâtiment relevé de sa ruine, comme dans la publication.
    Murs,
    /// Un pont du génie bâti, qui n'oppose rien : on passe sur ses cases d'eau.
    Pont,
}

impl Fermeture {
    /// Ferme les `cases` sur le terrain de leur tile, ou les ouvre.
    pub fn appliquer(self, terrain: &mut Terrain, cases: &[u32]) {
        match self {
            Fermeture::Construction(obstacle) => terrain.fermer(cases, obstacle),
            Fermeture::Gravats(obstacle) => terrain.ensevelir(cases, obstacle),
            Fermeture::Murs => terrain.relever(cases),
            Fermeture::Pont => terrain.ponter(cases),
        }
    }
}

/// Cases d'une tile que ne ferme plus une construction disparue (B-05), ou que le génie dégage de
/// leurs gravats (B-02) ou de leurs épaves : elles reprennent leur passage, si rien d'autre ne les ferme. Appliqué au
/// même tick que les [`Bloquer`], avant eux : une case qu'une autre construction ferme encore est
/// aussi dans un [`Bloquer`].
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct Debloquer {
    /// Tile.
    pub tile: TileId,
    /// Indices des cases de 2 m (`j * 500 + i`).
    pub cases: Vec<u32>,
    /// Ce qui n'est plus là.
    pub de: Rouverture,
}

/// Ce qui ne ferme plus des cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rouverture {
    /// Des constructions.
    Constructions,
    /// Des gravats.
    Gravats,
    /// Les épaves dont le centre est sur ces cases, où que soient les leurs.
    Epaves,
}

impl Debloquer {
    /// Rouvre les cases sur le terrain de la tile.
    fn appliquer(&self, terrain: &mut Terrain) {
        match self.de {
            Rouverture::Constructions => terrain.rouvrir(&self.cases),
            Rouverture::Gravats => terrain.deblayer(&self.cases),
            Rouverture::Epaves => {
                let rangs: BTreeSet<u32> = terrain.epaves_sous(&self.cases).map(|x| x.rang).collect();
                terrain.degager(|x| rangs.contains(&x.rang));
            }
        }
    }
}

/// Ponts détruits ou réparés (B-05) : identifiants de la BD TOPO des tabliers d'une traversée.
/// Le domaine des routes l'écrit ; les cases d'eau sous ces tabliers (C-09) redeviennent de
/// l'eau, ou leur passage sous le pont debout. Lu au tick suivant, en phase Tiles.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct PontsDetruits {
    /// Ponts de la BD TOPO, croissants.
    pub ponts: Vec<u64>,
    /// Détruits ; sinon réparés.
    pub detruits: bool,
}

/// Ponts détruits, identifiants de la BD TOPO : leurs cases d'eau le restent dans les tiles qui
/// se mettent en service. Sauvé avec les tiles actives (même section).
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct PontsTombes(pub BTreeSet<u64>);

/// Tile active.
#[derive(Component, Debug, Clone)]
pub struct TileActive {
    /// Tile.
    pub id: TileId,
    /// Terrain, partagé ; remplacé par une copie quand une construction y est bâtie.
    pub terrain: Arc<Terrain>,
    /// Tick de mise en service.
    pub depuis: u64,
    /// Tick de la dernière demande : la tile se désactive [`DELAI_DESACTIVATION`] après.
    pub requise: u64,
}

/// Tiles actives, triées : la seule façon déterministe de les parcourir.
#[derive(Resource, Default, Debug)]
pub struct TilesActives(pub BTreeMap<TileId, Entity>);

/// Publication lue (`None` : monde sans données, tout est mer).
#[derive(Resource, Clone)]
pub struct Donnees(pub Option<Arc<Publication>>);

/// De quoi lire en tâche de fond le terrain d'une tile tel que la simulation le parcourt : la publication, ce
/// qui se passe à gué (A-08), et les épaves de ses routes (B-05).
#[derive(Resource, Clone)]
pub struct Lecteur {
    publication: Option<Arc<Publication>>,
    regles: Arc<ReglesTerrain>,
}

/// Règles du jeu qui changent le terrain d'une tile à sa lecture.
#[derive(Debug, Clone, Default)]
pub struct ReglesTerrain {
    /// Largeur au plus d'un gué (m, A-08) ; `None` : toute eau douce en est un.
    pub gue: Option<f32>,
    /// Épaves des routes (B-05), et l'état de départ : elles sont là où le pays est tombé ; `None` : il n'y en a pas.
    pub epaves: Option<(ReglesEpaves, Depart)>,
}

impl Lecteur {
    /// Terrain de `t`, où l'eau trop large arrête les piétons, et où des épaves encombrent les routes.
    fn lire(&self, t: TileId) -> Result<Terrain, String> {
        let epaves = self.regles.epaves.as_ref().filter(|(_, depart)| depart.tombee(t));
        let mut terrain = charger(self.publication.as_deref(), t, epaves.map(|x| &x.0))?;
        if let Some(largeur) = self.regles.gue {
            terrain.garder_les_gues(largeur);
        }
        Ok(terrain)
    }

    /// Lance la lecture de `t`, mise en service au tick `pret_au`.
    fn lancer(&self, t: TileId, pret_au: u64) -> Chargement {
        let lecteur = self.clone();
        Chargement { pret_au, tache: IoTaskPool::get().spawn(async move { lecteur.lire(t) }) }
    }
}

/// Tiles du scénario, activées au premier tick.
#[derive(Resource, Clone, Default)]
struct TilesDuScenario(Vec<TileId>);

struct Chargement {
    pret_au: u64,
    tache: Task<Result<Terrain, String>>,
}

/// Chargements en cours, par tile.
#[derive(Resource, Default)]
pub struct Chargements(BTreeMap<TileId, Chargement>);

impl Chargements {
    /// Tiles en cours de lecture et leur tick de mise en service.
    fn en_cours(&self) -> Vec<(TileId, u64)> {
        self.0.iter().map(|(t, c)| (*t, c.pret_au)).collect()
    }
}

/// Plugin des tiles.
pub struct TilesPlugin {
    /// Publication ouverte, ou aucune.
    pub publication: Option<Arc<Publication>>,
    /// Règles du jeu que la lecture d'une tile applique.
    pub regles: ReglesTerrain,
    /// Tiles actives au démarrage.
    pub scenario: Vec<TileId>,
}

impl Plugin for TilesPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<TileDesactivee>()
            .insert_resource(Donnees(self.publication.clone()))
            .insert_resource(Lecteur { publication: self.publication.clone(), regles: Arc::new(self.regles.clone()) })
            .insert_resource(TilesDuScenario(self.scenario.clone()))
            .init_resource::<TilesActives>()
            .init_resource::<Chargements>()
            .init_resource::<PontsTombes>()
            .init_resource::<Gravats>()
            .init_resource::<Epaves>()
            .init_resource::<TerrainsLus>()
            .inscrire("tiles", Rang::Tiles, relever, reprendre)
            // Après « tiles », dont il prend les ponts détruits, les gravats et les épaves dégagées.
            .inscrire("tiles.lues", Rang::Tiles, lecture::relever, lecture::reprendre)
            .inscrire(
                "tiles.chargements",
                Rang::Reste,
                |c: Res<Chargements>| Section::de(&c.en_cours()),
                relancer_chargements,
            )
            .inscrire_messages::<ActiverTile>("tiles.demandes")
            .inscrire_messages::<LireTile>("tiles.a_lire")
            .inscrire_messages::<FermerLu>("tiles.lues_a_fermer")
            .inscrire_messages::<Bloquer>("tiles.a_fermer")
            .inscrire_messages::<Debloquer>("tiles.a_rouvrir")
            .inscrire_messages::<PontsDetruits>("tiles.ponts_detruits")
            .add_message::<Refermer>()
            .add_systems(FixedUpdate, demander_le_scenario.in_set(Phase::Entrees).run_if(premier_tick))
            .add_systems(FixedUpdate, refermer.in_set(Phase::Tiles).in_set(Refermeture).after(MiseEnService))
            .configure_sets(FixedUpdate, (Expiration, Rangement, Retrait, MiseEnService).chain().in_set(Phase::Tiles))
            // Les trois ensembles sont dans la phase Tiles, dans cet ordre.
            .add_systems(
                FixedUpdate,
                (
                    (
                        epaves::retenir,
                        (bloquer, lecture::bloquer, gravats::retenir),
                        ponts_detruits,
                        lancer,
                        crate::etat::lus::<ActiverTile>,
                        expirer,
                        lecture::demander,
                    )
                        .chain()
                        .in_set(Expiration),
                    retirer.in_set(Retrait),
                    (mettre_en_service, changer_les_nouvelles, epaves::decouvrir, lecture::mettre_en_service, maree)
                        .chain()
                        .in_set(MiseEnService),
                ),
            );
    }
}

fn premier_tick(tick: Res<Tick>, depart: Res<TickDeDepart>) -> bool {
    tick.0 == depart.0 + 1
}

/// Tiles actives : tile, tick de mise en service, dernière demande ; les ponts détruits, les gravats et les
/// épaves dégagées. Leur terrain se relit dans la publication ; ponts détruits, gravats, épaves, constructions
/// et marée le modifient de nouveau.
fn relever(
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    tombes: Res<PontsTombes>,
    (gravats, epaves): (Res<Gravats>, Res<Epaves>),
) -> Section {
    let v: Vec<(TileId, u64, u64)> =
        actives.0.iter().filter_map(|(id, &e)| tiles.get(e).ok().map(|t| (*id, t.depuis, t.requise))).collect();
    Section::ecrite(|w| {
        v.ecrire(w);
        tombes.0.iter().copied().collect::<Vec<u64>>().ecrire(w);
        gravats.ecrire(w);
        epaves.ecrire(w);
    })
}

/// Les tiles de l'instantané, lues tout de suite : rien ne bouge sur une tile absente. Les cases
/// d'eau des ponts détruits y redeviennent de l'eau, les bâtiments effondrés des gravats ; les épaves dégagées
/// n'y sont plus.
fn reprendre(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let lecteur = world.resource::<Lecteur>().clone();
    let ((actives, tombes), (gravats, epaves)) = lire::<((Vec<(TileId, u64, u64)>, Vec<u64>), (Gravats, Epaves))>(r)?;
    let tombes = PontsTombes(tombes.into_iter().collect());
    for (id, depuis, requise) in actives {
        let mut terrain = lecteur.lire(id)?;
        terrain.ponts_detruits(&tombes.0);
        gravats.poser(&mut terrain);
        epaves.poser(&mut terrain);
        let e = world.spawn(TileActive { id, terrain: Arc::new(terrain), depuis, requise }).id();
        world.resource_mut::<TilesActives>().0.insert(id, e);
    }
    world.insert_resource(tombes);
    world.insert_resource(gravats);
    world.insert_resource(epaves);
    Ok(())
}

/// Les tiles qui viennent d'être mises en service prennent les ponts détruits (B-05) et les gravats
/// (B-02), et perdent les épaves dégagées.
fn changer_les_nouvelles(
    tombes: Res<PontsTombes>,
    gravats: Res<Gravats>,
    epaves: Res<Epaves>,
    mut tiles: Query<&mut TileActive, Added<TileActive>>,
) {
    if tombes.0.is_empty() && gravats.tiles.is_empty() && epaves.tiles.is_empty() {
        return;
    }
    for mut tile in &mut tiles {
        if tile.terrain.ponts.iter().any(|(id, _)| tombes.0.contains(id)) {
            Arc::make_mut(&mut tile.terrain).ponts_detruits(&tombes.0);
        }
        if gravats.tiles.contains_key(&tile.id) {
            gravats.poser(Arc::make_mut(&mut tile.terrain));
        }
        if epaves.tiles.contains_key(&tile.id) {
            epaves.poser(Arc::make_mut(&mut tile.terrain));
        }
    }
}

/// Ponts détruits ou réparés (B-05) : le passage de leurs cases d'eau dans les tiles actives qui
/// les portent ; les tiles mises en service plus tard le prennent de [`PontsTombes`].
fn ponts_detruits(
    actives: Res<TilesActives>,
    mut lus: MessageReader<PontsDetruits>,
    mut tombes: ResMut<PontsTombes>,
    mut tiles: Query<&mut TileActive>,
    mut terrains: ResMut<TerrainsLus>,
) {
    let mut touches = BTreeSet::new();
    for m in lus.read() {
        for &p in &m.ponts {
            if m.detruits {
                tombes.0.insert(p);
            } else {
                tombes.0.remove(&p);
            }
            touches.insert(p);
        }
    }
    if touches.is_empty() {
        return;
    }
    for &e in actives.0.values() {
        let Ok(mut tile) = tiles.get_mut(e) else { continue };
        if tile.terrain.ponts.iter().any(|(id, _)| touches.contains(id)) {
            let n = Arc::make_mut(&mut tile.terrain).ponts_detruits(&tombes.0);
            debug!(ix = tile.id.ix, iy = tile.id.iy, "tile : {n} cases d'eau sous les ponts changent de passage");
        }
    }
    for (_, terrain) in terrains.tous_mut() {
        if terrain.ponts.iter().any(|(id, _)| touches.contains(id)) {
            Arc::make_mut(terrain).ponts_detruits(&tombes.0);
        }
    }
}

/// Relance les lectures en cours, pour le même tick de mise en service.
fn relancer_chargements(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let lecteur = world.resource::<Lecteur>().clone();
    for (t, pret_au) in lire::<Vec<(TileId, u64)>>(r)? {
        world.resource_mut::<Chargements>().0.insert(t, lecteur.lancer(t, pret_au));
    }
    Ok(())
}

fn demander_le_scenario(scenario: Res<TilesDuScenario>, mut demandes: MessageWriter<ActiverTile>) {
    demandes.write_batch(scenario.0.iter().map(|t| ActiverTile(*t)));
}

/// Rouvre les cases des constructions disparues, des gravats et des épaves dégagés, puis ferme celles des
/// constructions bâties et des gravats tombés.
fn bloquer(
    actives: Res<TilesActives>,
    mut disparues: MessageReader<Debloquer>,
    mut baties: MessageReader<Bloquer>,
    mut tiles: Query<&mut TileActive>,
) {
    for d in disparues.read() {
        let Some(mut tile) = actives.0.get(&d.tile).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
        d.appliquer(Arc::make_mut(&mut tile.terrain));
    }
    for b in baties.read() {
        fermer(&actives, &mut tiles, b);
    }
}

/// Ferme les cases des constructions déjà bâties d'une tile qui vient d'entrer en service, ou que le scénario y pose.
fn refermer(actives: Res<TilesActives>, mut lus: MessageReader<Refermer>, mut tiles: Query<&mut TileActive>) {
    for Refermer(b) in lus.read() {
        fermer(&actives, &mut tiles, b);
    }
}

/// Ferme les cases de `b` si sa tile est active.
fn fermer(actives: &TilesActives, tiles: &mut Query<&mut TileActive>, b: &Bloquer) {
    if let Some(mut tile) = actives.0.get(&b.tile).and_then(|&e| tiles.get_mut(e).ok()) {
        b.par.appliquer(Arc::make_mut(&mut tile.terrain), &b.cases);
    }
}

/// Renouvelle le bail des tiles actives demandées ; lance la lecture des autres, sauf
/// celles déjà en chargement.
fn lancer(
    tick: Res<Tick>,
    lecteur: Res<Lecteur>,
    actives: Res<TilesActives>,
    mut tiles: Query<&mut TileActive>,
    mut chargements: ResMut<Chargements>,
    mut demandes: MessageReader<ActiverTile>,
) {
    for &ActiverTile(t) in demandes.read() {
        if let Some(&e) = actives.0.get(&t) {
            if let Ok(mut tile) = tiles.get_mut(e)
                && tile.requise != tick.0
            {
                tile.requise = tick.0;
            }
            continue;
        }
        if chargements.0.contains_key(&t) {
            continue;
        }
        chargements.0.insert(t, lecteur.lancer(t, tick.0 + DELAI_ACTIVATION));
    }
}

/// Désactive, dans l'ordre des tiles, celles dont le bail a expiré : au plus
/// [`DESACTIVATIONS_PAR_TICK`], les autres attendent le tick suivant.
fn expirer(
    tick: Res<Tick>,
    mut actives: ResMut<TilesActives>,
    tiles: Query<&TileActive>,
    mut desactivees: MessageWriter<TileDesactivee>,
) {
    let expirees: Vec<(TileId, Entity)> = actives
        .0
        .iter()
        .filter(|(_, e)| tiles.get(**e).is_ok_and(|t| tick.0.saturating_sub(t.requise) >= DELAI_DESACTIVATION))
        .take(DESACTIVATIONS_PAR_TICK)
        .map(|(t, e)| (*t, *e))
        .collect();
    for (tile, entite) in expirees {
        actives.0.remove(&tile);
        debug!(ix = tile.ix, iy = tile.iy, "tile désactivée ; {} tiles actives", actives.0.len());
        desactivees.write(TileDesactivee { tile, entite });
    }
}

/// Retire les entités des tiles désactivées, une fois leur état rangé.
fn retirer(mut desactivees: MessageReader<TileDesactivee>, mut commands: Commands) {
    for d in desactivees.read() {
        commands.entity(d.entite).despawn();
    }
}

/// Les 9 tiles autour de `t`, elle comprise.
pub fn autour(t: TileId) -> impl Iterator<Item = TileId> {
    (-1..=1).flat_map(move |dy| (-1..=1).map(move |dx| TileId { ix: t.ix + dx, iy: t.iy + dy }))
}

/// Lit et décode une tile (tâche de fond), telle qu'elle est publiée, bâtiments retouchés par les mods et le scénario :
/// toute eau douce s'y passe à pied. `epaves` :
/// de quoi en semer sur ses routes.
pub fn charger(publication: Option<&Publication>, t: TileId, epaves: Option<&ReglesEpaves>) -> Result<Terrain, String> {
    let octets = match publication {
        Some(p) => p.lire(t).map_err(|e| e.to_string())?,
        None => None,
    };
    match octets {
        Some(b) => {
            let plus_haute_mer = publication.and_then(|p| p.marees.as_ref()?.constantes(t)).map(|c| c.plus_haute_mer());
            let retouche = publication.and_then(|p| p.retouche(t));
            Terrain::decoder(t, &b, plus_haute_mer, epaves, retouche)
                .map_err(|e| format!("tile ({}, {}) : {e}", t.ix, t.iy))
        }
        None => Ok(Terrain::mer(t)),
    }
}

/// Hauteur de la mer (cm, système du relief) sur la tile `t` au tick `tick`, si elle est côtière.
pub fn hauteur_maree(publication: Option<&Publication>, horloge: &Horloge, tick: u64, t: TileId) -> Option<i32> {
    let marees = publication?.marees.as_ref()?;
    let a = beta1_common::marees::Arguments::new(horloge.heure(tick));
    marees.hauteur(t, &a).map(|h| (h * 100.0).round() as i32)
}

/// Dernier tick de marée à `tick` (le tick lui-même s'il en est un).
fn tick_de_maree(tick: u64) -> u64 {
    tick - tick % PERIODE_MAREE
}

/// Couvre et découvre l'estran d'un terrain qui vient d'être lu, à la marée de la dernière minute.
fn a_la_maree(terrain: &mut Terrain, donnees: &Donnees, horloge: &Horloge, tick: u64) {
    if !terrain.estran.is_empty()
        && let Some(h) = hauteur_maree(donnees.0.as_deref(), horloge, tick_de_maree(tick), terrain.id)
    {
        terrain.maree(h);
    }
}

/// Marée, une fois par minute, sur les tiles côtières actives ou lues, dans l'ordre des tiles ; au
/// premier tick aussi, pour les tiles d'un instantané, relues sans elle.
fn maree(
    (tick, depart): (Res<Tick>, Res<TickDeDepart>),
    horloge: Res<Horloge>,
    donnees: Res<Donnees>,
    actives: Res<TilesActives>,
    mut tiles: Query<&mut TileActive>,
    mut terrains: ResMut<TerrainsLus>,
) {
    if !tick.0.is_multiple_of(PERIODE_MAREE) && tick.0 != depart.0 + 1 {
        return;
    }
    let Some(marees) = donnees.0.as_deref().and_then(|p| p.marees.as_ref()) else { return };
    let a = beta1_common::marees::Arguments::new(horloge.heure(tick_de_maree(tick.0)));
    // Hauteur de la mer sur la tile `t`, si elle y couvre ou découvre des cases.
    let nouvelle = |t: TileId, terrain: &Terrain| {
        if terrain.estran.is_empty() {
            return None;
        }
        let h = (marees.hauteur(t, &a)? * 100.0).round() as i32;
        (terrain.estran.partition_point(|c| c.altitude < h) != terrain.couvertes).then_some(h)
    };
    for &e in actives.0.values() {
        let Ok(mut tile) = tiles.get_mut(e) else { continue };
        if let Some(h) = nouvelle(tile.id, &tile.terrain) {
            Arc::make_mut(&mut tile.terrain).maree(h);
        }
    }
    for (t, terrain) in terrains.tous_mut() {
        if let Some(h) = nouvelle(t, terrain) {
            Arc::make_mut(terrain).maree(h);
        }
    }
}

/// Met en service, dans l'ordre des tiles, celles dont le tick est venu ; attend leur lecture
/// au besoin. Une tile côtière prend la marée de la dernière minute.
fn mettre_en_service(
    tick: Res<Tick>,
    horloge: Res<Horloge>,
    donnees: Res<Donnees>,
    mut chargements: ResMut<Chargements>,
    mut actives: ResMut<TilesActives>,
    mut commands: Commands,
    mut sortie: MessageWriter<AppExit>,
) {
    let prets: Vec<TileId> = chargements.0.iter().filter(|(_, c)| c.pret_au <= tick.0).map(|(t, _)| *t).collect();
    for t in prets {
        let Some(c) = chargements.0.remove(&t) else { continue };
        match crate::telemetrie::attendre("tile", c.tache) {
            Ok(mut terrain) => {
                a_la_maree(&mut terrain, &donnees, &horloge, tick.0);
                let e = commands
                    .spawn(TileActive { id: t, terrain: Arc::new(terrain), depuis: tick.0, requise: tick.0 })
                    .id();
                actives.0.insert(t, e);
            }
            Err(e) => {
                // Une publication contrôlée ne devrait jamais en arriver là : on s'arrête
                // plutôt que de simuler un monde différent de celui des données.
                error!("{e}");
                sortie.write(AppExit::error());
            }
        }
    }
}

crate::etat::format::sauver_newtype!(ActiverTile);
crate::etat::format::sauver_struct!(Bloquer { tile, cases, par });

impl Sauver for Fermeture {
    fn ecrire(&self, w: &mut Writer) {
        match self {
            Fermeture::Construction(o) => (0u8, *o).ecrire(w),
            Fermeture::Gravats(o) => (1u8, *o).ecrire(w),
            Fermeture::Murs => w.u8(2),
            Fermeture::Pont => w.u8(3),
        }
    }
    fn lire(r: &mut Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => Fermeture::Construction(Sauver::lire(r)?),
            1 => Fermeture::Gravats(Sauver::lire(r)?),
            2 => Fermeture::Murs,
            3 => Fermeture::Pont,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}
crate::etat::format::sauver_struct!(Debloquer { tile, cases, de });

impl Sauver for Rouverture {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> beta1_common::codec::Result<Self> {
        [Rouverture::Constructions, Rouverture::Gravats, Rouverture::Epaves]
            .get(usize::from(r.u8()?))
            .copied()
            .ok_or(beta1_common::codec::Invalid)
    }
}
crate::etat::format::sauver_struct!(PontsDetruits { ponts, detruits });
