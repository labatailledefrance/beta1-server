//! Zombies des tiles actives (ZOMBIES.md, P-04, P-26).
//!
//! Les zombies d'une tile active sont rangés dans un composant [`Zombies`]
//! posé sur l'entité de la tile : une liste et une grille d'occupation (au
//! plus [`PAR_CASE`] zombies par case de 2 m). C'est le rangement de P-26,
//! qui tenait 27 000 zombies en 2,3 ms par tick : une entité par zombie
//! coûterait plus cher en mémoire et en ordonnancement, pour rien.
//!
//! Un tick, en phase Mouvement :
//! 1. **décision**, en parallèle par tile : chaque zombie ne lit que sa tile ;
//! 2. **application**, dans l'ordre des tiles puis des zombies ;
//! 3. **passages de tile**, triés, après tous les déplacements.
//!
//! Le résultat ne dépend donc pas du nombre de threads. Le hasard est un
//! hachage de (graine, identifiant, tick).
//!
//! Les zombies errent jusqu'à percevoir un humain ; ils le chassent alors, et
//! l'alerte se relaie de proche en proche ([`chasse`]). Un tir entendu les
//! attire vers le tireur, comme une explosion ou la fumée d'un incendie.
//!
//! Le souffle d'une bombe tue ceux qui sont près du point d'impact ([`feu`]) ;
//! un zombie dans une case en feu s'enflamme, continue d'avancer en mettant le
//! feu à la végétation où il passe, et meurt quand le feu a détruit sa tête.
//!
//! L'eau douce ne les arrête pas (A-08) : ils marchent au fond, ralentis (`facteur_eau` au
//! catalogue), quelle que soit la profondeur, que les données ne donnent pas.
//!
//! Une construction ne les arrête que s'ils sont trop peu : entassés à son pied, ils montent
//! dessus ([`entassement`], A-05).
//!
//! **Activation étalée** (A-01, P-04, F-02) : une tile qui entre en service se peuple par
//! lots ([`LOT`] zombies par tick pour toutes les tiles), d'abord ses zombies rangés à sa
//! dernière désactivation ([`rangees`]), puis ceux de son compteur. Une tile de 20 000
//! zombies se peuple en une seconde. Pendant ce temps, elle reste inerte pour ses voisines :
//! aucun zombie n'y entre. Une tile active compte au plus [`CAPACITE`] zombies ; au-delà,
//! ceux qui arrivent attendent au bord, comme devant une case pleine.
//!
//! Les zombies des tiles inertes marchent aussi vers les bruits et les fumées, une tile après
//! l'autre ([`migration`], A-01).

pub mod batiments;
pub mod champs;
pub mod chasse;
mod entassement;
pub mod feu;
mod instantane;
pub mod migration;
pub mod placement;
pub mod presence;
pub mod rangees;
pub mod stocks;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::rng::{hash3, uniform};

use crate::app::{DT, DepartEnCours, Phase, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, IdZombie, TypeZombie};
use crate::corps::Corps;
use crate::incendies::fumee::Voilement;
use crate::tiles::terrain::{self, P_ZOMBIE, Terrain};
use crate::tiles::{Donnees, MiseEnService, Rangement, TileActive, TilesActives};
use entassement::Grimpeur;
use migration::Inertes;
pub use stocks::Stocks;

/// Zombies au plus par case de 2 m.
pub const PAR_CASE: u8 = 3;
/// Zombies au plus dans une tile active (A-01, P-04) : au-delà, ceux qui arrivent attendent
/// au bord, et ceux d'un compteur plus grand restent sans place, comptés.
pub const CAPACITE: usize = 65_000;
/// Zombies placés ou remis à leur place par tick, toutes tiles confondues (P-04 : une
/// activation étalée ne dépasse pas 3 ms par tick).
pub const LOT: u32 = 1_000; // analyse: autorise duree-en-ticks : un nombre de zombies, pas une durée

