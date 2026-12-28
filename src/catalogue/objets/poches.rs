//! Sites du scénario montrés sur la carte (C-02) : bases avancées, poches de survivants (A-10), et les lieux qu'il ajoute à
//! ceux de la chaîne.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::MAX_POCHES;
use beta1_common::lieux::{DU_SCENARIO, MAX_NOM};

use super::ZoneProjection;
use super::scenario::{hors_zone, verifier_stocks};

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

/// Lieu ajouté à ceux de la carte : il sert comme eux, si un objet `lieu` en fait un type.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LieuPose {
    /// Catégorie : une de la chaîne (`ports`, `gares`…), sauf `fob` et `survivants`, qui ont leur liste ; ou celle d'un
    /// objet `categorie_lieux`.
    pub categorie: String,
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Nom affiché : un nom propre. Un morceau de ce nom peut lui donner son type.
    #[schemars(length(min = 1, max = 200))]
    pub nom: String,
}

/// Vérifie les sites, les poches et les lieux d'un scénario.
pub(super) fn verifier((fob, poches, lieux): (&[SitePose], &[PochePosee], &[LieuPose]), erreurs: &mut Vec<String>) {
    for (genre, n) in [("fob", fob.len()), ("poches", poches.len()), ("lieux", lieux.len())] {
        if n > MAX_POCHES {
            erreurs.push(format!("{genre} : {n}, plus de {MAX_POCHES}"));
        }
    }
    let sites = fob.iter().enumerate().map(|(k, x)| (format!("fob[{k}]"), &x.nom, x.x, x.y));
    let retranches = poches.iter().enumerate().map(|(k, x)| (format!("poches[{k}]"), &x.nom, x.x, x.y));
    let autres = lieux.iter().enumerate().map(|(k, x)| (format!("lieux[{k}]"), &x.nom, x.x, x.y));
    for (ou, nom, x, y) in sites.chain(retranches).chain(autres) {
        if hors_zone(x, y) {
            erreurs.push(format!("{ou} : position hors de la zone"));
        }
        if nom.trim().is_empty() || nom.len() > MAX_NOM {
            erreurs.push(format!("{ou} : nom vide, ou de plus de {MAX_NOM} octets"));
        }
    }
    for (k, l) in lieux.iter().enumerate().filter(|(_, l)| DU_SCENARIO.contains(&l.categorie.as_str())) {
        erreurs.push(format!("lieux[{k}].categorie « {} » : elle a sa propre liste", l.categorie));
    }
    for (k, p) in poches.iter().enumerate() {
        if !(1..1000).contains(&p.survivants) {
            erreurs.push(format!("poches[{k}].survivants = {} hors des bornes [1, 999]", p.survivants));
        }
        verifier_stocks(&format!("poches[{k}]"), &p.stocks, erreurs);
    }
}
