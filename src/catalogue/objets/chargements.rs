//! Chargements d'un aéronef (D-05, A-06) : des bombes, ou la place laissée aux passagers et au fret.

use beta1_common::catalogue::{MAX_CHARGEMENTS, identifiant_valide};
use schemars::JsonSchema;
use serde::Deserialize;

/// Un chargement d'un aéronef (preset) : des bombes d'un seul type. Sans bombe, la soute est aux passagers et au fret :
/// un aéronef qui a un tel chargement ne transporte qu'avec lui.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Chargement {
    /// Identifiant, unique dans l'aéronef (clé de traduction `chargement-<id>`).
    pub id: String,
    /// Bombe ou missile (identifiant d'un objet `bombe`, pas balistique) ; absente : rien, il transporte.
    #[serde(default)]
    pub bombe: Option<String>,
    /// Nombre de bombes ; 0 (par défaut) sans bombe.
    #[serde(default)]
    #[schemars(range(min = 0, max = 64))]
    pub nombre: u16,
}

impl Chargement {
    /// Contrôle les chargements d'un aéronef ; `transport` : il a des places ou du fret.
    pub(super) fn verifier(chargements: &[Chargement], transport: bool, erreurs: &mut Vec<String>) {
        if chargements.len() > MAX_CHARGEMENTS {
            erreurs.push(format!("{} chargements : 8 au plus", chargements.len()));
        }
        for (k, c) in chargements.iter().enumerate() {
            let bornes = if c.bombe.is_some() { 1..=64 } else { 0..=0 };
            if !bornes.contains(&c.nombre) {
                let (min, max) = (bornes.start(), bornes.end());
                erreurs.push(format!("chargements[{k}].nombre = {} hors des bornes [{min}, {max}]", c.nombre));
            }
            if !identifiant_valide(&c.id) {
                erreurs.push(format!("chargements[{k}].id « {} » : identifiant invalide", c.id));
            }
            if chargements[..k].iter().any(|x| x.id == c.id) {
                erreurs.push(format!("chargements[{k}].id « {} » en double", c.id));
            }
        }
        match chargements.iter().filter(|c| c.bombe.is_none()).count() {
            0 => {}
            1 if transport => {}
            1 => erreurs.push("chargements : un chargement sans bombe demande des places ou du fret".to_owned()),
            n => erreurs.push(format!("chargements : {n} sans bombe, un seul au plus")),
        }
    }
}