/// État d'un zombie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Etat {
    /// Il erre, au hasard, à petite vitesse.
    Errance,
    /// Il court vers son but : une proie vue, ou l'alerte d'un voisin.
    Chasse,
    /// Il court vers un bruit (un tir) ; il ne relaie pas d'alerte.
    Attire,
}

/// Un zombie.
#[derive(Debug, Clone, PartialEq)]
pub struct Zombie {
    /// Identifiant unique dans le monde.
    pub id: u32,
    /// Type (catalogue).
    pub genre: IdZombie,
    /// Position locale dans sa tile (m).
    pub local: [f32; 2],
    /// Cap (radians).
    pub cap: f32,
    /// État.
    pub etat: Etat,
    /// Vitesse lissée (m/s) : celle que voit un observateur, envoyée aux clients pour l'estime.
    pub vitesse: [f32; 2],
    /// But de la chasse.
    pub but: Pos,
    /// Tick de la dernière alerte (proie vue ou alerte relayée).
    pub alerte: u64,
    /// Tick où la chasse s'arrête sans nouvelle alerte.
    pub fin: u64,
    /// Tick où il a pris feu ; 0 : il ne brûle pas.
    pub brule: u64,
}

impl Zombie {
    /// Zombie en errance.
    pub fn new(id: u32, genre: IdZombie, local: [f32; 2], cap: f32) -> Zombie {
        let but = Pos { tile: beta1_common::geo::TileId { ix: 0, iy: 0 }, local: [0.0; 2] };
        Zombie { id, genre, local, cap, etat: Etat::Errance, vitesse: [0.0; 2], but, alerte: 0, fin: 0, brule: 0 }
    }
}

/// Décision d'un zombie pour ce tick.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Decision {
    cap: f32,
    pas: [f32; 2],
}

/// Peuplement d'une tile qui vient d'entrer en service : ce qui reste à placer.
#[derive(Debug, Clone, PartialEq)]
pub struct Peuplement {
    /// Zombies rangés à remettre à leur place ([`rangees::OCTETS`] chacun).
    pub ranges: Vec<u8>,
    /// Zombies rangés déjà remis.
    pub lus: u32,
    /// Graine du placement des zombies du compteur.
    pub graine: u64,
    /// Rangs des zombies du compteur déjà placés.
    pub place: u32,
    /// Zombies arrivés d'une tile voisine pendant qu'elle était inerte, à placer le long du bord par
    /// lequel ils sont entrés ([`placement::BORDS`]).
    pub arrivees: [u32; 4],
    /// Zombies du compteur à placer en tout (rangs `0..a_placer`).
    pub a_placer: u32,
    /// Type des zombies placés depuis le compteur.
    pub genre: IdZombie,
    /// Disques dégagés autour des groupes de départ : (centre local, rayon) en m.
    pub degages: Vec<([f32; 2], f32)>,
}

crate::etat::format::sauver_struct!(Peuplement { ranges, lus, graine, place, arrivees, a_placer, genre, degages });

impl Peuplement {
    /// Zombies qui attendent encore leur place.
    pub fn restants(&self) -> u32 {
        let ranges = (self.ranges.len() / rangees::OCTETS) as u32 - self.lus;
        ranges + self.arrivees.iter().sum::<u32>() + self.a_placer - self.place
    }
}

/// Zombies d'une tile active.
#[derive(Component, Debug, Clone)]
pub struct Zombies {
    /// Zombies, dans l'ordre d'arrivée.
    pub liste: Vec<Zombie>,
    /// Zombies par case.
    pub occupation: Vec<u8>,
    /// Zombies de la tile sans place (comptés, jamais perdus).
    pub sans_place: u32,
    /// Peuplement en cours : la tile est inerte pour ses voisines tant qu'il dure.
    pub peuplement: Option<Peuplement>,
    decisions: Vec<Decision>,
}

