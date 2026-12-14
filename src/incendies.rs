//! Incendies (SYSTEMES, feu ; A-06) : la végétation brûle case par case.
//!
//! Le feu n'est simulé que là où il y a du feu ; ailleurs, rien ne coûte. Une
//! case de 2 m de végétation (forêt, bois, haie, lande… : un [combustible] par
//! classe de l'occupation du sol) est intacte, **en feu** jusqu'à un tick de
//! fin, puis **brûlée**, pour toujours.
//!
//! **Propagation en temps d'arrivée.** Quand une case s'allume, elle calcule
//! pour chacune de ses huit voisines combustibles le tick où le feu l'atteindra :
//! distance / vitesse du feu dans cette direction, avec un écart propre à la
//! case. Si c'est plus tôt que ce qui était prévu, la voisine est (re)programmée.
//! Une file triée par tick donne les allumages de chaque tick : c'est l'algorithme
//! de Dijkstra, déroulé au fil du temps réel. Analogie : une route annoncée par
//! un voisin remplace la précédente si son coût est plus faible ; ici le coût est
//! un temps, et l'annonce part quand le feu arrive. Rien ne dépend de l'ordre des
//! threads, et le coût est proportionnel au front, pas à la forêt.
//!
//! **Vitesse** : celle du combustible (sans vent, végétation sèche), multipliée par
//! exp(facteur × vent dans le sens de la propagation) (le feu court sous le vent et
//! recule à peine contre lui), par l'effet de l'**humidité** de l'air (nul au-delà
//! de l'humidité d'extinction du combustible) et de la **pluie** ; vent, humidité
//! et pluie sont la météo réelle au tick de l'allumage (A-11). Une **forte pluie**
//! éteint les cases en feu. Le relief n'est pas encore pris en compte (le serveur
//! ne le connaît pas).
//!
//! Le feu passe d'une tile à l'autre : une voisine dans une tile inactive l'active
//! et attend sa lecture. Ce qui l'allume : les bombes incendiaires
//! ([`crate::frappes`]) et les zombies en feu ([`Allumage`]). Il dégage une
//! **fumée** qui attire les zombies (ZOMBIES.md), et les zombies pris dans une
//! case en feu s'enflamment ([`crate::zombies`]).
//!
//! [combustible]: crate::catalogue::TypeCombustible

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::MeteoLocale;
use beta1_common::rng::{hash3, uniform};
use beta1_common::tile::codes::{OCC_SALT, OCC_SEA, OCC_WATER};
use beta1_common::tile::sections::{CELLS, GRID};

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, IdCombustible};
use crate::frappes::{Explosion, Explosions};
use crate::meteo::{Horloge, Meteo};
use crate::tiles::terrain::{CASE, Terrain, case};
use crate::tiles::{ActiverTile, PERIODE_DEMANDE, TileActive, TilesActives};
use crate::zombies::DT;

/// Humidité de l'air (%) à laquelle le feu va à pleine vitesse.
const HUMIDITE_SECHE: f32 = 20.0;
/// Pluie (mm/h) au-delà de laquelle le feu ne se propage plus et les cases en feu s'éteignent.
pub const PLUIE_EXTINCTION: f32 = 4.0;
/// Écart de vitesse d'une case à l'autre (fraction) : un front irrégulier.
const ECART: f32 = 0.3;
/// Période de la fumée et de l'extinction par la pluie (ticks) : 1 s.
const PERIODE: u64 = 20;
/// Attente d'une tile en lecture avant de réessayer d'y allumer une case (ticks).
const ATTENTE_TILE: u64 = 20;

/// Allumer la végétation à cet endroit (un zombie en feu, une flamme…) ; sans effet
/// si la case n'est pas combustible, déjà en feu ou brûlée.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Allumage {
    /// Où.
    pub pos: Pos,
}

/// Fumée d'un incendie, une fois par seconde par tile en feu : les zombies qui la
/// voient y vont, comme vers un bruit.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Fumee {
    /// Où, au sol (au milieu des cases en feu de la tile).
    pub de: Pos,
}

