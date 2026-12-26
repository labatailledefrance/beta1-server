//! Colons (A-14, A-15) : les civils installés en métropole, en **dossiers par bâtiment**.
//!
//! Un colon n'est jamais une entité tant qu'il est chez lui : c'est un petit enregistrement dans le
//! dossier de son logement ([`Colonies`]). Comme un pool de workers qui ne réveille que les dossiers
//! arrivés à échéance : chaque logement est examiné toutes les 10 s ([`PERIODE`]), à son tour, sur
//! l'intervalle exact écoulé depuis la dernière fois ([`vivre`]).
//!
//! - **Vivre** : la faim, la soif, le froid et la maladie suivent les règles de santé des soldats (objet
//!   `sante`) ; ce qui est propre aux colons (vivres, plancher, privation) est dans l'objet `colons`. Tout
//!   vient de la **mairie** de leur commune, sans transport simulé : les logements d'une commune examinés au
//!   même tick n'y font qu'une demande par ressource, partagée entre les plus pressés d'abord. L'eau vient du
//!   robinet là où l'usine de la commune est en service ([`crate::energie`]).
//! - **Une colonie n'est pas un objet du jeu** : rien ne la fonde, rien n'en décide la chute. Des zombies
//!   entrent dans un logement ([`crate::zombies::batiments`]) et y exposent des colons ([`ColonExpose`]) ;
//!   au bout du délai du zombie qui les a mordus, ceux-ci se relèvent devant la porte
//!   ([`ColonZombifie`]), et ainsi de suite.
//! - Un bâtiment perdu (brûlé, effondré) emporte ceux qui y sont encore.
//! - **Hygiène** (A-17) : les corps, les eaux usées là où l'eau courante n'arrive pas, l'eau non potable bue
//!   faute d'autre et les logements trop pleins rendent malade ([`recensement`]).
//! - **Travailler** ([`travail`]) : chacun a son métier, et gagne de l'expérience au poste que [`crate::emplois`] lui
//!   trouve.
//!
//! D'où viennent les colons et où ils logent n'est pas décidé ici : [`crate::colonisation`] annonce les
//! arrivées ([`Installes`]) et les déménagements ([`Demenager`]) ; les poches de survivants
//! ([`crate::poches`]) aussi, quand elles s'ouvrent. Ils en sortent pour devenir des unités
//! ([`mobilisation`]).

mod mobilisation;
mod recensement;
mod travail;
mod vivre;

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Hygiene;
use beta1_common::rng::hash3;

use crate::app::{Phase, ScenarioEnCours, Tick, secondes};
use crate::batiments::BatimentPerdu;
use crate::catalogue::{Catalogue, IdZombie};
use crate::corps::Tombe;
use crate::etat::Inscrire;
use crate::logistique::Service;
use crate::sante::CivilsPerdus;
use crate::tiles::{Donnees, Terrain, autour};
use crate::unites::ReceptionOrdres;
pub use mobilisation::{Leve, Leves};
pub use recensement::{Colonie, Recensement};
pub use travail::{Engage, Engages, Poste, metier};
pub use vivre::{Colon, besoins_par_heure};

/// Période de l'examen d'un logement (ticks) : 10 s (P-05).
pub const PERIODE: u64 = secondes(10);

/// Un bâtiment : la tile qui le possède, son identifiant (BD TOPO).
pub type Cle = (TileId, u64);

/// Un logement : ce qu'il faut savoir d'un bâtiment pour y vivre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Logement {
    /// Le bâtiment.
    pub cle: Cle,
    /// Devant sa porte (repère de la tile).
    pub porte: [f32; 2],
    /// Code de sa commune : sa mairie l'approvisionne.
    pub commune: u32,
    /// Colons qui y vivent à l'aise.
    pub places: u32,
}

impl Logement {
    /// Devant sa porte.
    pub fn devant(&self) -> Pos {
        Pos { tile: self.cle.0, local: self.porte }
    }