impl Zombies {
    /// Zombies d'une tile reprise d'un instantané : l'occupation des cases s'en déduit.
    pub fn repris(liste: Vec<Zombie>, sans_place: u32, peuplement: Option<Peuplement>) -> Zombies {
        let mut occupation = vec![0u8; beta1_common::tile::sections::GRID * beta1_common::tile::sections::GRID];
        for z in &liste {
            if let Some(o) = terrain::case(z.local).and_then(|k| occupation.get_mut(k)) {
                *o = o.saturating_add(1);
            }
        }
        Zombies { liste, occupation, sans_place, peuplement, decisions: Vec::new() }
    }

    /// Tous les zombies de la tile : placés, sans place, et ceux qui attendent la leur.
    pub fn total(&self) -> u32 {
        self.liste.len() as u32 + self.sans_place + self.peuplement.as_ref().map_or(0, Peuplement::restants)
    }

    /// La tile accepte un zombie venu d'une voisine : peuplée, et sous sa capacité.
    pub fn accueille(&self) -> bool {
        self.peuplement.is_none() && self.liste.len() < CAPACITE
    }

    /// Place jusqu'à `budget` zombies du peuplement en cours (il le décompte) ; le peuplement
    /// s'achève quand tous ont une place, ou sont comptés sans place.
    fn peupler(&mut self, terrain: &Terrain, budget: &mut u32, prochain: &mut u32) {
        let Some(mut p) = self.peuplement.take() else { return };
        let mut id = || {
            let id = *prochain;
            *prochain = prochain.wrapping_add(1);
            id
        };
        // Les rangés d'abord, à leur place si elle est encore libre ; sinon placés comme ceux
        // du compteur.
        let ranges = (p.ranges.len() / rangees::OCTETS) as u32;
        while *budget > 0 && p.lus < ranges {
            let (local, cap, genre) = rangees::decoder(&p.ranges, p.lus as usize);
            p.lus += 1;
            *budget -= 1;
            let libre = terrain::case(local)
                .filter(|&c| terrain.passage[c] & P_ZOMBIE != 0 && self.occupation[c] < PAR_CASE)
                .filter(|_| self.liste.len() < CAPACITE);
            match libre {
                Some(c) => {
                    self.occupation[c] += 1;
                    self.liste.push(Zombie::new(id(), genre, local, cap));
                }
                None => p.a_placer += 1,
            }
        }
        // Puis ceux arrivés par un bord, le long de lui ; sans place libre, comme ceux du compteur.
        while *budget > 0
            && p.lus == ranges
            && let Some(bord) = p.arrivees.iter().position(|&n| n > 0)
        {
            let graine = hash3(p.graine, bord as u64, u64::from(p.arrivees[bord]));
            p.arrivees[bord] -= 1;
            *budget -= 1;
            let place = placement::au_bord(terrain, &self.occupation, bord, graine);
            match place.filter(|_| self.liste.len() < CAPACITE) {
                Some((local, cap, case)) => {
                    self.occupation[case] += 1;
                    self.liste.push(Zombie::new(id(), p.genre, local, cap));
                }
                None => p.a_placer += 1,
            }
        }
        if p.lus == ranges && p.arrivees == [0; 4] {
            let n = (p.a_placer - p.place).min(*budget);
            let place = (CAPACITE.saturating_sub(self.liste.len()) as u32).min(n);
            let mut poses = Vec::with_capacity(place as usize);
            let rangs = u64::from(p.place)..u64::from(p.place + place);
            self.sans_place +=
                placement::poser_rangs(terrain, &mut self.occupation, &mut poses, rangs, p.graine, &p.degages);
            self.sans_place += n - place;
            self.liste.extend(poses.into_iter().map(|(local, cap)| Zombie::new(id(), p.genre, local, cap)));
            p.place += n;
            *budget -= n;
        }
        if p.restants() > 0 {
            self.peuplement = Some(p);
        }
    }
}

