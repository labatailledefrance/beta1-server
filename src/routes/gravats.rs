//! Routes sous les gravats d'un bâtiment effondré (A-07, B-02), ou barrées par une épave (B-05) : personne n'y passe, à
//! roues, à chenilles ou à pied, tant que le génie ne les a pas dégagés.
//!
//! Une chaussée est coupée là où ils atteignent son axe : tombés sur un seul bord, des gravats laissent de quoi passer ;
//! les épaves du bord aussi, et seules celles qui sont en travers comptent, une fois découvertes. Une cause par tile
//! ([`Cause::Gravats`], [`Cause::Epaves`]), refaite en entier quand elle change.

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::{CELLS, GRID};

use super::coupures::{Cause, Coupures, au_sol, toutes_classes};
use super::grille::absolue;
use super::{Reseau, Routes};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::tiles::terrain::CASE;
use crate::tiles::{Epaves, Gravats};

/// Demi-diagonale d'une tile de 1 km (m).
const DEMI_DIAGONALE: f64 = 708.0;
/// Pas du parcours d'une chaussée (m) : la moitié d'une case.
const PAS: f64 = 1.0;

/// Coupe et rouvre les chaussées des tiles dont les gravats ou les épaves ont changé à ce tick.
pub fn couper(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    routes: Res<Routes>,
    (gravats, epaves): (Res<Gravats>, Res<Epaves>),
    mut coupures: ResMut<Coupures>,
) {
    if gravats.version.max(epaves.version) == tick.0 {
        refaire(&catalogue, &routes, (&gravats, &epaves), tick.0, &mut coupures);
    }
}

/// Le réseau entre en service : les gravats tombés et les épaves découvertes avant coupent les chaussées.
pub fn couper_au_service(
    catalogue: Res<Catalogue>,
    routes: Res<Routes>,
    (gravats, epaves): (Res<Gravats>, Res<Epaves>),
    mut coupures: ResMut<Coupures>,
) {
    refaire(&catalogue, &routes, (&gravats, &epaves), 0, &mut coupures);
}

/// Refait les coupures des tiles dont les gravats ou les épaves ont changé depuis le tick `depuis`.
fn refaire(
    catalogue: &Catalogue,
    routes: &Routes,
    (gravats, epaves): (&Gravats, &Epaves),
    depuis: u64,
    coupures: &mut Coupures,
) {
    let Some(r) = routes.0.as_ref() else { return };
    let classes = toutes_classes(catalogue);
    let mut poser = |cause: Cause, aretes: Vec<u32>| {
        coupures.poser(cause, aretes.into_iter().map(|e| (e, classes)).collect());
    };
    for (&t, g) in gravats.tiles.iter().filter(|(_, g)| g.version >= depuis) {
        poser(Cause::Gravats(t), aretes_sous(r, t, g.cases.cases()));
    }
    for (&t, e) in epaves.tiles.iter().filter(|(_, e)| e.version >= depuis) {
        let cases = e.barrages.values().flat_map(|b| b.cases.iter().copied());
        poser(Cause::Epaves(t), aretes_sous(r, t, cases));
    }
}

/// Arêtes au sol dont l'axe passe par une des `cases` de la tile `t`, croissantes.
pub(super) fn aretes_sous(r: &Reseau, t: TileId, cases: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut cases = cases.peekable();
    if cases.peek().is_none() {
        return Vec::new();
    }
    let mut dessous = vec![false; CELLS];
    for k in cases {
        dessous[k as usize] = true;
    }
    let centre = Pos { tile: t, local: [0.0; 2] };
    let coin = absolue(centre).map(|v| v - 500.0);
    // Point de la géométrie (1/16 m) dans le repère du coin de la tile (m).
    let local = |p: &[i32; 2]| [f64::from(p[0]) / 16.0 - coin[0], f64::from(p[1]) / 16.0 - coin[1]];
    let touche = |[x, y]: [f64; 2]| {
        let (i, j) = ((x / f64::from(CASE)).floor(), (y / f64::from(CASE)).floor());
        let dedans = 0.0..GRID as f64;
        dedans.contains(&i) && dedans.contains(&j) && dessous[j as usize * GRID + i as usize]
    };
    let segment = |a: [f64; 2], b: [f64; 2]| {
        let v = [b[0] - a[0], b[1] - a[1]];
        let n = (v[0].hypot(v[1]) / PAS).ceil().max(1.0) as u32;
        (0..=n).any(|k| {
            let s = f64::from(k) / f64::from(n);
            touche([a[0] + s * v[0], a[1] + s * v[1]])
        })
    };
    let g = r.graphe();
    r.aretes_pres(centre, DEMI_DIAGONALE)
        .into_iter()
        .map(|(e, _)| e)
        .filter(|&e| au_sol(g, e) && g.edge_points(e as usize).windows(2).any(|p| segment(local(&p[0]), local(&p[1]))))
        .collect()
}