    /// Logements de la tile `t` : ses bâtiments d'habitation où l'on peut entrer, dans une commune. `surface` : plancher
    /// d'une personne (m²).
    pub fn de(t: TileId, terrain: &Terrain, surface: f32) -> Vec<Logement> {
        let Some(communes) = terrain.communes.as_ref() else { return Vec::new() };
        let habitations = terrain.batiments.iter().filter(|b| b.plancher > 0);
        habitations
            .filter_map(|b| {
                let places = ((b.plancher as f32 / surface) as u32).max(1);
                Some(Logement { cle: (t, b.id), porte: b.porte, commune: communes.code_en(b.porte)?, places })
            })
            .collect()
    }
}

/// Un logement où vivent, ou vont vivre, des colons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Foyer {
    /// Devant sa porte (repère de la tile).
    pub porte: [f32; 2],
    /// Code de sa commune.
    pub commune: u32,
    /// Colons qui y vivent à l'aise.
    pub places: u32,
    /// Colons présents, ceux qu'un zombie a mordus à part.
    pub presents: u32,
    /// Colons en route pour y vivre.
    pub attendus: u32,
    /// Malades parmi les présents, soignés ou non.
    pub malades: u32,
    /// Ceux des présents qui ont un travail.
    pub travaillent: u32,
    /// Ce qui les rend malades, corps et froid à part, au dernier examen.
    pub hygiene: Hygiene,
}

/// Logements d'une tile où vivent, ou ont vécu, des colons.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TileHabitee {
    /// Tick du dernier changement du nombre de colons présents.
    pub version: u64,
    /// Foyers, par bâtiment.
    pub foyers: BTreeMap<u64, Foyer>,
}

impl Foyer {
    /// Le logement `l`, encore vide.
    fn neuf(l: &Logement) -> Foyer {
        let (porte, commune, places) = (l.porte, l.commune, l.places);
        let hygiene = Hygiene::default();
        Foyer { porte, commune, places, presents: 0, attendus: 0, malades: 0, travaillent: 0, hygiene }
    }

    /// Colons de trop.
    pub fn surnombre(&self) -> u32 {
        self.presents.saturating_sub(self.places)
    }

    /// Devant sa porte ; `t` : la tile qui le possède.
    pub fn devant(&self, t: TileId) -> Pos {
        Pos { tile: t, local: self.porte }
    }
}

impl TileHabitee {
    /// Foyers où des colons sont présents, par bâtiment.
    pub fn habites(&self) -> impl Iterator<Item = (u64, &Foyer)> {
        self.foyers.iter().filter(|(_, f)| f.presents > 0).map(|(b, f)| (*b, f))
    }
}

/// Dossier d'un logement : ses colons.
#[derive(Debug, Clone, Default, PartialEq)]
struct Dossier {
    /// Le logement est chauffé jusqu'à ce tick.
    chauffe: u64,
    /// Colons présents.
    colons: Vec<Colon>,
}

impl Dossier {
    /// Ses malades, soignés ou non, puis ceux qui ont un travail au tick `t`.
    fn bilan(&self, t: u64) -> [u32; 2] {
        let combien = |x: &dyn Fn(&Colon) -> bool| self.colons.iter().filter(|c| x(c)).count() as u32;
        [combien(&|c| !c.valide()), combien(&|c| c.travaille(t))]
    }
}

/// Des colons marchent vers leur logement : ils n'y sont qu'au terme de leur trajet.
#[derive(Debug, Clone, Copy, PartialEq)]
struct EnRoute {
    logement: Logement,
    nombre: u32,
    /// Tick de leur départ.
    depuis: u64,
}

/// Un colon mordu : il se relève zombie devant la porte.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mordu {
    cle: Cle,
    porte: [f32; 2],
    genre: IdZombie,
}

/// Les colons du monde.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct Colonies {
    /// Dossiers, rangés par tick d'examen dans la période ([`phase`]).
    phases: Vec<BTreeMap<Cle, Dossier>>,
    /// Foyers, par tile : ce que les autres domaines en voient.
    tiles: BTreeMap<TileId, TileHabitee>,
    /// Colons en route, par tick d'arrivée.
    en_route: BTreeMap<u64, Vec<EnRoute>>,
    /// Colons mordus, par tick où ils se relèvent.
    mordus: BTreeMap<u64, Vec<Mordu>>,
    /// Dernière fois où des colons de chaque commune ont manqué de vivres ou d'eau : le tick, et où.
    penuries: BTreeMap<u32, (u64, Pos)>,
    /// Logements qui ont plus de colons que de places.
    serres: BTreeSet<Cle>,
    /// Prochain numéro de colon.
    prochain: u32,
}

