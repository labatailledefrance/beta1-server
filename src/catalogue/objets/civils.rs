//! Identité et allure des civils (A-15) : leurs prénoms, leurs noms, leurs personnages. De l'affichage : le client tire du
//! numéro d'un colon qui il est ; changer ces listes ne remet pas le monde à zéro.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::civils::{self as aff, NOMS_MAX, nom_valide};

use super::verifier_modele;

/// Ce qui fait l'identité d'un civil. Des noms répandus, qui ne désignent personne.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Civils {
    /// Prénoms des femmes : lettres, traits d'union, apostrophes et espaces.
    pub femmes: Vec<String>,
    /// Prénoms des hommes.
    pub hommes: Vec<String>,
    /// Noms de famille.
    pub familles: Vec<String>,
    /// Personnage d'une femme : `modeles/<nom>.vat` de beta1-assets.
    pub modele_femme: String,
    /// Personnage d'un homme.
    pub modele_homme: String,
}

impl Civils {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        for (champ, liste) in [("femmes", &self.femmes), ("hommes", &self.hommes), ("familles", &self.familles)] {
            if !(1..=NOMS_MAX).contains(&liste.len()) {
                erreurs.push(format!("{champ} : {} noms, de 1 à {NOMS_MAX}", liste.len()));
            }
            for faux in liste.iter().filter(|n| !nom_valide(n)) {
                erreurs.push(format!("{champ} : « {faux} » n'est pas un nom"));
            }
        }
        for modele in [&self.modele_femme, &self.modele_homme] {
            verifier_modele(&Some(modele.clone()), erreurs);
        }
    }

    /// Civils de l'affichage : chaque liste triée, sans doublon.
    pub fn compiler(&self) -> aff::Civils {
        let ranger = |liste: &[String]| {
            let mut v = liste.to_vec();
            v.sort();
            v.dedup();
            v
        };
        aff::Civils {
            femmes: ranger(&self.femmes),
            hommes: ranger(&self.hommes),
            familles: ranger(&self.familles),
            modele_femme: self.modele_femme.clone(),
            modele_homme: self.modele_homme.clone(),
        }
    }
}
