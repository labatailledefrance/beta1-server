//! Navires du catalogue compilés : leur carburant, leur canon et leurs armes de bord désignent des ressources et des armes par indice.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    CanonNaval, IdArme, PontEnvol, Propulsion, Ravitailleur, Reparation, TypeArme, TypeNavire, TypeRessource,
};

use super::objets::{self, Objet};
use super::scenario::quantites;
use super::{Erreurs, Lu, armes as compiler_armes, id_ressource};

/// Navires, par identifiant ; `ressources` et `armes` : tous les types, triés par identifiant.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (ressources, armes): (&[TypeRessource], &[TypeArme]),
    erreurs: &mut Erreurs,
) -> Vec<TypeNavire> {
    let mut navires = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Navire(n) = &lu.objet else { continue };
        let propulsion = n.propulsion.as_ref().and_then(|p| {
            let carburant = id_ressource(ressources, &p.carburant, "propulsion.carburant", &lu.chemin, erreurs)?;
            Some(Propulsion {
                carburant,
                reservoir: p.reservoir as f32,
                consommation: (p.consommation / 1000.0) as f32,
                seuil_bas: p.seuil_alerte as f32,
            })
        });
        let pieces = &n.coque.reparation;
        let cout = quantites((ressources, &lu.chemin), &pieces.cout, "coque.reparation.cout", erreurs);
        navires.push(TypeNavire {
            id: id.clone(),
            vitesse: (n.vitesse / 3.6) as f32,
            virage: n.virage.to_radians() as f32,
            tirant_eau: n.tirant_eau as f32,
            longueur: n.longueur as f32,
            largeur: n.largeur as f32,
            passagers: n.passagers,
            colons: n.colons,
            vehicules: n.vehicules,
            embarcations: n.embarcations,
            lits: n.lits,
            embarcation: n.embarcation,
            portee_bruit: n.portee_bruit as f32,
            chargement: n.chargement as f32,
            charge: n.charge as f32,
            cargaison: n.cargaison.compiler(),
            pont: n.pont.as_ref().map(|p| PontEnvol {
                hauteur: p.hauteur as f32,
                spots: p.spots.iter().map(|x| [x[0] as f32, x[1] as f32]).collect(),
                avions: p.avions,
            }),
            mer: n.mer as f32,
            propulsion,
            canon: n.canon.as_ref().and_then(|c| canon(c, armes, &lu.chemin, erreurs)),
            armes: compiler_armes::de_bord(armes, &n.armes, &lu.chemin, erreurs),
            hauteur_tir: n.hauteur_tir as f32,
            ravitailleur: n
                .ravitailleur
                .as_ref()
                .map(|r| Ravitailleur { portee: r.portee as f32, debit: (r.debit / 3.6) as f32 }),
            souffle: n.coque.seuils.map(|x| x as f32),
            allure_avarie: n.coque.allure as f32,
            reparation: Reparation { cout, duree: (pieces.duree * 60.0) as f32 },
        });
    }
    navires
}

/// Canon compilé ; `None`, erreur rapportée, si son arme est inconnue ou ne tire pas d'obus en indirect.
fn canon(c: &objets::CanonNaval, armes: &[TypeArme], chemin: &Path, erreurs: &mut Erreurs) -> Option<CanonNaval> {
    let arme = armes.binary_search_by(|a| a.id.as_str().cmp(&c.arme)).ok();
    let tire =
        |k: &usize| armes[*k].indirect.is_some() && armes[*k].munitions.first().is_some_and(|m| m.obus.is_some());
    let Some(k) = arme.filter(tire) else {
        erreurs.ajouter(chemin, format!("canon.arme « {} » : aucune arme à tir indirect de ce nom", c.arme));
        return None;
    };
    Some(CanonNaval { arme: IdArme(k as u16), dotation: c.dotation })
}