impl Default for Colonies {
    fn default() -> Self {
        Colonies {
            phases: vec![BTreeMap::new(); PERIODE as usize],
            tiles: BTreeMap::new(),
            en_route: BTreeMap::new(),
            mordus: BTreeMap::new(),
            penuries: BTreeMap::new(),
            serres: BTreeSet::new(),
            prochain: 0,
        }
    }
}

crate::etat::format::sauver_struct!(Logement { cle, porte, commune, places });
crate::etat::format::sauver_struct!(Hygiene { eaux_usees, eau_douteuse, entasses });
crate::etat::format::sauver_struct!(Foyer {
    porte,
    commune,
    places,
    presents,
    attendus,
    malades,
    travaillent,
    hygiene
});
crate::etat::format::sauver_struct!(TileHabitee { version, foyers });
crate::etat::format::sauver_struct!(Dossier { chauffe, colons });
crate::etat::format::sauver_struct!(EnRoute { logement, nombre, depuis });
crate::etat::format::sauver_struct!(Mordu { cle, porte, genre });
crate::etat::format::sauver_struct!(Colonies { phases, tiles, en_route, mordus, penuries, serres, prochain });

/// Tick de la période où le logement `cle` est examiné : la charge s'étale sur les 10 s.
fn phase((t, batiment): Cle) -> usize {
    (hash3(batiment, t.ix as u32 as u64, t.iy as u32 as u64) % PERIODE) as usize
}

impl Colonies {
    /// Le foyer du bâtiment `cle`.
    pub fn foyer(&self, (t, batiment): Cle) -> Option<&Foyer> {
        self.tiles.get(&t)?.foyers.get(&batiment)
    }

    /// Colons présents dans le bâtiment `cle`.
    pub fn presents(&self, cle: Cle) -> u32 {
        self.foyer(cle).map_or(0, |f| f.presents)
    }

    /// Devant la porte du bâtiment `cle`, si des colons y sont.
    pub fn porte(&self, cle: Cle) -> Option<Pos> {
        self.foyer(cle).filter(|f| f.presents > 0).map(|f| Pos { tile: cle.0, local: f.porte })
    }

    /// Les tiles où vivent, ou ont vécu, des colons.
    pub fn tiles(&self) -> impl Iterator<Item = (TileId, &TileHabitee)> {
        self.tiles.iter().map(|(t, h)| (*t, h))
    }

