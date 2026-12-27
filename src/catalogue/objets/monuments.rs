//! Monuments du catalogue (B-02, E-01) : le modèle qui remplace, à l'écran, les bâtiments que le client bâtirait lui-même
//! depuis la BD TOPO. De l'affichage : hors du hash d'état.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::monuments::{self as compile, BATIMENTS_MAX};

use super::{ZoneProjection, borne, verifier_modele};

/// Plus grande coordonnée de sa position (m).
const COORDONNEE: f64 = 2.0e7;
/// Plus haute altitude (m), et plus basse sous le niveau de la mer.
const ALTITUDE: f64 = 10_000.0;

/// Monument : un modèle fidèle à la place des bâtiments générés. L'emprise, la porte, la capacité et la barre de vie
/// restent celles de ses bâtiments.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Monument {
    /// Modèle 3D, au format des véhicules : origine au sol, +X devant, +Y à gauche.
    pub modele: String,
    /// Bâtiments de la BD TOPO qu'il habille : on ne les dessine pas. Le premier est le principal : le monument tombe avec
    /// lui.
    pub batiments: Vec<u64>,
    /// Zone de projection de sa position.
    pub zone: ZoneProjection,
    /// Où est l'origine du modèle : [x, y, altitude] (m).
    pub position: [f64; 3],
    /// Où regarde son devant : degrés, 0 au nord de la projection, dans le sens horaire ; au dixième.
    pub cap: f64,
    /// Il se voit jusqu'à l'horizon ; sinon, aussi loin que les autres bâtiments.
    #[serde(default)]
    pub loin: bool,
}

impl Monument {
    /// Bornes de chaque champ, aucun bâtiment en double.
    pub fn verifier(&self, erreurs: &mut Vec<String>) {
        verifier_modele(&Some(self.modele.clone()), erreurs);
        borne("batiments (nombre)", self.batiments.len() as f64, 1.0, BATIMENTS_MAX as f64, erreurs);
        let mut tries = self.batiments.clone();
        tries.sort_unstable();
        for w in tries.windows(2).filter(|w| w[0] == w[1]) {
            erreurs.push(format!("batiments : {} en double", w[0]));
        }
        let [x, y, z] = self.position;
        borne("position", x, -COORDONNEE, COORDONNEE, erreurs);
        borne("position", y, -COORDONNEE, COORDONNEE, erreurs);
        borne("position (altitude)", z, -ALTITUDE, ALTITUDE, erreurs);
        borne("cap", self.cap, 0.0, 359.9, erreurs);
    }

    /// Monument de l'affichage, en centimètres et en dixièmes de degré.
    pub fn compiler(&self, id: &str) -> compile::Monument {
        let mut batiments = self.batiments.clone();
        if let Some(autres) = batiments.get_mut(1..) {
            autres.sort_unstable();
        }
        compile::Monument {
            id: id.to_owned(),
            modele: self.modele.clone(),
            batiments,
            zone: self.zone.indice(),
            position: self.position.map(|v| (v * 100.0).round() as i32),
            cap: (self.cap * 10.0).round() as u16,
            loin: self.loin,
        }
    }
}
