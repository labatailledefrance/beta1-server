//! Métier d'un mécanicien (SYSTEMES, véhicules).

use beta1_common::catalogue;
use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Mécanicien, un fantassin : sans ordre et à l'arrêt près d'un véhicule ou d'un aéronef qu'on répare ou qu'on entretient,
/// il fait avancer le travail plus vite. Sans mécanicien, le travail se fait à la vitesse 1.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Mecanicien {
    /// Distance où il travaille (m).
    #[schemars(range(min = 1.0, max = 200.0))]
    pub portee: f64,
    /// Ce qu'il ajoute à la vitesse du travail.
    #[schemars(range(min = 0.01, max = 4.0))]
    pub gain: f64,
    /// Combien ils sont au plus sur un même engin ; `gain` × `equipe` : 4 au plus.
    #[schemars(range(min = 1, max = 255))]
    pub equipe: u8,
}

impl Mecanicien {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        let (portee_max, gain_max) =
            (f64::from(catalogue::Mecanicien::PORTEE_MAX), f64::from(catalogue::Mecanicien::GAIN_MAX));
        borne("mecanicien.portee", self.portee, 1.0, portee_max, erreurs);
        borne("mecanicien.gain", self.gain, 0.01, gain_max, erreurs);
        borne("mecanicien.gain × equipe", self.gain * f64::from(self.equipe), 0.01, gain_max, erreurs);
    }

    pub(in crate::catalogue) fn compiler(self) -> catalogue::Mecanicien {
        catalogue::Mecanicien { portee: self.portee as f32, gain: self.gain as f32, equipe: self.equipe }
    }
}
