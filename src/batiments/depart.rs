//! Dégâts de départ (G-06, B-02) : l'infrastructure est intacte en 2030, sauf là où le scénario ou un mod
//! l'a endommagée. Comme ceux d'un souffle : même barre de vie, mêmes états visibles, mêmes gravats.

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::batiment::etat;
use beta1_common::protocol::BATIMENT_EFFONDRE;

use super::souffle::batiments_du_feu;
use super::{BatimentPerdu, Degats, FeuxBatiments};
use crate::app::Tick;
use crate::tiles::Donnees;

/// Le premier tick d'un monde neuf ; une reprise a déjà ses dégâts.
pub fn monde_neuf(tick: Res<Tick>) -> bool {
    tick.0 == 1
}

/// Entame la barre de vie des bâtiments endommagés au départ.
pub fn endommager(
    tick: Res<Tick>,
    donnees: Res<Donnees>,
    mut degats: ResMut<Degats>,
    mut feux: ResMut<FeuxBatiments>,
    mut perdus: MessageWriter<BatimentPerdu>,
) {
    let Some(p) = &donnees.0 else { return };
    for (t, retouche) in p.retouches().iter().filter(|(_, r)| !r.endommages.is_empty()) {
        let connus = batiments_du_feu(&p.batiments(t));
        let etats = degats.tile(t, connus.ids.len());
        for &(id, perte) in &retouche.endommages {
            // Un bâtiment que la publication n'a pas a été signalé au démarrage.
            let Some(i) = connus.ids.iter().position(|x| *x == id) else { continue };
            (etats.pertes[i], etats.etats[i]) = (perte, etat(perte));
            if etats.etats[i] == BATIMENT_EFFONDRE {
                perdus.write(BatimentPerdu::de(t, &connus, i, true));
            }
        }
        etats.version = tick.0;
        degats.version = tick.0;
        feux.tiles.entry(t).or_insert_with(|| Arc::new(connus));
    }
}
