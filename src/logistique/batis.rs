//! Dépôts des constructions (CONSTRUCTIONS.md) : ils reçoivent ce qu'elles produisent ; celui d'une construction détruite
//! ou démontée reste, au sol, avec ce qu'il contenait.

use bevy::prelude::*;

use super::{Depot, Ferme, PERIODE_LIEUX, RAYON_SOL, StocksDeConstruction};
use crate::app::Tick;
use crate::constructions::Construction;

/// Une fois par seconde, le dépôt d'une construction qui n'est plus bâtie (détruite, en cours de
/// démontage) devient un dépôt au sol : vide, il disparaît.
pub(super) fn fermer_depots(
    tick: Res<Tick>,
    constructions: Query<&Construction>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
) {
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    for mut d in &mut depots {
        let Some(n) = d.construction else { continue };
        if constructions.iter().any(|c| c.numero == n && c.batie()) {
            continue;
        }
        info!(numero = n, "construction disparue : son dépôt {} reste au sol", d.numero);
        (d.construction, d.traites, d.sol, d.rayon) = (None, None, true, RAYON_SOL);
    }
}

/// Range dans les dépôts des constructions ce qu'elles ont produit.
pub(super) fn remplir(mut lus: MessageReader<StocksDeConstruction>, mut depots: Query<&mut Depot, Without<Ferme>>) {
    for x in lus.read() {
        if let Some(mut d) = depots.iter_mut().find(|d| d.construction == Some(x.construction)) {
            x.stocks.iter().for_each(|&(r, q)| d.ajouter(r, q));
        }
    }
}