/// Feu d'une tile : ce qui brûle, ce qui a brûlé, ce qui va brûler.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FeuDeTile {
    /// Cases brûlées, un bit par case.
    brulees: Vec<u64>,
    /// Nombre de cases brûlées.
    pub nb_brulees: u32,
    /// Cases en feu : tick de fin.
    pub en_feu: BTreeMap<u32, u64>,
    /// Cases programmées : tick d'allumage prévu.
    prevues: BTreeMap<u32, u64>,
    /// Tick du dernier changement (cases allumées ou éteintes) : l'envoi aux clients le suit.
    pub version: u64,
}

impl FeuDeTile {
    /// La case est brûlée.
    pub fn brulee(&self, k: u32) -> bool {
        self.brulees.get(k as usize / 64).is_some_and(|m| m >> (k % 64) & 1 == 1)
    }
    fn marquer(&mut self, k: u32) {
        if self.brulees.is_empty() {
            self.brulees = vec![0; CELLS.div_ceil(64)];
        }
        if !self.brulee(k) {
            self.brulees[k as usize / 64] |= 1 << (k % 64);
            self.nb_brulees += 1;
        }
    }
    /// Cases brûlées, dans l'ordre.
    pub fn cases_brulees(&self) -> impl Iterator<Item = u32> + '_ {
        self.brulees
            .iter()
            .enumerate()
            .flat_map(|(w, &m)| (0..64).filter(move |b| m >> b & 1 == 1).map(move |b| (w * 64 + b) as u32))
    }
}

/// Tous les feux : par tile, et la file des allumages et des fins.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Incendies {
    /// Feu par tile (seulement les tiles où le feu est passé).
    pub tiles: BTreeMap<TileId, FeuDeTile>,
    /// Allumages programmés : (tick, tile, case).
    file: BTreeSet<(u64, TileId, u32)>,
    /// Fins de combustion : (tick, tile, case).
    fins: BTreeSet<(u64, TileId, u32)>,
    /// Cases allumées depuis le démarrage.
    pub allumees: u64,
}

impl Incendies {
    /// La case `k` de la tile `t` est en feu.
    pub fn en_feu(&self, t: TileId, k: u32) -> bool {
        self.tiles.get(&t).is_some_and(|f| f.en_feu.contains_key(&k))
    }
    /// Cases en feu, toutes tiles.
    pub fn nb_en_feu(&self) -> usize {
        self.tiles.values().map(|f| f.en_feu.len()).sum()
    }
    /// Cases brûlées, toutes tiles.
    pub fn nb_brulees(&self) -> u64 {
        self.tiles.values().map(|f| u64::from(f.nb_brulees)).sum()
    }
}

/// Allumages et propagation (phase Combat) : les zombies s'enflamment après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Propagation;

/// Plugin des incendies.
pub struct IncendiesPlugin;

impl Plugin for IncendiesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Incendies>().add_message::<Allumage>().add_message::<Fumee>().add_systems(
            FixedUpdate,
            (allumer, propager).chain().in_set(Phase::Combat).in_set(Propagation).after(Explosions),
        );
    }
}

/// Combustible de la case `k` d'un terrain, s'il y en a un.
fn combustible(catalogue: &Catalogue, terrain: &Terrain, k: usize) -> Option<IdCombustible> {
    let o = *terrain.occupation.get(k)?;
    if o & (OCC_WATER | OCC_SEA | OCC_SALT) != 0 {
        return None;
    }
    catalogue.combustible_de(o & 15)
}

/// Ce que la propagation lit du monde pendant un tick.
struct Monde<'a> {
    tick: u64,
    graine: u64,
    catalogue: &'a Catalogue,
    terrains: BTreeMap<TileId, &'a Terrain>,
    meteo: &'a Meteo,
    heure: i64,
    /// Météo par tile, calculée une fois par tick.
    meteos: BTreeMap<TileId, MeteoLocale>,
    /// Tiles à activer.
    activer: BTreeSet<TileId>,
}

