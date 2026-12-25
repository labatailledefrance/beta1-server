//! Production (A-09) et arrivages (G-03) : l'objet `recette` du catalogue, et ce que reçoit un port.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Recette d'une usine ou d'une raffinerie : ce qu'un lot consomme et rend. Quel site la fait, son type de lieu
/// le dit (`recettes`).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recette {
    /// Ce qu'un lot consomme, par ressource (identifiant d'un objet `ressource`), pris aux dépôts du site.
    pub intrants: BTreeMap<String, f64>,
    /// Ce qu'il rend, de même, au dépôt du site.
    pub produits: BTreeMap<String, f64>,
    /// Durée d'un lot (min) quand le site a juste sa garnison ; deux fois plus de monde va deux fois plus vite,
    /// pas davantage.
    #[schemars(range(min = 0.1, max = 100000.0))]
    pub duree: f64,
}

impl Recette {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("duree", self.duree, 0.1, 100_000.0, erreurs);
        for (champ, vide) in [("intrants", self.intrants.is_empty()), ("produits", self.produits.is_empty())] {
            if vide {
                erreurs.push(format!("{champ} : aucune ressource"));
            }
        }
    }
}

/// Arrivages d'un port d'outre-mer : ce que des pays non spécifiés y livrent, sans que rien ne soit simulé hors
/// de France.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Arrivages {
    /// D'un arrivage au suivant (jours) ; le premier est au début de la partie.
    #[schemars(range(min = 0.001, max = 365.0))]
    pub periode: f64,
    /// Ce que chacun apporte, par ressource (identifiant d'un objet `ressource`).
    pub stocks: BTreeMap<String, f64>,
}

impl Arrivages {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("arrivages.periode", self.periode, 0.001, 365.0, erreurs);
        if self.stocks.is_empty() {
            erreurs.push("arrivages.stocks : aucune ressource".into());
        }
    }
}
