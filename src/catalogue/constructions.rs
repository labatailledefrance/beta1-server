//! Constructions du catalogue compilées (B-05) : leurs bâtisseurs, leurs matériaux et le
//! combustible d'un incinérateur, par indice.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{IdRessource, IdUnite, Traitement, TypeConstruction, TypeRessource, TypeUnite};

use super::objets::{Construction, Objet};
use super::{Erreurs, Lu, id_ressource};

/// Compile les constructions, dans l'ordre de leurs identifiants ; `ressources` et `unites` : tous
/// les types, triés de même. Celles qui renvoient à un objet inconnu sont signalées, et laissées de
/// côté.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    ressources: &[TypeRessource],
    unites: &[TypeUnite],
    erreurs: &mut Erreurs,
) -> Vec<TypeConstruction> {
    let mut constructions = Vec::new();
    for ((_, id), lu) in objets {
        if let Objet::Construction(c) = &lu.objet {
            constructions.extend(une(id, c, (ressources, unites), &lu.chemin, erreurs));
        }
    }
    constructions
}

/// Une construction ; `None` si elle renvoie à un objet inconnu.
fn une(
    id: &str,
    c: &Construction,
    (ressources, unites): (&[TypeRessource], &[TypeUnite]),
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<TypeConstruction> {
    let mut batisseurs = Vec::with_capacity(c.batisseurs.len());
    for b in &c.batisseurs {
        match unites.binary_search_by(|u| u.id.as_str().cmp(b)) {
            Ok(i) => batisseurs.push(IdUnite(i as u16)),
            Err(_) => erreurs.ajouter(chemin, format!("batisseurs : aucune unité « {b} »")),
        }
    }
    if batisseurs.len() < c.batisseurs.len() {
        return None;
    }
    batisseurs.sort_unstable();
    let mut cout: Vec<(IdRessource, f32)> = Vec::with_capacity(c.cout.len());
    for (r, &q) in &c.cout {
        if let Some(x) = id_ressource(ressources, r, "cout", chemin, erreurs) {
            cout.push((x, q as f32));
        }
    }
    if cout.len() < c.cout.len() {
        return None;
    }
    let four: Option<Traitement> = match &c.incinerateur {
        Some(i) => {
            let combustible = match i.combustible.iter().next() {
                Some((r, &q)) => {
                    Some((id_ressource(ressources, r, "incinerateur.combustible", chemin, erreurs)?, q as f32))
                }
                None => None,
            };
            Some(i.compiler(combustible))
        }
        None => None,
    };
    // Les identifiants sont triés, donc leurs indices aussi.
    Some(c.compiler(id, batisseurs, cout, four))
}
