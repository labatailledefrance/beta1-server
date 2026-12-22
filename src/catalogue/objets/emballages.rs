//! Emballages du catalogue (A-09, D-05) : caisses, palettes et conteneurs.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdRessource, TypeConteneur, TypeEmballage};

use super::borne;

/// Un genre de colis : ce qu'il contient au plus, et ce qu'y gagne la manutention.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Emballage {
    /// Masse au plus d'un colis (kg).
    #[schemars(range(min = 1.0, max = 100000.0))]
    pub masse: f64,
    /// Volume au plus d'un colis (L).
    #[schemars(range(min = 1.0, max = 100000.0))]
    pub volume: f64,
    /// Contenant vide pris par colis à l'emballage et rendu au déballage (identifiant d'un objet
    /// `ressource`) ; aucun par défaut.
    #[serde(default)]
    pub contenant: Option<String>,
    /// Le chargement et le déchargement vont tant de fois plus vite qu'en vrac.
    #[schemars(range(min = 1.0, max = 100.0))]
    pub rapidite: f64,
    /// Débit de l'emballage et du déballage (t/min).
    #[schemars(range(min = 0.01, max = 1000.0))]
    pub debit: f64,
}

impl Emballage {
    fn verifier(&self, prefixe: &str, erreurs: &mut Vec<String>) {
        borne(&format!("{prefixe}.masse"), self.masse, 1.0, 100000.0, erreurs);
        borne(&format!("{prefixe}.volume"), self.volume, 1.0, 100000.0, erreurs);
        borne(&format!("{prefixe}.rapidite"), self.rapidite, 1.0, 100.0, erreurs);
        borne(&format!("{prefixe}.debit"), self.debit, 0.01, 1000.0, erreurs);
    }

    /// Genre de colis compilé : kg, L et kg/s.
    pub fn compiler(&self, contenant: Option<IdRessource>) -> TypeEmballage {
        TypeEmballage {
            masse: self.masse as f32,
            volume: self.volume as f32,
            contenant,
            rapidite: self.rapidite as f32,
            debit: (self.debit * 1000.0 / 60.0) as f32,
        }
    }
}

/// Le conteneur : ce qu'il contient au plus, en palettes de plusieurs ressources.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Conteneur {
    /// Masse au plus de ce qu'il contient (kg).
    #[schemars(range(min = 1.0, max = 100000.0))]
    pub masse: f64,
    /// Volume au plus de ce qu'il contient (L).
    #[schemars(range(min = 1.0, max = 100000.0))]
    pub volume: f64,
    /// Conteneur vide (identifiant d'un objet `ressource`), pris pour en remplir un et rendu une
    /// fois ouvert : sa tare et son encombrement sont ceux de cette ressource.
    pub vide: String,
    /// Débit des palettes qu'on y met ou qu'on en sort (t/min).
    #[schemars(range(min = 0.01, max = 1000.0))]
    pub debit: f64,
}

impl Conteneur {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("conteneur.masse", self.masse, 1.0, 100000.0, erreurs);
        borne("conteneur.volume", self.volume, 1.0, 100000.0, erreurs);
        borne("conteneur.debit", self.debit, 0.01, 1000.0, erreurs);
    }

    /// Conteneur compilé : kg, L et kg/s.
    pub fn compiler(&self, vide: IdRessource) -> TypeConteneur {
        TypeConteneur {
            masse: self.masse as f32,
            volume: self.volume as f32,
            vide,
            debit: (self.debit * 1000.0 / 60.0) as f32,
        }
    }
}

/// Emballages (D-05) : un objet `emballages` au plus dans le catalogue. Hypothèses, à régler en
/// tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Emballages {
    /// Caisse, maniée à la main : `[emballages.caisse]`.
    pub caisse: Emballage,
    /// Palette, à déballer avant de distribuer : `[emballages.palette]`.
    pub palette: Emballage,
    /// Conteneur, qui ne prend que des palettes : `[emballages.conteneur]` ; aucun par défaut.
    #[serde(default)]
    pub conteneur: Option<Conteneur>,
}

impl Emballages {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        self.caisse.verifier("caisse", erreurs);
        self.palette.verifier("palette", erreurs);
        if let Some(x) = &self.conteneur {
            x.verifier(erreurs);
        }
    }
}
