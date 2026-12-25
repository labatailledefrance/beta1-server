//! Instruction (G-06, A-18) : la table `instruction` d'une formation. Hypothèses, à régler en tests de jeu
//! (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdUnite, Instruction as InstructionCompilee};

use super::borne;

/// Instruction d'une formation dans un camp d'entraînement : qui peut la suivre, et combien de temps.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Instruction {
    /// Durée (h).
    #[schemars(range(min = 0.01, max = 2000.0))]
    pub duree: f64,
    /// Expérience qu'une unité doit déjà avoir (A-18) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub experience: f64,
    /// Types d'unités qui peuvent la suivre, à pied (identifiants d'objets `unite`).
    pub depuis: Vec<String>,
}

impl Instruction {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("instruction.duree", self.duree, 0.01, 2000.0, erreurs);
        borne("instruction.experience", self.experience, 0.0, 1.0, erreurs);
        if self.depuis.is_empty() {
            erreurs.push("instruction.depuis vide : personne ne peut la suivre".into());
        }
    }

    /// Instruction compilée ; `depuis` : les types qui peuvent la suivre, triés.
    pub fn compiler(&self, depuis: Vec<IdUnite>) -> InstructionCompilee {
        InstructionCompilee { duree: (self.duree * 3600.0) as f32, experience: self.experience as f32, depuis }
    }
}