/// Prochain identifiant de zombie.
#[derive(Resource, Debug, Default)]
pub struct ProchainZombie(pub u32);

/// Disques sans zombie au départ : (centre, rayon), autour des groupes du scénario (ceux de
/// ses formations compris), posés par l'`App`.
#[derive(Resource, Debug, Clone, Default)]
pub struct Degages(pub Vec<(Pos, f32)>);

/// Plugin des zombies ; demande les ressources [`Donnees`], [`DepartEnCours`] et [`ScenarioEnCours`].
pub struct ZombiesPlugin;

impl Plugin for ZombiesPlugin {
    fn finish(&self, app: &mut App) {
        // Compteurs de départ de toutes les tiles de l'index national.
        let debut = std::time::Instant::now();
        let stocks = match &app.world().resource::<Donnees>().0 {
            Some(p) => Stocks::depart(&p.national, &app.world().resource::<DepartEnCours>().0),
            None => Stocks::default(),
        };
        info!(
            "zombies au départ : {} sur {} tiles, compteurs en {:.0} ms",
            stocks.total(),
            stocks.tous().len(),
            debut.elapsed().as_secs_f64() * 1000.0
        );
        app.insert_resource(stocks);
    }

    fn build(&self, app: &mut App) {
        instantane::inscrire(app);
        app.init_resource::<ProchainZombie>()
            .init_resource::<Degages>()
            .init_resource::<Stocks>()
            .init_resource::<rangees::Rangees>()
            .init_resource::<migration::Appels>()
            .add_message::<chasse::Morsure>()
            .add_message::<chasse::Zombification>()
            .init_resource::<chasse::Bruits>()
            .init_resource::<champs::Champs>()
            .add_systems(FixedUpdate, champs::mettre_a_jour.in_set(Phase::Decision))
            .add_systems(FixedUpdate, rangees::ranger.in_set(Rangement))
            .add_systems(FixedUpdate, (peupler, migration::migrer).chain().in_set(Phase::Tiles).after(MiseEnService))
            .add_systems(
                FixedUpdate,
                (chasse::percevoir, chasse::relayer).chain().in_set(Phase::Perception).after(Voilement),
            )
            .add_systems(FixedUpdate, (decider, deplacer).chain().in_set(Phase::Mouvement))
            .init_resource::<chasse::Abattus>()
            .init_resource::<batiments::ZombiesDedans>()
            .add_message::<batiments::AbattuDedans>()
            .init_resource::<feu::Pertes>()
            .add_systems(FixedUpdate, feu::eclair.in_set(crate::explosions::Effets))
            .add_systems(
                FixedUpdate,
                (
                    chasse::abattre,
                    feu::enflammer,
                    feu::bruler,
                    chasse::entendre,
                    crate::etat::lus::<crate::incendies::Fumee>,
                    migration::noter,
                    // Seuls les zombies déjà entrés, qui ont essuyé les tirs de la seconde, mordent.
                    (batiments::perir, batiments::abattre, batiments::mordre).chain(),
                    batiments::entrer,
                    chasse::contacts.in_set(chasse::Contacts),
                )
                    .chain()
                    .in_set(Phase::Combat)
                    .after(crate::unites::combat::Tirs)
                    .after(crate::incendies::Propagation)
                    .before(crate::colons::Assauts),
            )
            .add_systems(
                FixedUpdate,
                (chasse::relever, batiments::sortir)
                    .chain()
                    .in_set(Phase::Nettoyage)
                    .after(crate::unites::Pertes)
                    .after(crate::unites::Deceder)
                    .after(crate::colons::Zombifications),
            );
    }
}