impl Monde<'_> {
    fn meteo(&mut self, t: TileId) -> MeteoLocale {
        let (m, h) = (self.meteo, self.heure);
        *self.meteos.entry(t).or_insert_with(|| m.au_point(Pos { tile: t, local: [0.0; 2] }, h))
    }

    /// Vitesse du feu (m/s) vers la direction `dir` (unitaire), dans ce combustible, avec cette météo.
    fn vitesse(&self, c: IdCombustible, m: &MeteoLocale, dir: [f32; 2]) -> f32 {
        let Some(tc) = self.catalogue.combustible(c) else { return 0.0 };
        let pluie = m.pluie_mmh() + m.neige_mmh();
        if pluie >= PLUIE_EXTINCTION {
            return 0.0;
        }
        let h = f32::from(m.humidite);
        let humidite =
            ((tc.humidite_extinction - h) / (tc.humidite_extinction - HUMIDITE_SECHE).max(1.0)).clamp(0.0, 1.0);
        let w = m.vent_ms();
        let vent = (tc.facteur_vent * (w[0] * dir[0] + w[1] * dir[1])).exp();
        tc.vitesse * humidite * vent / (1.0 + 2.0 * pluie)
    }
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

/// Les huit voisines, dans un ordre fixe.
const VOISINES: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

impl Incendies {
    /// Allume la case `k` de la tile `t` maintenant, si elle peut brûler, et programme ses voisines.
    fn enflammer(&mut self, w: &mut Monde, t: TileId, k: u32) -> bool {
        let Some(terrain) = w.terrains.get(&t).copied() else { return false };
        let Some(c) = combustible(w.catalogue, terrain, k as usize) else { return false };
        let feu = self.tiles.entry(t).or_default();
        if feu.brulee(k) || feu.en_feu.contains_key(&k) {
            return false;
        }
        let Some(tc) = w.catalogue.combustible(c) else { return false };
        let fin = w.tick + (tc.duree / DT).ceil().max(1.0) as u64;
        feu.en_feu.insert(k, fin);
        feu.prevues.remove(&k);
        feu.version = w.tick;
        self.fins.insert((fin, t, k));
        self.allumees += 1;
        // Les voisines : dans ce combustible-ci si leur tile n'est pas encore lue.
        let (i, j) = ((k as usize % GRID) as i32, (k as usize / GRID) as i32);
        let m = w.meteo(t);
        for (di, dj) in VOISINES {
            let (tv, kv) = voisine(t, i, j, di, dj);
            let cv = match w.terrains.get(&tv) {
                Some(terr) => match combustible(w.catalogue, terr, kv as usize) {
                    Some(x) => x,
                    None => continue,
                },
                None => {
                    w.activer.insert(tv);
                    c
                }
            };
            if let Some(f) = self.tiles.get(&tv)
                && (f.brulee(kv) || f.en_feu.contains_key(&kv))
            {
                continue;
            }
            let d = CASE * ((di * di + dj * dj) as f32).sqrt();
            let dir = [di as f32 * CASE / d, dj as f32 * CASE / d];
            let v = w.vitesse(cv, &m, dir);
            if v <= 0.0 {
                continue;
            }
            let ecart = 1.0
                + ECART
                    * (2.0
                        * uniform(hash3(
                            w.graine,
                            (u64::from(tv.ix as u32) << 32) | u64::from(tv.iy as u32),
                            u64::from(kv),
                        ))
                        - 1.0);
            let ticks = (d / v * ecart / DT).ceil().max(1.0) as u64;
            let quand = w.tick + ticks;
            let fv = self.tiles.entry(tv).or_default();
            if fv.prevues.get(&kv).is_none_or(|&p| quand < p) {
                fv.prevues.insert(kv, quand);
                self.file.insert((quand, tv, kv));
            }
        }
        true
    }

