//! Incendies (SYSTEMES, feu ; A-06) : la végétation brûle case par case, **partout** (P-27 :
//! pas d'agrégation), y compris dans les tiles inertes, sans les activer.
//!
//! Une case de 2 m de végétation (un [combustible] par classe de l'occupation du sol) est
//! intacte, **en feu** jusqu'à sa fin de combustion, puis **brûlée**, pour toujours.
//!
//! **Structure taillée pour des millions de cases en feu** (P-27 : 26 millions d'un coup pour
//! une TNA par temps sec) :
//! - par tile, trois masques de bits (en feu, brûlée, promise à un allumage nucléaire) et le
//!   combustible de chaque case : rien n'est stocké par case en feu ;
//! - un **agenda** de ticks : un anneau de paquets (2¹⁵ ticks, environ 27 min) et un
//!   débordement ; un événement tient dans un `u64` (précalculé, nature, tile, case) ; chaque
//!   paquet est trié avant d'être joué : rien ne dépend de l'ordre d'insertion ni des threads ;
//! - un **agenda nucléaire** à part, précalculé en tâche de fond depuis le tir ([`eclair`]) :
//!   allumage de chaque case à son heure, fin de combustion, voisines.
//!
//! **Propagation en temps d'arrivée.** Quand une case s'allume, elle programme pour chacune de
//! ses huit voisines combustibles le tick où le feu l'atteindra : distance / vitesse du feu dans
//! cette direction, avec un écart propre à la case. Une arrivée programmée en double se règle
//! d'elle-même : la plus tôt sort la première, les suivantes trouvent la case en feu. C'est
//! l'algorithme de Dijkstra déroulé au fil du temps réel. Un tick chargé (plus de
//! [`SEUIL_PARALLELE`] événements) est joué en deux phases parallèles par tile : allumer et
//! éteindre, puis, l'état figé, programmer ; même résultat sur un thread.
//!
//! **Vitesse** : celle du combustible (sans vent, végétation sèche), multipliée par
//! exp(facteur × vent dans le sens de la propagation), par l'effet de la **pente** ([`sol`]), de
//! l'**humidité** de l'air et de la **pluie** ; la météo réelle de la tile qui s'allume (A-11), et le vent des **tempêtes
//! de feu** ([`tempete`]). Une **forte pluie** éteint les cases en feu, l'**eau** des lances et des
//! bombardiers d'eau aussi, et protège les autres un temps ([`eau`]).
//!
//! **Tiles inertes** : le feu y brûle sans les activer. Le combustible d'une tile active vient
//! de son terrain ; celui d'une tile inerte est lu en tâche de fond, mis en service à un tick
//! fixé ([`ATTENTE_TILE`]) ; les événements qui l'attendent sont reportés à ce tick.
//!
//! Ce qui l'allume : les bombes incendiaires ([`crate::frappes`]), les zombies en feu et les
//! flammes ([`Allumage`]), l'éclair d'une explosion nucléaire ([`eclair`]). Il dégage une
//! **fumée** qui attire les zombies, voile la vue et intoxique sous le vent ([`fumee`]), et les zombies
//! pris dans une case en feu s'enflamment. Il gagne les constructions et les dépôts, et eux la végétation ([`objets`]).
//!
//! [combustible]: crate::catalogue::TypeCombustible

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task};

use beta1_common::codec::{Reader, Writer};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{MeteoLocale, Plages};
use beta1_common::rng::{hash3, uniform};
use beta1_common::tempete::{Comptes, Tempete, maille};
use beta1_common::tile::sections::{CELLS, GRID};

use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, TypeCombustible};
use crate::etat::{Inscrire, Morceaux, Rang, Sauver, Section, lire as lire_section, reprendre_ressource};
use crate::explosions::Eclair;
use crate::meteo::{Horloge, Meteo};
use crate::tiles::terrain::{CASE, case, centre_de_case};
use crate::tiles::{Donnees, TileActive, TilesActives};

pub mod eau;
pub mod eclair;
pub mod fumee;
pub mod objets;
mod sol;
pub mod tempete;

use eau::{Arrosage, Mouillees};
pub use sol::Sol;
use tempete::{Brasier, Champ, Champs};

/// Humidité de l'air (%) à laquelle le feu va à pleine vitesse.
const HUMIDITE_SECHE: f32 = 20.0;
/// Pluie (mm/h) au-delà de laquelle le feu ne se propage plus et les cases en feu s'éteignent.
pub const PLUIE_EXTINCTION: f32 = beta1_common::protocol::PLUIE_FORTE;
/// Écart de vitesse d'une case à l'autre (fraction) : un front irrégulier.
const ECART: f32 = 0.3;
/// Période de la fumée et de l'extinction par la pluie (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);
/// Délai de lecture du combustible d'une tile inerte (ticks).
pub const ATTENTE_TILE: u64 = crate::app::secondes(1);
/// Au-delà de ce nombre d'événements, un tick est joué sur tous les threads.
pub const SEUIL_PARALLELE: usize = 20_000;
/// Taille de l'anneau de l'agenda (ticks).
const ANNEAU: u64 = 1 << 15;
/// Mots d'un masque de bits d'une tile.
const MOTS: usize = CELLS.div_ceil(64);
/// Combustible d'une case sans végétation.
pub const AUCUN: u8 = beta1_common::allumage::AUCUN;
/// Événement précalculé : ses suites (fin, voisines) sont déjà programmées.
pub const PRECALCULE: u64 = 1 << 43;

/// Les huit voisines, dans un ordre fixe.
const VOISINES: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

/// Allumer la végétation à cet endroit (un zombie en feu, une flamme…) ; sans effet
/// si la case n'est pas combustible, déjà en feu ou brûlée.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Allumage {
    /// Où.
    pub pos: Pos,
}

/// Les flammes d'une munition incendiaire atteignent `pos` (phase Combat) : les bâtiments à leur portée peuvent prendre feu
/// ([`crate::batiments`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Flammes {
    /// Où.
    pub pos: Pos,
    /// Jusqu'où elles vont (m).
    pub rayon: f32,
}

