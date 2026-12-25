//! Arbres du catalogue (B-04, G-05) : les essences et ce qui les abat, ce qui pousse sur chaque classe de
//! végétation.

use beta1_common::catalogue::{Chute, Essence as Modele, SousEtage as JeunesArbres, TypeEssence};
use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Hauteur d'un arbre au plus (m).
const HAUTEUR_MAX: f64 = 100.0;

/// Essence d'arbre : ses modèles, et le souffle qui l'abat.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Essence {
    /// Modèles d'arbres qui la dessinent ; une seule essence par modèle.
    pub modele: ModeleArbre,
    /// Ce qui l'abat : `[essence.chute]` ; absent : elle plie sans tomber.
    pub chute: Option<ChuteArbre>,
}

/// Modèles d'arbres du jeu ; feuillus et conifères sont des arbres tropicaux en outre-mer.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModeleArbre {
    /// Chêne, hêtre, frêne, châtaignier, bouleau.
    Feuillu,
    /// Sapin, épicéa, pin.
    Conifere,
    /// Peuplier.
    Peuplier,
    /// Pommier, poirier, olivier.
    Fruitier,
    /// Arbuste de lande ou de haie.
    Buisson,
}

/// Ce qui abat une essence (G-05), et ce qu'elle barre une fois couchée (B-05).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChuteArbre {
    /// Surpressions de crête (psi) d'un souffle qui dure, où tombent 30 % et 90 % des arbres.
    pub seuils: [f64; 2],
    /// Temps de réponse de l'arbre (s) : un souffle qui ne dure pas plus doit être deux fois plus fort.
    #[schemars(range(min = 0.0, max = 10.0))]
    pub reponse: f64,
    /// Part de sa hauteur qui barre le passage, depuis le pied.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub encombrement: f64,
}

/// Peuplement : ce qui pousse sur une classe de végétation de l'occupation du sol, et à quelle densité.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Peuplement {
    /// Classe de végétation (libellé exact de l'occupation, `beta1_common::tile::codes::VEGETATION`).
    pub vegetation: String,
    /// Pas de la grille des grands arbres, en cases de 2 m.
    #[schemars(range(min = 1, max = 50))]
    pub pas: u8,
    /// Probabilité d'un grand arbre à chaque nœud de la grille.
    #[schemars(range(min = 0.001, max = 1.0))]
    pub densite: f64,
    /// Plantés en rangs (verger, peupleraie) ; sinon, par défaut, dispersés.
    #[serde(default)]
    pub rangs: bool,
    /// Jeunes arbres entre les grands : `[peuplement.sous_etage]` ; aucun par défaut.
    pub sous_etage: Option<SousEtage>,
    /// Essences, dont les parts font 1 : `[[peuplement.essences]]`.
    pub essences: Vec<EssencePeuplement>,
}

/// Jeunes arbres d'un peuplement.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SousEtage {
    /// Probabilité d'un jeune arbre par case de 2 m hors de la grille des grands.
    #[schemars(range(min = 0.001, max = 1.0))]
    pub densite: f64,
    /// Hauteur au moins (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_min: f64,
    /// Hauteur au plus (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_max: f64,
}

/// Une essence d'un peuplement.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EssencePeuplement {
    /// Identifiant de l'essence.
    pub essence: String,
    /// Part des arbres du peuplement.
    #[schemars(range(min = 0.001, max = 1.0))]
    pub part: f64,
    /// Hauteur au moins des grands arbres (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_min: f64,
    /// Hauteur au plus (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_max: f64,
}

/// Des hauteurs (m) dans les bornes, la première au plus la seconde.
fn verifier_hauteurs(champ: &str, [min, max]: [f64; 2], erreurs: &mut Vec<String>) {
    borne(&format!("{champ}hauteur_min"), min, 0.1, HAUTEUR_MAX, erreurs);
    borne(&format!("{champ}hauteur_max"), max, 0.1, HAUTEUR_MAX, erreurs);
    if min > max {
        erreurs.push(format!("{champ}hauteur_min = {min} au-dessus de {champ}hauteur_max = {max}"));
    }
}

impl ChuteArbre {
    fn compiler(&self) -> Chute {
        Chute {
            seuils: self.seuils.map(|x| x as f32),
            reponse: self.reponse as f32,
            encombrement: self.encombrement as f32,
        }
    }
}

impl Essence {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        let Some(c) = &self.chute else { return };
        borne("chute.seuils[0]", c.seuils[0], 0.1, 100.0, erreurs);
        borne("chute.seuils[1]", c.seuils[1], 0.1, 100.0, erreurs);
        borne("chute.reponse", c.reponse, 0.0, 10.0, erreurs);
        borne("chute.encombrement", c.encombrement, 0.0, 1.0, erreurs);
        if c.seuils[0] >= c.seuils[1] {
            erreurs.push("chute.seuils : le premier (30 % d'abattus) sous le second (90 %)".to_owned());
        } else if c.compiler().debut() <= 0.0 {
            erreurs.push("chute.seuils : trop écartés, des arbres tomberaient sans souffle".to_owned());
        }
    }

    /// Essence compilée.
    pub fn compiler(&self, id: &str) -> TypeEssence {
        let essence = match self.modele {
            ModeleArbre::Feuillu => Modele::Feuillu,
            ModeleArbre::Conifere => Modele::Conifere,
            ModeleArbre::Peuplier => Modele::Peuplier,
            ModeleArbre::Fruitier => Modele::Fruitier,
            ModeleArbre::Buisson => Modele::Buisson,
        };
        TypeEssence { id: id.to_owned(), essence, chute: self.chute.as_ref().map(ChuteArbre::compiler) }
    }
}

impl SousEtage {
    /// Jeunes arbres compilés.
    pub fn compiler(&self) -> JeunesArbres {
        JeunesArbres { densite: self.densite as f32, hauteurs: [self.hauteur_min, self.hauteur_max].map(|x| x as f32) }
    }
}

impl Peuplement {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("pas", f64::from(self.pas), 1.0, 50.0, erreurs);
        borne("densite", self.densite, 0.001, 1.0, erreurs);
        if let Some(s) = &self.sous_etage {
            borne("sous_etage.densite", s.densite, 0.001, 1.0, erreurs);
            verifier_hauteurs("sous_etage.", [s.hauteur_min, s.hauteur_max], erreurs);
        }
        for (k, e) in self.essences.iter().enumerate() {
            borne(&format!("essences[{k}].part"), e.part, 0.001, 1.0, erreurs);
            verifier_hauteurs(&format!("essences[{k}]."), [e.hauteur_min, e.hauteur_max], erreurs);
            if self.essences[..k].iter().any(|x| x.essence == e.essence) {
                erreurs.push(format!("essences[{k}] : « {} » en double", e.essence));
            }
        }
        let total: f64 = self.essences.iter().map(|e| e.part).sum();
        if (total - 1.0).abs() > 1e-4 {
            erreurs.push(format!("essences : leurs parts font {total}, pas 1"));
        }
        if self.classe().is_none() {
            erreurs.push(format!("vegetation « {} » : aucune classe de végétation de ce nom", self.vegetation));
        }
    }

    /// Classe de végétation (1 à 10) ; aucune si le libellé n'en est pas une.
    pub fn classe(&self) -> Option<u8> {
        super::combustibles::classe_de_vegetation(&self.vegetation)
    }
}
