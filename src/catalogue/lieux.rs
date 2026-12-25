//! Types de lieux (LOCATIONS) : compile les objets `lieu`, qui renvoient aux unités et aux régiments.

use std::collections::BTreeMap;

use beta1_common::catalogue::{Regiment, TypeLieu, TypeUnite};

use super::objets::Objet;
use super::{Erreurs, Lu, id_regiment, types_unites};

/// Les types de lieux, par identifiant croissant. Une formation qui s'instruit demande un camp d'entraînement.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (unites, regiments): (&[TypeUnite], &[Regiment]),
    erreurs: &mut Erreurs,
) -> Vec<TypeLieu> {
    let mut types: Vec<TypeLieu> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Lieu(l) = &lu.objet else { continue };
        let gardes = types_unites(unites, &l.unites, "unites", &lu.chemin, erreurs);
        if gardes.iter().any(|u| unites[usize::from(u.0)].vehicule.is_some()) {
            erreurs.ajouter(&lu.chemin, "unites : des unités à pied seulement");
        }
        let mut seuls: Vec<_> =
            l.regiments.iter().filter_map(|r| id_regiment(regiments, r, "regiments", &lu.chemin, erreurs)).collect();
        seuls.sort_unstable();
        seuls.dedup();
        let Some(t) = l.compiler(id, gardes, seuls) else { continue };
        if t.noms.is_empty() && types.iter().any(|x| x.categorie == t.categorie && x.noms.is_empty()) {
            erreurs.ajouter(&lu.chemin, "noms : un autre type prend déjà tous les lieux de cette catégorie");
        }
        types.push(t);
    }
    if !types.iter().any(|t| t.instruction) {
        let instruites =
            objets.values().filter(|lu| matches!(&lu.objet, Objet::Formation(f) if f.instruction.is_some()));
        for lu in instruites {
            erreurs.ajouter(&lu.chemin, "instruction : aucun type de lieu n'est un camp d'entraînement");
        }
    }
    types
}
