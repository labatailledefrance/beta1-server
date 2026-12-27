//! Seuils du réflexe d'abri d'un groupe à pied et du réflexe de repli d'un véhicule ouvert (D-02).

use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

fn menace() -> f64 {
    1.0
}

fn rayon_menace() -> f64 {
    60.0
}

fn pertes() -> f64 {
    0.5
}

fn portee() -> f64 {
    150.0
}

/// Quand un groupe à pied sans ordre, au combat, se met à l'abri dans un véhicule ou un bâtiment :
/// les seuils du type de son chef. Un véhicule ouvert se replie sur les siens : zombies en chasse par homme armé à bord,
/// et distance où ils comptent. Hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Abri {
    /// Zombies en chasse autour du chef, par membre du groupe, à partir desquels il s'abrite ; 1
    /// par défaut.
    #[serde(default = "menace")]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub menace: f64,
    /// Distance au chef où ils comptent (m) ; 60 par défaut.
    #[serde(default = "rayon_menace")]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_menace: f64,
    /// Part de l'effectif de sa formation perdue à partir de laquelle un seul zombie suffit ; 1 :
    /// jamais ; 0,5 par défaut.
    #[serde(default = "pertes")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub pertes: f64,
    /// Distance au chef où il cherche un véhicule ou un bâtiment (m) ; 150 par défaut.
    #[serde(default = "portee")]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub portee: f64,
}

impl Default for Abri {
    fn default() -> Abri {
        Abri { menace: menace(), rayon_menace: rayon_menace(), pertes: pertes(), portee: portee() }
    }
}

impl Abri {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("abri.menace", self.menace, 0.0, 1000.0, erreurs);
        borne("abri.rayon_menace", self.rayon_menace, 0.0, 1000.0, erreurs);
        borne("abri.pertes", self.pertes, 0.0, 1.0, erreurs);
        borne("abri.portee", self.portee, 0.0, 1000.0, erreurs);
    }

    /// Seuils compilés.
    pub fn compiler(&self) -> beta1_common::catalogue::Abri {
        beta1_common::catalogue::Abri {
            menace: self.menace as f32,
            rayon_menace: self.rayon_menace as f32,
            pertes: self.pertes as f32,
            portee: self.portee as f32,
        }
    }
}
