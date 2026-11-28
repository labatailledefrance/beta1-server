//! Zombies des tiles inertes (A-01, P-04, P-26 `Stocks`) : un compteur par
//! tile de l'index national, sans position ni état.
//!
//! Une tile qui s'active **puise** dans son compteur (il tombe à zéro, les
//! zombies sont placés) ; une tile qui se désactivera y reversera les siens.
//! Comme un pool de connexions : le compteur dit combien attendent, la tile
//! active les ouvre. La population d'une tile est donc toujours son compteur,
//! plus ses zombies si elle est active.
//!
//! Le hash d'état couvre les compteurs par une **empreinte d'ensemble** tenue à
//! jour à chaque écriture (somme des hachages de (rang, compteur)) : la
//! recalculer sur 790 759 tiles à chaque tick coûterait plusieurs
//! millisecondes.

use bevy::prelude::*;

use beta1_common::index::NationalIndex;
use beta1_common::rng::hash3;

use crate::catalogue::Scenario;

/// Compteurs des tiles inertes, par rang dans l'index national.
#[derive(Resource, Debug, Default, Clone)]
pub struct Stocks {
    n: Vec<u32>,
    total: u64,
    empreinte: u64,
}

/// Zombies au départ d'une tile : habitants × densité, dans les zones peuplées
/// (la métropole ; l'outre-mer est humain, A-10).
pub fn population(scenario: &Scenario, zone: u8, habitants: u32) -> u32 {
    if !scenario.zones_peuplees.contains(&zone) {
        return 0;
    }
    (habitants as f32 * scenario.densite_zombies).round() as u32
}

fn trace(k: usize, n: u32) -> u64 {
    hash3(0x5354_4f43_4b53, k as u64, n as u64)
}

impl Stocks {
    /// Compteurs de départ du scénario ; sans scénario, aucun zombie.
    pub fn depart(index: &NationalIndex, scenario: Option<&Scenario>) -> Stocks {
        let n: Vec<u32> = match scenario {
            Some(s) => index.tiles().iter().map(|t| population(s, t.tile.zone(), t.inhabitants)).collect(),
            None => vec![0; index.len()],
        };
        let total = n.iter().map(|&v| u64::from(v)).sum();
        let empreinte = n.iter().enumerate().fold(0u64, |h, (k, &v)| h.wrapping_add(trace(k, v)));
        Stocks { n, total, empreinte }
    }

    /// Compteur de la tile de rang `k` (0 hors de l'index).
    pub fn n(&self, k: usize) -> u32 {
        self.n.get(k).copied().unwrap_or(0)
    }

    /// Compteurs, par rang.
    pub fn tous(&self) -> &[u32] {
        &self.n
    }

    /// Zombies de toutes les tiles inertes.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Empreinte de tous les compteurs, pour le hash d'état.
    pub fn empreinte(&self) -> u64 {
        self.empreinte
    }

    /// Pose le compteur de la tile `k`.
    pub fn poser(&mut self, k: usize, v: u32) {
        let Some(c) = self.n.get_mut(k) else { return };
        self.total = self.total - u64::from(*c) + u64::from(v);
        self.empreinte = self.empreinte.wrapping_sub(trace(k, *c)).wrapping_add(trace(k, v));
        *c = v;
    }

    /// Vide le compteur de la tile `k` et rend ce qu'il contenait (activation).
    pub fn prendre(&mut self, k: usize) -> u32 {
        let v = self.n(k);
        self.poser(k, 0);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;
    use beta1_common::index::TileInfo;

    #[test]
    fn empreinte_tenue_a_jour() {
        let tiles = (0..50)
            .map(|k| TileInfo { tile: TileId { ix: 100, iy: k }, flags: 1, built_share: 0, inhabitants: k as u32 * 3 })
            .collect();
        let index = NationalIndex::new(tiles).unwrap_or_default();
        let s = Scenario {
            id: "essai".into(),
            graine: 0,
            densite_zombies: 1.0,
            type_zombie: crate::catalogue::IdZombie(0),
            zones_peuplees: vec![0],
            tiles_actives: Vec::new(),
        };
        let mut a = Stocks::depart(&index, Some(&s));
        assert_eq!(a.total(), (0..50).map(|k| k * 3).sum::<u64>());
        let depart = a.empreinte();
        assert_eq!(a.prendre(10), 30);
        assert_eq!(a.n(10), 0);
        assert_ne!(a.empreinte(), depart);
        // Recalculée de zéro : la même.
        let mut b = Stocks::depart(&index, Some(&s));
        b.n[10] = 0;
        let recalculee = b.n.iter().enumerate().fold(0u64, |h, (k, &v)| h.wrapping_add(trace(k, v)));
        assert_eq!(a.empreinte(), recalculee);
        a.poser(10, 30);
        assert_eq!(a.empreinte(), depart);
        assert_eq!(a.n(999), 0);
        assert_eq!(Stocks::depart(&index, None).total(), 0);
    }
}