/// Peuple les tiles en service, dans l'ordre des tiles, [`LOT`] zombies par tick en tout : une
/// tile qui vient d'entrer en service vide son compteur et reprend sa rangée, puis se peuple.
/// Le compteur fait foi : une rangée qui en a plus perd les derniers, une qui en a moins en
/// place d'autres (une tile hors de l'index n'a que sa rangée).
#[allow(clippy::too_many_arguments)]
pub(crate) fn peupler(
    tick: Res<Tick>,
    (scenario, degages): (Res<ScenarioEnCours>, Res<Degages>),
    donnees: Res<Donnees>,
    mut stocks: ResMut<Stocks>,
    mut rangees: ResMut<rangees::Rangees>,
    actives: Res<TilesActives>,
    nouvelles: Query<&TileActive, Without<Zombies>>,
    mut en_cours: Query<(&TileActive, &mut Zombies)>,
    mut prochain: ResMut<ProchainZombie>,
    mut commands: Commands,
) {
    let mut budget = LOT;
    for (t, &e) in &actives.0 {
        if let Ok((tile, mut z)) = en_cours.get_mut(e) {
            if budget > 0 && z.peuplement.is_some() {
                z.peupler(&tile.terrain, &mut budget, &mut prochain.0);
            }
            continue;
        }
        let Ok(tile) = nouvelles.get(e) else { continue };
        let (graine, genre) = scenario.0.as_ref().map_or((0, IdZombie(0)), |s| (s.graine, s.type_zombie));
        // Hors de l'index (mer, hors des données) : pas de compteur.
        let compteur = donnees.0.as_ref().and_then(|p| p.national.rank(*t)).map(|k| stocks.prendre(k));
        let rangee = rangees.retirer(*t);
        let deja = rangee.is_some();
        let (rangees::Rangee { octets: mut ranges, mut a_placer, .. }, mut arrivees) = rangee.unwrap_or_default();
        if let Some(n) = compteur {
            let total = (ranges.len() / rangees::OCTETS) as u32 + a_placer + arrivees.iter().sum::<u32>();
            if n >= total {
                a_placer += n - total;
            } else {
                let mut trop = total - n;
                for x in std::iter::once(&mut a_placer).chain(&mut arrivees) {
                    let moins = trop.min(*x);
                    *x -= moins;
                    trop -= moins;
                }
                ranges.truncate(ranges.len() - trop as usize * rangees::OCTETS);
            }
        }
        // Disques dégagés autour des groupes de départ, dans le repère de la tile.
        let centre = Pos { tile: *t, local: [0.0; 2] };
        let degages: Vec<([f32; 2], f32)> = degages
            .0
            .iter()
            .map(|&(p, r)| (centre.vector_to(p), r))
            .filter(|(v, r)| v[0].abs() < 500.0 + r && v[1].abs() < 500.0 + r)
            .collect();
        // Première activation : le placement ne dépend que de la tile ; ensuite, du tick.
        let graine_tile = hash3(graine, t.ix as u32 as u64, t.iy as u32 as u64);
        let graine = if deja { hash3(graine_tile, tick.0, 0x5045_5550) } else { graine_tile };
        let p = Peuplement { ranges, lus: 0, graine, place: 0, arrivees, a_placer, genre, degages };
        if p.restants() > 0 {
            debug!(ix = t.ix, iy = t.iy, "tile : {} zombies à placer", p.restants());
        }
        let mut z = Zombies::repris(Vec::new(), 0, Some(p));
        z.peupler(&tile.terrain, &mut budget, &mut prochain.0);
        commands.entity(e).insert(z);
    }
}

/// Décision en errance : nouveau cap de temps en temps, petit pas devant soi.
fn decision_errance(z: &Zombie, tz: &TypeZombie, terrain: &Terrain, tick: u64, graine: u64) -> Decision {
    let mut cap = z.cap;
    if (z.id as u64 + tick).is_multiple_of(tz.periode_cap as u64) {
        cap = uniform(hash3(graine, z.id as u64, tick)) * std::f32::consts::TAU;
    }
    let mut v = tz.vitesse_errance * entassement::allure(z, tz, terrain);
    // Chacun sa vitesse, de -écart à +écart.
    v *= 1.0 - tz.ecart_vitesse + 2.0 * tz.ecart_vitesse * (z.id % 64) as f32 / 64.0;
    let (s, c) = cap.sin_cos();
    Decision { cap, pas: [c * v * DT, s * v * DT] }
}

