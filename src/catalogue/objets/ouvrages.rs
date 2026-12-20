//! Ouvrages d'art du catalogue (B-02, B-05) : ce que le souffle d'une explosion fait à un pont.

use schemars::JsonSchema;
use serde::Deserialize;

use super::{borne, verifier_seuils};

/// Type d'ouvrage d'art (passerelle, pont, grand pont) : un pont du jeu prend celui de la plus
/// grande charge qui ne dépasse pas sa charge limite (B-03). Ordres de grandeur, à vérifier ; à
/// régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Ouvrage {
    /// Charge limite (t) à partir de laquelle un pont est de ce type ; deux types n'ont jamais la
    /// même.
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub charge: f64,
    /// Surpressions de crête (psi) qui l'endommagent (la moitié de sa barre de vie : sa charge
    /// limite réduite de moitié), puis le détruisent.
    #[schemars(range(min = 0.1, max = 10000.0))]
    pub seuils: [f64; 2],
}

impl Ouvrage {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("charge", self.charge, 0.0, 1000.0, erreurs);
        verifier_seuils(self.seuils, 10000.0, "endommagé", erreurs);
    }

    /// Type compilé.
    pub fn compiler(&self, id: &str) -> beta1_common::catalogue::TypeOuvrage {
        beta1_common::catalogue::TypeOuvrage {
            id: id.to_owned(),
            charge: self.charge as f32,
            seuils: self.seuils.map(|x| x as f32),
        }
    }
}
