//! Inventaire individuel d'un soldat (D-05) : `[unite.inventaire]`.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue as compile;

use super::borne;

/// Masse et volume que porte un contenant.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Contenance {
    /// Masse au plus (kg).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub masse: f64,
    /// Volume au plus (L).
    #[schemars(range(min = 0.1, max = 200.0))]
    pub volume: f64,
}

impl Contenance {
    fn verifier(&self, prefixe: &str, erreurs: &mut Vec<String>) {
        borne(&format!("{prefixe}.masse"), self.masse, 0.1, 100.0, erreurs);
        borne(&format!("{prefixe}.volume"), self.volume, 0.1, 200.0, erreurs);
    }

    fn compiler(&self) -> compile::Contenance {
        compile::Contenance { masse: self.masse as f32, volume: self.volume as f32 }
    }
}

/// Inventaire d'un fantassin : ce qu'il peut porter, et les provisions qu'il emporte au plein en
/// plus des munitions de ses armes. Le plein doit y tenir.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Inventaire {
    /// Ce qu'il porte sur lui (gilet, ceinturon, poches).
    pub porte: Contenance,
    /// Ce que son sac à dos y ajoute ; pas de sac par défaut.
    #[serde(default)]
    pub sac_a_dos: Option<Contenance>,
    /// Rations de combat.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub rations: f64,
    /// Eau potable (L).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub eau: f64,
    /// Médicaments (kg).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub medicaments: f64,
    /// Matériel médical (kg) : son pansement individuel, la trousse d'un infirmier.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub materiel_medical: f64,
    /// Batteries et piles de son optique de nuit (`vision_nocturne`) ou de ses drones (`reconnaissance`).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub piles: f64,
    /// Sacs mortuaires : un par corps ramassé (A-16).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub sacs_mortuaires: f64,
}

impl Inventaire {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        self.porte.verifier("inventaire.porte", erreurs);
        if let Some(s) = &self.sac_a_dos {
            s.verifier("inventaire.sac_a_dos", erreurs);
        }
        for (nom, v) in [
            ("rations", self.rations),
            ("eau", self.eau),
            ("medicaments", self.medicaments),
            ("materiel_medical", self.materiel_medical),
            ("piles", self.piles),
            ("sacs_mortuaires", self.sacs_mortuaires),
        ] {
            borne(&format!("inventaire.{nom}"), v, 0.0, 100.0, erreurs);
        }
        for (nom, v) in [("rations", self.rations), ("sacs_mortuaires", self.sacs_mortuaires)] {
            if v.fract() != 0.0 {
                erreurs.push(format!("inventaire.{nom} = {v} : un nombre entier"));
            }
        }
    }

    /// Inventaire compilé.
    pub fn compiler(&self) -> compile::Inventaire {
        compile::Inventaire {
            porte: self.porte.compiler(),
            sac: self.sac_a_dos.as_ref().map(Contenance::compiler),
            provisions: compile::Provisions {
                rations: self.rations as f32,
                eau: self.eau as f32,
                medicaments: self.medicaments as f32,
                materiel: self.materiel_medical as f32,
                piles: self.piles as f32,
                sacs: self.sacs_mortuaires as f32,
            },
        }
    }
}