/// Pente du champ mêlée à l'écart individuel du zombie (ZOMBIES.md, P-24) : un vecteur à lui,
/// réorienté à chaque période de cap, de poids `ecart_direction`. La foule s'étale au lieu
/// d'avancer en colonne, et descend toujours le champ (poids sous 1).
fn ecarter(pente: [f32; 2], z: &Zombie, tz: &TypeZombie, tick: u64, graine: u64) -> [f32; 2] {
    if tz.ecart_direction <= 0.0 {
        return pente;
    }
    let periode = u64::from(tz.periode_cap).max(1);
    let a =
        uniform(hash3(graine ^ 0xEC47, u64::from(z.id), (tick + u64::from(z.id)) / periode)) * std::f32::consts::TAU;
    let (s, c) = a.sin_cos();
    let v = [pente[0] + tz.ecart_direction * c, pente[1] + tz.ecart_direction * s];
    let n = v[0].hypot(v[1]);
    if n > 0.0 { [v[0] / n, v[1] / n] } else { pente }
}

/// Course dans la direction `dir` (unitaire, ou nulle : il attend).
fn decision_de_course(z: &Zombie, tz: &TypeZombie, terrain: &Terrain, dir: [f32; 2]) -> Decision {
    let mut v = tz.vitesse_course * entassement::allure(z, tz, terrain);
    v *= 1.0 - tz.ecart_vitesse + 2.0 * tz.ecart_vitesse * (z.id % 64) as f32 / 64.0;
    let cap = if dir == [0.0; 2] { z.cap } else { dir[1].atan2(dir[0]) };
    Decision { cap, pas: [dir[0] * v * DT, dir[1] * v * DT] }
}

/// Phase 1 : décisions, en parallèle par tile (lecture de sa seule tile).
fn decider(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    champs: Res<champs::Champs>,
    mut tiles: Query<(&TileActive, &mut Zombies)>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    // Une tile par lot : une tile, c'est déjà des milliers de zombies.
    let lots = bevy::ecs::batching::BatchingStrategy::fixed(1);
    tiles.par_iter_mut().batching_strategy(lots).for_each(|(tile, mut z)| {
        let z = &mut *z;
        z.decisions.clear();
        for zombie in z.liste.iter_mut() {
            // Le genre vient du scénario, validé au chargement : toujours dans le catalogue.
            let tz = &catalogue.zombies()[zombie.genre.0 as usize];
            let chasse =
                if zombie.etat == Etat::Errance { None } else { chasse::pas_de_chasse(zombie, tz, tile.id, tick.0) };
            // Loin du but, la pente du champ contourne les obstacles ; près, ou hors du champ, tout droit.
            let chasse = chasse.map(|dir| {
                let p = Pos { tile: tile.id, local: zombie.local };
                if dir == [0.0; 2] || p.distance(zombie.but) < champs::DROIT {
                    return dir;
                }
                match champs.de(zombie.etat).and_then(|c| c.pente(p)) {
                    Some(pente) => ecarter(pente, zombie, tz, tick.0, graine),
                    None => dir,
                }
            });
            let d = match chasse {
                Some(dir) => decision_de_course(zombie, tz, &tile.terrain, dir),
                None => decision_errance(zombie, tz, &tile.terrain, tick.0, graine),
            };
            z.decisions.push(d);
        }
    });
}

/// Passage de tile demandé : (tile de départ, rang du zombie, arrivée, case de départ), et ce qu'il
/// peut franchir de l'autre côté.
struct Sortie {
    depart: Entity,
    rang: usize,
    arrivee: Pos,
    case: usize,
    grimpeur: Grimpeur,
}

