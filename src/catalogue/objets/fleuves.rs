//! Fleuves où entrent les navires (G-01).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::PROFONDEUR_FLEUVE_MAX;

use super::{MAX_TILES_ACTIVES, Rectangle, verifier_rectangles};

/// Fleuve ouvert aux navires (G-01) : là où passe son chenal, l'eau des tiles prolonge la carte marine depuis la
/// mer. Seule l'eau que rien ne coupe de la mer compte, au moins large d'une maille de 50 m : les étangs, les
/// ruisseaux et les bassins des mêmes tiles restent à terre.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fleuve {
    /// Eau que le chenal garde à toute heure (m) : aucune donnée ouverte ne la donne. Là où deux fleuves se recouvrent,
    /// la plus grande l'emporte.
    #[schemars(range(min = 0.1, max = 50.0))]
    pub profondeur: f64,
    /// Tiles où il passe, de l'embouchure au premier barrage ou au premier pont trop bas.
    pub tiles: Vec<Rectangle>,
}

impl Fleuve {
    /// Eau du chenal (cm).
    pub fn centimetres(&self) -> u16 {
        (self.profondeur * 100.0).round().clamp(0.0, f64::from(u16::MAX)) as u16
    }

    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        if !(1..=PROFONDEUR_FLEUVE_MAX).contains(&self.centimetres()) {
            erreurs.push(format!("profondeur : {} hors de [0.1, 50]", self.profondeur));
        }
        let total = verifier_rectangles("tiles", &self.tiles, erreurs);
        if self.tiles.is_empty() || total > MAX_TILES_ACTIVES {
            erreurs.push(format!("tiles : {total} tiles, hors de [1, {MAX_TILES_ACTIVES}]"));
        }
    }
}
