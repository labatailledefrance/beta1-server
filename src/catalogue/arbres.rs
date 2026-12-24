//! Essences et peuplements compilés (B-04, G-05) : un modèle d'arbre par essence, un peuplement par
//! classe de végétation, et chaque peuplement renvoie à ses essences.

use std::collections::BTreeMap;

use beta1_common::catalogue::{PartEssence, TypeEssence, TypePeuplement};

use super::objets::{self, Objet};
use super::{Erreurs, Lu};

/// Essences et peuplements, par identifiant.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    erreurs: &mut Erreurs,
) -> (Vec<TypeEssence>, Vec<TypePeuplement>) {
    let mut essences: Vec<TypeEssence> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Essence(e) = &lu.objet else { continue };
        let t = e.compiler(id);
        match essences.iter().find(|x| x.essence == t.essence) {
            Some(x) => erreurs.ajouter(&lu.chemin, format!("modele : déjà celui de l'essence « {} »", x.id)),
            None => essences.push(t),
        }
    }
    let mut peuplements: Vec<TypePeuplement> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Peuplement(p) = &lu.objet else { continue };
        // Un libellé inconnu est déjà signalé par la vérification.
        let Some(vegetation) = p.classe() else { continue };
        if let Some(x) = peuplements.iter().find(|x| x.vegetation == vegetation) {
            let m = format!("vegetation « {} » : déjà dans le peuplement « {} »", p.vegetation, x.id);
            erreurs.ajouter(&lu.chemin, m);
            continue;
        }
        let mut parts = Vec::with_capacity(p.essences.len());
        for (k, e) in p.essences.iter().enumerate() {
            match essences.iter().find(|x| x.id == e.essence) {
                Some(x) => parts.push(PartEssence {
                    essence: x.essence,
                    part: e.part as f32,
                    hauteurs: [e.hauteur_min, e.hauteur_max].map(|h| h as f32),
                }),
                None => {
                    erreurs.ajouter(&lu.chemin, format!("essences[{k}] : aucune essence « {} »", e.essence));
                }
            }
        }
        peuplements.push(TypePeuplement {
            id: id.clone(),
            vegetation,
            pas: p.pas,
            densite: p.densite as f32,
            rangs: p.rangs,
            sous_etage: p.sous_etage.as_ref().map(objets::SousEtage::compiler),
            essences: parts,
        });
    }
    (essences, peuplements)
}