/// Une fumée, une fois par seconde : les zombies qui la voient ou la sentent y vont, comme vers un
/// bruit ; le vent et la météo la portent ([`crate::zombies::chasse`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Fumee {
    /// Où, au sol (d'un incendie : au milieu des cases en feu de la tile).
    pub de: Pos,
    /// Sa portée par temps calme (m), pour un incinérateur (A-16) ; `None` : un incendie, à la portée
    /// du type de zombie.
    pub portee: Option<f32>,
}

crate::etat::format::sauver_struct!(Fumee { de, portee });

/// Masque de bits d'une tile, une case par bit ; vide tant que rien n'y est posé.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Masque(Vec<u64>);

impl Masque {
    /// La case `k` est-elle posée ?
    pub fn contient(&self, k: u32) -> bool {
        self.0.get(k as usize / 64).is_some_and(|m| m >> (k % 64) & 1 == 1)
    }
    fn poser(&mut self, k: u32) {
        if self.0.is_empty() {
            self.0 = vec![0; MOTS];
        }
        self.0[k as usize / 64] |= 1 << (k % 64);
    }
    fn oter(&mut self, k: u32) {
        if let Some(m) = self.0.get_mut(k as usize / 64) {
            *m &= !(1 << (k % 64));
        }
    }
    /// Cases posées des colonnes `i` et des lignes `j`, bornes comprises.
    fn dans(&self, i: [usize; 2], j: [usize; 2]) -> impl Iterator<Item = u32> + '_ {
        (j[0]..=j[1]).flat_map(move |j| {
            let (a, b) = (j * GRID + i[0], j * GRID + i[1]);
            (a / 64..=b / 64)
                .filter_map(move |w| self.0.get(w).filter(|m| **m != 0).map(|&m| (w, m)))
                .flat_map(|(w, m)| (0..64).filter(move |b| m >> b & 1 == 1).map(move |b| w * 64 + b))
                .filter(move |k| (a..=b).contains(k))
                .map(|k| k as u32)
        })
    }
    /// Cases posées, dans l'ordre.
    pub fn cases(&self) -> impl Iterator<Item = u32> + '_ {
        self.0
            .iter()
            .enumerate()
            .filter(|(_, m)| **m != 0)
            .flat_map(|(w, &m)| (0..64).filter(move |b| m >> b & 1 == 1).map(move |b| (w * 64 + b) as u32))
    }
    /// Plages de cases posées, tirées des mots (le coût suit le nombre de plages).
    pub fn plages(&self) -> Plages {
        let mut v = Vec::new();
        let mut debut: Option<u32> = None;
        for (i, &m) in self.0.iter().enumerate() {
            let base = (i * 64) as u32;
            let mut bit = 0u32;
            while bit < 64 {
                let reste = m >> bit;
                if let Some(d) = debut {
                    bit += reste.trailing_ones();
                    if bit < 64 {
                        v.push((d, base + bit));
                        debut = None;
                    }
                } else {
                    if reste == 0 {
                        break;
                    }
                    bit += reste.trailing_zeros();
                    debut = Some(base + bit);
                }
            }
        }
        if let Some(d) = debut {
            v.push((d, (self.0.len() * 64).min(CELLS) as u32));
        }
        Plages(v)
    }
    /// Mots non nuls (indice, mot), pour l'empreinte.
    pub fn mots(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.0.iter().copied().enumerate().filter(|(_, m)| *m != 0)
    }
}

/// Feu d'une tile.
#[derive(Debug, Clone, PartialEq)]
pub struct FeuDeTile {
    /// La tile.
    pub id: TileId,
    /// Cases en feu.
    pub en_feu: Masque,
    /// Cases brûlées.
    pub brulees: Masque,
    /// Cases promises à un allumage nucléaire (pas reprogrammées par leurs voisines).
    promises: Masque,
    /// Combustible de chaque case, et pente.
    sol: Sol,
    /// Cases en feu.
    pub nb_en_feu: u32,
    /// Cases en feu de chaque maille ([`tempete`]).
    comptes: Comptes,
    /// Cases brûlées.
    pub nb_brulees: u32,
    /// Cases mouillées.
    pub mouillees: Mouillees,
    /// Objets en feu ([`objets`]) : la case de leur centre, le rayon de leurs flammes (m).
    pub objets: BTreeMap<u32, u8>,
    /// Tick du dernier changement (0 : aucun) : l'envoi aux clients le suit.
    pub version: u64,
}

impl FeuDeTile {
    fn vide(id: TileId) -> FeuDeTile {
        FeuDeTile {
            id,
            en_feu: Masque::default(),
            brulees: Masque::default(),
            promises: Masque::default(),
            sol: Sol::default(),
            nb_en_feu: 0,
            comptes: Comptes::default(),
            nb_brulees: 0,
            mouillees: Mouillees::default(),
            objets: BTreeMap::new(),
            version: 0,
        }
    }
    /// La case `k` prend feu.
    fn allumer(&mut self, k: u32, t: u64) {
        self.en_feu.poser(k);
        self.promises.oter(k);
        self.nb_en_feu += 1;
        self.comptes[maille(k)] += 1;
        self.version = t;
    }
    /// La case `k` s'éteint, brûlée ; rend si elle était en feu.
    fn eteindre(&mut self, k: u32, t: u64) -> bool {
        if !self.en_feu.contient(k) {
            return false;
        }
        self.en_feu.oter(k);
        self.brulees.poser(k);
        self.nb_en_feu -= 1;
        self.comptes[maille(k)] -= 1;
        self.nb_brulees += 1;
        self.version = t;
        true
    }
    /// La case est brûlée.
    pub fn brulee(&self, k: u32) -> bool {
        self.brulees.contient(k)
    }
    /// Cases brûlées, dans l'ordre.
    pub fn cases_brulees(&self) -> impl Iterator<Item = u32> + '_ {
        self.brulees.cases()
    }
    /// Cases en feu, dans l'ordre.
    pub fn cases_en_feu(&self) -> impl Iterator<Item = u32> + '_ {
        self.en_feu.cases()
    }
}

/// Événement : reporté par l'eau (bit 44, [`eau`]), précalculé (bit 43), nature (bit 42 : éteindre),
/// tile (24 bits), case (18 bits).
pub fn evenement(eteindre: bool, tuile: u32, case: u32) -> u64 {
    (u64::from(eteindre) << 42) | (u64::from(tuile) << 18) | u64::from(case)
}

