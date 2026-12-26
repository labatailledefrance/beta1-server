//! Migration entre tiles inertes (A-01, A-16, P-04) : le monde n'est jamais figé.
//!
//! Les zombies d'une tile inerte n'ont ni oreilles ni position. Une fois par minute, une part de ceux
//! qu'un bruit ou une fumée de cette minute a pu atteindre ([`Appels`]) passe à la tile voisine, par le
//! bord le plus proche de sa source. Comme un protocole de bavardage entre nœuds : chaque tile ne
//! connaît que ses voisines, et de proche en proche la foule vient de loin.
//!
//! - Seuls bougent des **nombres** : le compteur de chaque tile ([`Stocks`]), et le journal de celles
//!   qui ont été actives ([`Rangees`]).
//! - Une tile **active** les reçoit en chair et en os, le long de son bord, courant vers le bruit.
//!   Dans l'autre sens, un zombie qui poursuit quelque chose hors des tiles actives
//!   rejoint le compteur de la tile où il entre ; sans but, il fait demi-tour.
//! - Personne ne passe par la **mer** ni par l'étranger, et une tile inerte de [`SATURATION`] zombies
//!   n'en reçoit plus : les autres restent chez eux. Aucun ne se perd.
//!
//! Déterministe : tout se calcule sur les compteurs d'avant la minute, dans l'ordre des tiles ; le
//! hasard des arrondis est un hachage de (graine, tick, tile).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::index::NationalIndex;
use beta1_common::rng::{hash3, uniform};

use super::chasse::{Bruit, Bruits};
use super::placement::{self, BORDS};
use super::rangees::Rangees;
use super::{Etat, ProchainZombie, Stocks, Zombie, Zombies};
use crate::app::{ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, IdZombie};
use crate::tiles::{Donnees, Terrain, TileActive, TilesActives};

/// Période de la migration (ticks) : une minute.
pub const PERIODE: u64 = crate::app::secondes(60);
/// Zombies d'une tile inerte au-delà desquels elle n'en reçoit plus (A-01, P-04). Sans cette borne, un
/// incinérateur en concentre plus que n'en tient une tile active ([`super::CAPACITE`]).
pub const SATURATION: u32 = 40_000;
/// Une tile de terre, dans les drapeaux de l'index national.
const TERRE: u8 = 1;

/// Bruits et fumées de la minute en cours : de chaque tile d'où il en vient, celui qui porte le plus loin.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct Appels(pub BTreeMap<TileId, Bruit>);

/// Retient les bruits et les fumées de ce tick (phase Combat, après [`super::chasse::entendre`]).
pub fn noter(tick: Res<Tick>, bruits: Res<Bruits>, mut appels: ResMut<Appels>) {
    for b in bruits.0.iter().filter(|b| b.tick == tick.0) {
        let x = appels.0.entry(b.de.tile).or_insert(*b);
        if b.etendue() > x.etendue() {
            *x = *b;
        }
    }
}

/// Zombies des tiles inertes : leurs compteurs, et le journal de celles qui ont été actives.
pub struct Inertes<'a> {
    /// Index national.
    pub index: &'a NationalIndex,
    /// Compteurs.
    pub stocks: &'a mut Stocks,
    /// Tiles rangées.
    pub rangees: &'a mut Rangees,
}

impl Inertes<'_> {
    /// `n` zombies entrent par `bord` ([`BORDS`]) dans la tile inerte `t` ; rend ceux qu'elle reçoit :
    /// aucun en mer ni à l'étranger, et jamais au-delà de [`SATURATION`].
    pub fn arriver(&mut self, t: TileId, bord: usize, n: u32) -> u32 {
        let Some(k) = self.index.rank(t).filter(|_| terre(self.index, t)) else { return 0 };
        let deja = self.stocks.n(k);
        let n = n.min(SATURATION.saturating_sub(deja));
        self.stocks.poser(k, deja + n);
        self.rangees.arriver(t, bord, n);
        n
    }

    /// `n` zombies sortent par `bord` de la tile inerte `t`.
    fn partir(&mut self, t: TileId, bord: usize, n: u32) {
        let Some(k) = self.index.rank(t) else { return };
        self.rangees.partir(t, bord, n);
        self.stocks.poser(k, self.stocks.n(k).saturating_sub(n));
    }
}

