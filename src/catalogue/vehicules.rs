//! Véhicules du catalogue compilés : ce que leur motorisation prend à d'autres objets (carburant,
//! catégorie de blindage, classes qu'un dépanneur remorque ou qu'un porte-char prend, fret qu'il porte en entrant en jeu), par indice.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{ClasseItineraire, IdItineraire, IdRessource, Motorisation, Reparation, TypeRessource};

use super::objets::{Blindage, Objet, Vehicule};
use super::scenario::quantites;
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

/// Ce que coûte la réparation d'un véhicule de ce `blindage` et de cette classe d'itinéraire : les pièces du premier, les
/// pneus ou les chenilles de la seconde.
fn reparation(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (blindage, fichier): (&Blindage, &Path),
    itineraire: &str,
    ressources: &[TypeRessource],
    erreurs: &mut Erreurs,
) -> Reparation {
    let pieces = &blindage.reparation;
    let mut cout = quantites((ressources, fichier), &pieces.cout, "reparation.cout", erreurs);
    // Une classe inconnue est déjà une erreur du type d'unité.
    if let Some(Lu { objet: Objet::Itineraire(i), chemin }) = objets.get(&("itineraire", itineraire.to_owned())) {
        for (r, q) in quantites((ressources, chemin), &i.roulement, "roulement", erreurs) {
            match cout.binary_search_by_key(&r, |x| x.0) {
                Ok(k) => cout[k].1 += q,
                Err(k) => cout.insert(k, (r, q)),
            }
        }
    }
    Reparation { cout, duree: (pieces.duree * 60.0) as f32 }
}

/// Motorisation du véhicule `v` de la classe `itineraire`, écrit dans `chemin` ; `ressources` et `itineraires` : tous les types,
/// triés par identifiant. `None`, erreurs rapportées, s'il renvoie à un objet inconnu.
pub(super) fn motorisation(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (v, itineraire): (&Vehicule, &str),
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
    let reparation = reparation(objets, (b, fichier), itineraire, ressources, erreurs);
    let mut dotation = Vec::with_capacity(v.dotation.len());
    for (r, &q) in &v.dotation {
        dotation.push((id_ressource(ressources, r, "vehicule.dotation", chemin, erreurs)?, q as f32));
    }
    let mut classe = |champ: &str, nom: &String| {
        let i = itineraires.binary_search_by(|c| c.id.cmp(nom)).ok();
        if i.is_none() {
            erreurs.ajouter(chemin, format!("vehicule.depannage.{champ} « {nom} » : aucune classe de ce nom"));
        }
        i.map(|i| IdItineraire(i as u8))
    };
    let depannage = match &v.depannage {
        None => None,
        Some(d) => {
            let classes = d.classes.iter().map(|nom| classe("classes", nom)).collect::<Option<Vec<_>>>()?;
            let charge = d.plateau.as_ref().map(|p| classe("plateau.itineraire", &p.itineraire));
            Some(d.compiler(classes, charge.flatten()))
        }
    };
    Some(v.compiler(carburants?, b.seuils.map(|x| x as f32), depannage, (reparation, dotation)))
}