    /// Éteint la case : elle est brûlée.
    fn eteindre(&mut self, t: TileId, k: u32, tick: u64) {
        if let Some(f) = self.tiles.get_mut(&t)
            && f.en_feu.remove(&k).is_some()
        {
            f.marquer(k);
            f.version = tick;
        }
    }
}

/// Les allumages de ce tick : bombes incendiaires et zombies en feu.
#[allow(clippy::too_many_arguments)]
fn allumer(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut explosions: MessageReader<Explosion>,
    mut allumages: MessageReader<Allumage>,
    mut incendies: ResMut<Incendies>,
    mut activer: MessageWriter<ActiverTile>,
) {
    let mut cases: Vec<Pos> = allumages.read().map(|a| a.pos).collect();
    for x in explosions.read() {
        let Some(b) = catalogue.bombe(x.bombe) else { continue };
        if b.rayon_feu <= 0.0 {
            continue;
        }
        // Toutes les cases du disque, ligne par ligne.
        let n = (b.rayon_feu / CASE).ceil() as i32;
        for dj in -n..=n {
            for di in -n..=n {
                let d = [di as f32 * CASE, dj as f32 * CASE];
                if d[0].hypot(d[1]) <= b.rayon_feu {
                    cases.push(x.pos.offset(d));
                }
            }
        }
        info!(
            "bombe incendiaire en ({:.0}, {:.0}) : {} cases sous le feu",
            x.pos.tile.ix as f32 * 1000.0 + 500.0 + x.pos.local[0],
            x.pos.tile.iy as f32 * 1000.0 + 500.0 + x.pos.local[1],
            cases.len()
        );
    }
    if cases.is_empty() {
        return;
    }
    let terrains = actives.0.iter().filter_map(|(t, &e)| tiles.get(e).ok().map(|x| (*t, x.terrain.as_ref()))).collect();
    let mut w = Monde {
        tick: tick.0,
        graine: scenario.0.as_ref().map_or(0, |s| s.graine),
        catalogue: &catalogue,
        terrains,
        meteo: &meteo,
        heure: horloge.heure(tick.0),
        meteos: BTreeMap::new(),
        activer: BTreeSet::new(),
    };
    let mut allumees = 0;
    for p in cases {
        let p = p.normalized();
        let Some(k) = case(p.local) else { continue };
        let k = k as u32;
        if !w.terrains.contains_key(&p.tile) {
            // Tile pas encore lue : l'allumage attend sa lecture.
            w.activer.insert(p.tile);
            let quand = tick.0 + ATTENTE_TILE;
            let f = incendies.tiles.entry(p.tile).or_default();
            if f.prevues.get(&k).is_none_or(|&q| quand < q) {
                f.prevues.insert(k, quand);
                incendies.file.insert((quand, p.tile, k));
            }
            continue;
        }
        if incendies.enflammer(&mut w, p.tile, k) {
            allumees += 1;
        }
    }
    if allumees > 0 {
        info!("tick {} : {allumees} cases allumées", tick.0);
    }
    activer.write_batch(std::mem::take(&mut w.activer).into_iter().map(ActiverTile));
}