/// On marche dans `t` : une tile des données, qui a de la terre.
fn terre(index: &NationalIndex, t: TileId) -> bool {
    index.rank(t).and_then(|k| index.get(k)).is_some_and(|x| x.flags & TERRE != 0)
}

/// Voisine de `t` par `bord`.
fn voisine(t: TileId, bord: usize) -> TileId {
    let (dx, dy) = BORDS[bord];
    TileId { ix: t.ix + dx, iy: t.iy + dy }
}

/// Bord de `vers` par lequel y entre un zombie venu de sa voisine `de`.
pub fn entree(de: TileId, vers: TileId) -> usize {
    let d = (de.ix - vers.ix, de.iy - vers.iy);
    BORDS.iter().position(|&(x, y)| (x != 0 && x == d.0) || (y != 0 && y == d.1)).unwrap_or(0)
}

/// Des zombies d'une tile inerte passent à sa voisine.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Depart {
    /// Tile qu'ils quittent.
    tile: TileId,
    /// Bord par lequel ils en sortent.
    bord: usize,
    /// Combien.
    n: u32,
    /// Ce qui les attire.
    source: Bruit,
}

/// Départs de la minute, dans l'ordre des tiles : de chaque tile inerte qu'un appel atteint, `part` des
/// zombies à sa portée, vers la source la plus proche, par la voisine de terre qui l'en approche le plus.
fn departs(
    index: &NationalIndex,
    stocks: &Stocks,
    active: impl Fn(TileId) -> bool,
    appels: &BTreeMap<TileId, Bruit>,
    part: f32,
    graine: u64,
) -> Vec<Depart> {
    let ecart = |t: TileId, source: &Bruit| Pos { tile: t, local: [0.0; 2] }.distance(source.de);
    // Par tile atteinte : distance à sa source la plus proche, part de la tile à sa portée, source.
    let mut atteintes: BTreeMap<usize, (f32, f32, Bruit)> = BTreeMap::new();
    for (s, source) in appels {
        let r = (source.etendue() / 1000.0).ceil() as i32;
        for ix in s.ix - r..=s.ix + r {
            for iy in s.iy - r..=s.iy + r {
                let t = TileId { ix, iy };
                let Some(k) = index.rank(t).filter(|&k| stocks.n(k) > 0 && !active(t)) else { continue };
                let d = ecart(t, source);
                if atteintes.get(&k).is_some_and(|x| x.0 <= d) {
                    continue;
                }
                let couverte = source.couverture(t);
                if couverte > 0.0 {
                    atteintes.insert(k, (d, couverte, *source));
                }
            }
        }
    }
    let depart = |(k, (d, couverte, source)): (usize, (f32, f32, Bruit))| {
        let tile = index.get(k)?.tile;
        let bord = (0..BORDS.len())
            .map(|b| (ecart(voisine(tile, b), &source), b))
            .filter(|&(e, b)| e < d && terre(index, voisine(tile, b)))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))?
            .1;
        // Arrondi au hasard : une tile presque vide se vide aussi, un zombie de temps en temps.
        let n = stocks.n(k) as f32 * part * couverte;
        let n = (n as u32 + u32::from(uniform(hash3(graine, k as u64, 0)) < n.fract())).min(stocks.n(k));
        (n > 0).then_some(Depart { tile, bord, n, source })
    };
    atteintes.into_iter().filter_map(depart).collect()
}

