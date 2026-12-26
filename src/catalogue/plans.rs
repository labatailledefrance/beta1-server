//! Plans de pose compilés (CONSTRUCTIONS.md) : leurs éléments renvoient aux constructions, un
//! élément empilé suit celui du dessous, et aucun n'en recouvre un autre : un plan posé sur un
//! terrain libre l'est en entier.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{ElementPlan, IdConstruction, Plan, TypeConstruction, cap_scenario};
use beta1_common::emprise::{EMPILE, Emprise, genent};
use beta1_common::geo::{Pos, TileId};

use super::objets::{self, Objet};
use super::{Erreurs, Lu};

/// Plans du catalogue, par identifiant ; `constructions` : tous les types, triés par identifiant.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    constructions: &[TypeConstruction],
    erreurs: &mut Erreurs,
) -> Vec<Plan> {
    let mut plans = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Plan(p) = &lu.objet else { continue };
        plans.push(plan(id, p, constructions, &lu.chemin, erreurs));
    }
    plans
}

/// Compile le plan `id` du fichier `chemin`.
fn plan(id: &str, p: &objets::Plan, constructions: &[TypeConstruction], chemin: &Path, erreurs: &mut Erreurs) -> Plan {
    // Éléments gardés et leur emprise, le pivot à l'origine.
    let mut faits: Vec<(ElementPlan, Emprise)> = Vec::with_capacity(p.constructions.len());
    for (k, e) in p.constructions.iter().enumerate() {
        let Ok(i) = constructions.binary_search_by(|c| c.id.as_str().cmp(&e.genre)) else {
            erreurs.ajouter(chemin, format!("constructions[{k}] : aucune construction « {} »", e.genre));
            continue;
        };
        let t = &constructions[i];
        let x = ElementPlan {
            genre: IdConstruction(i as u16),
            decalage: [e.x as f32, e.y as f32],
            cap: cap_scenario(e.cap),
            niveau: e.niveau,
        };
        let emprise = Emprise::de(t, Pos { tile: TileId { ix: 0, iy: 0 }, local: x.decalage }, x.cap);
        let dessous = x.niveau == 0
            || faits.iter().any(|(o, eo)| {
                o.genre == x.genre
                    && o.cap == x.cap
                    && o.niveau + 1 == x.niveau
                    && eo.centre.distance(emprise.centre) < EMPILE
            });
        if x.niveau >= t.niveaux || !dessous {
            let m = format!("constructions[{k}] : niveau {} sans l'élément du dessous, ou au-delà du type", e.niveau);
            erreurs.ajouter(chemin, m);
            continue;
        }
        let type_de = |o: &ElementPlan| &constructions[usize::from(o.genre.0)];
        let gene = faits.iter().position(|(o, eo)| o.niveau == x.niveau && genent((t, &emprise), (type_de(o), eo)));
        if let Some(j) = gene {
            erreurs.ajouter(chemin, format!("constructions[{k}] « {} » : recouvre l'élément {j} du plan", e.genre));
            continue;
        }
        faits.push((x, emprise));
    }
    Plan { id: id.to_owned(), elements: faits.into_iter().map(|(x, _)| x).collect() }
}
