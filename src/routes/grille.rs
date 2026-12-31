//! Chemins à pied sur la grille de 2 m des tiles actives (A\*, P-03, P-26).
//!
//! Les cases sont repérées par leurs coordonnées globales (`tile × 500 + i`).
//! Une tile absente de la [`Grille`] est infranchissable : un chemin ne sort
//! pas des tiles actives. Coûts entiers : 10 en ligne droite, 14 en diagonale,
//! cinq fois plus dans l'eau (gué) ; résultat lissé en lignes droites.
//! Des cases peuvent être bloquées en plus du terrain (véhicules arrêtés, pour
//! un détour : [`Grille::bloquee`]).

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Arc;

use bevy::prelude::Entity;

use beta1_common::emprise::HAUTEUR_OEIL;
use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::GRID;

use crate::tiles::TilesActives;
use crate::tiles::terrain::{CASE, P_BATI, P_EAU, P_PIETON, Terrain};

const G: i32 = GRID as i32;
/// Voisins : (di, dj, coût).
const VOISINS: [(i32, i32, u32); 8] =
    [(1, 0, 10), (-1, 0, 10), (0, 1, 10), (0, -1, 10), (1, 1, 14), (1, -1, 14), (-1, 1, 14), (-1, -1, 14)];
/// Surcoût d'un pas dans l'eau d'un gué (A-08) dans la recherche de chemin.
const GUE: u32 = 5;
/// Une poche fermée a moins de cases que cela (8 ha) ; au-delà, on la tient pour ouverte.
const POCHE: usize = 20_000;
/// Poches écartées au plus autour d'un but.
const MAX_POCHES: usize = 16;

/// Ce qu'une recherche note sur chaque case : son coût (0 : pas vue) et le sens par lequel on y
/// arrive. Un tableau par tile touchée, alloué à la demande : bien plus rapide qu'une table de
/// hachage quand la recherche ouvre des centaines de milliers de cases.
struct Etiquettes<'a> {
    grille: &'a Grille,
    blocs: Vec<Bloc<'a>>,
    /// Dernier bloc lu : presque toujours le bon.
    courant: Cell<usize>,
}

struct Bloc<'a> {
    tile: TileId,
    terrain: &'a Terrain,
    cout: Vec<u32>,
    sens: Vec<u8>,
}

/// Tile d'une case globale, et son rang dans la tile.
pub fn rang(c: [i32; 2]) -> (TileId, usize) {
    let t = TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) };
    (t, (c[1].rem_euclid(G) * G + c[0].rem_euclid(G)) as usize)
}

impl<'a> Etiquettes<'a> {
    fn new(grille: &'a Grille) -> Self {
        Etiquettes { grille, blocs: Vec::new(), courant: Cell::new(0) }
    }

    /// Bloc de la tile `t`, s'il est ouvert.
    fn bloc(&self, t: TileId) -> Option<usize> {
        let k = self.courant.get();
        if self.blocs.get(k).is_some_and(|b| b.tile == t) {
            return Some(k);
        }
        let k = self.blocs.iter().position(|b| b.tile == t)?;
        self.courant.set(k);
        Some(k)
    }

    /// Coût noté sur la case ; 0 : pas vue.
    fn cout(&self, c: [i32; 2]) -> u32 {
        let (t, k) = rang(c);
        self.bloc(t).map_or(0, |b| self.blocs[b].cout[k])
    }

    /// Sens noté sur la case.
    fn sens(&self, c: [i32; 2]) -> u8 {
        let (t, k) = rang(c);
        self.bloc(t).map_or(0, |b| self.blocs[b].sens[k])
    }

    /// La case est notée.
    fn vue(&self, c: [i32; 2]) -> bool {
        self.cout(c) != 0
    }

