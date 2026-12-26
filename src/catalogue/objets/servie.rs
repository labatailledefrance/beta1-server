//! Arme servie à deux (D-02) : `[arme.servie]`.

use beta1_common::catalogue as compile;
use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Arme servie à deux : un second l'approvisionne, ou observe pour le tireur. Les autres chiffres
/// de l'arme sont ceux du binôme ; ceux-ci les corrigent quand le tireur est seul. Hypothèses, à
/// régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ArmeServie {
    /// Le second se tient à cette distance du tireur au plus (m).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub portee: f64,
    /// Seul : facteur du temps de rechargement.
    #[schemars(range(min = 1.0, max = 20.0))]
    pub rechargement_seul: f64,
    /// Seul : facteur de la probabilité d'abattre.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub precision_seul: f64,
}

impl ArmeServie {
    /// Bornes.
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("servie.portee", self.portee, 1.0, 100.0, erreurs);
        borne("servie.rechargement_seul", self.rechargement_seul, 1.0, 20.0, erreurs);
        borne("servie.precision_seul", self.precision_seul, 0.0, 1.0, erreurs);
    }

    /// Compilée.
    pub fn compiler(&self) -> compile::ArmeServie {
        compile::ArmeServie {
            portee: self.portee as f32,
            rechargement_seul: self.rechargement_seul as f32,
            precision_seul: self.precision_seul as f32,
        }
    }
}
