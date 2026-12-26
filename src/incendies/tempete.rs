//! **Tempête de feu** (A-06, G-05) : les vents qu'un grand incendie dense aspire vers lui, ajoutés au
//! vent réel de la propagation. Les lois sont dans [`beta1_common::tempete`], que suit aussi le client.
//!
//! Toutes les 10 s, les cases en feu de chaque maille de 250 m, végétation, objets et bâtiments, disent s'il y
//! a tempête, où sont ses foyers, et ce qui fume ([`super::fumee`]) ; le vent est ensuite calculé par tile, là où le feu avance.

use std::collections::BTreeMap;
use std::f32::consts::PI;

use bevy::prelude::*;

use beta1_common::geo::TileId;
use beta1_common::tempete::{Comptes, Foyer, MAILLES, Tempete, maille};

use super::{FeuDeTile, Incendies};
use crate::app::{Tick, secondes};
use crate::catalogue::Catalogue;
use crate::tiles::terrain::CASE;

/// Période de la recherche des tempêtes (ticks).
pub const PERIODE: u64 = secondes(10);

/// Vent (m/s, est puis nord) au centre de chaque maille d'une tile.
pub type Champ = [[f32; 2]; MAILLES * MAILLES];

/// Bâtiments en feu d'une tile, en cases par maille ([`crate::batiments`], aux ticks multiples de
/// [`PERIODE`], avant [`super::Propagation`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Brasier {
    /// La tile.
    pub tile: TileId,
    /// Cases en feu de chaque maille.
    pub cases: Comptes,
}

/// Vent des tempêtes en cours sur les tiles où le feu avance ; hors de l'état, il s'en déduit.
#[derive(Resource, Debug, Default)]
pub struct Champs(BTreeMap<TileId, Champ>);

impl Champs {
    /// Vent des tempêtes, calculé au moins pour ces tiles ; vide sans tempête.
    pub(super) fn sur(&mut self, tempete: &Tempete, tiles: impl Iterator<Item = TileId>) -> &BTreeMap<TileId, Champ> {
        if !tempete.foyers.is_empty() {
            for t in tiles {
                self.0.entry(t).or_insert_with(|| tempete.champ(t));
            }
        }
        &self.0
    }
}

impl FeuDeTile {
    /// Cases en feu de chaque maille, celles que couvrent les objets comprises.
    fn comptes_avec_objets(&self) -> Comptes {
        let mut comptes = self.comptes;
        for (&k, &r) in &self.objets {
            let aire = PI * f32::from(r) * f32::from(r);
            comptes[maille(k)] += (aire / (CASE * CASE)).round() as u32;
        }
        comptes
    }
}

/// Cherche les tempêtes.
pub(super) fn lever(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut brasiers: MessageReader<Brasier>,
    mut incendies: ResMut<Incendies>,
    mut champs: ResMut<Champs>,
) {
    let brasiers: Vec<Brasier> = brasiers.read().copied().collect();
    let Some(regles) = catalogue.feu().filter(|_| tick.0.is_multiple_of(PERIODE)) else { return };
    let brulent = incendies.iter().filter(|(_, f)| f.nb_en_feu > 0 || !f.objets.is_empty());
    let mut comptes: BTreeMap<TileId, Comptes> = brulent.map(|(t, f)| (t, f.comptes_avec_objets())).collect();
    for b in brasiers {
        let c = comptes.entry(b.tile).or_default();
        c.iter_mut().zip(b.cases).for_each(|(x, n)| *x += n);
    }
    let tempete = Tempete::new(regles, &comptes);
    if incendies.foyers != comptes {
        incendies.foyers = comptes;
    }
    if tempete == incendies.tempete {
        return;
    }
    match (incendies.tempete.foyers.is_empty(), tempete.foyers.is_empty()) {
        (true, false) => info!("tempête de feu au tick {} : {} mailles", tick.0, tempete.foyers.len()),
        (false, true) => info!("tempête de feu retombée au tick {}", tick.0),
        _ => {}
    }
    incendies.tempete = tempete;
    champs.0.clear();
}

crate::etat::format::sauver_struct!(Tempete { aspiration, vent_max, foyers });
crate::etat::format::sauver_struct!(Foyer { centre, surface });
