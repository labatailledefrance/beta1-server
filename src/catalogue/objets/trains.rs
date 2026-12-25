//! Trains du catalogue (UNITS.md, véhicules lourds) : leurs voitures, leur marche, ce qu'ils portent, et la part des
//! gares où l'on en trouve un.

use beta1_common::catalogue::{LONGUEUR_VOITURE_MAX, MAX_VOITURES, TypeTrain, Voiture as VoitureCompilee};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{borne, verifier_modele, verifier_seuils};

/// Train (D-03) : du matériel électrique trouvé en gare, qui ne se recompose pas. Il roule d'une gare à l'autre tant
/// que les régions qu'il traverse ont du courant ; ni carburant, ni arme. Valeurs publiques approchées, à vérifier
/// (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Train {
    /// Vitesse (km/h).
    #[schemars(range(min = 1.0, max = 320.0))]
    pub vitesse: f64,
    /// Accélération et freinage (m/s²).
    #[schemars(range(min = 0.01, max = 3.0))]
    pub acceleration: f64,
    /// Ses voitures, de la tête à la queue, locomotive comprise.
    pub voitures: Vec<Voiture>,
    /// Personnes à bord au plus, conducteur compris.
    #[schemars(range(min = 1))]
    pub passagers: u16,
    /// Véhicules terrestres à bord au plus, sur ses wagons plats.
    #[serde(default)]
    pub vehicules: u16,
    /// Stocks qu'il porte au plus, d'une gare à l'autre (kg). Absent : aucun.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 10000000.0))]
    pub charge: f64,
    /// Portée du bruit de sa marche (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 50000.0))]
    pub portee_bruit: f64,
    /// Part des gares où il y en a un au départ ; celles de tous les trains font 1 au plus.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub part_des_gares: f64,
    /// Surpression de crête (psi) qui l'immobilise, puis le détruit (G-05).
    pub seuils: [f64; 2],
}

/// Voitures semblables à la suite, dans un train.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Voiture {
    /// Modèle 3D (nom dans `modeles/` de beta1-assets).
    pub modele: String,
    /// Longueur entre ses deux attelages (m).
    #[schemars(range(min = 1.0, max = 40.0))]
    pub longueur: f64,
    /// Combien à la suite.
    #[serde(default = "une")]
    #[schemars(range(min = 1, max = 32))]
    pub nombre: u8,
}

fn une() -> u8 {
    1
}

impl Train {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("vitesse", self.vitesse, 1.0, 320.0, erreurs);
        borne("acceleration", self.acceleration, 0.01, 3.0, erreurs);
        borne("charge", self.charge, 0.0, 1e7, erreurs);
        borne("portee_bruit", self.portee_bruit, 0.0, 50_000.0, erreurs);
        borne("part_des_gares", self.part_des_gares, 0.0, 1.0, erreurs);
        verifier_seuils(self.seuils, 1000.0, "immobilisé", erreurs);
        if self.seuils[0] == self.seuils[1] {
            erreurs.push("seuils : le premier plus petit que le second".to_owned());
        }
        if self.passagers == 0 {
            erreurs.push("passagers = 0 : au moins un, qui le conduit".to_owned());
        }
        let voitures: usize = self.voitures.iter().map(|v| usize::from(v.nombre)).sum();
        if !(1..=MAX_VOITURES).contains(&voitures) {
            erreurs.push(format!("voitures : {voitures} en tout, de 1 à {MAX_VOITURES}"));
        }
        for v in &self.voitures {
            borne("voitures.longueur", v.longueur, 1.0, f64::from(LONGUEUR_VOITURE_MAX), erreurs);
            verifier_modele(&Some(v.modele.clone()), erreurs);
        }
    }

    /// Type compilé.
    pub fn compiler(&self, id: &str) -> TypeTrain {
        let voiture = |v: &Voiture| VoitureCompilee { modele: v.modele.clone(), longueur: v.longueur as f32 };
        TypeTrain {
            id: id.to_owned(),
            vitesse: (self.vitesse / 3.6) as f32,
            acceleration: self.acceleration as f32,
            voitures: self
                .voitures
                .iter()
                .flat_map(|v| std::iter::repeat_n(voiture(v), usize::from(v.nombre)))
                .collect(),
            passagers: self.passagers,
            vehicules: self.vehicules,
            charge: self.charge as f32,
            portee_bruit: self.portee_bruit as f32,
            part_des_gares: self.part_des_gares as f32,
            seuils: self.seuils.map(|s| s as f32),
        }
    }
}
