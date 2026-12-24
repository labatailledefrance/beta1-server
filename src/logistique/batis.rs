//! Dépôts et matériaux des constructions qui disparaissent (CONSTRUCTIONS.md) : ce que rend un
//! démontage est laissé au sol ; le dépôt d'une construction détruite ou démontée reste, au sol,
//! avec ce qu'il contenait.

use bevy::prelude::*;

use super::{Depot, PERIODE_MAIRIES, ProchainDepot, RAYON_SOL, laisser_au_sol};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::constructions::{Construction, MateriauxRendus};

/// Les matériaux des constructions démontées vont au dépôt au sol le plus proche, ou en ouvrent un.
pub(super) fn poser_materiaux(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<MateriauxRendus>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot>,
    mut commands: Commands,
) {
    if lus.is_empty() {
        return;
    }
    let corps = catalogue.sante().map(|s| s.corps);
    let apports = lus.read().map(|x| (x.pos, x.stocks.as_slice()));
    let nouveaux = laisser_au_sol(apports, RAYON_SOL, corps, &mut depots, &mut prochain);
    commands.spawn_batch(nouveaux);
}

/// Une fois par seconde, le dépôt d'une construction qui n'est plus bâtie (détruite, en cours de
/// démontage) devient un dépôt au sol : vide, il disparaît.
pub(super) fn fermer_depots(tick: Res<Tick>, constructions: Query<&Construction>, mut depots: Query<&mut Depot>) {
    if !tick.0.is_multiple_of(PERIODE_MAIRIES) {
        return;
    }
    for mut d in &mut depots {
        let Some(n) = d.construction else { continue };
        if constructions.iter().any(|c| c.numero == n && c.batie()) {
            continue;
        }
        info!("construction {n} disparue : son dépôt {} reste au sol", d.numero);
        (d.construction, d.traites, d.sol, d.rayon) = (None, None, true, RAYON_SOL);
    }
}