/// Le feu avance : fins de combustion, allumages programmés, extinction par la pluie, fumée.
#[allow(clippy::too_many_arguments)]
fn propager(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut incendies: ResMut<Incendies>,
    mut activer: MessageWriter<ActiverTile>,
    mut fumees: MessageWriter<Fumee>,
) {
    let t = tick.0;
    if incendies.file.is_empty() && incendies.fins.is_empty() {
        return;
    }
    let inc = &mut *incendies;
    // Fins de combustion.
    while let Some(&(fin, tile, k)) = inc.fins.first()
        && fin <= t
    {
        inc.fins.pop_first();
        inc.eteindre(tile, k, t);
    }
    let terrains = actives.0.iter().filter_map(|(t, &e)| tiles.get(e).ok().map(|x| (*t, x.terrain.as_ref()))).collect();
    let mut w = Monde {
        tick: t,
        graine: scenario.0.as_ref().map_or(0, |s| s.graine),
        catalogue: &catalogue,
        terrains,
        meteo: &meteo,
        heure: horloge.heure(t),
        meteos: BTreeMap::new(),
        activer: BTreeSet::new(),
    };
    // Allumages programmés pour ce tick.
    let mut reportes = Vec::new();
    while let Some(&(quand, tile, k)) = inc.file.first()
        && quand <= t
    {
        inc.file.pop_first();
        // Programmation remplacée par une plus précoce : ignorée.
        if inc.tiles.get(&tile).and_then(|f| f.prevues.get(&k)) != Some(&quand) {
            continue;
        }
        if !w.terrains.contains_key(&tile) {
            // Tile en lecture : on réessaie un peu plus tard.
            w.activer.insert(tile);
            reportes.push((tile, k));
            continue;
        }
        // La météo a pu changer depuis la programmation : sous la pluie, plus rien ne s'allume.
        let m = w.meteo(tile);
        if m.pluie_mmh() + m.neige_mmh() >= PLUIE_EXTINCTION {
            if let Some(f) = inc.tiles.get_mut(&tile) {
                f.prevues.remove(&k);
            }
            continue;
        }
        inc.enflammer(&mut w, tile, k);
    }
    for (tile, k) in reportes {
        let quand = t + ATTENTE_TILE;
        if let Some(f) = inc.tiles.get_mut(&tile) {
            f.prevues.insert(k, quand);
        }
        inc.file.insert((quand, tile, k));
    }
    if t.is_multiple_of(PERIODE) {
        let en_feu: Vec<TileId> = inc.tiles.iter().filter(|(_, f)| !f.en_feu.is_empty()).map(|(t, _)| *t).collect();
        for tile in en_feu {
            // Forte pluie : les cases en feu de la tile s'éteignent.
            let m = w.meteo(tile);
            if m.pluie_mmh() + m.neige_mmh() >= PLUIE_EXTINCTION {
                let cases: Vec<u32> = inc.tiles[&tile].en_feu.keys().copied().collect();
                for k in cases {
                    inc.eteindre(tile, k, t);
                }
                continue;
            }
            // Fumée, au milieu des cases en feu.
            let f = &inc.tiles[&tile];
            let n = f.en_feu.len() as f32;
            let (sx, sy) = f
                .en_feu
                .keys()
                .fold((0.0f32, 0.0f32), |(x, y), &k| (x + (k as usize % GRID) as f32, y + (k as usize / GRID) as f32));
            let local = [(sx / n + 0.5) * CASE - 500.0, (sy / n + 0.5) * CASE - 500.0];
            fumees.write(Fumee { de: Pos { tile, local } });
        }
    }
    // Une tile où le feu brûle, ou va prendre, reste active (A-01) : le feu des tiles inertes
    // n'est pas encore agrégé (C-07).
    if t.is_multiple_of(PERIODE_DEMANDE) {
        w.activer
            .extend(inc.tiles.iter().filter(|(_, f)| !f.en_feu.is_empty() || !f.prevues.is_empty()).map(|(t, _)| *t));
    }
    // Les fins programmées vivent dans `fins` ; les cases éteintes par la pluie y restent, sans effet.
    activer.write_batch(std::mem::take(&mut w.activer).into_iter().map(ActiverTile));
}

crate::sauvegarde::format::sauver_struct!(Incendies { tiles, file, fins, allumees });
crate::sauvegarde::format::sauver_struct!(FeuDeTile { brulees, nb_brulees, en_feu, prevues, version });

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
    fn cases_brulees() {
        let mut f = FeuDeTile::default();
        for k in [3, 64, 249_999, 3] {
            f.marquer(k);
        }
        assert_eq!(f.nb_brulees, 3);
        assert_eq!(f.cases_brulees().collect::<Vec<_>>(), vec![3, 64, 249_999]);
        assert!(f.brulee(64) && !f.brulee(65));
    }
}
