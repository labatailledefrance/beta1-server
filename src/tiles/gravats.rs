//! Gravats des bâtiments effondrés (B-02, P-08) et arbres abattus (G-05), qui barrent le passage comme
//! eux : les cases qu'ils ferment, et celles que le génie a dégagées.
//!
//! Le domaine des bâtiments annonce les cases d'un effondrement ([`Bloquer`]), celui des arbres celles
//! de leurs troncs, celui des constructions celles d'un déblaiement ([`Debloquer`]), comme pour une construction bâtie. À la
//! différence d'une construction, personne d'autre ne garde trace des gravats : ils sont retenus
//! ici, tile par tile, et remis à toute tile qui entre en service ([`Gravats::poser`]), comme les
//! ponts détruits.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::TileId;
use beta1_common::protocol::Plages;

use super::terrain::{Obstacle, Terrain};
use super::{Bloquer, Debloquer};
use crate::app::Tick;

/// Gravats d'une tile.
#[derive(Debug, Clone, PartialEq)]
pub struct GravatsTile {
    /// Tick du dernier changement.
    pub version: u64,
    /// Ce qu'ils opposent à la vue et aux zombies.
    pub obstacle: Obstacle,
    /// Cases sous les gravats.
    pub cases: Plages,
    /// Cases qui l'étaient, dégagées depuis : du sol nu.
    pub deblayees: Plages,
}

/// Gravats de toutes les tiles, actives ou non.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Gravats {
    /// Par tile.
    pub tiles: BTreeMap<TileId, GravatsTile>,
    /// Tick du dernier changement, toutes tiles.
    pub version: u64,
}

impl Gravats {
    /// Met les gravats de sa tile sur un terrain relu dans la publication, où le bâtiment est encore
    /// debout.
    pub(super) fn poser(&self, terrain: &mut Terrain) {
        let Some(g) = self.tiles.get(&terrain.id) else { return };
        let deblayees: Vec<u32> = g.deblayees.cases().collect();
        terrain.ensevelir(&deblayees, g.obstacle);
        terrain.deblayer(&deblayees);
        terrain.ensevelir(&g.cases.cases().collect::<Vec<u32>>(), g.obstacle);
    }

    /// Des gravats tombent sur les `cases` de la tile `t`, dégagées ou non.
    fn tomber(&mut self, tick: u64, t: TileId, cases: &[u32], obstacle: Obstacle) {
        let nouveau = || GravatsTile { version: 0, obstacle, cases: Plages::default(), deblayees: Plages::default() };
        let g = self.tiles.entry(t).or_insert_with(nouveau);
        let tombees: BTreeSet<u32> = cases.iter().copied().collect();
        g.deblayees = Plages::depuis(g.deblayees.cases().filter(|k| !tombees.contains(k)));
        g.cases = reunion(&g.cases, tombees);
        (g.version, self.version) = (tick, tick);
    }

    /// Le génie dégage celles des `cases` de la tile `t` qui sont sous des gravats.
    fn degager(&mut self, tick: u64, t: TileId, cases: &[u32]) {
        let Some(g) = self.tiles.get_mut(&t) else { return };
        let degagees: BTreeSet<u32> = cases.iter().copied().filter(|&k| g.cases.contient(k)).collect();
        if degagees.is_empty() {
            return;
        }
        g.cases = Plages::depuis(g.cases.cases().filter(|k| !degagees.contains(k)));
        g.deblayees = reunion(&g.deblayees, degagees);
        (g.version, self.version) = (tick, tick);
    }
}

fn reunion(a: &Plages, mut b: BTreeSet<u32>) -> Plages {
    b.extend(a.cases());
    Plages::depuis(b)
}

/// Retient les gravats tombés et dégagés, dans l'ordre où le terrain les prend.
pub(super) fn retenir(
    tick: Res<Tick>,
    mut degagees: MessageReader<Debloquer>,
    mut tombees: MessageReader<Bloquer>,
    mut gravats: ResMut<Gravats>,
) {
    for d in degagees.read().filter(|d| d.gravats) {
        gravats.degager(tick.0, d.tile, &d.cases);
    }
    for b in tombees.read().filter(|b| b.gravats) {
        gravats.tomber(tick.0, b.tile, &b.cases, b.obstacle);
    }
}

crate::etat::format::sauver_struct!(GravatsTile { version, obstacle, cases, deblayees });
crate::etat::format::sauver_struct!(Gravats { tiles, version });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::terrain::{P_BATI, P_PIETON, P_ZOMBIE};

    const T: TileId = TileId { ix: 146, iy: 6837 };
    const TAS: Obstacle = Obstacle { vue: false, hauteur: 150, cout: 10, allure: 0 };

    #[test]
    fn tomber_degager_retomber() {
        let mut g = Gravats::default();
        g.tomber(5, T, &[3, 1, 2], TAS);
        g.tomber(6, T, &[2, 7], TAS);
        assert_eq!(g.tiles[&T].cases, Plages(vec![(1, 4), (7, 8)]));
        // Une case dégagée ; la 9 n'avait pas de gravats.
        g.degager(8, T, &[2, 9]);
        let t = &g.tiles[&T];
        assert_eq!(
            (t.version, &t.cases, &t.deblayees),
            (8, &Plages(vec![(1, 2), (3, 4), (7, 8)]), &Plages(vec![(2, 3)]))
        );
        g.degager(9, T, &[9]);
        assert_eq!(g.version, 8, "rien n'a changé");
        // Le voisin s'effondre à son tour dessus.
        g.tomber(10, T, &[2], TAS);
        assert_eq!((g.tiles[&T].cases.len(), g.tiles[&T].deblayees.is_empty()), (4, true));
    }

    #[test]
    fn une_tile_relue_reprend_ses_gravats() {
        let mut g = Gravats::default();
        g.tomber(5, T, &[0, 1, 2], TAS);
        g.degager(6, T, &[1]);
        // Dans la publication, le bâtiment (cases 0 et 1) est debout, la rue (2 et 3) est libre.
        let mut t = Terrain::mer(T);
        t.passage[..4].copy_from_slice(&[P_BATI, P_BATI, P_PIETON | P_ZOMBIE, P_PIETON | P_ZOMBIE]);
        g.poser(&mut t);
        assert_eq!(t.passage[..4], [0, P_PIETON | P_ZOMBIE, 0, P_PIETON | P_ZOMBIE]);
        assert_eq!([0, 1, 2, 3].map(|k| t.ensevelie(k)), [true, false, true, false]);
        // Un zombie qui s'entasse passe là où était le bâtiment.
        assert_eq!(t.naturel(0), P_PIETON | P_ZOMBIE);
    }
}
