//! Où se pose un hélicoptère, ou un drone sans piste : la case dégagée la plus proche du point demandé. Il laisse aux
//! avions leurs pistes et leurs emplacements (B-07) : posé au milieu d'une piste, il l'aurait fermée.

use bevy::prelude::*;

use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::GRID;

use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::tiles::terrain::{CASE, P_BATI, P_EAU, P_PIETON, Terrain, case, pistes_autour};
use crate::unites::anneau;

/// Rayon de recherche d'une case où se poser autour du point (cases de 2 m) : 100 m.
const RAYON_POSER: i32 = 50;
/// Demi-côté, en cases, du carré libre exigé autour du point de poser : 18 m de côté.
const DEGAGEMENT: i32 = 4;
/// Le même demi-côté (m).
const MARGE: f32 = (DEGAGEMENT as f32 + 0.5) * CASE;
/// Écart minimal entre deux aéronefs posés, ou entre un posé et un qui descend (m).
pub(super) const ECART_POSER: f32 = 25.0;

/// Ce qu'un hélicoptère qui se pose près de `p` laisse aux avions : les pistes en dur des tiles actives d'autour, les
/// emplacements et les tronçons de piste sommaire parmi les `constructions`, en chantier ou bâtis.
pub(super) fn aux_avions<'a>(
    catalogue: &Catalogue,
    constructions: &Query<&Construction>,
    p: Pos,
    terrain: impl Fn(TileId) -> Option<&'a Terrain>,
) -> Vec<Emprise> {
    // Le coin du carré de recherche, et le dégagement.
    let portee = (RAYON_POSER as f32 * CASE + MARGE) * std::f32::consts::SQRT_2;
    let pistes = pistes_autour(p, terrain).into_iter().map(|(r, x)| x.emprise(r.tile));
    let baties = constructions.iter().filter_map(|c| {
        let t = catalogue.construction(c.genre).filter(|t| t.emplacement.is_some() || t.piste.is_some())?;
        Some(Emprise::de(t, c.pos, c.cap))
    });
    pistes.chain(baties).filter(|e| e.distance(p) < portee).collect()
}

/// Case où se poser la plus proche de `centre` (spirale carrée, ordre fixe) : un
/// carré de 18 m praticable à pied, sans eau ni bâti, dans la tile, à
/// [`ECART_POSER`] au moins des places `prises`, et qui ne mord sur aucune des emprises `reservees`
/// ([`aux_avions`]) ; hors de l'estran, que la mer recouvrira, sauf s'il n'y a que lui à portée.
pub fn case_libre(terrain: &Terrain, centre: Pos, prises: &[Pos], reservees: &[Emprise]) -> Option<Pos> {
    let k = case(centre.local)?;
    let (i0, j0) = ((k % GRID) as i32, (k / GRID) as i32);
    let g = GRID as i32;
    let libre = |i: i32, j: i32| {
        if i < DEGAGEMENT || j < DEGAGEMENT || i + DEGAGEMENT >= g || j + DEGAGEMENT >= g {
            return false;
        }
        (-DEGAGEMENT..=DEGAGEMENT).all(|dj| {
            (-DEGAGEMENT..=DEGAGEMENT).all(|di| {
                let p = terrain.passage((i + di) as usize, (j + dj) as usize);
                p & P_PIETON != 0 && p & (P_EAU | P_BATI) == 0
            })
        })
    };
    let au_sec = |i: i32, j: i32| {
        [(-1, -1), (1, -1), (-1, 1), (1, 1)].iter().all(|(di, dj)| {
            let (i, j) = ((i + di * DEGAGEMENT) as usize, (j + dj * DEGAGEMENT) as usize);
            terrain.altitude_estran(j * GRID + i).is_none()
        })
    };
    let mut sur_l_estran = None;
    for r in 0..=RAYON_POSER {
        for (di, dj) in anneau(r) {
            let (i, j) = (i0 + di, j0 + dj);
            if !libre(i, j) {
                continue;
            }
            let local = [(i as f32 + 0.5) * CASE - 500.0, (j as f32 + 0.5) * CASE - 500.0];
            let p = Pos { tile: centre.tile, local };
            if prises.iter().any(|q| q.distance(p) < ECART_POSER) || reservees.iter().any(|e| e.contient(p, MARGE)) {
                continue;
            }
            if au_sec(i, j) {
                return Some(p);
            }
            sur_l_estran.get_or_insert(p);
        }
    }
    sur_l_estran
}
