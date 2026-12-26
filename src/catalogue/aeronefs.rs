//! Aéronefs du catalogue compilés : leurs chargements, leurs armes de bord, leur carburant et leur plateforme de largage
//! désignent des bombes, des armes, des ressources et des constructions par indice.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    ArmeDeBord, Chargement, IdBombe, IdConstruction, LargageFret, TypeAeronef, TypeArme, TypeBombe, TypeConstruction,
    TypeRessource,
};

use super::objets::{self, Objet};
use super::{Erreurs, Lu, compiler_dotation, vehicules};

/// Aéronefs, par identifiant ; `ressources`, `bombes` et `armes` : tous les types, triés par identifiant. Leur largage
/// vient après ([`rattacher_plateformes`]).
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (ressources, bombes, armes): (&[TypeRessource], &[TypeBombe], &[TypeArme]),
    erreurs: &mut Erreurs,
) -> Vec<TypeAeronef> {
    let mut aeronefs: Vec<TypeAeronef> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Aeronef(a) = &lu.objet else { continue };
        let Some(chargements) = compiler_chargements(bombes, &a.chargements, &lu.chemin, erreurs) else {
            continue;
        };
        let noms = (&a.carburant, a.secours.as_ref());
        let Some((carburant, secours)) = vehicules::carburants(ressources, noms, "carburant", &lu.chemin, erreurs)
        else {
            continue;
        };
        let mut armes_de_bord = Vec::with_capacity(a.armes.len());
        for x in &a.armes {
            let Some(dotation) = compiler_dotation(armes, &x.arme, &x.dotation, &lu.chemin, erreurs) else {
                continue;
            };
            let t = &armes[usize::from(dotation.arme.0)];
            if t.tourelle || t.indirect.is_some() {
                let m = format!("arme « {} » : en tourelle ou à tir indirect, pas à bord d'un aéronef", x.arme);
                erreurs.ajouter(&lu.chemin, m);
                continue;
            }
            // Du sens horaire depuis le nez au sens trigonométrique, dans [-π, π].
            let axe = if x.axe > 180.0 { 360.0 - x.axe } else { -x.axe };
            let ouverture = (x.ouverture / 2.0).to_radians() as f32;
            armes_de_bord.push(ArmeDeBord {
                dotation,
                axe: axe.to_radians() as f32,
                ouverture: ouverture.min(std::f32::consts::PI),
            });
        }
        aeronefs.push(TypeAeronef {
            id: id.clone(),
            vitesse: (a.vitesse / 3.6) as f32,
            vitesse_verticale: a.vitesse_verticale as f32,
            hauteur_croisiere: a.hauteur_croisiere as f32,
            longueur: a.longueur as f32,
            envergure: a.envergure as f32,
            places: a.places,
            carburant,
            secours,
            reservoir: a.reservoir as f32,
            consommation: (a.consommation / 3600.0) as f32,
            debit_plein: (a.debit_plein / 60.0) as f32,
            portee_bruit: a.portee_bruit as f32,
            voilure_fixe: a.voilure_fixe.as_ref().map(objets::VoilureFixe::compiler),
            chargements,
            fret: a.fret.as_ref().map(objets::Fret::compiler),
            // Plateforme : une construction, rattachée une fois toutes lues.
            largage: None,
            ecopage: a.ecopage.as_ref().map(objets::Ecopage::compiler),
            soute: a.soute.as_ref().map(objets::SouteVehicules::compiler),
            saut: a.saut.as_ref().map(objets::Saut::compiler),
            treuil: a.treuil.as_ref().map(objets::Treuil::compiler),
            elingue: a.elingue.as_ref().map(objets::Elingue::compiler),
            heliportage: a.heliportage.as_ref().map(objets::Heliportage::compiler),
            ravitailleur: a.ravitailleur.as_ref().map(objets::RavitailleurEnVol::compiler),
            perche: a.perche,
            guidage: a.guidage as f32,
            plafond: a.plafond as f32,
            reconnaissance: a.reconnaissance as f32,
            armes: armes_de_bord,
            vue_de_nuit: a.vue_de_nuit.map(|v| v.compiler()),
        });
    }
    aeronefs
}

/// Largage des aéronefs (D-03) : leur plateforme est une construction, compilée après eux.
pub(super) fn rattacher_plateformes(
    objets: &BTreeMap<(&'static str, String), Lu>,
    constructions: &[TypeConstruction],
    aeronefs: &mut [TypeAeronef],
    erreurs: &mut Erreurs,
) {
    for ((_, id), lu) in objets {
        let Objet::Aeronef(a) = &lu.objet else { continue };
        let (Some(l), Ok(i)) = (&a.largage, aeronefs.binary_search_by(|x| x.id.as_str().cmp(id))) else { continue };
        match constructions.binary_search_by(|c: &TypeConstruction| c.id.as_str().cmp(&l.plateforme)) {
            Ok(c) => {
                aeronefs[i].largage = Some(LargageFret {
                    plateforme: IdConstruction(c as u16),
                    charge: l.charge as f32,
                    hauteur: l.hauteur as f32,
                    descente: l.descente as f32,
                    intervalle: l.intervalle as f32,
                })
            }
            Err(_) => erreurs.ajouter(
                &lu.chemin,
                format!("largage.plateforme « {} » : aucune construction de ce nom", l.plateforme),
            ),
        }
    }
}

/// Chargements d'un aéronef, dans l'ordre ; `None` si l'un d'eux est refusé.
fn compiler_chargements(
    bombes: &[TypeBombe],
    chargements: &[objets::Chargement],
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<Vec<Chargement>> {
    let mut compiles = Vec::with_capacity(chargements.len());
    for (k, c) in chargements.iter().enumerate() {
        match bombes.binary_search_by(|b| b.id.as_str().cmp(&c.bombe)) {
            Ok(i) if bombes[i].nucleaire.as_ref().is_some_and(|n| n.balistique.is_some()) => erreurs.ajouter(
                chemin,
                format!("chargements[{k}].bombe « {} » : un missile balistique ne part pas d'un avion", c.bombe),
            ),
            Ok(i) => compiles.push(Chargement { id: c.id.clone(), bombe: IdBombe(i as u16), nombre: c.nombre }),
            Err(_) => {
                erreurs.ajouter(chemin, format!("chargements[{k}].bombe « {} » : aucune bombe de ce nom", c.bombe));
            }
        }
    }
    (compiles.len() == chargements.len()).then_some(compiles)
}
