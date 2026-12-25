//! Cratères des explosions au sol (B-05) : l'objet `crateres` du catalogue. Hypothèses, à régler en
//! tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::ReglesCrateres;

use super::{borne, parametres};

parametres! {
    /// Règles des cratères : la forme de ce qu'une explosion au sol creuse, selon le rayon que donne son
    /// arme, et la piste qu'il faut à un avion.
    pub struct Crateres {
        /// Profondeur au centre, en part du rayon.
        profondeur: [0.01, 2.0],
        /// Hauteur du bourrelet de terre au bord, en part du rayon.
        levre: [0.0, 1.0],
        /// Jusqu'où le bourrelet s'étend depuis le centre, en rayons.
        etendue: [1.01, 4.0],
        /// Bande libre qu'il faut à un avion de part et d'autre de l'axe de sa piste (m).
        bande: [0.0, 100.0],
    }
}

impl Crateres {
    /// Règles compilées.
    pub fn compiler(&self) -> ReglesCrateres {
        ReglesCrateres {
            profondeur: self.profondeur as f32,
            levre: self.levre as f32,
            etendue: self.etendue as f32,
            bande: self.bande as f32,
        }
    }
}
