//! Haute mer (G-01) : réunit les objets `ocean` de tous les mods en un seul réseau de passages.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use beta1_common::catalogue::{LienMer, Oceans, Passage, Porte};
use beta1_common::geodesie::{Geo, dans_zone};

use super::objets::{Objet, PassageMer};
use super::{Erreurs, Lu};

/// Le réseau des passages ; `None` si aucun mod n'en donne, ou s'il est refusé (erreurs rapportées).
pub(super) fn compiler(objets: &BTreeMap<(&'static str, String), Lu>, erreurs: &mut Erreurs) -> Option<Oceans> {
    let mut poses: BTreeMap<&str, (&PassageMer, &Path)> = BTreeMap::new();
    for lu in objets.values() {
        let Objet::Ocean(o) = &lu.objet else { continue };
        for p in &o.passages {
            if let Some((_, avant)) = poses.insert(&p.id, (p, &lu.chemin)) {
                erreurs.ajouter(&lu.chemin, format!("passage « {} » déjà défini dans {}", p.id, avant.display()));
            }
        }
    }
    let (_, premier) = *poses.values().next()?;
    // Bassins numérotés par territoire et par nom.
    let bassins: BTreeSet<(u8, &str)> = poses.values().filter_map(|(p, _)| bassin(p)).collect();
    let mut passages = Vec::with_capacity(poses.len());
    for (p, chemin) in poses.values() {
        let geo = Geo { lat: p.latitude, lon: p.longitude };
        let porte = bassin(p).and_then(|x| {
            if dans_zone(x.0, geo).is_none() {
                erreurs.ajouter(chemin, format!("passage « {} » : porte hors de sa zone", p.id));
            }
            Some(Porte { zone: x.0, bassin: u8::try_from(bassins.range(..x).count()).ok()? })
        });
        passages.push(Passage { id: p.id.clone(), geo, porte });
    }
    let liens = liens(&poses, erreurs);
    let reseau = Oceans::new(passages, liens);
    if reseau.is_none() {
        erreurs.ajouter(premier, "ocean : passages en plusieurs morceaux, trop nombreux ou refusés");
    }
    reseau
}

/// Le bassin qu'ouvre un passage, s'il est une porte.
fn bassin(p: &PassageMer) -> Option<(u8, &str)> {
    p.porte.as_ref().map(|x| (x.zone.indice(), x.bassin.as_str()))
}

/// Les routes entre passages, chacune une fois, par rangs croissants.
fn liens(poses: &BTreeMap<&str, (&PassageMer, &Path)>, erreurs: &mut Erreurs) -> Vec<LienMer> {
    let rangs: BTreeMap<&str, u16> = poses.keys().zip(0u16..).map(|(id, k)| (*id, k)).collect();
    let mut liens: BTreeMap<[u16; 2], Option<f32>> = BTreeMap::new();
    for (id, (p, chemin)) in poses {
        let routes = p.vers.iter().map(|v| (v, None));
        let canaux = p.canaux.iter().map(|c| (&c.vers, Some((c.vitesse / 3.6) as f32)));
        for (vers, vitesse) in routes.chain(canaux) {
            let (Some(&a), Some(&b)) = (rangs.get(id), rangs.get(vers.as_str())) else {
                erreurs.ajouter(chemin, format!("passage « {id} » : aucun passage « {vers} »"));
                continue;
            };
            if a == b || liens.insert([a.min(b), a.max(b)], vitesse).is_some() {
                erreurs.ajouter(chemin, format!("passage « {id} » : route vers « {vers} » déjà écrite"));
            }
        }
    }
    liens.into_iter().map(|(entre, vitesse)| LienMer { entre, vitesse }).collect()
}
