//! Armes et bombes : compile les objets `arme` et `bombe`. Un obus d'une arme à tir indirect est une bombe : il y
//! renvoie, une fois toutes lues.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{ArmeDeBord, IdBombe, MunitionArme, TirIndirect, TypeArme, TypeBombe, TypeRessource};

use super::objets::{self, Objet};
use super::{Erreurs, Lu, compiler_dotation, id_ressource};

/// Les armes et les bombes, par identifiant croissant.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    ressources: &[TypeRessource],
    erreurs: &mut Erreurs,
) -> (Vec<TypeArme>, Vec<TypeBombe>) {
    let mut bombes: Vec<TypeBombe> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Bombe(b) = &lu.objet else { continue };
        let munition = id_ressource(ressources, &b.munition, "munition", &lu.chemin, erreurs);
        bombes.extend(munition.map(|m| b.compiler(id, m)));
    }
    let mut armes = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Arme(a) = &lu.objet else { continue };
        let mut munitions = Vec::with_capacity(a.munitions.len());
        for (k, m) in a.munitions.iter().enumerate() {
            let Some(ressource) = id_ressource(ressources, &m.ressource, "munition", &lu.chemin, erreurs) else {
                continue;
            };
            let obus = m.obus.as_ref().and_then(|nom| {
                let rang = bombes.binary_search_by(|b| b.id.as_str().cmp(nom)).ok();
                if rang.is_none() {
                    erreurs.ajouter(&lu.chemin, format!("munitions[{k}].obus « {nom} » : aucune bombe de ce nom"));
                }
                rang.map(|b| IdBombe(b as u16))
            });
            munitions.push(MunitionArme {
                ressource,
                rayon_effet: m.rayon_effet as f32,
                efficacite: m.efficacite as f32,
                obus,
                incendiaire: m.incendiaire,
                extinction: m.extinction.as_ref().map(objets::Extinction::compiler),
                vitesse: m.vitesse.unwrap_or(0.0) as f32,
            });
        }
        if munitions.len() == a.munitions.len() {
            armes.push(arme(id, a, munitions));
        }
    }
    (armes, bombes)
}

/// Une arme, dont les munitions sont compilées.
fn arme(id: &str, a: &objets::Arme, munitions: Vec<MunitionArme>) -> TypeArme {
    TypeArme {
        id: id.to_owned(),
        munitions,
        portee: a.portee as f32,
        portee_errants: a.portee_errants as f32,
        intervalle: (60.0 / a.cadence) as f32,
        rafale: a.rafale,
        pause: a.pause.map(|v| v as f32),
        chargeur: a.chargeur,
        rechargement: a.rechargement as f32,
        reaction: a.reaction.map(|v| v as f32),
        touche_pres: a.touche_pres as f32,
        distance_touche: a.distance_touche as f32,
        touche_plancher: a.touche_plancher as f32,
        facteur_mouvement: a.facteur_mouvement as f32,
        portee_bruit: a.portee_bruit as f32,
        tourelle: a.tourelle,
        indirect: a.indirect.as_ref().map(|t| TirIndirect {
            portee_min: (t.portee_min * 1000.0) as f32,
            portee_max: (t.portee_max * 1000.0) as f32,
            mise_en_batterie: t.mise_en_batterie as f32,
        }),
        groupe_min: a.groupe_min,
        servie: a.servie.as_ref().map(objets::ArmeServie::compiler),
        tuyaux: a.tuyaux as f32,
    }
}

/// Armes de bord d'un aéronef ou d'un navire ; une arme inconnue, en tourelle ou à tir indirect est une erreur.
pub(super) fn de_bord(
    armes: &[TypeArme],
    lues: &[objets::ArmeDeBord],
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Vec<ArmeDeBord> {
    let mut compilees = Vec::with_capacity(lues.len());
    for x in lues {
        let Some(dotation) = compiler_dotation(armes, &x.arme, &x.dotation, chemin, erreurs) else { continue };
        let t = &armes[usize::from(dotation.arme.0)];
        if t.tourelle || t.indirect.is_some() {
            erreurs
                .ajouter(chemin, format!("arme « {} » : en tourelle ou à tir indirect, pas une arme de bord", x.arme));
            continue;
        }
        // Du sens horaire depuis le nez au sens trigonométrique, dans [-π, π].
        let axe = if x.axe > 180.0 { 360.0 - x.axe } else { -x.axe };
        let ouverture = (x.ouverture / 2.0).to_radians() as f32;
        compilees.push(ArmeDeBord {
            dotation,
            axe: axe.to_radians() as f32,
            ouverture: ouverture.min(std::f32::consts::PI),
        });
    }
    compilees
}
