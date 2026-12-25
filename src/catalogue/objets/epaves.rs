//! Épaves des routes (B-05, SYSTEMES.md, véhicules) : l'objet `epaves` du catalogue. Le serveur et le client les sèment
//! d'après lui, par le même calcul. Hypothèses, à régler en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdRessource, MAX_MODELES_EPAVE, ModeleEpave as Modele, ReglesEpaves};

use super::{borne, verifier_modele};

/// Règles des épaves : des véhicules civils abandonnés le long des routes. La plupart sont au bord et laissent
/// passer ; quelques-unes, en travers, coupent la route de tous tant que le génie ne les a pas dégagées.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Epaves {
    /// Écart entre deux places le long d'une route (m).
    #[schemars(range(min = 5.0, max = 10000.0))]
    pub ecart: f64,
    /// Part des places prises, par importance de la route (de 1, la plus grande, à 6 : BD TOPO).
    pub parts: [f64; 6],
    /// Part des épaves en travers de la chaussée, si elles sont assez longues pour la barrer ; les autres sont au bord.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub travers: f64,
    /// Pas sur une chaussée plus étroite (m).
    #[schemars(range(min = 0.0, max = 100.0))]
    pub largeur_min: f64,
    /// Libre de part et d'autre de l'axe devant une épave au bord (m).
    #[schemars(range(min = 0.0, max = 100.0))]
    pub libre: f64,
    /// Ce qu'une épave au bord prend d'une chaussée assez large (m).
    #[schemars(range(min = 0.0, max = 100.0))]
    pub empiete: f64,
    /// Coût d'une de ses cases dans le chemin des zombies, en cases de rue.
    pub cout: u16,
    /// Ce qu'elles donnent une fois dégagées, compté en pièces (identifiant d'un objet `ressource`).
    pub ressource: String,
    /// Modèles : `[[epaves.modeles]]`.
    pub modeles: Vec<ModeleEpave>,
}

/// Un modèle d'épave.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModeleEpave {
    /// Nom du modèle dans `modeles/epaves-projet.p24v` (beta1-assets).
    pub modele: String,
    /// Encombrement au sol (m), le long de la route.
    #[schemars(range(min = 0.5, max = 30.0))]
    pub longueur: f64,
    /// Encombrement au sol (m), en largeur : au plus sa longueur.
    #[schemars(range(min = 0.5, max = 30.0))]
    pub largeur: f64,
    /// Hauteur (m) : ce que les zombies ont à monter ; au-dessus de 1,8 m, elle coupe la vue.
    #[schemars(range(min = 0.1, max = 10.0))]
    pub hauteur: f64,
    /// Fréquence, relative à celle des autres modèles.
    #[schemars(range(min = 1))]
    pub poids: u16,
    /// Pièces qu'elle donne une fois dégagée.
    pub pieces: u8,
}

impl Epaves {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("ecart", self.ecart, 5.0, 10000.0, erreurs);
        for part in self.parts {
            borne("parts", part, 0.0, 1.0, erreurs);
        }
        borne("travers", self.travers, 0.0, 1.0, erreurs);
        for (champ, v) in [("largeur_min", self.largeur_min), ("libre", self.libre), ("empiete", self.empiete)] {
            borne(champ, v, 0.0, 100.0, erreurs);
        }
        if !(1..=MAX_MODELES_EPAVE).contains(&self.modeles.len()) {
            erreurs.push(format!("modeles : {}, de 1 à {MAX_MODELES_EPAVE}", self.modeles.len()));
        }
        for m in &self.modeles {
            verifier_modele(&Some(m.modele.clone()), erreurs);
            borne("modeles.longueur", m.longueur, 0.5, 30.0, erreurs);
            borne("modeles.largeur", m.largeur, 0.5, m.longueur.max(0.5), erreurs);
            borne("modeles.hauteur", m.hauteur, 0.1, 10.0, erreurs);
            if m.poids == 0 {
                erreurs.push(format!("modele « {} » : poids nul", m.modele));
            }
        }
    }

    /// Règles compilées ; `ressource` : celle qu'elles donnent.
    pub fn compiler(&self, ressource: IdRessource) -> ReglesEpaves {
        ReglesEpaves {
            ecart: self.ecart as f32,
            parts: self.parts.map(|p| p as f32),
            travers: self.travers as f32,
            largeur_min: self.largeur_min as f32,
            libre: self.libre as f32,
            empiete: self.empiete as f32,
            cout: self.cout,
            ressource,
            modeles: self.modeles.iter().map(ModeleEpave::compiler).collect(),
        }
    }
}

impl ModeleEpave {
    fn compiler(&self) -> Modele {
        Modele {
            modele: self.modele.clone(),
            longueur: self.longueur as f32,
            largeur: self.largeur as f32,
            hauteur: self.hauteur as f32,
            poids: self.poids,
            pieces: self.pieces,
        }
    }
}
