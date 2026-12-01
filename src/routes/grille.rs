//! Chemins à pied sur la grille de 2 m des tiles actives (A\*, P-03, P-26).
//!
//! Les cases sont repérées par leurs coordonnées globales (`tile × 500 + i`).
//! Une tile absente de la [`Grille`] est infranchissable : un chemin ne sort
//! pas des tiles actives. Coûts entiers : 10 en ligne droite, 14 en diagonale,
//! cinq fois plus dans l'eau (gué) ; résultat lissé en lignes droites.
//! Des cases peuvent être bloquées en plus du terrain (véhicules arrêtés, pour
//! un détour : [`Grille::bloquer`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};
use std::sync::Arc;

use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::GRID;

use crate::tiles::terrain::{CASE, P_EAU, Terrain};

const G: i32 = GRID as i32;
/// Voisins : (di, dj, coût).
const VOISINS: [(i32, i32, u32); 8] =
    [(1, 0, 10), (-1, 0, 10), (0, 1, 10), (0, -1, 10), (1, 1, 14), (1, -1, 14), (-1, 1, 14), (-1, -1, 14)];
/// Surcoût d'un pas dans l'eau (gué) pour un piéton.
const GUE: u32 = 5;

/// Position globale (m) : x porte la zone de projection, comme `TileId::ix`.
pub fn absolue(p: Pos) -> [f64; 2] {
    [
        f64::from(p.tile.ix) * 1000.0 + 500.0 + f64::from(p.local[0]),
        f64::from(p.tile.iy) * 1000.0 + 500.0 + f64::from(p.local[1]),
    ]
}

/// Position d'une position globale (m).
pub fn depuis_absolue(x: f64, y: f64) -> Pos {
    let (ix, iy) = ((x / 1000.0).floor(), (y / 1000.0).floor());
    Pos::new(ix as i32, iy as i32, (x - ix * 1000.0 - 500.0) as f32, (y - iy * 1000.0 - 500.0) as f32)
}

/// Case globale d'une position.
pub fn case_globale(p: Pos) -> [i32; 2] {
    let f = |t: i32, l: f32| t * G + (((l + 500.0) / CASE) as i32).clamp(0, G - 1);
    [f(p.tile.ix, p.local[0]), f(p.tile.iy, p.local[1])]
}

/// Centre d'une case globale.
pub fn centre(c: [i32; 2]) -> Pos {
    let tile = TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) };
    let l = |v: i32| (v.rem_euclid(G) as f32 + 0.5) * CASE - 500.0;
    Pos { tile, local: [l(c[0]), l(c[1])] }
}

/// Terrains des tiles actives, instantané partagé avec les tâches de fond.
#[derive(Clone, Default)]
pub struct Grille {
    tiles: BTreeMap<TileId, Arc<Terrain>>,
    /// Cases globales infranchissables en plus du terrain.
    bloquees: BTreeSet<[i32; 2]>,
}

impl Grille {
    /// Grille de ces terrains.
    pub fn new(tiles: BTreeMap<TileId, Arc<Terrain>>) -> Grille {
        Grille { tiles, bloquees: BTreeSet::new() }
    }

    /// Rend ces cases globales infranchissables (aucun bit de passage).
    pub fn bloquer(&mut self, cases: impl IntoIterator<Item = [i32; 2]>) {
        self.bloquees.extend(cases);
    }

    /// Terrains, par tile.
    pub fn terrains(&self) -> &BTreeMap<TileId, Arc<Terrain>> {
        &self.tiles
    }

