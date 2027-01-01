//! **Course** (D-02) : un soldat à pied marche ; poursuivi, il court jusqu'à ce qu'il ait distancé les zombies. Il garde son
//! ordre et sa destination : seule son allure change. Le catalogue le fait courir plus vite qu'eux.
//!
//! Poursuivi : un zombie en chasse est à moins de [`PORTEE`] m, ailleurs que devant lui. Vers un zombie, on marche : y courir
//! jetterait le soldat dans ses bras. Relevé à chaque tick depuis les zombies, cela ne laisse rien dans l'état.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TILE_SIZE, TileId};

use crate::tiles::TilesActives;
use crate::zombies::{Etat, Zombies};

/// Un zombie en chasse plus loin que cela (m) ne fait pas courir.
const PORTEE: f32 = 50.0;
/// Devant : à moins de 60° de la marche (cosinus).
const DEVANT: f32 = 0.5;
/// Côté d'une maille (m), et combien il y en a d'un côté d'une tile.
const MAILLE: f32 = 25.0;
const COTE: usize = (TILE_SIZE / MAILLE) as usize;
/// Mailles regardées de chaque côté de la sienne : toutes celles à [`PORTEE`].
const ANNEAUX: i32 = (PORTEE / MAILLE) as i32;

/// Où sont les zombies en chasse : par tile qui en a, leurs positions locales dans chaque maille.
pub(super) struct Poursuivants(BTreeMap<TileId, Vec<Vec<[f32; 2]>>>);

impl Poursuivants {
    /// Ceux des tiles actives.
    pub(super) fn relever(actives: &TilesActives, zombies: &Query<&Zombies>) -> Poursuivants {
        let tiles = actives.0.iter().filter_map(|(&tile, &e)| Some((tile, zombies.get(e).ok()?)));
        Poursuivants::new(tiles.map(|(tile, z)| {
            let en_chasse = z.en_quete().filter(|z| z.etat == Etat::Chasse);
            (tile, en_chasse.map(|z| z.local))
        }))
    }

    fn new<I: Iterator<Item = [f32; 2]>>(tiles: impl Iterator<Item = (TileId, I)>) -> Poursuivants {
        let mut mailles: BTreeMap<TileId, Vec<Vec<[f32; 2]>>> = BTreeMap::new();
        for (tile, positions) in tiles {
            for local in positions {
                mailles.entry(tile).or_insert_with(|| vec![Vec::new(); COTE * COTE])[maille(local)].push(local);
            }
        }
        Poursuivants(mailles)
    }

    /// L'un d'eux poursuit qui va de `p` vers `but`.
    pub(super) fn derriere(&self, p: Pos, but: Pos) -> bool {
        let marche = p.vector_to(but);
        let norme = marche[0].hypot(marche[1]);
        let poursuit = |z: Pos| {
            let d = p.vector_to(z);
            let distance = d[0].hypot(d[1]);
            distance < PORTEE && d[0] * marche[0] + d[1] * marche[1] <= DEVANT * distance * norme
        };
        let autour = || (-ANNEAUX..=ANNEAUX).flat_map(|j| (-ANNEAUX..=ANNEAUX).map(move |i| [i, j]));
        let la = |d: [i32; 2]| {
            let q = p.offset(d.map(|x| x as f32 * MAILLE));
            let ici = self.0.get(&q.tile).map_or(&[][..], |m| &m[maille(q.local)]);
            ici.iter().any(|&local| poursuit(Pos { tile: q.tile, local }))
        };
        !self.0.is_empty() && autour().any(la)
    }
}

/// Rang de la maille d'une position locale dans sa tile.
fn maille(local: [f32; 2]) -> usize {
    let [i, j] = local.map(|x| (((x + TILE_SIZE / 2.0) / MAILLE).max(0.0) as usize).min(COTE - 1));
    j * COTE + i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_ne_court_que_devant_un_poursuivant() {
        let (t, est) = (TileId { ix: 146, iy: 6837 }, TileId { ix: 147, iy: 6837 });
        let ici = Pos { tile: t, local: [490.0, 0.0] };
        let (ouest, nord) = (ici.offset([-100.0, 0.0]), ici.offset([0.0, 100.0]));
        let un = |tile, local| Poursuivants::new([(tile, [local].into_iter())].into_iter());
        assert!(un(est, [-470.0, 0.0]).derriere(ici, ouest), "à 40 m, de l'autre côté de la limite");
        assert!(
            un(t, [490.0, -49.0]).derriere(ici, nord) && un(t, [441.0, 0.0]).derriere(ici, nord),
            "derrière, à côté"
        );
        assert!(!un(t, [450.0, 5.0]).derriere(ici, ouest), "devant : on n'y court pas");
        assert!(
            !un(t, [490.0, -52.0]).derriere(ici, nord) && !un(est, [-400.0, 0.0]).derriere(ici, ouest),
            "trop loin"
        );
        assert!(!Poursuivants::new(std::iter::empty::<(TileId, std::iter::Empty<[f32; 2]>)>()).derriere(ici, nord));
    }
}
