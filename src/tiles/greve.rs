//! Mise à terre : où poser ce qui descend d'un engin échoué sur la grève, d'un navire ou d'un train à quai.

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::cap_octet;
use beta1_common::tile::sections::GRID;

use super::terrain::{CASE, Terrain, a_pied, case};
use super::{TileActive, TilesActives};

/// Débarquement : places cherchées à cette distance devant l'étrave (m).
const DEVANT: f32 = 15.0;
/// Une place de débarquement plus loin que cela de l'étrave est refusée (m).
const PORTEE_DEBARQUEMENT: f32 = 80.0;
/// Écart d'un véhicule débarqué à ses voisins (m).
const ECART_VEHICULE: f32 = 6.0;
/// Écart entre deux fantassins débarqués (m) : une case chacun.
const ECART_FANTASSIN: f32 = 2.0;
/// Stocks débarqués : place cherchée sur la terre ferme à cette distance au plus de l'étrave
/// (m), au-dessus des plus hautes mers.
const PORTEE_STOCKS: f32 = 300.0;

/// Places de mise à terre devant l'étrave d'une embarcation échouée : les cases praticables à
/// pied et **découvertes** les plus proches, à moins de [`PORTEE_DEBARQUEMENT`], libres de ce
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
        let cases: Vec<Pos> = self.decouvertes(etrave, (cap, DEVANT), PORTEE_DEBARQUEMENT).map(|(p, ..)| p).collect();
        let mut occupees: Vec<(Pos, bool)> =
            pris.iter().copied().filter(|(p, _)| p.distance(etrave) <= PORTEE_DEBARQUEMENT + ECART_VEHICULE).collect();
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
        for (p, t, k) in self.decouvertes(etrave, (cap, DEVANT), PORTEE_STOCKS) {
            if t.altitude_estran(k).is_none() {
                return Some(p);
            }
            estran_proche.get_or_insert(p);
        }
        estran_proche
    }
}
