//! Cours d'eau (A-08) : l'objet `eaux` du catalogue. Hypothèses, à régler en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::ReglesEaux;

use super::{borne, parametres};

parametres! {
    /// Règles des cours d'eau : les étroits se passent à gué, les autres arrêtent les humains et les
    /// véhicules, pas les zombies, qui marchent au fond.
    pub struct Eaux {
        /// Largeur au plus d'un cours d'eau qui se passe à gué (m).
        gue: [0.0, 100.0],
        /// Allure de qui le passe, en part de sa vitesse.
        allure: [0.01, 1.0],
    }
}

impl Eaux {
    /// Règles compilées.
    pub fn compiler(&self) -> ReglesEaux {
        ReglesEaux { gue: self.gue as f32, allure: self.allure as f32 }
    }
}