/// Un zombie entre-t-il sur la case `k` ? Praticable, ou fermée par un obstacle qu'il franchit
/// (A-05) ; `grimpeur` n'est calculé que devant un obstacle.
fn entre(terrain: &Terrain, k: usize, tz: &TypeZombie, grimpeur: impl FnOnce() -> Grimpeur) -> bool {
    terrain.passage[k] & P_ZOMBIE != 0 || terrain.fermees.get(&(k as u32)).is_some_and(|f| grimpeur().passe(f, tz))
}

/// Phases 2 et 3 : déplacements dans l'ordre des tiles, puis passages de tile, triés.
fn deplacer(
    actives: Res<TilesActives>,
    catalogue: Res<Catalogue>,
    corps: Res<Corps>,
    donnees: Res<Donnees>,
    (mut stocks, mut rangees): (ResMut<Stocks>, ResMut<rangees::Rangees>),
    mut tiles: Query<(&TileActive, &mut Zombies)>,
) {
    // Le genre vient du scénario, validé au chargement : toujours dans le catalogue.
    let type_de = |z: &Zombie| &catalogue.zombies()[z.genre.0 as usize];
    let mut sorties: Vec<Sortie> = Vec::new();
    for &e in actives.0.values() {
        let Ok((tile, mut z)) = tiles.get_mut(e) else { continue };
        let z = &mut *z;
        let terrain = &tile.terrain;
        for (rang, (zombie, d)) in z.liste.iter_mut().zip(&z.decisions).enumerate() {
            zombie.cap = d.cap;
            let Some(k0) = terrain::case(zombie.local) else { continue };
            // Devant un obstacle : sa hauteur et le tas à son pied, le même pour les trois pas essayés.
            let mut devant: Option<Grimpeur> = None;
            let mut bouge = false;
            let mut sort = false;
            let mut fait = [0.0f32; 2];
            // Le pas entier, sinon glisser le long d'un obstacle (x seul, puis y seul).
            for pas in [d.pas, [d.pas[0], 0.0], [0.0, d.pas[1]]] {
                if pas == [0.0, 0.0] {
                    continue;
                }
                let n = Pos { tile: tile.id, local: [zombie.local[0] + pas[0], zombie.local[1] + pas[1]] }.normalized();
                let mut grimpeur =
                    || *devant.get_or_insert_with(|| Grimpeur::new(zombie, tile.id, terrain, &z.occupation, &corps));
                if n.tile != tile.id {
                    let grimpeur = grimpeur();
                    sorties.push(Sortie { depart: e, rang, arrivee: n, case: k0, grimpeur });
                    sort = true;
                    fait = pas;
                    break;
                }
                let Some(k1) = terrain::case(n.local) else { continue };
                if (k1 != k0 && z.occupation[k1] >= PAR_CASE) || !entre(terrain, k1, type_de(zombie), grimpeur) {
                    continue;
                }
                z.occupation[k0] -= 1;
                z.occupation[k1] += 1;
                zombie.local = n.local;
                zombie.cap = d.pas[1].atan2(d.pas[0]);
                bouge = true;
                fait = pas;
                break;
            }
            // Lissage sur une seconde environ (P-26).
            for k in 0..2 {
                zombie.vitesse[k] = zombie.vitesse[k] * 0.85 + fait[k] / DT * 0.15;
            }
            if !bouge && !sort {
                // Bloqué : il se détourne.
                zombie.cap += 2.0;
            }
        }
    }
    // Passages de tile, dans l'ordre des tiles de départ puis des zombies.
    let mut partis: Vec<(Entity, usize)> = Vec::new();
    for s in &sorties {
        let arrivee = actives.0.get(&s.arrivee.tile).copied();
        let tz = tiles.get(s.depart).ok().and_then(|(_, z)| z.liste.get(s.rang)).map(type_de);
        let place = arrivee.zip(tz).and_then(|(a, tz)| {
            let (tile, z) = tiles.get(a).ok()?;
            // Tile qui se peuple, ou pleine : il attend au bord (A-01).
            if !z.accueille() {
                return None;
            }
            let k1 = terrain::case(s.arrivee.local)?;
            (z.occupation[k1] < PAR_CASE && entre(&tile.terrain, k1, tz, || s.grimpeur)).then_some((a, k1))
        });
        let Ok((tile, mut depart)) = tiles.get_mut(s.depart) else { continue };
        let Some((a, k1)) = place else {
            // Il poursuit quelque chose dans une tile inerte : il en rejoint le compteur (P-04).
            let zombie = &depart.liste[s.rang];
            let suit = arrivee.is_none() && zombie.etat != Etat::Errance && zombie.brule == 0;
            if let Some(p) = donnees.0.as_ref().filter(|_| suit) {
                let mut inertes = Inertes { index: &p.national, stocks: &mut stocks, rangees: &mut rangees };
                if inertes.arriver(s.arrivee.tile, migration::entree(tile.id, s.arrivee.tile), 1) == 1 {
                    depart.occupation[s.case] -= 1;
                    partis.push((s.depart, s.rang));
                    continue;
                }
            }
            // Bord d'une tile inerte, qui se peuple ou pleine, ou case pleine : il se détourne
            // (bord réfléchissant, P-04).
            depart.liste[s.rang].cap += 2.0;
            continue;
        };
        depart.occupation[s.case] -= 1;
        let mut zombie = depart.liste[s.rang].clone();
        zombie.local = s.arrivee.local;
        partis.push((s.depart, s.rang));
        if let Ok((_, mut z)) = tiles.get_mut(a) {
            z.occupation[k1] += 1;
            z.liste.push(zombie);
        }
    }
    // Retrait des partis, en ordre décroissant de rang pour garder les indices valides.
    partis.sort_by_key(|p| std::cmp::Reverse(p.1));
    for (e, rang) in partis {
        if let Ok((_, mut z)) = tiles.get_mut(e) {
            z.liste.remove(rang);
        }
    }
}

