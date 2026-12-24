//! Gravats d'un bâtiment effondré (B-02) : l'objet `gravats` du catalogue. Hypothèses, à régler en
//! tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::ReglesGravats;

use super::{borne, parametres};

parametres! {
    /// Règles des gravats qu'un bâtiment effondré laisse sur son emprise et autour : ni humain ni
    /// véhicule n'y passe tant que le génie ne les a pas dégagés.
    pub struct Gravats {
        /// Étalement autour de l'emprise, en part de la hauteur du bâtiment.
        etalement: [0.0, 1.0],
        /// Hauteur du tas (m) : ce que les zombies ont à monter ; au-dessus de 1,8 m, il coupe la vue.
        hauteur: [0.1, 100.0],
        /// Coût d'une case de gravats dans le chemin des zombies, en cases de rue.
        cout: [0.0, 10000.0],
    }
}

impl Gravats {
    /// Règles compilées.
    pub fn compiler(&self) -> ReglesGravats {
        ReglesGravats { etalement: self.etalement as f32, hauteur: self.hauteur as f32, cout: self.cout.round() as u16 }
    }
}