fn lire(e: u64) -> (bool, bool, u32, u32) {
    (e >> 43 & 1 == 1, e >> 42 & 1 == 1, (e >> 18 & 0xff_ffff) as u32, (e & 0x3_ffff) as u32)
}

/// Fusion de deux paquets triés.
fn fusion(a: Vec<u64>, b: Vec<u64>) -> Vec<u64> {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] <= b[j] {
            out.push(a[i]);
            i += 1;
        } else {
            out.push(b[j]);
            j += 1;
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

/// Agenda : un anneau de paquets de ticks et un débordement.
#[derive(Debug, Clone, PartialEq)]
pub struct Agenda {
    anneau: Vec<Vec<u64>>,
    loin: BTreeMap<u64, Vec<u64>>,
    taille: usize,
}

impl Default for Agenda {
    fn default() -> Self {
        Agenda { anneau: (0..ANNEAU).map(|_| Vec::new()).collect(), loin: BTreeMap::new(), taille: 0 }
    }
}

impl Agenda {
    fn programmer(&mut self, maintenant: u64, quand: u64, e: u64) {
        let quand = quand.max(maintenant + 1);
        if quand - maintenant < ANNEAU {
            self.anneau[(quand % ANNEAU) as usize].push(e);
        } else {
            self.loin.entry(quand).or_default().push(e);
        }
        self.taille += 1;
    }
    /// Événements du tick `t`, triés.
    fn prendre(&mut self, t: u64) -> Vec<u64> {
        let proches: Vec<u64> = self.loin.range(..t + ANNEAU).map(|(k, _)| *k).collect();
        for k in proches {
            if let Some(v) = self.loin.remove(&k) {
                self.anneau[(k % ANNEAU) as usize].extend(v);
            }
        }
        let mut v = std::mem::take(&mut self.anneau[(t % ANNEAU) as usize]);
        self.taille -= v.len();
        v.sort_unstable();
        v
    }
    /// Événements programmés.
    pub fn taille(&self) -> usize {
        self.taille
    }
}

/// Tous les feux.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Incendies {
    /// Feu par tile, dans l'ordre d'arrivée des tiles (l'indice des événements).
    tuiles: Vec<FeuDeTile>,
    /// Indice de chaque tile.
    index: BTreeMap<TileId, u32>,
    /// Agenda des allumages et des fins.
    agenda: Agenda,
    /// Agenda précalculé d'un allumage nucléaire : paquets triés, par tick.
    pub(crate) nucleaire: BTreeMap<u64, Vec<u64>>,
    /// Allumages de ce tick (bombes, flammes, zombies), joués avec l'agenda.
    immediats: Vec<u64>,
    /// Tiles inertes dont le combustible est en lecture : tick de mise en service.
    lectures: BTreeMap<TileId, u64>,
    /// Cases allumées depuis le démarrage.
    pub allumees: u64,
    /// Tempêtes de feu en cours.
    pub tempete: Tempete,
    /// Cases en feu par maille, végétation et bâtiments, au dernier compte ([`tempete`]) : ce qui fume.
    pub foyers: BTreeMap<TileId, Comptes>,
}