    /// Logements habités de la tile `t` : bâtiment, devant sa porte.
    pub fn portes(&self, t: TileId) -> impl Iterator<Item = (Cle, Pos)> + '_ {
        let habites = self.tiles.get(&t).into_iter().flat_map(TileHabitee::habites);
        habites.map(move |(b, f)| ((t, b), f.devant(t)))
    }

    /// Logements habités de la tile `t` et de ses voisines.
    pub fn portes_autour(&self, t: TileId) -> impl Iterator<Item = (Cle, Pos)> + '_ {
        autour(t).flat_map(|v| self.portes(v))
    }

    /// Les colons présents dans le bâtiment `cle`.
    pub fn habitants(&self, cle: Cle) -> &[Colon] {
        self.phases[phase(cle)].get(&cle).map_or(&[], |d| &d.colons)
    }

    /// Tiles où des colons mordus vont se relever.
    pub fn tiles_des_mordus(&self) -> impl Iterator<Item = TileId> + '_ {
        self.mordus.values().flatten().map(|m| m.cle.0)
    }

    /// Aucun colon n'est installé.
    pub fn est_vide(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Colons présents, en route et mordus, en tout.
    pub fn effectifs(&self) -> [u64; 3] {
        let presents = self.tiles.values().flat_map(|h| h.foyers.values()).map(|f| u64::from(f.presents)).sum();
        let en_route = self.en_route.values().flatten().map(|x| u64::from(x.nombre)).sum();
        [presents, en_route, self.mordus.values().map(|v| v.len() as u64).sum()]
    }

    /// Logements qui ont plus de colons que de places.
    pub fn serres(&self) -> impl Iterator<Item = (Cle, &Foyer)> {
        self.serres.iter().filter_map(|&cle| Some((cle, self.foyer(cle)?)))
    }

    /// Colons présents, un par un : dans l'ordre des examens, puis des logements.
    pub fn colons(&self) -> impl Iterator<Item = (Cle, &Colon)> {
        self.phases.iter().flatten().flat_map(|(cle, d)| d.colons.iter().map(move |c| (*cle, c)))
    }

    /// Communes dont des colons manquaient de vivres ou d'eau à leur dernier examen avant `tick`, et où.
    pub fn penuries(&self, tick: u64) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let recentes = self.penuries.iter().filter(move |(_, (t, _))| tick.saturating_sub(*t) <= PERIODE);
        recentes.map(|(commune, (_, ou))| (*commune, *ou))
    }

    /// Des colons partent s'installer.
    fn partir(&mut self, x: &Installes) {
        let l = &x.logement;
        let foyers = &mut self.tiles.entry(l.cle.0).or_default().foyers;
        foyers.entry(l.cle.1).or_insert_with(|| Foyer::neuf(l)).attendus += x.nombre;
        let groupe = EnRoute { logement: *l, nombre: x.nombre, depuis: x.depuis };
        self.en_route.entry(x.arrivee).or_default().push(groupe);
    }

    /// Ajoute ces colons au logement `l`.
    fn loger(&mut self, l: &Logement, colons: Vec<Colon>, tick: u64) {
        self.tiles.entry(l.cle.0).or_default().foyers.entry(l.cle.1).or_insert_with(|| Foyer::neuf(l));
        self.phases[phase(l.cle)].entry(l.cle).or_default().colons.extend(colons);
        self.recompter(l.cle, tick);
    }

    /// Retire `nombre` colons au plus du logement `cle` : les derniers arrivés.
    fn retirer(&mut self, cle: Cle, nombre: u32, tick: u64) -> Vec<Colon> {
        let Some(d) = self.phases[phase(cle)].get_mut(&cle) else { return Vec::new() };
        let partis = d.colons.split_off(d.colons.len().saturating_sub(nombre as usize));
        self.recompter(cle, tick);
        partis
    }

    /// Met le foyer `cle` au compte de son dossier ; vide, sans personne en route, il disparaît.
    fn recompter(&mut self, cle: Cle, tick: u64) {
        let dossiers = &mut self.phases[phase(cle)];
        let bilan = |d: &Dossier| (d.colons.len() as u32, d.bilan(tick));
        let (presents, [malades, travaillent]) = dossiers.get(&cle).map_or((0, [0, 0]), bilan);
        if presents == 0 {
            dossiers.remove(&cle);
        }
        let Some(h) = self.tiles.get_mut(&cle.0) else { return };
        let Some(f) = h.foyers.get_mut(&cle.1) else { return };
        if f.presents != presents {
            (f.presents, h.version) = (presents, tick);
        }
        (f.malades, f.travaillent) = (malades, travaillent);
        if f.surnombre() > 0 {
            self.serres.insert(cle);
        } else {
            self.serres.remove(&cle);
        }
        if presents == 0 && f.attendus == 0 {
            h.foyers.remove(&cle.1);
        }
    }

    /// Le foyer habité le plus proche de `p`, dans sa tile ou une voisine.
    fn voisin(&self, p: Pos) -> Option<Logement> {
        let portes = self.portes_autour(p.tile).map(|(cle, porte)| (p.distance(porte), cle));
        let (_, cle) = portes.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))?;
        self.foyer(cle).map(|f| Logement { cle, porte: f.porte, commune: f.commune, places: f.places })
    }
}

/// Des colons partent s'installer dans un logement (phase Logistique, avant [`Vie`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Installes {
    /// Leur logement.
    pub logement: Logement,
    /// Combien ils sont.
    pub nombre: u32,
    /// Tick de leur départ.
    pub depuis: u64,
    /// Tick de leur arrivée.
    pub arrivee: u64,
}

/// Des colons passent d'un logement à un autre (phase Logistique, avant [`Vie`]) : le leur brûle, ou est trop plein.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Demenager {
    /// Le bâtiment qu'ils quittent.
    pub de: Cle,
    /// Leur nouveau logement.
    pub vers: Logement,
    /// Combien ils sont.
    pub nombre: u32,
}

