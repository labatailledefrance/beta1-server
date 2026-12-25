//! Types de lieux (LOCATIONS) : compile les objets `lieu`, qui renvoient aux unités, aux régiments, aux
//! ressources et aux recettes de la production (A-09), les objets `recette`, compilés ici aussi.

use std::collections::BTreeMap;

use beta1_common::catalogue::{IdRecette, Recette, Regiment, TypeLieu, TypeRessource, TypeUnite};

use super::objets::{Objet, Renvois};
use super::scenario::quantites;
use super::{Erreurs, Lu, id_regiment, id_ressource, types_unites};

/// Les recettes, par identifiant croissant.
fn recettes(
    objets: &BTreeMap<(&'static str, String), Lu>,
    ressources: &[TypeRessource],
    erreurs: &mut Erreurs,
) -> Vec<Recette> {
    let mut v = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Recette(r) = &lu.objet else { continue };
        let ou = (ressources, lu.chemin.as_path());
        v.push(Recette {
            id: id.clone(),
            intrants: quantites(ou, &r.intrants, "intrants", erreurs),
            produits: quantites(ou, &r.produits, "produits", erreurs),
            duree: (r.duree * 60.0) as f32,
        });
    }
    v
}

/// Les recettes et les types de lieux, par identifiant croissant. Une formation qui s'instruit demande un camp
/// d'entraînement.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (unites, regiments, ressources): (&[TypeUnite], &[Regiment], &[TypeRessource]),
    erreurs: &mut Erreurs,
) -> (Vec<Recette>, Vec<TypeLieu>) {
    let recettes = recettes(objets, ressources, erreurs);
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
        let mut faites = Vec::with_capacity(l.recettes.len());
        for nom in &l.recettes {
            match recettes.binary_search_by(|r| r.id.as_str().cmp(nom)) {
                Ok(k) => faites.push(IdRecette(k as u16)),
                Err(_) => erreurs.ajouter(&lu.chemin, format!("recettes : aucune recette « {nom} »")),
            }
        }
        faites.sort_unstable();
        faites.dedup();
        let arrivages = l.arrivages.as_ref().map(|a| &a.stocks);
        let ou = (ressources, lu.chemin.as_path());
        let arrivages = arrivages.map(|x| quantites(ou, x, "arrivages.stocks", erreurs)).unwrap_or_default();
        let mut carburant = |nom: Option<&String>, champ: &str| {
            nom.and_then(|n| id_ressource(ressources, n, champ, &lu.chemin, erreurs))
        };
        let renvois = Renvois {
            unites: gardes,
            regiments: seuls,
            redemarrage: carburant(l.redemarrage.as_ref().map(|x| &x.ressource), "redemarrage.ressource"),
            groupes: carburant(l.groupes.as_ref().map(|x| &x.ressource), "groupes.ressource"),
            recettes: faites,
            arrivages,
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
    (recettes, types)
}
