//! Types de lieux (LOCATIONS) : compile les objets `lieu`, qui renvoient aux unités, aux régiments, aux
//! ressources, aux recettes de la production (A-09) et aux métiers des colons (A-15) : les objets `recette` et `metier`,
//! compilés ici aussi.

use std::collections::BTreeMap;

use std::path::Path;

use beta1_common::catalogue::{
    Engin, EnginNeuf, IdAeronef, IdMetier, IdNavire, IdRecette, IdUnite, Metier, Recette, Regiment, TypeAeronef,
    TypeLieu, TypeNavire, TypeRessource, TypeUnite,
};

use super::categories::Categories;
use super::objets::{self, Objet, Renvois};
use super::scenario::quantites;
use super::{Erreurs, Lu, id_regiment, id_ressource, types_unites};

/// Ce qu'une usine peut monter : les véhicules, les aéronefs et les navires du catalogue.
pub(super) type Engins<'a> = (&'a [TypeUnite], &'a [TypeAeronef], &'a [TypeNavire]);

/// L'engin d'une recette ; `None` s'il n'existe pas, ou si c'est une personne : signalé.
fn engin(
    e: &objets::EnginNeuf,
    (unites, aeronefs, navires): Engins<'_>,
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<EnginNeuf> {
    let rang = |x: Result<usize, usize>| x.ok().map(|k| k as u16);
    let (quoi, nom) = match (&e.unite, &e.aeronef, &e.navire) {
        (Some(n), None, None) => {
            let k = rang(unites.binary_search_by(|t| t.id.as_str().cmp(n)));
            (k.filter(|&k| unites[usize::from(k)].vehicule.is_some()).map(|k| Engin::Unite(IdUnite(k))), n)
        }
        (None, Some(n), None) => {
            (rang(aeronefs.binary_search_by(|t| t.id.as_str().cmp(n))).map(|k| Engin::Aeronef(IdAeronef(k))), n)
        }
        (None, None, Some(n)) => {
            (rang(navires.binary_search_by(|t| t.id.as_str().cmp(n))).map(|k| Engin::Navire(IdNavire(k))), n)
        }
        // Déjà signalé par la vérification.
        _ => return None,
    };
    if quoi.is_none() {
        erreurs.ajouter(chemin, format!("engin : aucun véhicule, aéronef ou navire « {nom} »"));
    }
    Some(EnginNeuf { quoi: quoi?, equipage: e.equipage, portee: e.portee as f32 })
}

/// Les recettes, par identifiant croissant.
fn recettes(
    objets: &BTreeMap<(&'static str, String), Lu>,
    ressources: &[TypeRessource],
    engins: Engins<'_>,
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
            engin: r.engin.as_ref().and_then(|e| engin(e, engins, &lu.chemin, erreurs)),
            duree: (r.duree * 60.0) as f32,
        });
    }
    v
}

/// Les métiers, par identifiant croissant : ensemble, ils ne dépassent pas le nombre des colons.
fn metiers(objets: &BTreeMap<(&'static str, String), Lu>, erreurs: &mut Erreurs) -> Vec<Metier> {
    let mut v: Vec<Metier> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Metier(m) = &lu.objet else { continue };
        v.push(Metier { id: id.clone(), part: m.part as f32 });
        if v.iter().map(|m| m.part).sum::<f32>() > 1.0 {
            erreurs.ajouter(&lu.chemin, "part : les métiers dépassent ensemble le nombre des colons");
        }
    }
    v
}

/// Ce que donnent les objets de la production et des lieux.
pub(super) struct Lieux {
    pub(super) recettes: Vec<Recette>,
    pub(super) metiers: Vec<Metier>,
    pub(super) types: Vec<TypeLieu>,
}

/// Les recettes, les métiers et les types de lieux, par identifiant croissant. Une formation qui s'instruit demande un camp
/// d'entraînement.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (categories, regiments, ressources): (&Categories, &[Regiment], &[TypeRessource]),
    engins: Engins<'_>,
    erreurs: &mut Erreurs,
) -> Lieux {
    let unites = engins.0;
    let recettes = recettes(objets, ressources, engins, erreurs);
    let metiers = metiers(objets, erreurs);
    let mut types: Vec<TypeLieu> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Lieu(l) = &lu.objet else { continue };
        let categorie = categories.code(&l.categorie, "categorie", &lu.chemin, erreurs);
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
        let metier = l.emploi.as_ref().and_then(|e| {
            let k = metiers.binary_search_by(|m| m.id.as_str().cmp(&e.metier)).ok();
            if k.is_none() {
                erreurs.ajouter(&lu.chemin, format!("emploi.metier : aucun métier « {} »", e.metier));
            }
            k.map(|k| IdMetier(k as u16))
        });
        let arrivages = l.arrivages.as_ref().map(|a| &a.stocks);
        let ou = (ressources, lu.chemin.as_path());
        let arrivages = arrivages.map(|x| quantites(ou, x, "arrivages.stocks", erreurs)).unwrap_or_default();
        let mut carburant = |nom: Option<&String>, champ: &str| {
            nom.and_then(|n| id_ressource(ressources, n, champ, &lu.chemin, erreurs))
        };
        let redemarrage = carburant(l.redemarrage.as_ref().map(|x| &x.ressource), "redemarrage.ressource");
        let groupes = carburant(l.groupes.as_ref().map(|x| &x.ressource), "groupes.ressource");
        let Some(categorie) = categorie else { continue };
        let renvois = Renvois {
            categorie,
            unites: gardes,
            regiments: seuls,
            redemarrage,
            groupes,
            recettes: faites,
            metier,
            arrivages,
        };
        let t = l.compiler(id, renvois);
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
    Lieux { recettes, metiers, types }
}