impl Incendies {
    /// La case `k` de la tile `t` est en feu.
    pub fn en_feu(&self, t: TileId, k: u32) -> bool {
        self.tuile(t).is_some_and(|f| f.en_feu.contient(k))
    }
    /// Il y a le feu en `p`.
    pub fn brule(&self, p: Pos) -> bool {
        let p = p.normalized();
        case(p.local).is_some_and(|k| self.en_feu(p.tile, k as u32))
    }
    /// Une case ou un objet en feu à moins de `d` m de `p`.
    pub fn proche(&self, p: Pos, d: f32) -> bool {
        let p = p.normalized();
        let Some(k) = case(p.local) else { return false };
        if self.objet_proche(p, d) {
            return true;
        }
        // Les tiles autour, une seule recherche chacune : la plupart du temps, aucune ne brûle.
        let feux: [Option<&FeuDeTile>; 9] = std::array::from_fn(|n| {
            let (di, dj) = ((n % 3) as i32 - 1, (n / 3) as i32 - 1);
            self.tuile(TileId { ix: p.tile.ix + di, iy: p.tile.iy + dj }).filter(|f| f.nb_en_feu > 0)
        });
        if feux.iter().all(Option::is_none) {
            return false;
        }
        let n = (d / CASE).ceil() as i32;
        let (i, j) = ((k % GRID) as i32, (k / GRID) as i32);
        (-n..=n).any(|dj| {
            (-n..=n).filter(|di| ((di * di + dj * dj) as f32) * CASE * CASE < d * d).any(|di| {
                let (t, k) = voisine(p.tile, i, j, di, dj);
                let f = feux[((t.iy - p.tile.iy + 1) * 3 + t.ix - p.tile.ix + 1) as usize];
                f.is_some_and(|f| f.en_feu.contient(k))
            })
        })
    }
    /// La case ou l'objet en feu le plus proche de `p`, parmi ceux à `rayon` m au plus de `centre` (moins d'une
    /// tile).
    pub fn plus_proche(&self, p: Pos, centre: Pos, rayon: f32) -> Option<Pos> {
        let centre = centre.normalized();
        let tiles = crate::tiles::autour(centre.tile).filter_map(|t| Some((t, self.tuile(t)?)));
        let cases = tiles.filter(|(_, f)| f.nb_en_feu > 0).flat_map(|(t, f)| {
            let c = Pos { tile: t, local: [0.0; 2] }.vector_to(centre);
            // Colonnes, puis lignes, que touche le disque.
            let bornes = c.map(|x| {
                let (a, b) = ((x - rayon + 500.0) / CASE, (x + rayon + 500.0) / CASE);
                (b >= 0.0 && a < GRID as f32).then(|| [a.max(0.0) as usize, (b as usize).min(GRID - 1)])
            });
            let [i, j] = bornes;
            i.zip(j).into_iter().flat_map(move |(i, j)| f.en_feu.dans(i, j)).map(move |k| centre_de_case(t, k as usize))
        });
        let cases = cases.filter(|q| q.distance(centre) <= rayon);
        let flammes = cases.chain(self.objet_le_plus_proche(p, centre, rayon));
        flammes.min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
    }
    /// Cases en feu, toutes tiles.
    pub fn nb_en_feu(&self) -> usize {
        self.tuiles.iter().map(|f| f.nb_en_feu as usize).sum()
    }
    /// Cases brûlées, toutes tiles.
    pub fn nb_brulees(&self) -> u64 {
        self.tuiles.iter().map(|f| u64::from(f.nb_brulees)).sum()
    }
    /// Feu de la tile `t`, si le feu y est passé.
    pub fn tuile(&self, t: TileId) -> Option<&FeuDeTile> {
        self.index.get(&t).map(|&i| &self.tuiles[i as usize])
    }
    /// Feux, dans l'ordre des tiles.
    pub fn iter(&self) -> impl Iterator<Item = (TileId, &FeuDeTile)> + '_ {
        self.index.iter().map(|(t, &i)| (*t, &self.tuiles[i as usize]))
    }
    /// Tiles connues du feu.
    pub fn nb_tiles(&self) -> usize {
        self.tuiles.len()
    }
    /// Événements programmés (agenda et agenda nucléaire).
    pub fn programmes(&self) -> usize {
        self.agenda.taille() + self.nucleaire.values().map(Vec::len).sum::<usize>()
    }
    /// Indice de la tile `t`, ajoutée si besoin (combustible à lire).
    pub fn indice(&mut self, t: TileId) -> u32 {
        if let Some(&i) = self.index.get(&t) {
            return i;
        }
        let i = self.tuiles.len() as u32;
        self.tuiles.push(FeuDeTile::vide(t));
        self.index.insert(t, i);
        i
    }
    /// Feu réduit à une zone, pour un précalcul : `n` indices, dont seules les tiles données
    /// (indice, tile, sol) existent.
    pub fn zone(n: usize, tiles: Vec<(u32, TileId, Sol)>) -> Incendies {
        let mut z = Incendies {
            tuiles: (0..n).map(|_| FeuDeTile::vide(TileId { ix: 0, iy: 0 })).collect(),
            ..Default::default()
        };
        for (i, id, sol) in tiles {
            z.tuiles[i as usize] = FeuDeTile { sol, ..FeuDeTile::vide(id) };
            z.index.insert(id, i);
        }
        z
    }
    /// Installe un allumage nucléaire précalculé ([`eclair`]) : sol des tiles de la zone (s'il
    /// n'est pas déjà lu), cases promises, agenda.
    pub fn installer(&mut self, tiles: Vec<(u32, Sol, Vec<u32>)>, agenda: BTreeMap<u64, Vec<u64>>) {
        for (i, sol, promises) in tiles {
            self.poser_sol(i, sol);
            for k in promises {
                self.promettre(i, k);
            }
        }
        for (t, v) in agenda {
            let deja = self.nucleaire.remove(&t).unwrap_or_default();
            self.nucleaire.insert(t, fusion(deja, v));
        }
    }
    /// Le sol de la tile d'indice `i` est-il lu ?
    pub fn lue(&self, i: u32) -> bool {
        self.tuiles[i as usize].sol.lu()
    }
    /// Pose le sol de la tile d'indice `i` (s'il n'est pas encore lu).
    pub fn poser_sol(&mut self, i: u32, sol: Sol) {
        let f = &mut self.tuiles[i as usize];
        if !f.sol.lu() {
            f.sol = sol;
        }
    }
    /// Retire le sol de la tile `i` (fin d'un précalcul).
    pub fn prendre_sol(&mut self, i: u32) -> Sol {
        std::mem::take(&mut self.tuiles[i as usize].sol)
    }
    /// Promet la case `k` de la tile `i` à un allumage nucléaire.
    pub fn promettre(&mut self, i: u32, k: u32) {
        self.tuiles[i as usize].promises.poser(k);
    }
    /// Combustible de la case `k` de la tile `i` ([`AUCUN`] si la tile n'est pas lue).
    pub fn combustible(&self, i: u32, k: u32) -> u8 {
        self.tuiles[i as usize].sol.combustible(k)
    }
    /// La case `k` de la tile `i` est en feu, brûlée ou promise.
    pub fn prise(&self, i: u32, k: u32) -> bool {
        let f = &self.tuiles[i as usize];
        f.en_feu.contient(k) || f.brulees.contient(k) || f.promises.contient(k)
    }
}

/// Combustible de chaque classe de végétation (0 à 15) du catalogue.
pub fn table_combustibles(catalogue: &Catalogue) -> [u8; 16] {
    std::array::from_fn(|v| catalogue.combustible_de(v as u8).map_or(AUCUN, |c| c.0))
}

/// Points des cases à moins de `rayon` m de `centre`, un par case.
pub(crate) fn disque(centre: Pos, rayon: f32) -> impl Iterator<Item = Pos> {
    let n = (rayon / CASE).ceil() as i32;
    (-n..=n)
        .flat_map(move |dj| (-n..=n).map(move |di| [di as f32 * CASE, dj as f32 * CASE]))
        .filter(move |d| d[0].hypot(d[1]) <= rayon)
        .map(move |d| centre.offset(d).normalized())
}

/// Vitesse du feu (m/s) vers la direction `dir` (unitaire), dans ce combustible, avec cette météo et
/// ce vent `w` (m/s, est puis nord).
fn vitesse(tc: &TypeCombustible, m: &MeteoLocale, w: [f32; 2], dir: [f32; 2]) -> f32 {
    let pluie = m.pluie_mmh() + m.neige_mmh();
    if pluie >= PLUIE_EXTINCTION {
        return 0.0;
    }
    let h = f32::from(m.humidite);
    let humidite = ((tc.humidite_extinction - h) / (tc.humidite_extinction - HUMIDITE_SECHE).max(1.0)).clamp(0.0, 1.0);
    let vent = (tc.facteur_vent * (w[0] * dir[0] + w[1] * dir[1])).exp();
    tc.vitesse * humidite * vent / (1.0 + 2.0 * pluie)
}

/// Écart propre à une case (1 ± [`ECART`]).
pub fn ecart(graine: u64, t: TileId, k: u32) -> f32 {
    1.0 + ECART
        * (2.0 * uniform(hash3(graine, (u64::from(t.ix as u32) << 32) | u64::from(t.iy as u32), u64::from(k))) - 1.0)
}

