//! Mise à terre : où poser ce qui descend d'un engin échoué sur la grève, d'un navire ou d'un train à quai.
//!
//! Un engin s'échoue dès que l'eau ne le porte plus : sur une plage en pente douce, le sable découvert est encore loin.
//! On y va **à gué** ([`Greve::rivage`]) : là où l'engin ne flotte plus, un homme et un véhicule passent.

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::cap_octet;
use beta1_common::tile::sections::GRID;

use super::terrain::{CASE, P_BATI, Terrain, a_pied, case};
use super::{TileActive, TilesActives};
use crate::app::ticks_de;

/// De l'étrave à la terre découverte, au plus (m) : ce que laisse à gué une plage dont la pente est d'un demi pour cent.
const PORTEE_GUE: f32 = 250.0;
/// Directions où l'on cherche la terre, de chaque côté du cap, et l'angle de l'une à la suivante (rad).
const RAYONS: i32 = 3;
const ANGLE: f32 = std::f32::consts::PI / 12.0;
/// Un fond plus bas de cela que celui où l'étrave a touché (cm) est un chenal : on n'y a plus pied.
const CREUX: i32 = 30;
/// Sous l'étrave, la mer peut être sans relief connu jusque-là (m).
const SOUS_L_ETRAVE: f32 = 6.0;
/// Pas d'homme ou de véhicule dans l'eau (m/s), et distance à l'étrave où l'on y est aussitôt (m).
const A_GUE: f32 = 0.5;
const TOUT_PRES: f32 = 20.0;
/// Débarquement : places cherchées à cette distance devant le bord de l'eau (m).
const DEVANT: f32 = 15.0;
/// Une place de débarquement plus loin que cela du bord de l'eau est refusée (m).
const PORTEE_DEBARQUEMENT: f32 = 80.0;
/// Écart d'un véhicule débarqué à ses voisins (m).
const ECART_VEHICULE: f32 = 6.0;
/// Écart entre deux fantassins débarqués (m) : une case chacun.
const ECART_FANTASSIN: f32 = 2.0;
/// Stocks débarqués : place cherchée sur la terre ferme à cette distance au plus de l'étrave
/// (m), au-dessus des plus hautes mers.
const PORTEE_STOCKS: f32 = 300.0;

/// Places de mise à terre devant l'étrave d'une embarcation échouée : les cases praticables à
/// pied et **découvertes** les plus proches du bord de l'eau, à moins de [`PORTEE_DEBARQUEMENT`], libres de ce
/// qui y est déjà ; les véhicules d'abord, à leur écart. Faute de place, une unité n'en a pas :
/// elle reste à bord.
pub struct Greve<'a, 'w, 's> {
    /// Tiles actives.
    pub actives: &'a TilesActives,
    /// Leur contenu.
    pub tiles: &'a Query<'w, 's, &'static TileActive>,
}

