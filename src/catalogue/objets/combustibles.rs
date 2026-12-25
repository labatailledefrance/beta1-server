//! Combustibles du catalogue (A-06, G-05) : comment brûle chaque classe de végétation.

use beta1_common::catalogue::TypeCombustible;
use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Combustible : une classe de végétation de l'occupation du sol et comment elle brûle.
/// Ordres de grandeur des feux de forêt réels, à vérifier ; à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Combustible {
    /// Classe de végétation (libellé exact de l'occupation, `beta1_common::tile::codes::VEGETATION`).
    pub vegetation: String,
    /// Vitesse de propagation sans vent, végétation sèche (m/min).
    #[schemars(range(min = 0.01, max = 1000.0))]
    pub vitesse: f64,
    /// Durée de combustion d'une case de 2 m (min).
    #[schemars(range(min = 0.05, max = 600.0))]
    pub duree: f64,
    /// Effet du vent (par m/s) : vitesse × exp(facteur × vent dans le sens du feu).
    #[schemars(range(min = 0.0, max = 2.0))]
    pub facteur_vent: f64,
    /// Humidité de l'air (%) à partir de laquelle le feu ne se propage plus.
    #[schemars(range(min = 0.0, max = 100.0))]
    pub humidite_extinction: f64,
    /// Seuil médian d'allumage par l'éclair d'une explosion nucléaire, air sec (cal/cm²) : à
    /// 100 kt et à 300 kt (Glasstone et Dolan, table 7.40), interpolé entre les deux (G-05).
    pub seuils_allumage: [f64; 2],
}

/// Classe de végétation (1 à 10) d'un libellé de l'occupation du sol.
pub(super) fn classe_de_vegetation(libelle: &str) -> Option<u8> {
    let k = beta1_common::tile::codes::VEGETATION.iter().position(|v| *v == libelle)?;
    (k > 0).then_some(k as u8)
}

impl Combustible {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("seuils_allumage[0]", self.seuils_allumage[0], 0.1, 100.0, erreurs);
        borne("seuils_allumage[1]", self.seuils_allumage[1], 0.1, 100.0, erreurs);
        borne("vitesse", self.vitesse, 0.01, 1000.0, erreurs);
        borne("duree", self.duree, 0.05, 600.0, erreurs);
        borne("facteur_vent", self.facteur_vent, 0.0, 2.0, erreurs);
        borne("humidite_extinction", self.humidite_extinction, 0.0, 100.0, erreurs);
        if self.classe().is_none() {
            erreurs.push(format!("vegetation « {} » : aucune classe de végétation de ce nom", self.vegetation));
        }
    }

    /// Classe de végétation (1 à 10) ; aucune si le libellé n'en est pas une.
    pub fn classe(&self) -> Option<u8> {
        classe_de_vegetation(&self.vegetation)
    }

    /// Combustible compilé, de classe `vegetation`.
    pub fn compiler(&self, id: &str, vegetation: u8) -> TypeCombustible {
        TypeCombustible {
            id: id.to_owned(),
            vegetation,
            vitesse: (self.vitesse / 60.0) as f32,
            duree: (self.duree * 60.0) as f32,
            facteur_vent: self.facteur_vent as f32,
            humidite_extinction: self.humidite_extinction as f32,
            seuils_allumage: self.seuils_allumage.map(|x| x as f32),
        }
    }
}
