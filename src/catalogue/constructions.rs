//! Constructions du catalogue compilées (B-05) : leurs bâtisseurs, leurs matériaux et le
//! combustible d'un incinérateur, ce que consomment ses installations électriques, par indice.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    IdRegiment, IdRessource, IdUnite, Regiment, Traitement, TypeConstruction, TypeRessource, TypeUnite,
};

use super::objets::{Construction, Objet, compiler_electrique};
use super::{Erreurs, Lu, id_regiment, id_ressource};

/// Compile les constructions, dans l'ordre de leurs identifiants ; `ressources`, `unites` et `regiments` : tous,
/// triés de même. Celles qui renvoient à un objet inconnu sont signalées, et laissées de
/// côté.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    ressources: &[TypeRessource],
    (unites, regiments): (&[TypeUnite], &[Regiment]),
    erreurs: &mut Erreurs,
) -> Vec<TypeConstruction> {
    let mut constructions = Vec::new();
    for ((_, id), lu) in objets {
        if let Objet::Construction(c) = &lu.objet {
            constructions.extend(une(id, c, (ressources, unites, regiments), &lu.chemin, erreurs));
        }
    }
    constructions
}

/// Une construction ; `None` si elle renvoie à un objet inconnu.
fn une(
    id: &str,
    c: &Construction,
    (ressources, unites, regiments): (&[TypeRessource], &[TypeUnite], &[Regiment]),
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<TypeConstruction> {
    let mut batisseurs = Vec::with_capacity(c.batisseurs.len());
    for b in &c.batisseurs {
        match unites.binary_search_by(|u| u.id.as_str().cmp(b)) {
            // Un véhicule qui n'est pas un engin du génie n'a pas de bras.
            Ok(i) if unites[i].bras() == 0 => {
                erreurs.ajouter(chemin, format!("batisseurs : « {b} » est un véhicule sans `travaux`"));
            }
            Ok(i) => batisseurs.push(IdUnite(i as u16)),
            Err(_) => erreurs.ajouter(chemin, format!("batisseurs : aucune unité « {b} »")),
        }
    }
    if batisseurs.len() < c.batisseurs.len() {
        return None;
    }
    if c.levage && !batisseurs.iter().any(|b| unites[usize::from(b.0)].vehicule.is_some()) {
        erreurs.ajouter(chemin, "levage : aucun engin parmi ses `batisseurs`".to_owned());
        return None;
    }
    batisseurs.sort_unstable();
    let mut seuls: Vec<IdRegiment> =
        c.regiments.iter().filter_map(|r| id_regiment(regiments, r, "regiments", chemin, erreurs)).collect();
    seuls.sort_unstable();
    seuls.dedup();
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
    let electrique = compiler_electrique(c, |champ, r| id_ressource(ressources, r, champ, chemin, erreurs))?;
    // Les identifiants sont triés, donc leurs indices aussi.
    Some(c.compiler(id, (batisseurs, seuls), cout, (four, electrique)))
}