/// Voisine de la case (i, j) de la tile `t` par (di, dj) : (tile, case).
fn voisine(t: TileId, i: i32, j: i32, di: i32, dj: i32) -> (TileId, u32) {
    let g = GRID as i32;
    let (mut x, mut y) = (i + di, j + dj);
    let mut tile = t;
    if x < 0 {
        x += g;
        tile.ix -= 1;
    } else if x >= g {
        x -= g;
        tile.ix += 1;
    }
    if y < 0 {
        y += g;
        tile.iy -= 1;
    } else if y >= g {
        y -= g;
        tile.iy += 1;
    }
    (tile, (y * g + x) as u32)
}

/// Ce que lit la programmation des suites d'un allumage (fin de combustion, voisines).
pub struct Lecteur<'a> {
    /// Combustible de chaque case, état des cases (en feu, brûlée, promise), par tile.
    pub feu: &'a Incendies,
    /// Combustibles du catalogue.
    pub catalogue: &'a Catalogue,
    /// Météo des tiles qui s'allument.
    pub meteos: &'a BTreeMap<TileId, MeteoLocale>,
    /// Vent des tempêtes de feu sur ces tiles ; vide sans tempête.
    pub vents: &'a BTreeMap<TileId, Champ>,
    /// Graine du scénario.
    pub graine: u64,
}

impl Lecteur<'_> {
    /// Fin de combustion et arrivées chez les voisines d'une case qui s'allume au tick `tick` :
    /// (quand, événement). Une voisine dans une tile pas encore lue prend le combustible de la
    /// case qui brûle ; sa tile est lue quand l'événement sort (il attend la lecture).
    pub fn suites(&self, tick: u64, ti: u32, k: u32, out: &mut Vec<(u64, u64)>) {
        let f = &self.feu.tuiles[ti as usize];
        let c = f.sol.combustible(k);
        let Some(tc) = self.catalogue.combustible(crate::catalogue::IdCombustible(c)) else { return };
        let id = f.id;
        let duree = tc.duree / DT * ecart(self.graine, id, k ^ 0x5555);
        out.push((tick + duree.ceil().max(1.0) as u64, evenement(true, ti, k)));
        let m = self.meteos.get(&id).copied().unwrap_or(MeteoLocale::CALME);
        let (reel, tempete) = (m.vent_ms(), self.vents.get(&id).map_or([0.0; 2], |c| c[maille(k)]));
        let vent = [reel[0] + tempete[0], reel[1] + tempete[1]];
        let pente = self.catalogue.feu().map_or(0.0, |r| r.pente);
        let (i, j) = ((k as usize % GRID) as i32, (k as usize / GRID) as i32);
        let g = GRID as i32;
        for (di, dj) in VOISINES {
            let meme = (0..g).contains(&(i + di)) && (0..g).contains(&(j + dj));
            let (tv_id, kv) = voisine(id, i, j, di, dj);
            let tv = if meme {
                ti
            } else {
                let Some(&tv) = self.feu.index.get(&tv_id) else { continue };
                tv
            };
            if self.feu.prise(tv, kv) {
                continue;
            }
            let cv = if self.feu.lue(tv) { self.feu.combustible(tv, kv) } else { c };
            if cv == AUCUN {
                continue;
            }
            let Some(tcv) = self.catalogue.combustible(crate::catalogue::IdCombustible(cv)) else { continue };
            let d = CASE * ((di * di + dj * dj) as f32).sqrt();
            let dir = [di as f32 * CASE / d, dj as f32 * CASE / d];
            let v = vitesse(tcv, &m, vent, dir) * sol::effet(pente, f.sol.pente(k, dir));
            if v <= 0.0 {
                continue;
            }
            let ticks = (d / v * ecart(self.graine, tv_id, kv) / DT).ceil().max(1.0) as u64;
            out.push((tick + ticks, evenement(false, tv, kv)));
        }
    }
}

/// Lectures du sol des tiles inertes : tâche par tile (hors de l'état sauvé).
#[derive(Resource, Default)]
pub struct LecturesFeu(BTreeMap<TileId, Task<Sol>>);

/// Allumages et propagation (phase Combat) : les zombies s'enflamment après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Propagation;

/// Plugin des incendies.
pub struct IncendiesPlugin;

impl Plugin for IncendiesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire("incendies", Rang::Reste, relever, reprendre_ressource::<Incendies>)
            .inscrire("incendies.lues", Rang::Reste, relever_lues, reprendre_lues)
            .inscrire_ressource::<fumee::Voiles>("incendies.voiles")
            .inscrire_messages::<Allumage>("incendies.allumages")
            // Celle d'un incinérateur s'écrit après les zombies : ils la voient au tick suivant.
            .inscrire_messages::<Fumee>("incendies.fumees");
        app.init_resource::<Incendies>()
            .init_resource::<LecturesFeu>()
            .init_resource::<Champs>()
            .init_resource::<fumee::Voiles>()
            .init_resource::<eclair::Precalculs>()
            .add_message::<Arrosage>()
            .add_message::<Brasier>()
            .add_message::<Flammes>()
            .add_message::<objets::ObjetEnFeu>()
            .configure_sets(
                FixedUpdate,
                (objets::Embrasement::Constructions, objets::Embrasement::Depots)
                    .chain()
                    .in_set(Phase::Combat)
                    .after(crate::explosions::Effets)
                    .before(Propagation),
            )
            .add_systems(FixedUpdate, fumee::voiler.in_set(Phase::Perception).in_set(fumee::Voilement))
            .add_systems(FixedUpdate, eclair::lancer.in_set(crate::explosions::Annonces))
            .add_systems(FixedUpdate, eclair::installer.in_set(crate::explosions::Effets))
            .add_systems(
                FixedUpdate,
                // Un zombie en feu allume sa case après la propagation : pour le tick suivant.
                (allumer, crate::etat::lus::<Allumage>, eau::arroser, objets::relever, tempete::lever, propager)
                    .chain()
                    .in_set(Phase::Combat)
                    .in_set(Propagation)
                    // Donc après les frappes : bombes et largages d'eau.
                    .after(crate::explosions::Effets),
            );
    }
}

