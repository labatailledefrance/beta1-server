//! Dépôts des lieux (LOCATIONS) que le scénario n'a pas dotés : ils s'ouvrent avec le premier stock qui y est
//! laissé ([`StocksDeLieu`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use super::{Depot, ProchainDepot, StocksDeLieu};
use crate::catalogue::Catalogue;
use crate::lieux::Lieux;

/// Range les stocks laissés dans un lieu : à son dépôt, sinon dans un nouveau, qui sert dans toute son emprise
/// et reste une fois vide.
pub(super) fn deposer(
    (catalogue, lieux): (Res<Catalogue>, Res<Lieux>),
    mut lus: MessageReader<StocksDeLieu>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot>,
    mut commands: Commands,
) {
    if lus.is_empty() {
        return;
    }
    let mut nouveaux: BTreeMap<u32, Depot> = BTreeMap::new();
    for x in lus.read() {
        let ranger = |d: &mut Depot| x.stocks.iter().for_each(|&(r, q)| d.ajouter(r, q));
        // Un lieu a un dépôt au plus.
        if let Some(mut d) = depots.iter_mut().find(|d| d.lieu == Some(x.lieu)) {
            ranger(&mut d);
            continue;
        }
        if let Some(d) = nouveaux.get_mut(&x.lieu) {
            ranger(d);
            continue;
        }
        let (Some(pos), Some(genre)) = (lieux.position(x.lieu), lieux.genre(&catalogue, x.lieu)) else { continue };
        let d = Depot::fixe(prochain.0, pos, genre.rayon, x.stocks.clone());
        info!("dépôt {} ouvert : {}", prochain.0, lieux.nom(x.lieu));
        prochain.0 += 1;
        nouveaux.insert(x.lieu, Depot { lieu: Some(x.lieu), ..d });
    }
    commands.spawn_batch(nouveaux.into_values());
}
