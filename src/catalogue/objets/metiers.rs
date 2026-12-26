//! Métiers des colons (A-15, A-18), et emplois d'un lieu : l'objet `metier` du catalogue, et ce qu'un type de lieu offre
//! à ceux qui vivent autour.

use schemars::JsonSchema;
use serde::Deserialize;

use super::{borne, parametres};

parametres! {
    /// Métier : ce qu'un colon sait faire en plus de donner un coup de main. Chacun en a un, ou aucun ; les parts de tous
    /// les métiers font 1 au plus.
    pub struct Metier {
        /// Part des colons qui l'ont.
        part: [0.001, 1.0],
    }
}

/// Emplois d'un lieu (`[lieu.emploi]`) : les colons des environs y travaillent d'eux-mêmes.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Emploi {
    /// Colons qu'il peut faire travailler.
    #[schemars(range(min = 1, max = 10000))]
    pub postes: u16,
    /// Le métier qu'il demande (identifiant d'un objet `metier`).
    pub metier: String,
}

impl Emploi {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        if !(1..=10_000).contains(&self.postes) {
            erreurs.push(format!("emploi.postes = {} hors des bornes [1, 10000]", self.postes));
        }
    }
}
