//! Transport aérien au catalogue : véhicules en soute, parachutistes (D-05), ravitaillement en vol.

use beta1_common::catalogue as compile;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Aeronef, borne};

/// Soute à véhicules (`[aeronef.soute]`) : posé, des véhicules y montent par la rampe, l'un derrière l'autre. Valeurs
/// publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SouteVehicules {
    /// Masse des véhicules au plus (kg).
    #[schemars(range(min = 1.0, max = 200000.0))]
    pub masse: f64,
    /// Longueur du plancher (m).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub longueur: f64,
    /// Largeur du plancher (m).
    #[schemars(range(min = 0.5, max = 10.0))]
    pub largeur: f64,
}

impl SouteVehicules {
    /// Soute compilée.
    pub fn compiler(&self) -> compile::SouteVehicules {
        let [masse, longueur, largeur] = [self.masse, self.longueur, self.largeur].map(|v| v as f32);
        compile::SouteVehicules { masse, longueur, largeur }
    }
}

/// Saut de ses passagers en parachute (`[aeronef.saut]`, ordre Larguer). Valeurs publiques approchées, à vérifier
/// (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Saut {
    /// Hauteur du saut au-dessus du sol (m).
    #[schemars(range(min = 50.0, max = 5000.0))]
    pub hauteur: f64,
    /// Vitesse de descente sous voile (m/s).
    #[schemars(range(min = 1.0, max = 30.0))]
    pub descente: f64,
    /// Écart entre deux parachutistes le long de l'axe (m).
    #[schemars(range(min = 1.0, max = 1000.0))]
    pub intervalle: f64,
}

impl Saut {
    /// Saut compilé.
    pub fn compiler(&self) -> compile::Saut {
        let [hauteur, descente, intervalle] = [self.hauteur, self.descente, self.intervalle].map(|v| v as f32);
        compile::Saut { hauteur, descente, intervalle }
    }
}

/// Avion ravitailleur (`[aeronef.ravitailleur]`) : en vol, il donne le carburant de son réservoir à ceux qui ont une
/// `perche`. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RavitailleurEnVol {
    /// Aéronefs servis à la fois.
    #[schemars(range(min = 1, max = 8))]
    pub tuyaux: u8,
    /// Débit d'un tuyau (L/min).
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub debit: f64,
}

impl RavitailleurEnVol {
    /// Ravitailleur compilé : litres par seconde.
    pub fn compiler(&self) -> compile::RavitailleurEnVol {
        compile::RavitailleurEnVol { tuyaux: self.tuyaux, debit: (self.debit / 60.0) as f32 }
    }
}

/// Contrôle ce qu'un aéronef transporte et sert en vol.
pub(super) fn verifier(a: &Aeronef, erreurs: &mut Vec<String>) {
    if let Some(s) = &a.soute {
        borne("soute.masse", s.masse, 1.0, 200_000.0, erreurs);
        borne("soute.longueur", s.longueur, 1.0, 100.0, erreurs);
        borne("soute.largeur", s.largeur, 0.5, 10.0, erreurs);
    }
    if let Some(s) = &a.saut {
        borne("saut.hauteur", s.hauteur, 50.0, 5000.0, erreurs);
        borne("saut.descente", s.descente, 1.0, 30.0, erreurs);
        borne("saut.intervalle", s.intervalle, 1.0, 1000.0, erreurs);
        if a.places == 0 {
            erreurs.push("saut sans places : personne ne saute".to_owned());
        }
    }
    if let Some(r) = &a.ravitailleur {
        borne("ravitailleur.debit", r.debit, 1.0, 10_000.0, erreurs);
        if !(1..=8).contains(&r.tuyaux) {
            erreurs.push(format!("ravitailleur.tuyaux = {} : de 1 à 8", r.tuyaux));
        }
        if a.voilure_fixe.is_none() {
            erreurs.push("ravitailleur sans voilure_fixe : un avion seulement".to_owned());
        }
    }
}
