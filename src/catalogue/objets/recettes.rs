//! Production (A-09) et arrivages (G-03) : l'objet `recette` du catalogue, et ce que reçoit un port.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Portée de mise en service d'un engin neuf (m).
const PORTEE: (f64, f64) = (10.0, 50_000.0);

/// Recette d'une usine ou d'une raffinerie : ce qu'un lot consomme et rend, des ressources ou un engin neuf. Quel site
/// la fait, son type de lieu le dit (`recettes`).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recette {
    /// Ce qu'un lot consomme, par ressource (identifiant d'un objet `ressource`), pris aux dépôts du site.
    pub intrants: BTreeMap<String, f64>,
    /// Ce qu'il rend, de même, au dépôt du site ; vide seulement si le lot monte un engin.
    #[serde(default)]
    pub produits: BTreeMap<String, f64>,
    /// L'engin qu'il monte, neuf, le plein fait et sans munitions. Absent : aucun.
    #[serde(default)]
    pub engin: Option<EnginNeuf>,
    /// Durée d'un lot (min) quand le site a juste sa garnison ; une garnison double va deux fois plus vite, pas
    /// davantage, et les colons qui y travaillent plus vite encore (`plein_emploi` de l'objet `colons`).
    #[schemars(range(min = 0.1, max = 100000.0))]
    pub duree: f64,
}

impl Recette {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("duree", self.duree, 0.1, 100_000.0, erreurs);
        if self.intrants.is_empty() {
            erreurs.push("intrants : aucune ressource".into());
        }
        if self.produits.is_empty() && self.engin.is_none() {
            erreurs.push("produits : aucune ressource, ni engin".into());
        }
        if let Some(e) = &self.engin {
            borne("engin.portee", e.portee, PORTEE.0, PORTEE.1, erreurs);
            if [&e.unite, &e.aeronef, &e.navire].into_iter().flatten().count() != 1 {
                erreurs.push("engin : un seul de `unite`, `aeronef` et `navire`".into());
            }
        }
    }
}

/// L'engin que monte une recette (`[recette.engin]`) : un véhicule, un aéronef ou un navire, un seul des trois.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EnginNeuf {
    /// Un véhicule (identifiant d'un objet `unite`), qui forme son propre groupe.
    #[serde(default)]
    pub unite: Option<String>,
    /// Un hélicoptère ou un avion (identifiant d'un objet `aeronef`).
    #[serde(default)]
    pub aeronef: Option<String>,
    /// Un navire (identifiant d'un objet `navire`).
    #[serde(default)]
    pub navire: Option<String>,
    /// Son équipage : des personnes de la garnison du site, en plus de celles qu'il exige. Faute de monde, il attend.
    pub equipage: u8,
    /// Où il peut être mis en service, autour du site (m) : la route d'un véhicule, l'emplacement libre d'un avion, le
    /// mouillage d'un navire. Un hélicoptère sort au plus près.
    #[schemars(range(min = 10.0, max = 50000.0))]
    pub portee: f64,
}

/// Arrivages d'un port d'outre-mer : ce que des pays non spécifiés y livrent et ce que le territoire produit pour la
/// métropole, sans que rien n'en soit simulé.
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