/// Un zombie entré dans un logement y a exposé un colon (phase Combat, avant [`Assauts`]).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColonExpose {
    /// Le bâtiment.
    pub cle: Cle,
    /// Type du zombie : son délai de zombification.
    pub genre: IdZombie,
}

/// Un colon mordu est devenu zombie (phase Nettoyage, [`Zombifications`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct ColonZombifie {
    /// Où : devant la porte de son logement.
    pub pos: Pos,
    /// Type de zombie.
    pub genre: IdZombie,
}

/// Mairie de chaque commune qui en a une : le dépôt de ses colons (mairies.md).
#[derive(Resource, Debug, Clone, Default)]
pub struct Mairies(pub BTreeMap<u32, Pos>);

/// Colons qui se lèvent en formation (phase Entrees, après les ordres) : qui lit [`Leves`] se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Mobilisation;

/// Arrivées, examen des logements et demandes aux mairies (phase Logistique, avant [`Service`]) : qui
/// installe des colons se range avant.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Vie;

/// Colons mordus, bâtiments perdus (phase Combat) : les zombies se rangent avant.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Assauts;

/// Colons qui se relèvent (phase Nettoyage) : les zombies se rangent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Zombifications;

/// Plugin des colons.
pub struct ColonsPlugin;

impl Plugin for ColonsPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Colonies>("colons").inscrire_ressource::<Recensement>("colons.recensement");
        app.init_resource::<Colonies>()
            .init_resource::<Mairies>()
            .init_resource::<Recensement>()
            .init_resource::<vivre::Besoins>()
            .add_message::<Installes>()
            .add_message::<Demenager>()
            .add_message::<ColonExpose>()
            .add_message::<ColonZombifie>()
            .add_message::<Leves>()
            .add_message::<Engages>()
            .add_systems(FixedUpdate, recensement::relever.in_set(Phase::Tiles))
            .add_systems(
                FixedUpdate,
                mobilisation::lever.in_set(Phase::Entrees).in_set(Mobilisation).after(ReceptionOrdres),
            )
            .add_systems(
                FixedUpdate,
                (installer, travail::engager, vivre::examiner)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(Vie)
                    .after(crate::corps::Ramassage)
                    .after(crate::sante::Demandes)
                    .after(crate::energie::DemandesDesLieux)
                    .before(Service),
            )
            .add_systems(FixedUpdate, vivre::recevoir.in_set(Phase::Logistique).after(Service))
            .add_systems(FixedUpdate, (exposer, perdre).chain().in_set(Phase::Combat).in_set(Assauts))
            .add_systems(FixedUpdate, zombifier.in_set(Phase::Nettoyage).in_set(Zombifications));
    }

    fn finish(&self, app: &mut App) {
        let Some(p) = app.world().get_resource::<Donnees>().and_then(|d| d.0.clone()) else { return };
        // Illisibles : la vue contrôle le dit déjà.
        let Some(communes) = p.communes() else { return };
        let mairies = communes.communes().iter().filter_map(|c| Some((c.code, c.mairie?))).collect();
        app.insert_resource(Mairies(mairies));
    }
}

/// Départs, déménagements, puis arrivées de ce tick. Un groupe dont le logement a été perdu en route
/// s'entasse chez les voisins ; sans voisin, il meurt dehors.
fn installer(
    tick: Res<Tick>,
    (mut departs, mut demenagements): (MessageReader<Installes>, MessageReader<Demenager>),
    mut colonies: ResMut<Colonies>,
    mut morts: Morts,
) {
    let t = tick.0;
    for x in departs.read() {
        colonies.partir(x);
    }
    for x in demenagements.read() {
        let partis = colonies.retirer(x.de, x.nombre, t);
        if !partis.is_empty() {
            colonies.loger(&x.vers, partis, t);
        }
    }
    if colonies.en_route.first_key_value().is_none_or(|(arrivee, _)| *arrivee > t) {
        return;
    }
    let plus_tard = colonies.en_route.split_off(&(t + 1));
    let arrives = std::mem::replace(&mut colonies.en_route, plus_tard);
    for x in arrives.into_values().flatten() {
        let foyer = colonies.tiles.get_mut(&x.logement.cle.0).and_then(|h| h.foyers.get_mut(&x.logement.cle.1));
        let logement = match foyer {
            Some(f) => {
                f.attendus = f.attendus.saturating_sub(x.nombre);
                x.logement
            }
            None => match colonies.voisin(x.logement.devant()) {
                Some(l) => l,
                None => {
                    morts.mourir(x.logement.devant(), x.nombre as usize);
                    continue;
                }
            },
        };
        let premier = colonies.prochain;
        colonies.prochain = premier.wrapping_add(x.nombre);
        let colons = (0..x.nombre).map(|k| Colon::neuf(premier.wrapping_add(k), x.depuis)).collect();
        colonies.loger(&logement, colons, t);
    }
}

