//! **Course** (D-02) : un soldat à pied marche ; poursuivi, il court jusqu'à ce qu'il ait distancé les zombies. Il garde son
//! ordre et sa destination : seule son allure change. Le catalogue le fait courir plus vite qu'eux.
//!
//! Poursuivi : un zombie en chasse est à moins de [`MAILLE`] × [`ANNEAUX`] m, à une maille près. Relevé à chaque tick depuis
//! les zombies, il ne laisse rien dans l'état.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TILE_SIZE, TileId};

use crate::tiles::TilesActives;
use crate::zombies::{Etat, Zombies};

/// Côté d'une maille (m), et combien il y en a d'un côté d'une tile.
const MAILLE: f32 = 25.0;
const COTE: usize = (TILE_SIZE / MAILLE) as usize;
/// Mailles regardées de chaque côté de la sienne.
const ANNEAUX: i32 = 2;

/// Où sont les zombies en chasse : par tile qui en a, ses mailles occupées.
pub(super) struct Poursuivants(BTreeMap<TileId, Vec<bool>>);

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
        let mut mailles: BTreeMap<TileId, Vec<bool>> = BTreeMap::new();
        for (tile, positions) in tiles {
            for local in positions {
                mailles.entry(tile).or_insert_with(|| vec![false; COTE * COTE])[maille(local)] = true;
            }
        }
        Poursuivants(mailles)
    }

    /// L'un d'eux est près de `p`.
    pub(super) fn pres_de(&self, p: Pos) -> bool {
        let autour = || (-ANNEAUX..=ANNEAUX).flat_map(|j| (-ANNEAUX..=ANNEAUX).map(move |i| [i, j]));
        let occupee = |d: [i32; 2]| {
            let q = p.offset(d.map(|x| x as f32 * MAILLE));
            self.0.get(&q.tile).is_some_and(|m| m[maille(q.local)])
        };
        !self.0.is_empty() && autour().any(occupee)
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
    fn un_poursuivant_pres_ou_loin_meme_dans_la_tile_d_a_cote() {
        let (t, est) = (TileId { ix: 146, iy: 6837 }, TileId { ix: 147, iy: 6837 });
        let ici = Pos { tile: t, local: [490.0, 0.0] };
        let un = |tile, local| Poursuivants::new([(tile, [local].into_iter())].into_iter());
        assert!(un(t, [490.0, 49.0]).pres_de(ici) && un(t, [441.0, 0.0]).pres_de(ici));
        assert!(un(est, [-470.0, 0.0]).pres_de(ici), "à 40 m, de l'autre côté de la limite");
        assert!(!un(t, [400.0, 0.0]).pres_de(ici) && !un(est, [-400.0, 0.0]).pres_de(ici));
        assert!(!Poursuivants::new(std::iter::empty::<(TileId, std::iter::Empty<[f32; 2]>)>()).pres_de(ici));
    }
}
