//! Haute mer (G-01) : l'objet `ocean` du catalogue, les passages où se croisent les routes maritimes.

use std::collections::BTreeSet;

use beta1_common::catalogue::identifiant_valide;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{ZoneProjection, borne};

/// Les passages d'un océan : hors des tiles, un navire va de l'un à l'autre par le plus court. Les objets `ocean`
/// de tous les mods ne font qu'un réseau, d'un seul tenant.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Ocean {
    /// Passages.
    pub passages: Vec<PassageMer>,
}

/// Un passage : un cap qu'on double, un détroit, le large d'un territoire.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PassageMer {
    /// Son nom, à lui seul dans tout le réseau.
    pub id: String,
    /// Latitude (degrés, positive au nord).
    #[schemars(range(min = -80.0, max = 80.0))]
    pub latitude: f64,
    /// Longitude (degrés, positive à l'est).
    #[schemars(range(min = -180.0, max = 180.0))]
    pub longitude: f64,
    /// Ce qu'il ouvre, s'il est une porte : un navire y passe des tiles d'un territoire à la haute mer.
    #[serde(default)]
    pub porte: Option<PorteMer>,
    /// Passages où l'on va d'ici tout droit, et d'où l'on revient : chaque route s'écrit une fois.
    #[serde(default)]
    pub vers: Vec<String>,
    /// De même, par un canal, où la vitesse est limitée.
    #[serde(default)]
    pub canaux: Vec<CanalMer>,
}

/// La mer qu'ouvre une porte. Deux points d'un même bassin se rejoignent par les tiles ; d'un bassin à l'autre, il
/// faut la haute mer.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PorteMer {
    /// Zone de projection du territoire.
    pub zone: ZoneProjection,
    /// Nom du bassin : le même pour toutes ses portes.
    pub bassin: String,
}

/// Une route par un canal.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CanalMer {
    /// Passage à l'autre bout.
    pub vers: String,
    /// Vitesse au plus (km/h).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub vitesse: f64,
}

impl Ocean {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        if self.passages.is_empty() {
            erreurs.push("passages : aucun".into());
        }
        let mut vus = BTreeSet::new();
        for p in &self.passages {
            if !identifiant_valide(&p.id) || !vus.insert(&p.id) {
                erreurs.push(format!("passage « {} » : nom invalide, ou pris deux fois", p.id));
            }
            borne(&format!("{} : latitude", p.id), p.latitude, -80.0, 80.0, erreurs);
            borne(&format!("{} : longitude", p.id), p.longitude, -180.0, 180.0, erreurs);
            for c in &p.canaux {
                borne(&format!("{} : canaux, vitesse", p.id), c.vitesse, 1.0, 100.0, erreurs);
            }
        }
    }
}