/// Les allumages de ce tick : bombes incendiaires, flammes et zombies en feu.
fn allumer(
    mut eclairs: MessageReader<Eclair>,
    mut allumages: MessageReader<Allumage>,
    mut incendies: ResMut<Incendies>,
) {
    let mut cases: Vec<Pos> = allumages.read().map(|a| a.pos).collect();
    for Eclair(x) in eclairs.read() {
        let Some(rayon) = x.charge.incendiaire else { continue };
        cases.extend(disque(x.pos, rayon));
    }
    for p in cases {
        let p = p.normalized();
        let Some(k) = case(p.local) else { continue };
        let i = incendies.indice(p.tile);
        incendies.immediats.push(evenement(false, i, k as u32));
    }
}

/// Ce que le feu lit du monde.
#[derive(SystemParam)]
struct Milieu<'w, 's> {
    scenario: Res<'w, ScenarioEnCours>,
    catalogue: Res<'w, Catalogue>,
    horloge: Res<'w, Horloge>,
    meteo: Res<'w, Meteo>,
    donnees: Res<'w, Donnees>,
    actives: Res<'w, TilesActives>,
    tiles: Query<'w, 's, &'static TileActive>,
}

/// Le feu avance : lectures mises en service, allumages et fins du tick (agenda, agenda
/// nucléaire, allumages immédiats), extinction par la pluie, fumée.
fn propager(
    tick: Res<Tick>,
    milieu: Milieu,
    mut incendies: ResMut<Incendies>,
    mut lectures: ResMut<LecturesFeu>,
    mut champs: ResMut<Champs>,
    mut fumees: MessageWriter<Fumee>,
    mut journal: Local<(f32, f32, usize)>,
) {
    let t = tick.0;
    let debut = std::time::Instant::now();
    propager_tick(t, &milieu, &mut incendies, &mut lectures, &mut champs, &mut fumees);
    // Journal : pire tick et total de la période, toutes les 10 s s'il y a du feu.
    let ms = debut.elapsed().as_secs_f32() * 1000.0;
    journal.0 = journal.0.max(ms);
    journal.1 += ms;
    journal.2 += 1;
    if t.is_multiple_of(200) {
        if incendies.nb_en_feu() > 0 || incendies.programmes() > 0 {
            debug!(
                "feu, tick {t} : {} en feu, {} brûlées, {} programmés, {} tiles ; tick moyen {:.2} ms, pire {:.1} ms",
                incendies.nb_en_feu(),
                incendies.nb_brulees(),
                incendies.programmes(),
                incendies.nb_tiles(),
                journal.1 / journal.2.max(1) as f32,
                journal.0
            );
        }
        *journal = (0.0, 0.0, 0);
    }
}

fn propager_tick(
    t: u64,
    milieu: &Milieu,
    inc: &mut Incendies,
    lectures: &mut LecturesFeu,
    champs: &mut Champs,
    fumees: &mut MessageWriter<Fumee>,
) {
    let Milieu { scenario, catalogue, horloge, meteo, donnees, .. } = milieu;
    // Lectures mises en service à leur tick (le tick attend la tâche s'il le faut).
    let pretes: Vec<TileId> = inc.lectures.iter().filter(|(_, q)| **q <= t).map(|(id, _)| *id).collect();
    for id in pretes {
        inc.lectures.remove(&id);
        let sol = match lectures.0.remove(&id) {
            Some(tache) => crate::telemetrie::attendre("combustible", tache),
            None => lire_sol(donnees.0.as_deref(), &table_combustibles(catalogue), id),
        };
        let i = inc.indice(id);
        inc.poser_sol(i, sol);
    }
    let heure = horloge.heure(t);
    let mut meteos: BTreeMap<TileId, MeteoLocale> = BTreeMap::new();
    let mut evs = inc.agenda.prendre(t);
    // La météo a pu changer depuis la programmation : sous une forte pluie, le feu ne gagne plus
    // de case (une flamme, une bombe ou l'éclair allument quand même la leur).
    evs.retain(|&e| {
        let (pre, eteindre, ti, _) = lire(e);
        if pre || eteindre {
            return true;
        }
        let id = inc.tuiles[ti as usize].id;
        let m = meteos.entry(id).or_insert_with(|| meteo.au_point(Pos { tile: id, local: [0.0; 2] }, heure));
        m.pluie_mmh() + m.neige_mmh() < PLUIE_EXTINCTION
    });
    if let Some(n) = inc.nucleaire.remove(&t) {
        evs = fusion(evs, n);
    }
    if !inc.immediats.is_empty() {
        let mut im = std::mem::take(&mut inc.immediats);
        im.sort_unstable();
        evs = fusion(evs, im);
    }
    if evs.is_empty() && !t.is_multiple_of(PERIODE) {
        return;
    }
    let jouables = jouables(t, milieu, inc, lectures, evs);
    // Météo et vent des tempêtes sur les tiles qui s'allument (vitesse vers leurs voisines).
    for &e in &jouables {
        let (_, eteindre, ti, _) = lire(e);
        if !eteindre {
            let id = inc.tuiles[ti as usize].id;
            meteos.entry(id).or_insert_with(|| meteo.au_point(Pos { tile: id, local: [0.0; 2] }, heure));
        }
    }
    let vents = champs.sur(&inc.tempete, meteos.keys().copied());
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let fils = if jouables.len() > SEUIL_PARALLELE { fils() } else { 1 };
    if !jouables.is_empty() {
        jouer(inc, t, jouables, fils, (catalogue, &meteos, vents, graine));
    }
    if t.is_multiple_of(PERIODE) {
        entretenir(t, meteo, heure, inc, fumees);
    }
}

