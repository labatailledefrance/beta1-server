//! Dépôts des lieux (LOCATIONS) : ceux que le scénario n'a pas dotés s'ouvrent avec le premier stock qui y est
//! laissé ([`StocksDeLieu`]) ; ce qu'il y a dans une emprise ([`disponibles`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::Pos;

use super::{Depot, ProchainDepot, StocksDeLieu, VIDE};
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

/// Ce que distribuent ensemble les dépôts où l'on puise depuis `p`, ceux à moins de `portee` compris
/// ([`super::Demande::portee`]) ; ni la soute d'un navire, ni ce qui est sur palettes.
pub fn disponibles<'a>(depots: impl Iterator<Item = &'a Depot>, p: Pos, portee: f32) -> BTreeMap<IdRessource, f32> {
    let mut total = BTreeMap::new();
    let ici = |d: &&Depot| d.libre && d.navire.is_none() && d.pos.distance(p) <= d.rayon.max(portee);
    for (r, q) in depots.filter(ici).flat_map(Depot::disponibles) {
        if q > VIDE {
            *total.entry(r).or_insert(0.0) += q;
        }
    }
    total
}
