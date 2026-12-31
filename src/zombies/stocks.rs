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

use std::collections::BTreeSet;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::index::NationalIndex;
use beta1_common::protocol::Depart;
use beta1_common::rng::hash3;

/// Compteurs des tiles inertes, par rang dans l'index national.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct Stocks {
    n: Vec<u32>,
    /// Compteurs au départ : ce que le client calcule lui-même (protocole, `Depart`). Ils ne changent plus : la copie
    /// d'un instantané les partage.
    depart: Arc<Vec<u32>>,
    /// Rangs dont le compteur n'est plus celui du départ.
    ecarts: BTreeSet<u32>,
    total: u64,
    empreinte: u64,
}

fn trace(k: usize, n: u32) -> u64 {
    hash3(0x5354_4f43_4b53, k as u64, n as u64)
}

impl Stocks {
    /// Compteurs de départ (habitants × densité dans les zones peuplées, A-10 ; zéro
    /// ailleurs : l'outre-mer est sans zombie, A-14), calculés comme le client les calcule
    /// ([`Depart::zombies`]).
    pub fn depart(index: &NationalIndex, depart: &Depart) -> Stocks {
        let n: Vec<u32> = index.tiles().iter().map(|t| depart.zombies(t.tile, t.inhabitants)).collect();
        let total = n.iter().map(|&v| u64::from(v)).sum();
        let empreinte = n.iter().enumerate().fold(0u64, |h, (k, &v)| h.wrapping_add(trace(k, v)));
        Stocks { depart: Arc::new(n.clone()), n, ecarts: BTreeSet::new(), total, empreinte }
    }

    /// Compteur de départ de la tile de rang `k`.
    pub fn au_depart(&self, k: usize) -> u32 {
        self.depart.get(k).copied().unwrap_or(0)
    }

    /// Rangs dont le compteur n'est plus celui du départ, croissants.
    pub fn ecarts(&self) -> impl Iterator<Item = usize> + '_ {
        self.ecarts.iter().map(|&k| k as usize)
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
        if v == self.depart[k] {
            self.ecarts.remove(&(k as u32));
        } else {
            self.ecarts.insert(k as u32);
        }
    }

    /// Vide le compteur de la tile `k` et rend ce qu'il contenait (activation).
    pub fn prendre(&mut self, k: usize) -> u32 {
        let v = self.n(k);
        self.poser(k, 0);
        v
    }
}

crate::etat::format::sauver_struct!(Stocks { n, depart, ecarts, total, empreinte });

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
        let s = Depart { publication: "0".into(), densite: 1.0, zones: 1, sans_zombie: Vec::new() };
        let mut a = Stocks::depart(&index, &s);
        assert_eq!(a.total(), (0..50).map(|k| k * 3).sum::<u64>());
        let depart = a.empreinte();
        assert_eq!(a.prendre(10), 30);
        assert_eq!(a.n(10), 0);
        assert_ne!(a.empreinte(), depart);
        assert_eq!(a.ecarts().collect::<Vec<_>>(), [10]);
        assert_eq!(a.au_depart(10), 30);
        // Recalculée de zéro : la même.
        let mut b = Stocks::depart(&index, &s);
        b.n[10] = 0;
        let recalculee = b.n.iter().enumerate().fold(0u64, |h, (k, &v)| h.wrapping_add(trace(k, v)));
        assert_eq!(a.empreinte(), recalculee);
        a.poser(10, 30);
        assert_eq!(a.empreinte(), depart);
        assert_eq!(a.ecarts().count(), 0);
        assert_eq!(a.n(999), 0);
        let vide = Depart { publication: "0".into(), densite: 0.0, zones: 0, sans_zombie: Vec::new() };
        assert_eq!(Stocks::depart(&index, &vide).total(), 0);
    }
}
