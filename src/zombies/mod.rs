//! Zombies des tiles actives (ZOMBIES.md, P-04, P-26).
//!
//! Les zombies d'une tile active sont rangés dans un composant [`Zombies`]
//! posé sur l'entité de la tile : une liste et une grille d'occupation (au
//! plus [`PAR_CASE`] zombies par case de 2 m). C'est le rangement de P-26,
//! qui tenait 27 000 zombies en 2,3 ms par tick : une entité par zombie
//! coûterait plus cher en mémoire et en ordonnancement, pour rien.
//!
//! Un tick, en phase Mouvement :
//! 1. **marche**, en parallèle par tile : chaque zombie choisit son pas et le fait, dans
//!    l'ordre de sa tile, sans lire ni écrire les autres ([`marche`]) ;
//! 2. **passages de tile**, dans l'ordre des tiles, après tous les déplacements.
//!
//! Le résultat ne dépend donc pas du nombre de threads. Le hasard est un
//! hachage de (graine, identifiant, tick).
//!
//! Les zombies errent jusqu'à percevoir un humain ; ils le chassent alors, et
//! l'alerte se relaie de proche en proche ([`chasse`]) ; loin de tout humain, ils
//! sont en veille profonde et ne font qu'un pas par seconde ([`veille`]). Un tir entendu les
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
pub mod embarcations;
mod entassement;
pub mod feu;
mod instantane;
mod marche;
pub mod migration;
pub mod placement;
pub mod presence;
pub mod rangees;
mod regard;
pub mod stocks;
pub mod veille;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::rng::hash3;

use crate::app::{DepartEnCours, Phase, ScenarioEnCours, Tick};
use crate::catalogue::IdZombie;
use crate::incendies::fumee::Voilement;
use crate::paquets::en_parallele;
use crate::tiles::terrain::{self, P_ZOMBIE, Terrain};
use crate::tiles::{Donnees, MiseEnService, Rangement, TileActive, TilesActives};
pub use stocks::Stocks;
use veille::Eveil;

/// Zombies au plus par case de 2 m.
pub const PAR_CASE: u8 = 3;
/// Zombies au plus dans une tile active (A-01, P-04) : au-delà, ceux qui arrivent attendent
/// au bord, et ceux d'un compteur plus grand restent sans place, comptés.
pub const CAPACITE: usize = 65_000;
/// Zombies placés ou remis à leur place par tick, toutes tiles confondues (P-04 : une
/// activation étalée ne dépasse pas 3 ms par tick).
pub const LOT: u32 = 1_000; // analyse: autorise duree-en-ticks : un nombre de zombies, pas une durée

/// Au plus tant de zombies : leur boucle se fait sur place ([`crate::paquets`]).
const SUR_PLACE: usize = 256;

/// Une tile active où il y a des zombies.
type Peuplee<'a> = (&'a TileActive, Mut<'a, Zombies>);

/// Applique `avant` à toutes les tiles actives, et rend celles où il y a des zombies : une armée en garnison en tient des
/// centaines où il n'y en a aucun.
fn peuplees<'a>(tiles: &'a mut Query<(&TileActive, &mut Zombies)>, avant: impl Fn(&mut Zombies)) -> Vec<Peuplee<'a>> {
    let vue = tiles.iter_mut().map(|(tile, mut z)| {
        avant(&mut z);
        (tile, z)
    });
    vue.filter(|(_, z)| !z.liste.is_empty()).collect()
}

/// Applique `faire` à chacune de ces tiles, en parallèle, selon le nombre de leurs zombies.
fn par_tile(mut tiles: Vec<Peuplee>, faire: impl Fn(&TileActive, &mut Zombies) + Sync) {
    en_parallele(&mut tiles, SUR_PLACE, |(_, z)| z.liste.len(), |(tile, z)| faire(tile, z));
}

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
    /// Où les siens veillent, un humain n'étant pas loin ; ailleurs, ils sont en veille profonde. Refait
    /// à chaque tick.
    pub eveil: Eveil,
    /// Ceux qui passent dans une autre tile à ce tick.
    sorties: Vec<marche::Sortie>,
    /// Il s'y trouve peut-être un zombie qui n'erre pas, ou en feu. Presque partout il n'y en a pas : le savoir évite de les
    /// lire tous à chaque tick. Qui rend un zombie tel le note ici ; celui qui n'en trouve plus l'efface.
    en_quete: bool,
    en_feu: bool,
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
        let (en_quete, en_feu) = (true, true);
        Zombies {
            liste,
            occupation,
            sans_place,
            peuplement,
            eveil: Eveil::default(),
            sorties: Vec::new(),
            en_quete,
            en_feu,
        }
    }

    /// Ceux qui n'errent pas : en chasse, ou attirés.
    pub fn en_quete(&self) -> impl Iterator<Item = &Zombie> {
        let liste = if self.en_quete { self.liste.as_slice() } else { &[] };
        liste.iter().filter(|z| z.etat != Etat::Errance)
    }

    /// Un zombie de plus, qui peut déjà être en chasse ou en feu ; sa case est comptée à part.
    pub fn ajouter(&mut self, zombie: Zombie) {
        self.en_quete |= zombie.etat != Etat::Errance;
        self.en_feu |= zombie.brule != 0;
        self.liste.push(zombie);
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
            .add_systems(FixedUpdate, (marche::marcher, marche::passer).chain().in_set(Phase::Mouvement))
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

crate::etat::format::sauver_struct!(Zombie { id, genre, local, cap, etat, vitesse, but, alerte, fin, brule });

crate::etat::format::sauver_enum!(Etat { Errance, Chasse, Attire });
