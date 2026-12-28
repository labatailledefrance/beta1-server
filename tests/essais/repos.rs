//! La partie officielle au repos : personne n'a d'ordre ni n'en donne, rien ne s'écrit. Un composant touché, même pour
//! y remettre la même valeur, passe pour changé : ce qui guette ses changements (vues des joueurs, organigramme, index)
//! se refait à chaque tick pour toutes les entités.

use std::collections::{BTreeMap, HashMap};

use bevy::ecs::component::ComponentId;
use bevy::prelude::*;

use beta1_server::app;

/// Ticks laissés à la partie pour se poser, puis suivis.
const POSE: u64 = 600;
const SUIVIS: u8 = 20;

/// Ce qui s'écrit à presque chaque tick, et dont rien ne guette les changements. Un nouveau se corrige (`set_if_neq`, ou ne
/// l'emprunter en écriture que s'il change), ou s'ajoute ici si personne ne le guette.
const A_CHAQUE_TICK: &[&str] = &[
    // Le temps passe.
    "app::Tick",
    // Navires au mouillage, zombies des tiles actives : revus à chaque tick.
    "navires::Nage",
    "zombies::Zombies",
    // Files et calculs, vidés ou relevés à chaque tick, même vides.
    "batiments::Degats",
    "batiments::FeuxBatiments",
    "constructions::feu::EnFeu",
    "dissuasion::Dissuasion",
    "dissuasion::Votes",
    "explosions::AVenir",
    "incendies::Incendies",
    "incendies::LecturesFeu",
    "incendies::tempete::Champs",
    "logistique::feu::EnFeu",
    "navigation::EnAttente",
    "sante::Affectations",
    "sante::FileSante",
    "unites::trajet::EnAttente",
    "unites::trajet::EnLecture",
    "zombies::chasse::Bruits",
    "zombies::feu::Pertes",
];

#[test]
fn au_repos_la_partie_officielle_ne_s_ecrit_pas() {
    let Some(mut a) = crate::officiel::partie(true) else { return };
    app::avancer_de(&mut a, POSE);
    let noms: HashMap<ComponentId, String> = a
        .world()
        .components()
        .iter_registered()
        .filter_map(|(id, c)| Some((id, c.name().to_string().strip_prefix("beta1_server::")?.to_owned())))
        // Les messages en transit se relèvent à chaque tick : c'est leur rôle (A-13).
        .filter(|(_, nom)| !nom.starts_with("etat::EnTransit<"))
        .collect();
    let mut ecrits: HashMap<(ComponentId, Entity), u8> = HashMap::new();
    for _ in 0..SUIVIS {
        let depuis = a.world_mut().increment_change_tick();
        app::avancer_de(&mut a, 1);
        let w = a.world();
        let maintenant = w.read_change_tick();
        for e in w.iter_entities() {
            for id in e.archetype().components().iter().filter(|id| noms.contains_key(*id)) {
                if e.get_change_ticks_by_id(*id).is_some_and(|t| t.changed.is_newer_than(depuis, maintenant)) {
                    *ecrits.entry((*id, e.id())).or_default() += 1;
                }
            }
        }
    }
    let mut comptes: BTreeMap<&str, usize> = BTreeMap::new();
    for ((id, _), _) in ecrits.into_iter().filter(|(_, n)| *n > SUIVIS / 2) {
        *comptes.entry(&noms[&id]).or_default() += 1;
    }
    let trop: Vec<_> = comptes.iter().filter(|(nom, _)| !A_CHAQUE_TICK.contains(*nom)).collect();
    assert!(trop.is_empty(), "écrits à chaque tick alors que rien ne bouge, et sur combien d'entités : {trop:#?}");
    let perimes: Vec<_> = A_CHAQUE_TICK.iter().filter(|nom| !comptes.contains_key(*nom)).collect();
    assert!(perimes.is_empty(), "ne s'écrivent plus à chaque tick, à retirer de la liste : {perimes:?}");
}