    /// Passage de la case ; `None` hors des tiles de la grille.
    fn passage(&self, c: [i32; 2]) -> Option<u8> {
        let (t, k) = rang(c);
        let terrain = match self.bloc(t) {
            Some(b) => self.blocs[b].terrain,
            None => self.grille.tiles.get(&t)?,
        };
        Some(if self.grille.bloquees.contient(c) { 0 } else { terrain.passage[k] })
    }

    /// Note un coût et un sens sur la case ; sans effet hors des tiles.
    fn marquer(&mut self, c: [i32; 2], cout: u32, sens: u8) {
        let (t, k) = rang(c);
        let b = match self.bloc(t) {
            Some(b) => b,
            None => {
                let Some(terrain) = self.grille.tiles.get(&t) else { return };
                self.blocs.push(Bloc { tile: t, terrain, cout: vec![0; GRID * GRID], sens: vec![0; GRID * GRID] });
                self.blocs.len() - 1
            }
        };
        (self.blocs[b].cout[k], self.blocs[b].sens[k]) = (cout, sens);
    }
}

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

/// Des cases globales, un bit chacune dans le rectangle qui les contient toutes : une recherche de chemin le lit huit
/// fois par case ouverte.
#[derive(Clone, Default)]
struct Masque {
    /// Case du coin sud-ouest.
    coin: [i32; 2],
    /// Largeur et hauteur (cases) ; nulles s'il est vide.
    cotes: [i32; 2],
    bits: Vec<u64>,
}

impl Masque {
    fn new(cases: &[[i32; 2]]) -> Masque {
        let Some(&premiere) = cases.first() else { return Masque::default() };
        let (mut coin, mut haut) = (premiere, premiere);
        for c in cases {
            (coin, haut) = ([0, 1].map(|x| coin[x].min(c[x])), [0, 1].map(|x| haut[x].max(c[x])));
        }
        let cotes = [0, 1].map(|x| haut[x] - coin[x] + 1);
        let mut masque = Masque { coin, cotes, bits: vec![0; (cotes[0] as usize * cotes[1] as usize).div_ceil(64)] };
        for k in cases.iter().filter_map(|&c| masque.rang(c)).collect::<Vec<_>>() {
            masque.bits[k / 64] |= 1 << (k % 64);
        }
        masque
    }

    /// Rang d'une case dans le rectangle ; `None` en dehors.
    fn rang(&self, c: [i32; 2]) -> Option<usize> {
        let [i, j] = [0, 1].map(|x| c[x] - self.coin[x]);
        let dedans = (0..self.cotes[0]).contains(&i) && (0..self.cotes[1]).contains(&j);
        dedans.then(|| j as usize * self.cotes[0] as usize + i as usize)
    }

    fn contient(&self, c: [i32; 2]) -> bool {
        self.rang(c).is_some_and(|k| self.bits[k / 64] >> (k % 64) & 1 != 0)
    }
}

/// Terrains des tiles actives, instantané partagé avec les tâches de fond.
#[derive(Clone, Default)]
pub struct Grille {
    tiles: BTreeMap<TileId, Arc<Terrain>>,
    /// Cases globales infranchissables en plus du terrain.
    bloquees: Masque,
}

impl Grille {
    /// Grille de ces terrains.
    pub fn new(tiles: BTreeMap<TileId, Arc<Terrain>>) -> Grille {
        Grille { tiles, bloquees: Masque::default() }
    }

    /// Grille des tiles actives ; `terrain` : celui de la tile que porte une entité.
    pub fn active(actives: &TilesActives, terrain: impl Fn(Entity) -> Option<Arc<Terrain>>) -> Grille {
        Grille::new(actives.0.iter().filter_map(|(&t, &e)| Some((t, terrain(e)?))).collect())
    }

    /// La même, avec les terrains de tiles qui n'y sont pas encore.
    pub fn avec(mut self, terrains: impl IntoIterator<Item = (TileId, Arc<Terrain>)>) -> Grille {
        for (t, terrain) in terrains {
            self.tiles.entry(t).or_insert(terrain);
        }
        self
    }

