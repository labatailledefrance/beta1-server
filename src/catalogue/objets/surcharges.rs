//! Bâtiments retouchés (B-02, F-03, G-06) : ceux de la BD TOPO qu'un mod ou un scénario supprime ou endommage,
//! ceux qu'il ajoute.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{MAX_AJOUTS, MAX_ETENDUE, MAX_SOMMETS};
use beta1_common::tile::codes::{BUILDING_NATURES, USAGES};

use super::{ZoneProjection, borne, hors_zone};

/// Ce qui change aux bâtiments. Dans un objet, pour tous les scénarios (les monuments) ; dans un scénario, pour lui
/// seul (ses bâtiments, les dégâts de départ).
#[derive(Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Batiments {
    /// Bâtiments supprimés.
    #[serde(default)]
    pub supprimes: Vec<BatimentDesigne>,
    /// Bâtiments ajoutés.
    #[serde(default)]
    pub ajoutes: Vec<BatimentAjoute>,
    /// Bâtiments endommagés au départ.
    #[serde(default)]
    pub endommages: Vec<BatimentEndommage>,
}

/// Un bâtiment de la BD TOPO.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BatimentDesigne {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse du bâtiment dans la projection de la zone (m vers l'est) : elle dit sa tile.
    pub x: f64,
    /// Ordonnée du bâtiment (m vers le nord).
    pub y: f64,
    /// Les chiffres de son identifiant dans la BD TOPO (`cleabs`).
    pub batiment: u64,
}

/// Un bâtiment de la BD TOPO, endommagé au départ.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BatimentEndommage {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse du bâtiment dans la projection de la zone (m vers l'est) : elle dit sa tile.
    pub x: f64,
    /// Ordonnée du bâtiment (m vers le nord).
    pub y: f64,
    /// Les chiffres de son identifiant dans la BD TOPO (`cleabs`).
    pub batiment: u64,
    /// Part de sa barre de vie déjà perdue, jusqu'à 1 : vitres soufflées dès un quart, toit arraché à la moitié,
    /// effondré à 1.
    #[schemars(range(min = 0.01, max = 1.0))]
    pub degats: f64,
}

/// Un bâtiment que la BD TOPO n'a pas : une emprise de `longueur` sur `largeur`, ou un `contour`.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BatimentAjoute {
    /// Latitude de son centre (WGS84, degrés).
    #[schemars(range(min = -90.0, max = 90.0))]
    pub latitude: f64,
    /// Longitude de son centre (WGS84, degrés).
    #[schemars(range(min = -180.0, max = 180.0))]
    pub longitude: f64,
    /// Cap de sa façade : en degrés depuis le nord géographique, sens horaire.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Longueur (m), dans le sens du cap ; avec `largeur`.
    #[serde(default)]
    #[schemars(range(min = 1.0, max = 400.0))]
    pub longueur: Option<f64>,
    /// Largeur (m), en travers du cap ; avec `longueur`.
    #[serde(default)]
    #[schemars(range(min = 1.0, max = 400.0))]
    pub largeur: Option<f64>,
    /// Contour, à la place de `longueur` et `largeur` : ses sommets, en m depuis le centre, [à droite du cap,
    /// devant].
    #[serde(default)]
    #[schemars(length(max = 64))]
    pub contour: Vec<[f64; 2]>,
    /// Côté de la porte : celui qui part de ce sommet du contour (0 : le premier) ; sans contour, 0 est la façade,
    /// puis viennent la gauche, l'arrière et la droite.
    #[serde(default)]
    pub porte: u8,
    /// Hauteur des murs (m).
    #[schemars(range(min = 1.0, max = 300.0))]
    pub hauteur: f64,
    /// Hauteur du toit (m) ; 0 : toit plat.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub toit: f64,
    /// Étages.
    #[serde(default = "un")]
    #[schemars(range(min = 1, max = 100))]
    pub etages: u8,
    /// Logements.
    #[serde(default)]
    pub logements: u16,
    /// Nature, au sens de la BD TOPO (« Indifférenciée », « Eglise », « Fort, blockhaus, casemate »…).
    #[serde(default = "indifferenciee")]
    pub nature: String,
    /// Usage, au sens de la BD TOPO (« Résidentiel », « Industriel », « Indifférencié »…).
    #[serde(default = "indifferencie")]
    pub usage: String,
    /// Construction légère (abri, hangar ouvert) : on n'y entre pas.
    #[serde(default)]
    pub leger: bool,
    /// Part de sa barre de vie déjà perdue, de 0 à 1 (effondré).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub degats: f64,
}