/// Des civils meurent : leurs corps tombent, et le moral des soldats qui sont là avec eux (A-18).
#[derive(SystemParam)]
pub struct Morts<'w> {
    tombes: MessageWriter<'w, Tombe>,
    perdus: MessageWriter<'w, CivilsPerdus>,
}

impl Morts<'_> {
    /// `nombre` civils meurent en `pos`.
    pub fn mourir(&mut self, pos: Pos, nombre: usize) {
        let nombre = nombre.min(usize::from(u16::MAX)) as u16;
        self.tombes.write(Tombe { pos, nombre });
        self.perdus.write(CivilsPerdus { pos, nombre });
    }
}

/// Un colon exposé est mordu : il quitte son dossier, et se relèvera au bout du délai du zombie. Lequel :
/// un hachage de (graine, bâtiment, tick, rang).
fn exposer(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    mut lus: MessageReader<ColonExpose>,
    mut colonies: ResMut<Colonies>,
    mut perdus: MessageWriter<CivilsPerdus>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    for (k, x) in lus.read().enumerate() {
        let Some(porte) = colonies.foyer(x.cle).map(|f| f.porte) else { continue };
        let Some(d) = colonies.phases[phase(x.cle)].get_mut(&x.cle).filter(|d| !d.colons.is_empty()) else {
            continue;
        };
        let i = hash3(graine ^ x.cle.1, tick.0, k as u64) % d.colons.len() as u64;
        d.colons.remove(i as usize);
        colonies.recompter(x.cle, tick.0);
        let delai = catalogue.zombie(x.genre).map_or(0, |z| u64::from(z.delai_zombification));
        let mordu = Mordu { cle: x.cle, porte, genre: x.genre };
        colonies.mordus.entry(tick.0 + delai).or_default().push(mordu);
        perdus.write(CivilsPerdus { pos: Pos { tile: x.cle.0, local: porte }, nombre: 1 });
    }
}

/// Un bâtiment perdu emporte ses colons, mordus compris : leurs corps sont devant la porte.
fn perdre(tick: Res<Tick>, mut lus: MessageReader<BatimentPerdu>, mut colonies: ResMut<Colonies>, mut deuil: Morts) {
    for b in lus.read() {
        let cle = (b.tile, b.batiment);
        let Some(porte) = colonies.foyer(cle).map(|f| Pos { tile: b.tile, local: f.porte }) else { continue };
        let mut morts = colonies.retirer(cle, u32::MAX, tick.0).len();
        for mordus in colonies.mordus.values_mut() {
            let avant = mordus.len();
            mordus.retain(|m| m.cle != cle);
            morts += avant - mordus.len();
        }
        if let Some(h) = colonies.tiles.get_mut(&b.tile) {
            h.foyers.remove(&b.batiment);
        }
        if morts > 0 {
            info!("bâtiment {} perdu : {morts} colons morts", b.batiment);
            deuil.mourir(porte, morts);
        }
    }
}

/// Les colons mordus dont le tick est venu se relèvent, devant la porte.
fn zombifier(tick: Res<Tick>, mut colonies: ResMut<Colonies>, mut zombifies: MessageWriter<ColonZombifie>) {
    if colonies.mordus.first_key_value().is_none_or(|(quand, _)| *quand > tick.0) {
        return;
    }
    let plus_tard = colonies.mordus.split_off(&(tick.0 + 1));
    let releves = std::mem::replace(&mut colonies.mordus, plus_tard);
    zombifies.write_batch(
        releves
            .into_values()
            .flatten()
            .map(|m| ColonZombifie { pos: Pos { tile: m.cle.0, local: m.porte }, genre: m.genre }),
    );
}