    /// La même, où ces cases globales, et elles seules, sont infranchissables en plus du terrain (aucun bit de passage).
    pub fn bloquee(&self, cases: &[[i32; 2]]) -> Grille {
        Grille { tiles: self.tiles.clone(), bloquees: Masque::new(cases) }
    }

    /// Terrains, par tile.
    pub fn terrains(&self) -> &BTreeMap<TileId, Arc<Terrain>> {
        &self.tiles
    }

    /// Passage de la case globale (bits `P_*`) ; 0 hors des tiles.
    pub fn passage(&self, c: [i32; 2]) -> u8 {
        if self.bloquees.contient(c) {
            return 0;
        }
        let t = TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) };
        self.tiles.get(&t).map_or(0, |te| te.passage(c[0].rem_euclid(G) as usize, c[1].rem_euclid(G) as usize))
    }

    /// De l'eau où aucun piéton ne passe sépare `a` et `b` en ligne droite (A-08) : ni gué ni pont. Hors des tiles, on ne
    /// sait pas : rien ne les sépare.
    pub fn eau_entre(&self, a: Pos, b: Pos) -> bool {
        !self.ligne(a, b, CASE, |passage| passage & (P_EAU | P_PIETON) != P_EAU)
    }

    /// Altitude (m) du sol en `p` pour une ligne de vue : 0 hors des tiles et en mer.
    fn sol(&self, p: Pos) -> f32 {
        let p = p.normalized();
        self.tiles.get(&p.tile).and_then(|t| t.altitude(p.local)).unwrap_or(0.0)
    }

    /// Altitudes (m) du regard de qui se tient en `a`, à `hauteur` m au-dessus du sol, et d'un homme debout en `b`.
    fn regards(&self, (a, hauteur): (Pos, f32), b: Pos) -> [f32; 2] {
        [self.sol(a) + HAUTEUR_OEIL + hauteur, self.sol(b) + HAUTEUR_OEIL]
    }

    /// Ligne de vue, et de tir : rien ne cache un homme debout en `b` à qui se tient en `a`, à `hauteur` m au-dessus du
    /// sol, échantillonné tous les `pas` m. Le relief, un bâtiment, une construction, des gravats ou une épave la coupent
    /// s'ils montent plus haut que le regard là où il passe. En hauteur, la construction qui touche `a` n'y compte pas :
    /// c'est sa tour. Hors des tiles, on ne sait pas : rien ne cache.
    pub fn vue(&self, (a, hauteur): (Pos, f32), b: Pos, pas: f32) -> bool {
        let [oeil, but] = self.regards((a, hauteur), b);
        let mut au_pied = hauteur > 0.0;
        self.parcourir(a, b, pas, |part, case| {
            let Some((t, k)) = case else {
                au_pied = false;
                return true;
            };
            let regard = oeil + (but - oeil) * part - t.sol(k);
            let masque = t.masque(k);
            au_pied &= masque.is_some() && t.obstacle(k).is_some();
            regard >= 0.0 && (au_pied || masque.is_none_or(|haut| haut <= regard))
        })
    }

    /// Comme [`Grille::vue`], vers un point qu'un bâtiment peut porter : celui-là ne compte pas, c'est lui qu'on regarde.
    pub fn vue_dominante(&self, (a, hauteur): (Pos, f32), b: Pos, pas: f32) -> bool {
        let [oeil, but] = self.regards((a, hauteur), b);
        // Le dernier bâtiment qui le cache, tant qu'on n'en est pas ressorti.
        let mut cache = false;
        let jusqu_au_bout = self.parcourir(a, b, pas, |part, case| {
            let Some((t, k)) = case else { return !cache };
            let regard = oeil + (but - oeil) * part - t.sol(k);
            let masque = t.masque(k);
            if regard < 0.0 || cache && masque.is_none() {
                return false;
            }
            cache |= masque.is_some_and(|haut| haut > regard);
            true
        });
        jusqu_au_bout && (!cache || self.passage(case_globale(b)) & P_BATI != 0)
    }

    /// Toutes les cases entre `a` et `b`, échantillonnés tous les `pas` m (extrémités exclues), sont
    /// `libre`s d'après leur passage (0 hors des tiles).
    fn ligne(&self, a: Pos, b: Pos, pas: f32, libre: impl Fn(u8) -> bool) -> bool {
        self.parcourir(a, b, pas, |_, case| libre(case.map_or(0, |(t, k)| t.passage[k])))
    }

    /// Visite les cases entre `a` et `b`, échantillonnés tous les `pas` m (extrémités exclues), tant que `visiter` rend
    /// vrai ; rend vrai si c'est jusqu'au bout. Il reçoit la part du chemin faite, et le terrain et l'indice de la case,
    /// `None` hors des tiles. La tile courante est gardée d'un échantillon à l'autre : la table n'est relue qu'en
    /// changeant de tile.
    fn parcourir(
        &self,
        a: Pos,
        b: Pos,
        pas: f32,
        mut visiter: impl FnMut(f32, Option<(&Terrain, usize)>) -> bool,
    ) -> bool {
        let v = a.vector_to(b);
        let n = ((v[0] * v[0] + v[1] * v[1]).sqrt() / pas).ceil() as usize;
        let mut courante: Option<(TileId, Option<&Terrain>)> = None;
        (1..n).all(|s| {
            let f = s as f32 / n as f32;
            let (t, k) = rang(case_globale(a.offset([v[0] * f, v[1] * f])));
            let te = match courante {
                Some((id, te)) if id == t => te,
                _ => {
                    let te = self.tiles.get(&t).map(|x| &**x);
                    courante = Some((t, te));
                    te
                }
            };
            visiter(f, te.map(|te| (te, k)))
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

    /// Case `bit` d'où l'on peut partir, la plus proche de `but` à moins de `rayon` cases : celle
    /// de [`Grille::case_proche`], sauf si elle est dans une **poche** fermée (cour, recoin entre
    /// des bâtiments) où `depuis` n'est pas ; alors la plus proche hors des poches. Sans elle,
    /// la recherche d'un chemin fouillerait tout le terrain pour rien.
    pub fn case_accessible(&self, depuis: Pos, but: Pos, rayon: i32, bit: u8) -> Option<Pos> {
        let b = self.case_proche(but, rayon, bit)?;
        let Some(poche) = self.poche(case_globale(b), bit) else { return Some(b) };
        if poche.vue(case_globale(depuis)) {
            return Some(b);
        }
        let c = case_globale(but);
        let mut candidates = Vec::new();
        for dj in -rayon..=rayon {
            for di in -rayon..=rayon {
                let q = [c[0] + di, c[1] + dj];
                if self.passage(q) & bit != 0 {
                    candidates.push((di * di + dj * dj, q));
                }
            }
        }
        candidates.sort_unstable();
        let mut poches = vec![poche];
        for (_, q) in candidates {
            if poches.iter().any(|p| p.vue(q)) {
                continue;
            }
            match self.poche(q, bit) {
                Some(p) if !p.vue(case_globale(depuis)) && poches.len() < MAX_POCHES => poches.push(p),
                Some(p) if !p.vue(case_globale(depuis)) => break,
                _ => return Some(centre(q)),
            }
        }
        Some(b)
    }

    /// Poche fermée autour de la case `c` : ses cases, si l'on n'en sort pas et qu'elle en a moins
    /// de [`POCHE`]. Au bord des tiles actives, on ne sait pas : ce n'en est pas une.
    fn poche(&self, c: [i32; 2], bit: u8) -> Option<Etiquettes<'_>> {
        let mut vues = Etiquettes::new(self);
        vues.marquer(c, 1, 0);
        let mut file = vec![c];
        let mut n = 0;
        while let Some(c) = file.pop() {
            n += 1;
            if n > POCHE {
                return None;
            }
            // Quatre voisins : une diagonale ne coupe pas les coins, elle ne mène pas plus loin.
            for &(di, dj, _) in &VOISINS[..4] {
                let q = [c[0] + di, c[1] + dj];
                let p = vues.passage(q)?;
                if p & bit != 0 && vues.cout(q) == 0 {
                    vues.marquer(q, 1, 0);
                    file.push(q);
                }
            }
        }
        Some(vues)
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
        // Coût (plus un) et sens d'arrivée de chaque case vue.
        let mut vues = Etiquettes::new(self);
        vues.marquer(ca, 1, 0);
        if !vues.vue(ca) {
            return None; // Départ hors des tiles.
        }
        let mut tas = BinaryHeap::new();
        tas.push(Reverse((h(ca), cle(ca))));
        let mut ouvertes = 0;
        let mut trouve = false;
        while let Some(Reverse((f, k))) = tas.pop() {
            let c = inv(k);
            if c == cb {
                trouve = true;
                break;
            }
            let gk = vues.cout(c) - 1;
            if f > gk + h(c) {
                continue;
            }
            ouvertes += 1;
            if ouvertes > max {
                return None;
            }
            // Les quatre voisins droits d'abord : une diagonale ne coupe pas un coin.
            let mut droits = [0u8; 4];
            for (n, &(di, dj, w)) in VOISINS.iter().enumerate() {
                let q = [c[0] + di, c[1] + dj];
                let p = vues.passage(q).unwrap_or(0);
                if n < 4 {
                    droits[n] = p;
                } else if droits[usize::from(di < 0)] & bit == 0 || droits[2 + usize::from(dj < 0)] & bit == 0 {
                    continue;
                }
                if p & bit == 0 {
                    continue;
                }
                let ng = gk + if p & P_EAU != 0 { w * GUE } else { w };
                let vu = vues.cout(q);
                if vu == 0 || ng + 1 < vu {
                    vues.marquer(q, ng + 1, n as u8);
                    tas.push(Reverse((ng + h(q), cle(q))));
                }
            }
        }
        if !trouve {
            return None;
        }
        let mut pts = vec![b];
        let mut c = cb;
        while c != ca {
            let (di, dj, _) = VOISINS[usize::from(vues.sens(c))];
            c = [c[0] - di, c[1] - dj];
            pts.push(centre(c));
        }
        pts.reverse();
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
    use crate::tiles::terrain::{Obstacle, P_ZOMBIE};
    use beta1_common::tile::relief::Nodes;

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
    fn vue_par_dessus_les_murs() {
        let t = TileId { ix: 146, iy: 6837 };
        let mut te = Terrain::mer(t);
        te.passage.fill(P_PIETON | P_ZOMBIE);
        let p = |x: f32, y: f32| Pos { tile: t, local: [x, y] };
        let cases = |x: f32| -> Vec<u32> {
            (-20..20).filter_map(|k| crate::tiles::terrain::case([x, 2.0 * k as f32 + 1.0])).map(|k| k as u32).collect()
        };
        let mur = |hauteur| Obstacle { vue: true, hauteur, cout: 40, allure: 0, porte: false };
        // Sa tour, haute de 6 m, autour de (1, 1) ; à 20 m à l'est, un mur de 3 m.
        te.fermer(&cases(1.0)[20..21], mur(600));
        te.fermer(&cases(3.0)[20..21], mur(600));
        te.fermer(&cases(21.0), mur(300));
        let vue = |te: &Terrain, hauteur: f32, x: f32| {
            Grille::new([(t, Arc::new(te.clone()))].into_iter().collect()).vue((p(1.0, 1.0), hauteur), p(x, 1.0), 1.5)
        };
        assert!(!vue(&te, 0.0, 61.0), "au sol, le mur la coupe");
        // De 4 m de haut, le regard passe à plus de 4 m du sol là où est le mur s'il va loin, à moins de 3 m sinon.
        assert!(vue(&te, 4.0, 61.0));
        assert!(!vue(&te, 4.0, 27.0), "au ras du mur, derrière");
        assert!(vue(&te, 4.0, 15.0), "devant le mur, sa propre tour ne compte pas");
        // Un bâtiment coupe celle d'une tour, pas celle d'un aéronef qui passe au-dessus de son toit.
        cases(41.0).into_iter().for_each(|k| te.passage[k as usize] = P_BATI);
        assert!(!vue(&te, 4.0, 61.0));
        assert!(vue(&te, 4.0, 39.0));
        assert!(vue(&te, 40.0, 61.0), "d'en haut, par-dessus le toit");
        let mut toits = vec![0; GRID * GRID];
        cases(41.0).into_iter().for_each(|k| toits[k as usize] = 30);
        te.toits = Arc::new(toits);
        assert!(!vue(&te, 40.0, 61.0), "un immeuble de 30 m, lui, cache la rue derrière");
    }

    #[test]
    fn vue_sur_le_relief_et_le_bati() {
        let t = TileId { ix: 146, iy: 6837 };
        let p = |x: f32| Pos { tile: t, local: [x, 1.0] };
        // Terrain plat à 10 m, une crête de `crete` m entre x = 0 et x = 20 ; des bâtiments entre `bati`.
        let vue = |crete: i32, bati: std::ops::Range<usize>, hauteur: f32, vers: f32| {
            let mut te = Terrain::mer(t);
            for (k, c) in te.passage.iter_mut().enumerate() {
                *c = if bati.contains(&(k % GRID)) { P_BATI } else { P_PIETON | P_ZOMBIE };
            }
            let mut n = Nodes::new(2);
            for (k, a) in n.cm.iter_mut().enumerate() {
                *a = if (250..=260).contains(&(k % n.side)) { 1000 + crete * 100 } else { 1000 };
            }
            te.relief = Some(Arc::new(n));
            let g = Grille::new([(t, Arc::new(te))].into_iter().collect());
            // Une ligne de tir voit comme un guetteur, sauf ce que porte un bâtiment.
            let dominante = g.vue_dominante((p(-200.0), hauteur), p(vers), CASE);
            if !bati.contains(&(((vers + 500.0) / CASE) as usize)) {
                assert_eq!(g.vue((p(-200.0), hauteur), p(vers), 1.5), dominante, "{crete} m, {bati:?}, vers {vers}");
            }
            dominante
        };
        assert!(vue(0, 0..0, 0.0, 200.0), "en plaine");
        assert!(vue(1, 0..0, 0.0, 200.0), "une bosse sous le regard");
        assert!(!vue(5, 0..0, 0.0, 200.0), "derrière la crête");
        assert!(vue(5, 0..0, 0.0, -20.0), "devant la crête");
        assert!(vue(5, 0..0, 12.0, 200.0), "du haut d'une tour");
        // Un pâté de maisons entre x = 0 et x = 20 : il cache ce qui est derrière, pas lui-même.
        assert!(!vue(0, 250..260, 0.0, 200.0));
        assert!(vue(0, 250..260, 0.0, 11.0), "on voit le bâtiment visé");
        assert!(vue(0, 250..260, 20.0, 200.0), "par-dessus les toits");
        assert!(!vue(0, 250..260, 20.0, 31.0), "au pied du mur, derrière");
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
    fn des_cases_bloquees_se_contournent() {
        let (g, t) = (grille(), TileId { ix: 146, iy: 6837 });
        let (a, b) = (Pos { tile: t, local: [-400.0, 1.0] }, Pos { tile: t, local: [-300.0, 1.0] });
        assert_eq!(g.chemin(a, b, P_PIETON, 6000), Some(vec![b]));
        // Un barrage en travers, de 40 m de haut, et une case à part.
        let [i, j] = case_globale(Pos { tile: t, local: [-350.0, 1.0] });
        let mut barrage: Vec<[i32; 2]> = (-10..10).map(|k| [i, j + k]).collect();
        barrage.push([i + 7, j - 3]);
        let bloquee = g.bloquee(&barrage);
        for (di, dj) in (-12..12).flat_map(|di| (-12..12).map(move |dj| (di, dj))) {
            let c = [i + di, j + dj];
            let attendu = if barrage.contains(&c) { 0 } else { g.passage(c) };
            assert_eq!(bloquee.passage(c), attendu, "{di}, {dj}");
        }
        let detour = bloquee.chemin(a, b, P_PIETON, 6000).unwrap();
        assert!(detour.len() > 1 && detour.iter().any(|p| p.local[1].abs() > 18.0), "{detour:?}");
        assert_eq!(bloquee.bloquee(&[]).chemin(a, b, P_PIETON, 6000), Some(vec![b]), "les précédentes sont oubliées");
    }

    #[test]
    fn un_but_dans_une_cour_est_ramene_dehors() {
        let t = TileId { ix: 146, iy: 6837 };
        let mut te = Terrain::mer(t);
        for j in 0..GRID {
            for i in 0..GRID {
                // Un pâté de maisons de 40 m sur 40, sa cour de 20 m sur 20 au milieu.
                let dans = |a: usize, b: usize| (a..b).contains(&i) && (a..b).contains(&j);
                te.passage[j * GRID + i] = if dans(240, 260) && !dans(245, 255) { P_BATI } else { P_PIETON };
            }
        }
        let g = Grille::new([(t, Arc::new(te))].into_iter().collect());
        let case = |i: i32, j: i32| centre([t.ix * G + i, t.iy * G + j]);
        let (dehors, cour) = (case(100, 100), case(246, 250));
        // Dehors, au plus près : de l'autre côté du bâtiment, à l'ouest.
        let b = g.case_accessible(dehors, cour, 100, P_PIETON).unwrap();
        assert_eq!(case_globale(b), [t.ix * G + 239, t.iy * G + 250]);
        assert!(g.chemin(dehors, b, P_PIETON, 100_000).is_some());
        // Déjà dans la cour, l'unité s'y déplace ; un but dehors ne change pas.
        assert_eq!(g.case_accessible(case(250, 250), cour, 100, P_PIETON), Some(cour));
        assert_eq!(g.case_accessible(cour, dehors, 100, P_PIETON), Some(dehors));
        // Un départ hors des tiles n'a pas de chemin.
        let ailleurs = Pos { tile: TileId { ix: 150, iy: 6837 }, local: [0.0; 2] };
        assert!(g.chemin(ailleurs, dehors, P_PIETON, 100_000).is_none());
    }

    #[test]
    fn un_fleuve_separe_ses_rives() {
        let mut g = grille();
        let t = TileId { ix: 146, iy: 6837 };
        let te = Arc::make_mut(g.tiles.get_mut(&t).unwrap());
        // Un fleuve d'ouest en est, un gué dans une moitié.
        for i in 0..GRID {
            te.passage[300 * GRID + i] = P_ZOMBIE | P_EAU | if i < 250 { P_PIETON } else { 0 };
        }
        let au = |x: f32, y: f32| Pos { tile: t, local: [x, y] };
        assert!(g.eau_entre(au(100.0, 0.0), au(100.0, 300.0)));
        assert!(!g.eau_entre(au(100.0, 0.0), au(200.0, 0.0)), "la même rive");
        assert!(!g.eau_entre(au(-100.0, 0.0), au(-100.0, 300.0)), "à gué");
        assert!(!g.eau_entre(au(0.0, 900.0), au(100.0, 900.0)), "tile inconnue");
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
