//! Installations électriques d'une base, telles qu'on les écrit (CONSTRUCTIONS.md, soutien ; G-04) : groupe électrogène,
//! éclairage de périmètre, point de traitement de l'eau. Une construction en est une au plus.

use beta1_common::catalogue::{Eclairage, Electrique, GroupeElectrogene, IdRessource, TraitementEau};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Construction, borne};

/// Ce qu'un groupe électrogène a de plus qu'une autre construction (G-04) : dans une région éteinte, il alimente les
/// installations qui l'entourent, et ne tourne que si l'une d'elles a besoin de lui.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GroupeBati {
    /// Carburant (identifiant d'un objet `ressource`), pris à un dépôt à moins de `portee_materiaux`.
    pub ressource: String,
    /// Ce qu'il en brûle par heure de marche.
    #[schemars(range(min = 0.01, max = 10000.0))]
    pub par_heure: f64,
    /// Rayon où il alimente les installations, depuis son centre (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub rayon: f64,
}

/// Ce qu'un éclairage de périmètre a de plus qu'une autre construction (A-11) : alimenté, il s'allume la nuit, et l'on
/// voit comme de jour ce qu'il éclaire.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EclairageBati {
    /// Rayon de ce qu'il éclaire, depuis son centre (m).
    #[schemars(range(min = 1.0, max = 1000.0))]
    pub rayon: f64,
    /// Distance d'où il attire les zombies, comme un bruit (m).
    #[schemars(range(min = 0.0, max = 10000.0))]
    pub attirance: f64,
}

/// Ce qu'un point de traitement de l'eau a de plus qu'une autre construction : alimenté, il fait de l'eau potable, qu'il
/// range dans son dépôt (`depot`).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EauBatie {
    /// Ce qu'il traite (identifiant d'un objet `ressource`), pris à un dépôt à moins de `portee_materiaux` là où sa pompe
    /// n'atteint pas l'eau douce.
    pub brute: String,
    /// Ce qu'il en fait (identifiant d'un objet `ressource`), litre pour litre.
    pub potable: String,
    /// Quantité traitée par heure de marche.
    #[schemars(range(min = 0.1, max = 1000000.0))]
    pub par_heure: f64,
    /// Portée de sa pompe, depuis son centre (m) : cours d'eau, étang ou lac.
    #[schemars(range(min = 0.0, max = 400.0))]
    pub portee: f64,
    /// Ce que ses cuves gardent de ce qu'il en fait : pleines, il s'arrête.
    #[schemars(range(min = 1.0, max = 10000000.0))]
    pub cuves: f64,
}

/// Contrôle les installations électriques de `c`.
pub(super) fn verifier(c: &Construction, erreurs: &mut Vec<String>) {
    if u8::from(c.groupe.is_some()) + u8::from(c.eclairage.is_some()) + u8::from(c.eau.is_some()) > 1 {
        erreurs.push("groupe, eclairage, eau : un seul des trois".to_owned());
    }
    if let Some(g) = &c.groupe {
        borne("groupe.par_heure", g.par_heure, 0.01, 10000.0, erreurs);
        borne("groupe.rayon", g.rayon, 1.0, 5000.0, erreurs);
    }
    if let Some(e) = &c.eclairage {
        borne("eclairage.rayon", e.rayon, 1.0, 1000.0, erreurs);
        borne("eclairage.attirance", e.attirance, 0.0, 10000.0, erreurs);
    }
    if let Some(e) = &c.eau {
        borne("eau.par_heure", e.par_heure, 0.1, 1_000_000.0, erreurs);
        borne("eau.portee", e.portee, 0.0, 400.0, erreurs);
        borne("eau.cuves", e.cuves, 1.0, 10_000_000.0, erreurs);
        if e.brute == e.potable {
            erreurs.push(format!("eau : il traite et rend « {} »", e.brute));
        }
        if c.depot.is_none() {
            erreurs.push("eau : il lui faut un `depot`, où il range ce qu'il produit".to_owned());
        }
    }
}

/// L'installation compilée ; `resoudre` : l'indice d'une ressource que nomme ce champ, `None` si elle n'existe pas.
/// `None` : l'une des ressources manque ; `Some(None)` : ce n'est pas une installation électrique.
pub fn compiler(
    c: &Construction,
    mut resoudre: impl FnMut(&str, &str) -> Option<IdRessource>,
) -> Option<Option<Electrique>> {
    if let Some(g) = &c.groupe {
        let ressource = resoudre("groupe.ressource", &g.ressource)?;
        let (par_heure, rayon) = (g.par_heure as f32, g.rayon as f32);
        return Some(Some(Electrique::Groupe(GroupeElectrogene { ressource, par_heure, rayon })));
    }
    if let Some(e) = &c.eclairage {
        return Some(Some(Electrique::Eclairage(Eclairage { rayon: e.rayon as f32, attirance: e.attirance as f32 })));
    }
    let Some(e) = &c.eau else { return Some(None) };
    let (brute, potable) = (resoudre("eau.brute", &e.brute)?, resoudre("eau.potable", &e.potable)?);
    let (par_heure, portee, cuves) = (e.par_heure as f32, e.portee as f32, e.cuves as f32);
    Some(Some(Electrique::Eau(TraitementEau { brute, potable, par_heure, portee, cuves })))
}