/// Les zombies de `d` entrent dans une tile active, attirés, le long du bord d'où ils viennent ; rend
/// ceux qui y ont trouvé une place : aucun si elle se peuple encore, ou si elle est pleine.
fn entrer(
    terrain: &Terrain,
    z: &mut Zombies,
    prochain: &mut u32,
    d: &Depart,
    (genre, fin, graine): (IdZombie, u64, u64),
) -> u32 {
    let mut places = 0;
    for k in 0..d.n {
        if !z.accueille() {
            break;
        }
        let graine = hash3(graine, hash3(0, d.tile.ix as u32 as u64, d.tile.iy as u32 as u64), u64::from(k));
        let Some((local, cap, case)) = placement::au_bord(terrain, &z.occupation, d.bord ^ 1, graine) else { continue };
        let mut zombie = Zombie::new(*prochain, genre, local, cap);
        (zombie.etat, zombie.but, zombie.fin) = (Etat::Attire, d.source.de, fin);
        *prochain = prochain.wrapping_add(1);
        z.occupation[case] += 1;
        z.liste.push(zombie);
        places += 1;
    }
    places
}

/// Une fois par minute (phase Tiles, après [`super::peupler`]) : les zombies des tiles inertes que les
/// appels de la minute atteignent s'en approchent d'une tile.
pub fn migrer(
    (tick, catalogue, scenario, donnees): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>, Res<Donnees>),
    actives: Res<TilesActives>,
    mut appels: ResMut<Appels>,
    (mut stocks, mut rangees, mut prochain): (ResMut<Stocks>, ResMut<Rangees>, ResMut<ProchainZombie>),
    mut tiles: Query<(&TileActive, &mut Zombies)>,
) {
    if !tick.0.is_multiple_of(PERIODE) || appels.0.is_empty() {
        return;
    }
    let appels = std::mem::take(&mut appels.0);
    let (Some(p), Some(s)) = (donnees.0.as_ref(), scenario.0.as_ref()) else { return };
    // Le genre vient du scénario, validé au chargement : toujours dans le catalogue.
    let genre = s.type_zombie;
    let tz = &catalogue.zombies()[genre.0 as usize];
    let graine = hash3(s.graine, tick.0, 0x4d49_4752);
    let fin = tick.0 + u64::from(tz.duree_attirance);
    let liste = departs(&p.national, &stocks, |t| actives.0.contains_key(&t), &appels, tz.migration, graine);
    let mut inertes = Inertes { index: &p.national, stocks: &mut stocks, rangees: &mut rangees };
    let (mut passes, mut refuses) = (0u64, 0u64);
    for d in &liste {
        let vers = voisine(d.tile, d.bord);
        let recus = match actives.0.get(&vers) {
            Some(&e) => tiles
                .get_mut(e)
                .map_or(0, |(x, mut z)| entrer(&x.terrain, &mut z, &mut prochain.0, d, (genre, fin, graine))),
            None => inertes.arriver(vers, d.bord ^ 1, d.n),
        };
        inertes.partir(d.tile, d.bord, recus);
        passes += u64::from(recus);
        refuses += u64::from(d.n - recus);
    }
    if passes + refuses > 0 {
        debug!("migration : {passes} zombies de {} tiles inertes ont avancé, {refuses} sans place", liste.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::index::TileInfo;
    use beta1_common::protocol;

    const fn tile(ix: i32, iy: i32) -> TileId {
        TileId { ix: 100 + ix, iy: 6800 + iy }
    }

    /// 5 × 5 tiles de 1 000 zombies ; `mer` : sans terre.
    fn monde(mer: &[TileId]) -> (NationalIndex, Stocks) {
        let info = |t: TileId| TileInfo {
            tile: t,
            flags: if mer.contains(&t) { 2 } else { TERRE },
            built_share: 0,
            inhabitants: 1000,
        };
        let index = NationalIndex::new((0..25).map(|k| info(tile(k % 5, k / 5))).collect()).unwrap();
        let depart = protocol::Depart { publication: "0".into(), densite: 1.0, zones: 1, sans_zombie: Vec::new() };
        let stocks = Stocks::depart(&index, &depart);
        (index, stocks)
    }

    fn appel(t: TileId, portee: f32) -> BTreeMap<TileId, Bruit> {
        BTreeMap::from([(t, Bruit::new(Pos { tile: t, local: [0.0; 2] }, portee, 0))])
    }

    #[test]
    fn ils_vont_a_la_voisine_la_plus_proche_du_bruit() {
        let (index, stocks) = monde(&[]);
        let l = departs(&index, &stocks, |t| t == tile(1, 0), &appel(tile(0, 0), 2400.0), 0.02, 7);
        let vers = |t| l.iter().find(|d| d.tile == t).map(|d| (voisine(t, d.bord), d.n));
        assert_eq!(vers(tile(0, 0)), None, "déjà sur place");
        assert_eq!(vers(tile(1, 0)), None, "tile active : ils l'entendent eux-mêmes");
        assert_eq!(vers(tile(0, 1)), Some((tile(0, 0), 20)), "2 % de mille");
        assert_eq!(vers(tile(1, 1)), Some((tile(0, 1), 20)), "à égalité, le premier bord");
        let (v, n) = vers(tile(2, 0)).unwrap();
        assert!(v == tile(1, 0) && (1..20).contains(&n), "la tile n'est qu'en partie à portée : {n}");
        assert_eq!(vers(tile(4, 4)), None, "trop loin");
        assert!(l.windows(2).all(|w| w[0].tile < w[1].tile), "dans l'ordre des tiles");
    }

    #[test]
    fn la_mer_se_contourne_ou_arrete() {
        // Entre la tile (1, 1) et le bruit, une voisine en mer : ils passent par l'autre.
        let (index, stocks) = monde(&[tile(0, 1)]);
        let appels = appel(tile(0, 0), 3000.0);
        let l = departs(&index, &stocks, |_| false, &appels, 0.02, 7);
        assert_eq!(l.iter().find(|d| d.tile == tile(1, 1)).map(|d| voisine(d.tile, d.bord)), Some(tile(1, 0)));
        let (index, stocks) = monde(&[tile(0, 1), tile(1, 0)]);
        let l = departs(&index, &stocks, |_| false, &appels, 0.02, 7);
        assert!(!l.iter().any(|d| d.tile == tile(1, 1)), "la mer de tous côtés");
    }

    #[test]
    fn une_tile_presque_vide_se_vide_aussi() {
        let (index, mut stocks) = monde(&[]);
        let k = index.rank(tile(1, 0)).unwrap();
        stocks.poser(k, 5);
        let partis = (0..1000)
            .filter(|&g| {
                let l = departs(&index, &stocks, |_| false, &appel(tile(0, 0), 9000.0), 0.02, g);
                l.iter().any(|d| d.tile == tile(1, 0) && d.n == 1)
            })
            .count();
        assert!((60..140).contains(&partis), "un zombie une minute sur dix : {partis} sur 1 000");
    }

    #[test]
    fn saturation_et_conservation() {
        let (index, mut stocks) = monde(&[tile(4, 4)]);
        let (a, b) = (index.rank(tile(0, 0)).unwrap(), index.rank(tile(1, 0)).unwrap());
        stocks.poser(a, SATURATION - 30);
        let total = stocks.total();
        let mut rangees = Rangees::default();
        let mut i = Inertes { index: &index, stocks: &mut stocks, rangees: &mut rangees };
        let recus = i.arriver(tile(0, 0), 1, 100);
        i.partir(tile(1, 0), 0, recus);
        assert_eq!((recus, i.arriver(tile(0, 0), 1, 1)), (30, 0), "elle n'en reçoit plus");
        assert_eq!(i.arriver(tile(4, 4), 0, 10), 0, "en mer");
        assert_eq!(i.arriver(tile(9, 9), 0, 10), 0, "hors des données");
        assert_eq!((stocks.n(a), stocks.n(b), stocks.total()), (SATURATION, 970, total));
    }

    #[test]
    fn on_entre_par_le_bord_d_ou_l_on_vient() {
        for bord in 0..BORDS.len() {
            assert_eq!(entree(tile(2, 2), voisine(tile(2, 2), bord)), bord ^ 1);
        }
        assert_eq!(entree(tile(0, 0), tile(1, 1)), 0, "par un coin : par l'ouest");
    }
}
