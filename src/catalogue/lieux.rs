//! Types de lieux (LOCATIONS) : compile les objets `lieu`, qui renvoient aux unités, aux régiments et aux
//! ressources.

use std::collections::BTreeMap;

use beta1_common::catalogue::{Regiment, TypeLieu, TypeRessource, TypeUnite};

use super::objets::{Objet, Renvois};
use super::{Erreurs, Lu, id_regiment, id_ressource, types_unites};

/// Les types de lieux, par identifiant croissant. Une formation qui s'instruit demande un camp d'entraînement.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (unites, regiments, ressources): (&[TypeUnite], &[Regiment], &[TypeRessource]),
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
        let mut carburant = |nom: Option<&String>, champ: &str| {
            nom.and_then(|n| id_ressource(ressources, n, champ, &lu.chemin, erreurs))
        };
        let renvois = Renvois {
            unites: gardes,
            regiments: seuls,
            redemarrage: carburant(l.redemarrage.as_ref().map(|x| &x.ressource), "redemarrage.ressource"),
            groupes: carburant(l.groupes.as_ref().map(|x| &x.ressource), "groupes.ressource"),
        };
        let Some(t) = l.compiler(id, renvois) else { continue };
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