/// Ceux des événements `evs` dont le combustible est connu : le terrain d'une tile active, sinon une lecture en tâche de
/// fond, à la mise en service de laquelle ils sont reportés. L'eau en retient d'autres.
fn jouables(t: u64, milieu: &Milieu, inc: &mut Incendies, lectures: &mut LecturesFeu, evs: Vec<u64>) -> Vec<u64> {
    let Milieu { catalogue, donnees, actives, tiles, .. } = milieu;
    let mut jouables = Vec::with_capacity(evs.len());
    for e in evs {
        if inc.retenir(t, e) {
            continue;
        }
        let (_, _, ti, _) = lire(e);
        if inc.lue(ti) {
            jouables.push(e);
            continue;
        }
        let id = inc.tuiles[ti as usize].id;
        if let Some(terr) = actives.0.get(&id).and_then(|&en| tiles.get(en).ok()) {
            inc.poser_sol(ti, Sol::de(&table_combustibles(catalogue), &terr.terrain));
            jouables.push(e);
            continue;
        }
        let quand = *inc.lectures.entry(id).or_insert_with(|| {
            let (d, table) = (donnees.0.clone(), table_combustibles(catalogue));
            lectures.0.insert(id, IoTaskPool::get().spawn(async move { lire_sol(d.as_deref(), &table, id) }));
            t + ATTENTE_TILE
        });
        inc.agenda.programmer(t, quand, e);
    }
    jouables
}

/// Chaque [`PERIODE`], pour chaque tile : ce qui était mouillé sèche, une forte pluie éteint les cases en feu, sinon elles
/// fument.
fn entretenir(t: u64, meteo: &Meteo, heure: i64, inc: &mut Incendies, fumees: &mut MessageWriter<Fumee>) {
    for f in &mut inc.tuiles {
        if f.mouillees.secher(t) {
            f.version = t;
        }
        if f.nb_en_feu == 0 {
            if let Some((&k, _)) = f.objets.first_key_value() {
                fumees.write(Fumee { de: centre_de_case(f.id, k as usize), portee: None });
            }
            continue;
        }
        let m = meteo.au_point(Pos { tile: f.id, local: [0.0; 2] }, heure);
        if m.pluie_mmh() + m.neige_mmh() >= PLUIE_EXTINCTION {
            let cases: Vec<u32> = f.en_feu.cases().collect();
            for k in cases {
                f.eteindre(k, t);
            }
            continue;
        }
        // Au milieu des cases en feu : par mots de 64 cases (128 m d'une ligne).
        let (mut sx, mut sy, mut n) = (0.0f32, 0.0f32, 0.0f32);
        for (w, m) in f.en_feu.mots() {
            let k = w * 64 + 32;
            let poids = m.count_ones() as f32;
            sx += (k % GRID) as f32 * poids;
            sy += (k / GRID) as f32 * poids;
            n += poids;
        }
        if n > 0.0 {
            let local = [(sx / n + 0.5) * CASE - 500.0, (sy / n + 0.5) * CASE - 500.0];
            fumees.write(Fumee { de: Pos { tile: f.id, local }, portee: None });
        }
    }
}

/// Threads des ticks chargés et des précalculs : ceux de la simulation (`--threads`), sinon
/// tous ; le résultat n'en dépend pas.
pub fn fils() -> usize {
    bevy::tasks::ComputeTaskPool::try_get()
        .map(|p| p.thread_num())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
        .max(1)
}

/// Sol d'une tile, lu dans la publication (tâche de fond).
pub fn lire_sol(p: Option<&crate::tiles::publication::Publication>, table: &[u8; 16], t: TileId) -> Sol {
    crate::tiles::charger(p, t, None).map_or_else(|_| Sol::nu(), |terr| Sol::de(table, &terr))
}

