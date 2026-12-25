//! Types de lieux (LOCATIONS, règles communes) : l'objet `lieu` du catalogue, ce qu'il faut pour tenir un lieu
//! de la carte.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdRegiment, IdUnite, TypeLieu};
use beta1_common::lieux::CATEGORIES;

use super::borne;

/// Type de lieu : la garnison sans laquelle les lieux de la carte qui en sont ne s'utilisent pas. Un lieu sans
/// type s'utilise sans garnison ; outre-mer, un lieu est tenu d'office.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Lieu {
    /// Catégorie de ses lieux (nom de `beta1_common::lieux::CATEGORIES` : `ports`, `aerien`…).
    pub categorie: String,
    /// Morceaux de nom, en minuscules, qui reconnaissent ses lieux : l'un d'eux suffit. Absent : tous les lieux
    /// de la catégorie qu'aucun autre type ne reconnaît. De plusieurs types, celui de la plus forte garnison.
    #[serde(default)]
    pub noms: Vec<String>,
    /// Rayon de l'emprise autour du lieu (m).
    #[schemars(range(min = 10.0, max = 5000.0))]
    pub rayon: f64,
    /// Garnison : au moins ce nombre de personnes aptes dans l'emprise.
    #[schemars(range(min = 1, max = 1000))]
    pub garnison: u16,
    /// Types d'unités qui comptent, à pied (identifiants d'objets `unite`) ; absent : toutes.
    #[serde(default)]
    pub unites: Vec<String>,
    /// Régiments seuls à le tenir (identifiants d'objets `regiment`) ; ils ne comptent alors dans aucun autre
    /// type de lieu. Absent : tous les autres.
    #[serde(default)]
    pub regiments: Vec<String>,
    /// C'est un camp d'entraînement : on s'y instruit (A-18).
    #[serde(default)]
    pub instruction: bool,
}

impl Lieu {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("rayon", self.rayon, 10.0, 5000.0, erreurs);
        if !(1..=1000).contains(&self.garnison) {
            erreurs.push(format!("garnison = {} hors des bornes [1, 1000]", self.garnison));
        }
        if self.indice().is_none() {
            erreurs.push(format!("categorie « {} » inconnue, une parmi {CATEGORIES:?}", self.categorie));
        }
        for n in self.noms.iter().filter(|n| n.trim().is_empty() || **n != n.to_lowercase()) {
            erreurs.push(format!("noms : « {n} » vide ou pas en minuscules"));
        }
    }

    /// Indice de sa catégorie.
    fn indice(&self) -> Option<u8> {
        CATEGORIES.iter().position(|c| *c == self.categorie).map(|k| k as u8)
    }

    /// Type compilé, ses unités et ses régiments résolus, triés ; `None` : catégorie inconnue.
    pub fn compiler(&self, id: &str, unites: Vec<IdUnite>, regiments: Vec<IdRegiment>) -> Option<TypeLieu> {
        let mut noms = self.noms.clone();
        noms.sort_unstable();
        noms.dedup();
        Some(TypeLieu {
            id: id.to_owned(),
            categorie: self.indice()?,
            noms,
            rayon: self.rayon as f32,
            garnison: self.garnison,
            unites,
            regiments,
            instruction: self.instruction,
        })
    }
}