impl Greve<'_, '_, '_> {
    /// Passage de la case où est `p` (`None` : hors des tiles actives), et sa case.
    pub fn case_de(&self, p: Pos) -> Option<(&Terrain, usize)> {
        let t = &self.tiles.get(*self.actives.0.get(&p.tile)?).ok()?.terrain;
        Some((t, case(p.local)?))
    }

    /// Bord de l'eau devant l'étrave d'un engin échoué : la terre découverte la plus proche, et ce qui les sépare (m), à
    /// gué. `None` : pas de terre devant lui, ou un chenal les sépare.
    pub fn rivage(&self, etrave: Pos, cap: f32) -> Option<(Pos, f32)> {
        let vers = |k: i32| {
            let a = cap + k as f32 * ANGLE;
            let mut touche = None;
            for d in (0..=(PORTEE_GUE / CASE) as usize).map(|n| n as f32 * CASE) {
                let p = etrave.offset([a.cos() * d, a.sin() * d]).normalized();
                let (t, k) = self.case_de(p)?;
                let x = t.passage(k % GRID, k / GRID);
                if a_pied(x) {
                    return Some((p, d));
                }
                match t.fond(k) {
                    _ if x & P_BATI != 0 => return None,
                    Some(z) if z < *touche.get_or_insert(z) - CREUX => return None,
                    None if d > SOUS_L_ETRAVE => return None,
                    _ => {}
                }
            }
            None
        };
        // Droit devant d'abord : à distance égale, le premier reste.
        let directions = std::iter::once(0).chain((1..=RAYONS).flat_map(|k| [k, -k]));
        directions.filter_map(vers).min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Temps pour gagner la terre à pied depuis l'étrave, ou la rampe depuis la terre (ticks).
    pub fn a_gue(distance: f32) -> u64 {
        ticks_de((distance - TOUT_PRES).max(0.0) / A_GUE)
    }

    /// Cases à moins de `portee` de l'étrave qu'on peut fouler, la plus proche du point à `avance` mètres devant elle
    /// d'abord.
    fn decouvertes(
        &self,
        etrave: Pos,
        (cap, avance): (f32, f32),
        portee: f32,
    ) -> impl Iterator<Item = (Pos, &Terrain, usize)> {
        let devant = etrave.offset([cap.cos() * avance, cap.sin() * avance]).normalized();
        // Centre de la case de `devant` : toutes les places sont des centres de case.
        let centre = |x: f32| ((x + 500.0) / CASE).floor() * CASE - 500.0 + CASE / 2.0;
        let o = Pos { tile: devant.tile, local: [centre(devant.local[0]), centre(devant.local[1])] };
        let rayon = ((portee + avance) / CASE) as i32;
        beta1_common::formation::cases(cap_octet(cap), rayon).into_iter().filter_map(move |(i, j)| {
            let p = o.offset([i as f32 * CASE, j as f32 * CASE]).normalized();
            if p.distance(etrave) > portee {
                return None;
            }
            let (t, k) = self.case_de(p)?;
            a_pied(t.passage(k % GRID, k / GRID)).then_some((p, t, k))
        })
    }

    /// Place de chaque unité `unites` (numéro, véhicule), rangées par numéro en sortie ;
    /// `pris` : ce qui est déjà au sol autour (position, véhicule).
    pub fn places(&self, etrave: Pos, cap: f32, unites: &[(u32, bool)], pris: &[(Pos, bool)]) -> Vec<(u32, Pos)> {
        let ecart = |a: bool, b: bool| if a || b { ECART_VEHICULE } else { ECART_FANTASSIN };
        let bord = self.rivage(etrave, cap).map_or(etrave, |x| x.0);
        let cases: Vec<Pos> = self.decouvertes(bord, (cap, DEVANT), PORTEE_DEBARQUEMENT).map(|(p, ..)| p).collect();
        let mut occupees: Vec<(Pos, bool)> =
            pris.iter().copied().filter(|(p, _)| p.distance(bord) <= PORTEE_DEBARQUEMENT + ECART_VEHICULE).collect();
        let mut places = Vec::with_capacity(unites.len());
        for vehicule in [true, false] {
            let mut libres = cases.iter();
            for &(n, _) in unites.iter().filter(|u| u.1 == vehicule) {
                let libre = |p: &&Pos| occupees.iter().all(|&(q, v)| p.distance(q) >= ecart(vehicule, v) - 0.01);
                let Some(&p) = libres.by_ref().find(libre) else { break };
                occupees.push((p, vehicule));
                places.push((n, p));
            }
        }
        places.sort_unstable_by_key(|x| x.0);
        places
    }

    /// Où poser le véhicule suspendu sous `crochet` (D-03) : la case libre la plus proche, à son écart de ce qui est
    /// `pris`.
    pub fn place_sous(&self, crochet: Pos, cap: f32, pris: &[(Pos, bool)]) -> Option<Pos> {
        let libre = |p: &Pos| pris.iter().all(|(q, _)| p.distance(*q) >= ECART_VEHICULE - 0.01);
        self.decouvertes(crochet, (cap, 0.0), PORTEE_DEBARQUEMENT).map(|(p, ..)| p).find(libre)
    }

    /// Où poser des stocks débarqués : la terre ferme la plus proche, hors de l'estran (la marée
    /// n'y vient pas), à moins de [`PORTEE_STOCKS`] ; à défaut, la case découverte la plus proche.
    pub fn place_stocks(&self, etrave: Pos, cap: f32) -> Option<Pos> {
        let mut estran_proche = None;
        let bord = self.rivage(etrave, cap).map_or(etrave, |x| x.0);
        for (p, t, k) in self.decouvertes(bord, (cap, DEVANT), PORTEE_STOCKS) {
            if t.altitude_estran(k).is_none() {
                return Some(p);
            }
            estran_proche.get_or_insert(p);
        }
        estran_proche
    }
}
