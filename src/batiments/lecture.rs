//! Bâtiments des tiles où brûle la végétation, ou que des flammes atteignent (A-06) : lus en tâche de
//! fond, connus du feu à un tick fixé. Sans explosion, un feu de forêt peut ainsi gagner un village.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task};

use beta1_common::geo::TileId;

use super::souffle::{batiments_du_feu, lire_batiments};
use super::{BatimentsTile, FeuxBatiments, PERIODE};
use crate::app::{Tick, secondes};
use crate::incendies::Incendies;
use crate::tiles::Donnees;

/// Délai de lecture des bâtiments d'une tile (ticks).
const ATTENTE: u64 = secondes(2);

/// Lectures en cours (hors de l'état sauvé : une lecture perdue se refait au tick de sa mise en
/// service).
#[derive(Resource, Default)]
pub struct Lectures(BTreeMap<TileId, Task<BatimentsTile>>);

/// Met en service les bâtiments lus ; lance la lecture de ceux que le feu ne connaît pas : des tiles où des flammes les
/// attendent, aussitôt, et de celles qui brûlent, toutes les 30 s.
pub fn connaitre(
    tick: Res<Tick>,
    donnees: Res<Donnees>,
    incendies: Res<Incendies>,
    mut feux: ResMut<FeuxBatiments>,
    mut lectures: ResMut<Lectures>,
) {
    let t = tick.0;
    let pretes: Vec<TileId> = feux.lectures.iter().filter(|(_, quand)| **quand <= t).map(|(id, _)| *id).collect();
    for id in pretes {
        feux.lectures.remove(&id);
        let b = match lectures.0.remove(&id) {
            Some(tache) => crate::telemetrie::attendre("batiments", tache),
            None => batiments_du_feu(&lire_batiments(donnees.0.as_deref(), id)),
        };
        feux.tiles.entry(id).or_insert(b);
    }
    let mut a_lire: BTreeSet<TileId> = feux.flammes.iter().map(|f| f.pos.normalized().tile).collect();
    if t.is_multiple_of(PERIODE) {
        a_lire.extend(incendies.iter().filter(|(_, f)| f.nb_en_feu > 0).map(|(id, _)| id));
    }
    let inconnue = |id: &TileId| !feux.tiles.contains_key(id) && !feux.lectures.contains_key(id);
    let inconnues: Vec<TileId> = a_lire.into_iter().filter(inconnue).collect();
    for id in inconnues {
        let publication = donnees.0.clone();
        let tache = async move { batiments_du_feu(&lire_batiments(publication.as_deref(), id)) };
        lectures.0.insert(id, IoTaskPool::get().spawn(tache));
        feux.lectures.insert(id, t + ATTENTE);
    }
}
