//! Véhicules terrestres du catalogue : leur motorisation, et leur catégorie de blindage, ce que
//! le souffle d'une explosion leur fait (G-05).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdRessource, Motorisation};

use super::{Fret, borne, ecart_vehicules, seuil_alerte};

/// Catégorie de blindage d'un véhicule (G-05) : non blindé, blindé léger, blindé lourd. Ordres de
/// grandeur de Glasstone et Dolan (1977, chapitre V), à vérifier ; à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Blindage {
    /// Surpressions de crête (psi) qui l'immobilisent (la moitié de sa barre de vie), puis le
    /// détruisent.
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub seuils: [f64; 2],
}

impl Blindage {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        super::verifier_seuils(self.seuils, 1000.0, "immobilisé", erreurs);
    }
}

fn gue() -> f64 {
    1.0
}

/// Motorisation d'un véhicule terrestre. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Vehicule {
    /// Passagers au plus (l'équipage n'en fait pas partie).
    pub places: u16,
    /// Catégorie de blindage (identifiant d'un objet `blindage`) : ce que le souffle lui fait.
    pub blindage: String,
    /// Carburant (identifiant d'un objet `ressource`).
    pub carburant: String,
    /// Contenance du réservoir (L).
    #[schemars(range(min = 1.0, max = 100000.0))]
    pub reservoir: f64,
    /// Consommation en roulant (L/100 km).
    #[schemars(range(min = 0.0, max = 10000.0))]
    pub consommation: f64,
    /// Débit du plein à l'arrêt, depuis un dépôt (L/min).
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub debit_plein: f64,
    /// Portée du bruit du moteur en marche (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub portee_bruit: f64,
    /// Écart entre deux véhicules d'une formation, ou au déploiement (m) ; 12 par défaut.
    #[serde(default = "ecart_vehicules")]
    #[schemars(range(min = 2.0, max = 100.0))]
    pub ecart: f64,
    /// Gabarit au sol : longueur hors tout (m), canon compris. Colonnes et évitement.
    #[schemars(range(min = 1.0, max = 40.0))]
    pub longueur: f64,
    /// Gabarit au sol : largeur hors tout (m), au plus la longueur.
    #[schemars(range(min = 0.5, max = 10.0))]
    pub largeur: f64,
    /// Vitesse de rotation de la tourelle (°/s) ; 0 (par défaut) : pas de tourelle.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub vitesse_tourelle: f64,
    /// Seuil de l'alerte « carburant bas » (D-04), part du réservoir ; 0,25 par défaut.
    #[serde(default = "seuil_alerte")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub seuil_alerte: f64,
    /// Profondeur d'eau qu'il passe à gué (m) ; au-delà, son moteur se noie (A-11) ; 1 par défaut.
    #[serde(default = "gue")]
    #[schemars(range(min = 0.0, max = 10.0))]
    pub gue: f64,
    /// Fret d'un véhicule logistique (D-05) ; absent : il n'emporte que ses passagers et les
    /// munitions de ses armes.
    #[serde(default)]
    pub fret: Option<Fret>,
}

impl Vehicule {
    /// Motorisation compilée : litres par mètre, litres par seconde, radians par seconde.
    pub fn compiler(&self, carburant: IdRessource, souffle: [f32; 2]) -> Motorisation {
        Motorisation {
            places: self.places,
            carburant,
            reservoir: self.reservoir as f32,
            consommation: (self.consommation / 100_000.0) as f32,
            debit_plein: (self.debit_plein / 60.0) as f32,
            portee_bruit: self.portee_bruit as f32,
            ecart: self.ecart as f32,
            longueur: self.longueur as f32,
            largeur: self.largeur as f32,
            vitesse_tourelle: self.vitesse_tourelle.to_radians() as f32,
            seuil_alerte: self.seuil_alerte as f32,
            souffle,
            gue: self.gue as f32,
            fret: self.fret.as_ref().map(Fret::compiler),
        }
    }

    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("vehicule.reservoir", self.reservoir, 1.0, 1.0e5, erreurs);
        borne("vehicule.consommation", self.consommation, 0.0, 1.0e4, erreurs);
        borne("vehicule.debit_plein", self.debit_plein, 1.0, 1.0e4, erreurs);
        borne("vehicule.portee_bruit", self.portee_bruit, 0.0, 20000.0, erreurs);
        borne("vehicule.ecart", self.ecart, 2.0, 100.0, erreurs);
        borne("vehicule.longueur", self.longueur, 1.0, 40.0, erreurs);
        borne("vehicule.largeur", self.largeur, 0.5, 10.0, erreurs);
        borne("vehicule.vitesse_tourelle", self.vitesse_tourelle, 0.0, 360.0, erreurs);
        borne("vehicule.seuil_alerte", self.seuil_alerte, 0.0, 1.0, erreurs);
        borne("vehicule.gue", self.gue, 0.0, 10.0, erreurs);
        if let Some(f) = &self.fret {
            f.verifier("vehicule.fret", erreurs);
        }
        if self.largeur > self.longueur {
            erreurs.push("vehicule.largeur plus grande que vehicule.longueur".to_owned());
        }
        if self.carburant.trim().is_empty() {
            erreurs.push("vehicule.carburant vide".to_owned());
        }
    }
}
