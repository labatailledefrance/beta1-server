//! Véhicules du catalogue compilés : ce que leur motorisation prend à d'autres objets (carburant,
//! catégorie de blindage, classes qu'un dépanneur remorque, fret qu'il porte en entrant en jeu), par indice.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{ClasseItineraire, IdItineraire, IdRessource, Motorisation, Reparation, TypeRessource};

use super::objets::{Objet, Vehicule};
use super::{Erreurs, Lu, id_ressource};

/// Le carburant d'un moteur et celui de secours, de ces noms, écrits dans `chemin` ; `None`, erreurs rapportées, si l'un
/// n'existe pas, ou si c'est le même.
pub(super) fn carburants(
    ressources: &[TypeRessource],
    (carburant, secours): (&String, Option<&String>),
    champ: &str,
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<(IdRessource, Option<IdRessource>)> {
    let carburant = id_ressource(ressources, carburant, champ, chemin, erreurs)?;
    let Some(nom) = secours else { return Some((carburant, None)) };
    let secours = id_ressource(ressources, nom, "secours", chemin, erreurs)?;
    if secours == carburant {
        erreurs.ajouter(chemin, format!("secours « {nom} » : c'est déjà son carburant"));
        return None;
    }
    Some((carburant, Some(secours)))
}

/// Motorisation du véhicule `v`, écrit dans `chemin` ; `ressources` et `itineraires` : tous les types,
/// triés par identifiant. `None`, erreurs rapportées, s'il renvoie à un objet inconnu.
pub(super) fn motorisation(
    objets: &BTreeMap<(&'static str, String), Lu>,
    v: &Vehicule,
    (ressources, itineraires): (&[TypeRessource], &[ClasseItineraire]),
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<Motorisation> {
    let noms = (&v.carburant, v.secours.as_ref());
    let carburants = carburants(ressources, noms, "vehicule.carburant", chemin, erreurs);
    let Some((b, fichier)) = objets.get(&("blindage", v.blindage.clone())).and_then(|lu| match &lu.objet {
        Objet::Blindage(b) => Some((b, &lu.chemin)),
        _ => None,
    }) else {
        erreurs.ajouter(chemin, format!("blindage « {} » : aucun de ce nom", v.blindage));
        return None;
    };
    let mut cout = Vec::with_capacity(b.reparation.cout.len());
    // Les identifiants sont triés, donc leurs indices aussi.
    for (r, &q) in &b.reparation.cout {
        cout.push((id_ressource(ressources, r, "reparation.cout", fichier, erreurs)?, q as f32));
    }
    let reparation = Reparation { cout, duree: (b.reparation.duree * 60.0) as f32 };
    let mut dotation = Vec::with_capacity(v.dotation.len());
    for (r, &q) in &v.dotation {
        dotation.push((id_ressource(ressources, r, "vehicule.dotation", chemin, erreurs)?, q as f32));
    }
    let depannage = match &v.depannage {
        None => None,
        Some(d) => {
            let mut classes = Vec::with_capacity(d.classes.len());
            for nom in &d.classes {
                let Ok(i) = itineraires.binary_search_by(|c| c.id.as_str().cmp(nom)) else {
                    erreurs.ajouter(chemin, format!("vehicule.depannage.classes « {nom} » : aucune classe de ce nom"));
                    return None;
                };
                classes.push(IdItineraire(i as u8));
            }
            Some(d.compiler(classes))
        }
    };
    Some(v.compiler(carburants?, b.seuils.map(|x| x as f32), depannage, (reparation, dotation)))
}
