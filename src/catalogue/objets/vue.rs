//! Vue la nuit d'une unité, ou des tireurs d'un aéronef (A-11).

use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Vue la nuit, par temps clair, sans optique ; entre les deux, la lune.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VueDeNuit {
    /// Par nuit noire (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub noire: f64,
    /// Sous la pleine lune (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub pleine_lune: f64,
}

impl VueDeNuit {
    /// Vue compilée.
    pub fn compiler(&self) -> beta1_common::catalogue::VueDeNuit {
        beta1_common::catalogue::VueDeNuit { noire: self.noire as f32, pleine_lune: self.pleine_lune as f32 }
    }
}

/// Qui a une arme dit ce qu'il voit la nuit : une optique (`vision_nocturne`) ou des distances
/// (`vue_de_nuit`), jamais les deux.
pub(super) fn verifier(arme: bool, vision_nocturne: bool, vue: Option<VueDeNuit>, erreurs: &mut Vec<String>) {
    match vue {
        Some(_) if vision_nocturne => {
            erreurs.push("vision_nocturne et vue_de_nuit : l'une ou l'autre".to_owned());
        }
        None if arme && !vision_nocturne => {
            erreurs.push("une arme demande vision_nocturne = true, ou vue_de_nuit".to_owned());
        }
        _ => {}
    }
    if let Some(v) = vue {
        borne("vue_de_nuit.noire", v.noire, 1.0, 5000.0, erreurs);
        borne("vue_de_nuit.pleine_lune", v.pleine_lune, 1.0, 5000.0, erreurs);
        if v.pleine_lune < v.noire {
            erreurs.push("vue_de_nuit : pleine_lune inférieure à noire".to_owned());
        }
    }
}

/// Des `piles` vont avec l'optique ou les drones d'un soldat (`electrique`), et eux seuls : ceux d'un véhicule marchent sur
/// sa batterie.
pub(super) fn verifier_piles(electrique: bool, piles: f64, erreurs: &mut Vec<String>) {
    if electrique && piles <= 0.0 {
        erreurs.push(
            "vision_nocturne, reconnaissance : l'optique et les drones d'un soldat marchent sur ses piles (inventaire.piles)"
                .to_owned(),
        );
    }
    if !electrique && piles > 0.0 {
        erreurs
            .push("inventaire.piles : elles ne servent qu'à la vision_nocturne ou aux drones d'un soldat".to_owned());
    }
}
