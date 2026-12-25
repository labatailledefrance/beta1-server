//! Sites du scénario montrés sur la carte (C-02) : bases avancées et poches de survivants (A-10).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::MAX_POCHES;
use beta1_common::lieux::MAX_NOM;

use super::{ZoneProjection, hors_zone, verifier_stocks};

/// Site du scénario montré sur la carte : une base avancée (FOB Ouessant, G-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SitePose {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Nom affiché : un nom propre.
    #[schemars(length(min = 1, max = 200))]
    pub nom: String,
}

/// Poche de survivants (A-10) : des gens retranchés dans un bâtiment, qui tiennent sur leur stock tant
/// qu'il dure ; sans vivres ou sans eau, ils sortent aussitôt.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PochePosee {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse du bâtiment dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée du bâtiment (m vers le nord).
    pub y: f64,
    /// Nom affiché : un nom propre (« Mont-Saint-Michel »).
    #[schemars(length(min = 1, max = 200))]
    pub nom: String,
    /// Le bâtiment où ils sont : les chiffres de son identifiant dans la BD TOPO (`cleabs`).
    pub batiment: u64,
    /// Combien ils sont : moins de 1 000.
    #[schemars(range(min = 1, max = 999))]
    pub survivants: u16,
    /// Leur stock par ressource (identifiant d'un objet `ressource`), dans son unité de compte.
    pub stocks: BTreeMap<String, f64>,
}

/// Vérifie les sites et les poches d'un scénario.
pub(super) fn verifier(fob: &[SitePose], poches: &[PochePosee], erreurs: &mut Vec<String>) {
    for (genre, n) in [("fob", fob.len()), ("poches", poches.len())] {
        if n > MAX_POCHES {
            erreurs.push(format!("{genre} : {n}, plus de {MAX_POCHES}"));
        }
    }
    let sites = fob.iter().enumerate().map(|(k, x)| (format!("fob[{k}]"), &x.nom, x.x, x.y));
    let retranches = poches.iter().enumerate().map(|(k, x)| (format!("poches[{k}]"), &x.nom, x.x, x.y));
    for (ou, nom, x, y) in sites.chain(retranches) {
        if hors_zone(x, y) {
            erreurs.push(format!("{ou} : position hors de la zone"));
        }
        if nom.trim().is_empty() || nom.len() > MAX_NOM {
            erreurs.push(format!("{ou} : nom vide, ou de plus de {MAX_NOM} octets"));
        }
    }
    for (k, p) in poches.iter().enumerate() {
        if !(1..1000).contains(&p.survivants) {
            erreurs.push(format!("poches[{k}].survivants = {} hors des bornes [1, 999]", p.survivants));
        }
        verifier_stocks(&format!("poches[{k}]"), &p.stocks, erreurs);
    }
}