    /// Passage de la case globale (bits `P_*`) ; 0 hors des tiles.
    pub fn passage(&self, c: [i32; 2]) -> u8 {
        if !self.bloquees.is_empty() && self.bloquees.contains(&c) {
            return 0;
        }
        let t = TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) };
        self.tiles.get(&t).map_or(0, |te| te.passage(c[0].rem_euclid(G) as usize, c[1].rem_euclid(G) as usize))
    }

    /// Aucune case n'a le bit `bloque` entre `a` et `b`, échantillonnés tous les
    /// `pas` m (extrémités exclues). La tile courante est gardée d'un
    /// échantillon à l'autre : la table n'est relue qu'en changeant de tile.
    pub fn ligne_libre(&self, a: Pos, b: Pos, pas: f32, bloque: u8) -> bool {
        let v = a.vector_to(b);
        let n = ((v[0] * v[0] + v[1] * v[1]).sqrt() / pas).ceil() as usize;
        let mut courante: Option<(TileId, Option<&Terrain>)> = None;
        (1..n).all(|s| {
            let f = s as f32 / n as f32;
            let c = case_globale(a.offset([v[0] * f, v[1] * f]));
            let t = TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) };
            let te = match courante {
                Some((id, te)) if id == t => te,
                _ => {
                    let te = self.tiles.get(&t).map(|x| &**x);
                    courante = Some((t, te));
                    te
                }
            };
            te.map_or(0, |te| te.passage(c[0].rem_euclid(G) as usize, c[1].rem_euclid(G) as usize)) & bloque == 0
        })
    }

    /// La position est sur une case qui a le bit `bit`.
    pub fn passe(&self, p: Pos, bit: u8) -> bool {
        self.passage(case_globale(p)) & bit != 0
    }

    /// Segment praticable (`bit` sur chaque case) ; les cases `eviter` ne sont
    /// tolérées qu'aux extrémités.
    pub fn segment_ok(&self, a: Pos, b: Pos, bit: u8, eviter: u8) -> bool {
        let v = a.vector_to(b);
        let n = ((v[0] * v[0] + v[1] * v[1]).sqrt() / 0.8).ceil().max(1.0) as usize;
        (0..=n).all(|s| {
            let f = s as f32 / n as f32;
            let p = self.passage(case_globale(a.offset([v[0] * f, v[1] * f])));
            p & bit != 0 && (s == 0 || s == n || p & eviter == 0)
        })
    }

    /// Centre de la case `bit` la plus proche à vol d'oiseau, à moins de `rayon`
    /// cases ; à égalité, la première dans l'ordre fixe des anneaux carrés.
    pub fn case_proche(&self, p: Pos, rayon: i32, bit: u8) -> Option<Pos> {
        if self.passe(p, bit) {
            return Some(p);
        }
        let c = case_globale(p);
        let mut best: Option<(i32, [i32; 2])> = None;
        // Au premier anneau carré touché (rayon r), la plus proche est à moins de r √2 :
        // on finit les anneaux jusque-là.
        let mut fin = rayon;
        let mut r = 1;
        while r <= fin {
            for d in -r..r {
                for (di, dj) in [(d, -r), (r, d), (-d, r), (-r, -d)] {
                    let q = [c[0] + di, c[1] + dj];
                    let d2 = di * di + dj * dj;
                    if best.is_none_or(|b| d2 < b.0) && self.passage(q) & bit != 0 {
                        best = Some((d2, q));
                        fin = fin.min((r as f32 * std::f32::consts::SQRT_2).ceil() as i32);
                    }
                }
            }
            r += 1;
        }
        best.map(|(_, q)| centre(q))
    }

    /// Chemin de `a` à `b` sur les cases `bit` (A\*, au plus `max` cases
    /// ouvertes), lissé ; le dernier point est `b`. `None` s'il n'y en a pas.
    pub fn chemin(&self, a: Pos, b: Pos, bit: u8, max: usize) -> Option<Vec<Pos>> {
        if self.segment_ok(a, b, bit, P_EAU) {
            return Some(vec![b]);
        }
        let (ca, cb) = (case_globale(a), case_globale(b));
        if (ca[0] - cb[0]).abs() > 30_000 || (ca[1] - cb[1]).abs() > 30_000 || self.passage(cb) & bit == 0 {
            return None;
        }
        // Indices relatifs à l'arrivée, sur 16 bits chacun.
        let cle = |c: [i32; 2]| (((c[0] - cb[0] + 32_768) as u32) << 16) | ((c[1] - cb[1] + 32_768) as u32 & 0xFFFF);
        let inv = |k: u32| [(k >> 16) as i32 - 32_768 + cb[0], (k & 0xFFFF) as i32 - 32_768 + cb[1]];
        let h = |c: [i32; 2]| {
            let (dx, dy) = ((c[0] - cb[0]).unsigned_abs(), (c[1] - cb[1]).unsigned_abs());
            10 * dx.max(dy) + 4 * dx.min(dy)
        };
        // Coût et prédécesseur de chaque case vue ; seules les recherches comptent, jamais l'ordre.
        let mut g: HashMap<u32, (u32, u32)> = HashMap::new();
        let (k0, kb) = (cle(ca), cle(cb));
        g.insert(k0, (0, u32::MAX));
        let mut tas = BinaryHeap::new();
        tas.push(Reverse((h(ca), k0)));
        let mut ouvertes = 0;
        let mut trouve = false;
        while let Some(Reverse((f, k))) = tas.pop() {
            if k == kb {
                trouve = true;
                break;
            }
            let c = inv(k);
            let gk = g.get(&k).map_or(u32::MAX, |x| x.0);
            if f > gk + h(c) {
                continue;
            }
            ouvertes += 1;
            if ouvertes > max {
                return None;
            }
            for &(di, dj, w) in &VOISINS {
                let q = [c[0] + di, c[1] + dj];
                let p = self.passage(q);
                // Pas de diagonale qui coupe un coin.
                let coin = di != 0
                    && dj != 0
                    && (self.passage([c[0] + di, c[1]]) & bit == 0 || self.passage([c[0], c[1] + dj]) & bit == 0);
                if p & bit == 0 || coin {
                    continue;
                }
                let m = cle(q);
                let ng = gk + if p & P_EAU != 0 { w * GUE } else { w };
                if g.get(&m).is_none_or(|x| ng < x.0) {
                    g.insert(m, (ng, k));
                    tas.push(Reverse((ng + h(q), m)));
                }
            }
        }
        if !trouve {
            return None;
        }
        let mut cases = vec![kb];
        let mut k = kb;
        while let Some(&(_, p)) = g.get(&k) {
            if p == u32::MAX {
                break;
            }
            cases.push(p);
            k = p;
        }
        cases.reverse();
        let mut pts: Vec<Pos> = cases.iter().map(|&k| centre(inv(k))).collect();
        if let Some(d) = pts.last_mut() {
            *d = b;
        }
        Some(self.lisser(a, &pts, bit))
    }

    /// Garde, depuis chaque point, le plus lointain qu'on voit en ligne droite praticable.
    fn lisser(&self, a: Pos, pts: &[Pos], bit: u8) -> Vec<Pos> {
        let mut out = Vec::new();
        let mut cur = a;
        let mut s = 0;
        while s < pts.len() {
            let mut best = s;
            // Dichotomie sur la portée : assez bon, et borné.
            let mut pas = 128usize;
            while pas > 0 {
                let t = best + pas;
                if t < pts.len() && self.segment_ok(cur, pts[t], bit, P_EAU) {
                    best = t;
                }
                pas /= 2;
            }
            out.push(pts[best]);
            cur = pts[best];
            s = best + 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::terrain::{P_BATI, P_PIETON, P_ZOMBIE};

    /// Tile de terre, avec un mur nord-sud en i = 250 sauf une porte en j = 10.
    fn grille() -> Grille {
        let t = TileId { ix: 146, iy: 6837 };
        let mut te = Terrain::mer(t);
        for j in 0..GRID {
            for i in 0..GRID {
                te.passage[j * GRID + i] = if i == 250 && j != 10 { P_BATI } else { P_PIETON | P_ZOMBIE };
            }
        }
        Grille::new([(t, Arc::new(te))].into_iter().collect())
    }

    #[test]
    fn absolue_aller_retour() {
        let p = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [12.25, -400.5] };
        let a = absolue(p);
        assert_eq!(a, [146_512.25, 6_837_099.5]);
        assert_eq!(depuis_absolue(a[0], a[1]), p);
        assert_eq!(case_globale(centre([73_123, 3_418_600])), [73_123, 3_418_600]);
    }

    #[test]
    fn chemin_par_la_porte() {
        let g = grille();
        let t = TileId { ix: 146, iy: 6837 };
        let (a, b) = (Pos { tile: t, local: [-100.0, 300.0] }, Pos { tile: t, local: [100.0, 300.0] });
        let c = g.chemin(a, b, P_PIETON, 600_000).unwrap();
        assert_eq!(*c.last().unwrap(), b);
        // Passe par la porte (j = 10 : y ≈ -479).
        assert!(c.iter().any(|p| (p.local[1] + 479.0).abs() < 4.0), "{c:?}");
        let mut prec = a;
        for p in &c {
            assert!(g.segment_ok(prec, *p, P_PIETON, P_EAU));
            prec = *p;
        }
        // Hors de la tile : rien.
        assert!(g.chemin(a, Pos { tile: TileId { ix: 147, iy: 6837 }, local: [0.0; 2] }, P_PIETON, 600_000).is_none());
    }

    #[test]
    fn case_proche_hors_du_mur() {
        let g = grille();
        let t = TileId { ix: 146, iy: 6837 };
        let sur_le_mur = Pos { tile: t, local: [1.0, 0.0] };
        let p = g.case_proche(sur_le_mur, 5, P_PIETON).unwrap();
        assert!(g.passe(p, P_PIETON));
        assert!(p.distance(sur_le_mur) < 3.0);
    }
}
