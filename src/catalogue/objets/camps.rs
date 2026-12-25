//! Camps d'entraînement et instruction (G-06, A-18) : l'objet `camps` du catalogue, et la table `instruction`
//! d'une formation. Hypothèses, à régler en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdUnite, Instruction as InstructionCompilee, ReglesCamps};

use super::borne;

/// Camps d'entraînement : lesquels des lieux de la carte en sont, et la garnison qui les tient (LOCATIONS).
/// Sans elle, l'instruction s'arrête, et reprend quand elle revient.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Camps {
    /// Leurs noms, exactement ceux des lieux de la carte.
    pub lieux: Vec<String>,
    /// Rayon de leur emprise autour du lieu (m).
    #[schemars(range(min = 10.0, max = 5000.0))]
    pub rayon: f64,
    /// Garnison du génie : au moins ce nombre d'unités de `unites_garnison` dans l'emprise.
    #[schemars(range(min = 0, max = 1000))]
    pub garnison: u16,
    /// Types d'unités qui comptent pour la garnison (identifiants d'objets `unite`).
    pub unites_garnison: Vec<String>,
}

impl Camps {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("rayon", self.rayon, 10.0, 5000.0, erreurs);
        if self.garnison > 1000 {
            erreurs.push(format!("garnison = {} hors des bornes [0, 1000]", self.garnison));
        }
        if self.garnison > 0 && self.unites_garnison.is_empty() {
            erreurs.push("unites_garnison vide : aucune unité ne peut tenir un camp".into());
        }
        for (k, l) in self.lieux.iter().enumerate() {
            if self.lieux[..k].contains(l) {
                erreurs.push(format!("lieux : « {l} » en double"));
            }
        }
    }

    /// Règles compilées ; `unites` : les types de la garnison, triés.
    pub fn compiler(&self, unites: Vec<IdUnite>) -> ReglesCamps {
        let mut lieux = self.lieux.clone();
        lieux.sort_unstable();
        ReglesCamps { lieux, rayon: self.rayon as f32, garnison: self.garnison, unites }
    }
}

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