crate::etat::format::sauver_struct!(Zombie { id, genre, local, cap, etat, vitesse, but, alerte, fin, brule });

impl crate::etat::format::Sauver for Etat {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.u8(match self {
            Etat::Errance => 0,
            Etat::Chasse => 1,
            Etat::Attire => 2,
        });
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => Etat::Errance,
            1 => Etat::Chasse,
            2 => Etat::Attire,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l_ecart_individuel_descend_toujours_le_champ() {
        let catalogue = crate::catalogue::charger(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods")),
            &["base".to_owned()],
        )
        .unwrap();
        let mut tz = catalogue.zombies()[0].clone();
        let pente = [0.6, 0.8];
        let mut directions = std::collections::BTreeSet::new();
        for id in 0..200 {
            let z = Zombie::new(id, IdZombie(0), [0.0; 2], 0.0);
            let d = ecarter(pente, &z, &tz, 1000, 7);
            assert!((d[0].hypot(d[1]) - 1.0).abs() < 1e-5);
            // Toujours vers le bas du champ, à moins d'une vingtaine de degrés.
            assert!(d[0] * pente[0] + d[1] * pente[1] > 0.93, "{d:?}");
            assert_eq!(d, ecarter(pente, &z, &tz, 1000, 7), "même tick, même écart");
            directions.insert((d[0] * 100.0).round() as i32);
        }
        assert!(directions.len() > 20, "des écarts différents d'un zombie à l'autre");
        // Une période de cap plus tard, il s'est réorienté.
        let z = Zombie::new(3, IdZombie(0), [0.0; 2], 0.0);
        let p = u64::from(tz.periode_cap);
        assert_ne!(ecarter(pente, &z, &tz, 1000, 7), ecarter(pente, &z, &tz, 1000 + p, 7));
        tz.ecart_direction = 0.0;
        assert_eq!(ecarter(pente, &z, &tz, 1000, 7), pente);
    }
}