fn un() -> u8 {
    1
}

fn indifferenciee() -> String {
    "Indifférenciée".into()
}

fn indifferencie() -> String {
    "Indifférencié".into()
}

impl BatimentAjoute {
    /// Ses sommets, en m depuis le centre, [à droite du cap, devant].
    pub fn sommets(&self) -> Vec<[f64; 2]> {
        match (self.longueur, self.largeur) {
            (Some(l), Some(t)) => {
                let (l, t) = (l / 2.0, t / 2.0);
                vec![[t, l], [-t, l], [-t, -l], [t, -l]]
            }
            _ => self.contour.clone(),
        }
    }

    fn verifier(&self, ou: &str, erreurs: &mut Vec<String>) {
        borne(&format!("{ou}.latitude"), self.latitude, -90.0, 90.0, erreurs);
        borne(&format!("{ou}.longitude"), self.longitude, -180.0, 180.0, erreurs);
        borne(&format!("{ou}.cap"), self.cap, 0.0, 360.0, erreurs);
        borne(&format!("{ou}.hauteur"), self.hauteur, 1.0, 300.0, erreurs);
        borne(&format!("{ou}.toit"), self.toit, 0.0, 100.0, erreurs);
        borne(&format!("{ou}.etages"), f64::from(self.etages), 1.0, 100.0, erreurs);
        borne(&format!("{ou}.degats"), self.degats, 0.0, 1.0, erreurs);
        for (nom, cote) in [("longueur", self.longueur), ("largeur", self.largeur)] {
            borne(&format!("{ou}.{nom}"), cote.unwrap_or(1.0), 1.0, MAX_ETENDUE, erreurs);
        }
        let rectangle = self.longueur.is_some() && self.largeur.is_some();
        if (self.longueur.is_some() != self.largeur.is_some()) || rectangle != self.contour.is_empty() {
            erreurs.push(format!("{ou} : « longueur » et « largeur », ou « contour »"));
        }
        if self.contour.len() > MAX_SOMMETS {
            erreurs.push(format!("{ou}.contour : plus de {MAX_SOMMETS} sommets"));
        }
        if usize::from(self.porte) >= self.sommets().len() {
            erreurs.push(format!("{ou}.porte = {} : pas de côté de ce rang", self.porte));
        }
        for (champ, v, connus) in [("nature", &self.nature, BUILDING_NATURES), ("usage", &self.usage, USAGES)] {
            if !connus.contains(&v.as_str()) {
                erreurs.push(format!("{ou}.{champ} « {v} » : aucune de {connus:?}"));
            }
        }
    }
}

impl Batiments {
    /// Vérifie les bornes ; `ou` : ce qui précède le nom du champ dans un message.
    pub(super) fn verifier(&self, ou: &str, erreurs: &mut Vec<String>) {
        let designes = self.supprimes.iter().enumerate().map(|(k, b)| (format!("{ou}supprimes[{k}]"), b.x, b.y));
        let endommages = self.endommages.iter().enumerate().map(|(k, b)| (format!("{ou}endommages[{k}]"), b.x, b.y));
        for (champ, x, y) in designes.chain(endommages) {
            if hors_zone(x, y) {
                erreurs.push(format!("{champ} : position hors de la zone"));
            }
        }
        for (k, b) in self.endommages.iter().enumerate() {
            borne(&format!("{ou}endommages[{k}].degats"), b.degats, 0.01, 1.0, erreurs);
        }
        if self.ajoutes.len() > MAX_AJOUTS {
            erreurs.push(format!("{ou}ajoutes : plus de {MAX_AJOUTS} bâtiments"));
        }
        for (k, b) in self.ajoutes.iter().enumerate() {
            b.verifier(&format!("{ou}ajoutes[{k}]"), erreurs);
        }
    }
}
