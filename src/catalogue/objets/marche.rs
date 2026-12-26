//! Marche motorisée (D-01) : l'objet `marche` du catalogue. Hypothèses, à régler en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::ReglesMarche;

use super::{borne, parametres};

parametres! {
    /// Règles de la marche motorisée : des unités à pied envoyées loin montent dans les véhicules qui vont au même
    /// endroit et ont des places libres, et en descendent à l'arrivée.
    pub struct Marche {
        /// Distance au but (m) en deçà de laquelle on y va à pied ; un véhicule arrêté plus près dépose ceux qu'il emmène.
        a_pied: [50.0, 5000.0],
        /// On monte dans un véhicule à cette distance au plus (m).
        rayon: [1.0, 1000.0],
        /// Il attend ceux qui y viennent pendant ce temps au plus (s).
        attente: [1.0, 3600.0],
        /// Qui n'a pas pu y monter part à pied, et n'en cherche pas d'autre pendant ce temps (s).
        renoncement: [0.0, 86400.0],
    }
}

impl Marche {
    /// Règles compilées.
    pub fn compiler(&self) -> ReglesMarche {
        ReglesMarche {
            a_pied: self.a_pied as f32,
            rayon: self.rayon as f32,
            attente: self.attente as f32,
            renoncement: self.renoncement as f32,
        }
    }
}
