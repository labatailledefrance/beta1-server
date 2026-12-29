//! Consignes de tir (D-02) : feu libre, riposte ou cessez-le-feu, et une portée au plus.
//!
//! C'est un réglage, pas un ordre : l'unité, l'aéronef ou le navire le garde d'un ordre à l'autre, et continue ce qu'il
//! faisait. Le commandement répartit celui d'une formation entre ses unités ([`ReglerTir`]) ; le tir le lit à chaque
//! recherche de cible ([`super::combat`]). Une mission de feu et une frappe, ordonnées, n'en tiennent pas compte.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::protocol::{ConsigneTir, ConsigneTirVue, MAX_CONSIGNES_TIR, MAX_PLAGES_MEMBRES, ModeTir, Plages};

use super::Unite;
use crate::aeronefs::Aeronef;
use crate::etat::format::{sauver_enum, sauver_newtype, sauver_struct};
use crate::navires::Navire;

/// Ceux-là prennent cette consigne de tir.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct ReglerTir {
    /// Leurs numéros.
    pub unites: Vec<u32>,
    /// Leur consigne.
    pub consigne: ConsigneTir,
}

/// Consignes de tir, par numéro d'unité, d'aéronef ou de navire ; qui n'y est pas a celle par défaut.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct ConsignesTir(BTreeMap<u32, ConsigneTir>);

sauver_newtype!(ConsignesTir);
sauver_struct!(ConsigneTir { mode, portee });
sauver_enum!(ModeTir { Libre, Riposte, CessezLeFeu });

impl ConsignesTir {
    /// Celle de `numero`.
    pub fn de(&self, numero: u32) -> ConsigneTir {
        self.0.get(&numero).copied().unwrap_or_default()
    }

    /// Personne n'en a d'autre que celle par défaut.
    pub fn est_vide(&self) -> bool {
        self.0.is_empty()
    }

    fn regler(&mut self, r: &ReglerTir) {
        if r.consigne == ConsigneTir::default() {
            for u in &r.unites {
                self.0.remove(u);
            }
        } else {
            self.0.extend(r.unites.iter().map(|&u| (u, r.consigne)));
        }
    }

    /// Ce que les clients en voient : un groupe par consigne, ou plusieurs s'il a trop de plages.
    pub fn vues(&self) -> Vec<ConsigneTirVue> {
        let mut par_consigne: BTreeMap<ConsigneTir, Vec<u32>> = BTreeMap::new();
        for (&n, &c) in &self.0 {
            par_consigne.entry(c).or_default().push(n);
        }
        let groupes = par_consigne.into_iter().flat_map(|(consigne, unites)| {
            let plages = Plages::depuis(unites).0;
            let parts: Vec<Plages> = plages.chunks(MAX_PLAGES_MEMBRES).map(|p| Plages(p.to_vec())).collect();
            parts.into_iter().map(move |unites| ConsigneTirVue { consigne, unites })
        });
        groupes.take(MAX_CONSIGNES_TIR).collect()
    }
}

/// Applique les consignes reçues, et oublie celles de qui n'est plus là : un numéro ne ressert jamais.
pub(super) fn regler(
    mut lus: MessageReader<ReglerTir>,
    (unites, aeronefs, navires): (Query<&Unite>, Query<&Aeronef>, Query<&Navire>),
    mut consignes: ResMut<ConsignesTir>,
) {
    if lus.is_empty() {
        return;
    }
    lus.read().for_each(|r| consignes.regler(r));
    let numeros = unites.iter().map(|u| u.numero).chain(aeronefs.iter().map(|a| a.numero));
    let la: BTreeSet<u32> = numeros.chain(navires.iter().map(|n| n.numero)).collect();
    consignes.0.retain(|n, _| la.contains(n));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regler_et_montrer() {
        let mut c = ConsignesTir::default();
        let retenu = ConsigneTir { mode: ModeTir::CessezLeFeu, portee: None };
        let pres = ConsigneTir { mode: ModeTir::Libre, portee: Some(100) };
        c.regler(&ReglerTir { unites: vec![3, 4, 5, 9], consigne: retenu });
        c.regler(&ReglerTir { unites: vec![4], consigne: pres });
        assert_eq!([3, 4, 5, 6].map(|n| c.de(n)), [retenu, pres, retenu, ConsigneTir::default()]);
        let vue = |consigne, u: &[u32]| ConsigneTirVue { consigne, unites: Plages::depuis(u.iter().copied()) };
        assert_eq!(c.vues(), [vue(pres, &[4]), vue(retenu, &[3, 5, 9])]);
        c.regler(&ReglerTir { unites: vec![3, 4, 5, 9], consigne: ConsigneTir::default() });
        assert!(c.est_vide() && c.vues().is_empty());
        // Un numéro sur deux : autant de plages que d'unités, en plusieurs groupes.
        c.regler(&ReglerTir { unites: (0..600).map(|k| 2 * k).collect(), consigne: retenu });
        assert_eq!(c.vues().iter().map(|g| g.unites.len()).collect::<Vec<_>>(), [256, 256, 88]);
    }
}
