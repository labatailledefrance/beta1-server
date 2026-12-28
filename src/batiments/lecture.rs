//! Bâtiments des tiles où brûle la végétation, que des flammes atteignent, ou qu'un bâtiment en feu peut gagner
//! (A-06) : lus en tâche de fond, connus du feu à un tick fixé. Sans explosion, un feu de forêt peut ainsi gagner un
//! village, et le feu d'une rue passer d'une tile à l'autre.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task};

use beta1_common::geo::{Pos, TileId};

use super::souffle::{batiments_du_feu, lire_batiments};
use super::{BatimentsTile, Degats, EN_FEU, FeuxBatiments, PANIER, PERIODE, a_son_tour};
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
/// attendent, aussitôt, et de celles qui brûlent ou qu'un bâtiment en feu peut gagner, toutes les 30 s.
pub fn connaitre(
    tick: Res<Tick>,
    donnees: Res<Donnees>,
    (incendies, degats): (Res<Incendies>, Res<Degats>),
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
        feux.tiles.entry(id).or_insert_with(|| Arc::new(b));
    }
    let mut a_lire: BTreeSet<TileId> = feux.flammes.iter().map(|f| f.pos.normalized().tile).collect();
    if t.is_multiple_of(PERIODE) {
        a_lire.extend(incendies.iter().filter(|(_, f)| f.nb_en_feu > 0).map(|(id, _)| id));
    }
    a_lire.extend(menacees(t, &feux, &degats));
    let inconnue = |id: &TileId| !feux.tiles.contains_key(id) && !feux.lectures.contains_key(id);
    let inconnues: Vec<TileId> = a_lire.into_iter().filter(inconnue).collect();
    for id in inconnues {
        let publication = donnees.0.clone();
        let tache = async move { batiments_du_feu(&lire_batiments(publication.as_deref(), id)) };
        lectures.0.insert(id, IoTaskPool::get().spawn(tache));
        feux.lectures.insert(id, t + ATTENTE);
    }
}

/// Tiles qu'un bâtiment en feu peut gagner : celles que touche son voisinage ([`FeuxBatiments::autour`]), cherchées depuis
/// les tiles dont c'est le tour au tick `t` ([`a_son_tour`]).
fn menacees(t: u64, feux: &FeuxBatiments, degats: &Degats) -> BTreeSet<TileId> {
    const COINS: [[f32; 2]; 4] = [[-PANIER, -PANIER], [PANIER, -PANIER], [-PANIER, PANIER], [PANIER, PANIER]];
    let mut menacees = BTreeSet::new();
    if feux.en_feu == 0 {
        return menacees;
    }
    for (&tile, b) in feux.tiles.iter().filter(|(tile, _)| a_son_tour(t, **tile)) {
        for i in (0..b.ids.len()).filter(|&i| degats.feu(tile, i) == EN_FEU) {
            let p = Pos { tile, local: b.centres[i] };
            menacees.extend(COINS.map(|c| p.offset(c).tile));
        }
    }
    menacees
}