/// Joue les événements d'un tick en deux phases (par tile sur `fils` threads) : allumer et
/// éteindre, puis, l'état figé, programmer fins et voisines. Le même résultat sur un thread : les
/// paquets de l'agenda sont triés avant d'être joués.
fn jouer(
    inc: &mut Incendies,
    tick: u64,
    evs: Vec<u64>,
    fils: usize,
    (catalogue, meteos, vents, graine): (&Catalogue, &BTreeMap<TileId, MeteoLocale>, &BTreeMap<TileId, Champ>, u64),
) {
    let n = inc.tuiles.len().max(1);
    let par = n.div_ceil(fils);
    let mut parts: Vec<Vec<(bool, bool, u32, u32)>> = (0..fils).map(|_| Vec::new()).collect();
    for e in evs {
        let (pre, eteindre, ti, k) = lire(e);
        parts[ti as usize / par].push((pre, eteindre, ti, k));
    }
    // Phase 1 : chaque thread a ses tiles.
    let resultats: Vec<(Vec<(u32, u32)>, u64)> = std::thread::scope(|s| {
        let hs: Vec<_> = inc
            .tuiles
            .chunks_mut(par)
            .zip(parts)
            .enumerate()
            .map(|(b, (tuiles, evs))| {
                s.spawn(move || {
                    let (mut nouv, mut pre_n) = (Vec::new(), 0u64);
                    for (pre, eteindre, ti, k) in evs {
                        let f = &mut tuiles[ti as usize - b * par];
                        if eteindre {
                            f.eteindre(k, tick);
                        } else if !f.en_feu.contient(k) && !f.brulees.contient(k) && f.sol.combustible(k) != AUCUN {
                            f.allumer(k, tick);
                            if pre { pre_n += 1 } else { nouv.push((ti, k)) }
                        }
                    }
                    (nouv, pre_n)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    let precalculees: u64 = resultats.iter().map(|r| r.1).sum();
    let nouvelles: Vec<Vec<(u32, u32)>> = resultats.into_iter().map(|r| r.0).collect();
    // Tiles voisines des cases allumées au bord : connues du feu avant de programmer.
    let g = GRID as i32;
    for &(ti, k) in nouvelles.iter().flatten() {
        let (i, j) = ((k as usize % GRID) as i32, (k as usize / GRID) as i32);
        if i > 0 && j > 0 && i < g - 1 && j < g - 1 {
            continue;
        }
        let id = inc.tuiles[ti as usize].id;
        for (di, dj) in VOISINES {
            if !((0..g).contains(&(i + di)) && (0..g).contains(&(j + dj))) {
                inc.indice(voisine(id, i, j, di, dj).0);
            }
        }
    }
    // Phase 2 : programmer, l'état figé.
    let lecteur = Lecteur { feu: inc, catalogue, meteos, vents, graine };
    let lecteur = &lecteur;
    let suites: Vec<Vec<(u64, u64)>> = std::thread::scope(|s| {
        let hs: Vec<_> = nouvelles
            .iter()
            .map(|nv| {
                s.spawn(move || {
                    let mut out = Vec::with_capacity(nv.len() * 2);
                    for &(ti, k) in nv {
                        lecteur.suites(tick, ti, k, &mut out);
                    }
                    out
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    inc.allumees += nouvelles.iter().map(|v| v.len() as u64).sum::<u64>() + precalculees;
    for v in suites {
        for (quand, e) in v {
            inc.agenda.programmer(tick, quand, e);
        }
    }
}

// Sauvegarde : du sol, seules les tiles qui l'ont lu ; il se relit à la reprise, comme les
// tiles.

/// Les feux, en morceaux : une frappe nucléaire en laisse des dizaines de millions de cases.
fn relever(incendies: Res<Incendies>) -> Section {
    let Incendies { tuiles, index, agenda, nucleaire, immediats, lectures, allumees, tempete, foyers } = &*incendies;
    let paquet = |(_, v): &(&u64, &Vec<u64>)| v.len() * 8;
    let ecrire_paquet = |(t, v): &(&u64, &Vec<u64>), w: &mut Writer| {
        t.ecrire(w);
        v.ecrire(w);
    };
    let mut m = Morceaux::default();
    m.liste(tuiles.iter(), |_| 3 * CELLS / 8, |f, w| f.ecrire(w));
    m.valeur(index);
    m.liste(agenda.anneau.iter(), |v| v.len() * 8, |v, w| v.ecrire(w));
    m.liste(agenda.loin.iter(), paquet, ecrire_paquet);
    m.valeur(&agenda.taille);
    m.liste(nucleaire.iter(), paquet, ecrire_paquet);
    m.valeur(immediats);
    m.valeur(lectures);
    m.valeur(allumees);
    m.valeur(tempete);
    m.valeur(foyers);
    m.section()
}

/// Tiles dont le sol est lu, par indice croissant.
fn relever_lues(incendies: Res<Incendies>) -> Section {
    Section::de(&(0..incendies.tuiles.len() as u32).filter(|&i| incendies.lue(i)).collect::<Vec<u32>>())
}

/// Relit leur sol : sans lui, le feu y reprendrait en retard d'une lecture.
fn reprendre_lues(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let lues: Vec<u32> = lire_section(r)?;
    let publication = world.resource::<Donnees>().0.clone();
    let table = table_combustibles(world.resource::<Catalogue>());
    let mut incendies = world.resource_mut::<Incendies>();
    let ids = lues.iter().map(|&i| Some((i, incendies.tuiles.get(i as usize)?.id)));
    let ids: Vec<(u32, TileId)> = ids.collect::<Option<_>>().ok_or("tile en feu absente")?;
    let relus: Vec<(u32, Sol)> = std::thread::scope(|s| {
        let lire = |ch: &[(u32, TileId)]| -> Vec<(u32, Sol)> {
            ch.iter().map(|&(i, t)| (i, lire_sol(publication.as_deref(), &table, t))).collect()
        };
        let hs: Vec<_> = ids.chunks(ids.len().div_ceil(fils()).max(1)).map(|ch| s.spawn(move || lire(ch))).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    for (i, sol) in relus {
        incendies.poser_sol(i, sol);
    }
    Ok(())
}

impl Sauver for Masque {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        self.0.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(Masque(Sauver::lire(r)?))
    }
}
impl Sauver for FeuDeTile {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        self.id.ecrire(w);
        self.en_feu.ecrire(w);
        self.brulees.ecrire(w);
        self.promises.ecrire(w);
        self.nb_en_feu.ecrire(w);
        self.comptes.ecrire(w);
        self.nb_brulees.ecrire(w);
        self.mouillees.ecrire(w);
        self.objets.ecrire(w);
        self.version.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(FeuDeTile {
            id: Sauver::lire(r)?,
            en_feu: Sauver::lire(r)?,
            brulees: Sauver::lire(r)?,
            promises: Sauver::lire(r)?,
            sol: Sol::default(),
            nb_en_feu: Sauver::lire(r)?,
            comptes: Sauver::lire(r)?,
            nb_brulees: Sauver::lire(r)?,
            mouillees: Sauver::lire(r)?,
            objets: Sauver::lire(r)?,
            version: Sauver::lire(r)?,
        })
    }
}
crate::etat::format::sauver_struct!(Allumage { pos });
crate::etat::format::sauver_struct!(Flammes { pos, rayon });
crate::etat::format::sauver_struct!(Agenda { anneau, loin, taille });
crate::etat::format::sauver_struct!(Incendies {
    tuiles,
    index,
    agenda,
    nucleaire,
    immediats,
    lectures,
    allumees,
    tempete,
    foyers
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voisines_entre_tiles() {
        let t = TileId { ix: 10, iy: 20 };
        assert_eq!(voisine(t, 0, 0, -1, 0), (TileId { ix: 9, iy: 20 }, 499));
        assert_eq!(voisine(t, 499, 499, 1, 1), (TileId { ix: 11, iy: 21 }, 0));
        assert_eq!(voisine(t, 5, 5, 1, 0), (t, 5 * 500 + 6));
    }

    #[test]
    fn masques_et_evenements() {
        let mut m = Masque::default();
        for k in [3, 64, 249_999, 3] {
            m.poser(k);
        }
        assert_eq!(m.cases().collect::<Vec<_>>(), vec![3, 64, 249_999]);
        assert!(m.contient(64) && !m.contient(65));
        m.oter(64);
        assert!(!m.contient(64));
        let e = PRECALCULE | evenement(true, 1234, 249_999);
        assert_eq!(lire(e), (true, true, 1234, 249_999));
        assert_eq!(fusion(vec![1, 4, 9], vec![2, 3, 10]), vec![1, 2, 3, 4, 9, 10]);
        let mut m = Masque::default();
        let cases = [0u32, 1, 2, 63, 64, 65, 127, 128, 200, 249_998, 249_999];
        for k in cases {
            m.poser(k);
        }
        assert_eq!(m.plages(), Plages::depuis(cases));
        m.0[10] = u64::MAX;
        m.0[11] = u64::MAX;
        assert_eq!(m.plages(), Plages::depuis(m.cases()));
    }
}
