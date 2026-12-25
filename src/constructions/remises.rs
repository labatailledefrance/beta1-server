//! Remises en état bâties (B-05, phase Logistique, après les travaux) : comblement, réparation, déblaiement. Chacune
//! remet en état ce que couvre son emprise, puis disparaît ; ses bâtisseurs choisissent un autre chantier.
//!
//! Cratères, ponts, mairies et voies ferrées sont à leurs domaines, qu'un message prévient ([`RemiseFaite`]) ; gravats et
//! épaves sont au terrain, dont les cases se rouvrent ([`Debloquer`]). Une épave dégagée laisse ses pièces au sol.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IdRessource, Remise};
use beta1_common::emprise::Emprise;
use beta1_common::geo::TileId;

use super::{Construction, rendre};
use crate::catalogue::Catalogue;
use crate::explosions::RemiseFaite;
use crate::logistique::StocksATerre;
use crate::tiles::terrain::Terrain;
use crate::tiles::{Debloquer, Rouverture, TileActive, TilesActives};

/// Applique les remises en état bâties, dans l'ordre de leurs numéros.
pub(super) fn remettre_en_etat(
    catalogue: Res<Catalogue>,
    constructions: Query<(Entity, &Construction)>,
    (actives, tiles): (Res<TilesActives>, Query<&TileActive>),
    (mut faites, mut debloquer): (MessageWriter<RemiseFaite>, MessageWriter<Debloquer>),
    mut rendus: MessageWriter<StocksATerre>,
    mut commands: Commands,
) {
    let mut baties: Vec<(&Construction, Entity, Remise, Emprise)> = constructions
        .iter()
        .filter(|(_, c)| c.batie())
        .filter_map(|(x, c)| {
            let t = catalogue.construction(c.genre)?;
            Some((c, x, t.remise?, Emprise::de(t, c.pos, c.cap)))
        })
        .collect();
    baties.sort_unstable_by_key(|x| x.0.numero);
    let terrain = |t: TileId| actives.0.get(&t).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain);
    for (c, x, quoi, emprise) in baties {
        info!("remise en état {} faite : {quoi:?}", c.numero);
        faites.write(RemiseFaite { quoi, emprise });
        let de = match quoi {
            Remise::Gravats => Some(Rouverture::Gravats),
            Remise::Epaves => Some(Rouverture::Epaves),
            Remise::Cratere | Remise::Pont | Remise::Mairie | Remise::Voie => None,
        };
        if let Some(de) = de {
            let cases = par_tile(&emprise);
            if de == Rouverture::Epaves {
                rendre(c.pos, pieces(&catalogue, &cases, terrain).into_iter(), &mut rendus);
            }
            debloquer.write_batch(cases.into_iter().map(|(tile, cases)| Debloquer { tile, cases, de }));
        }
        commands.entity(x).despawn();
    }
}

/// Cases d'une emprise, par tile.
pub(super) fn par_tile(emprise: &Emprise) -> BTreeMap<TileId, Vec<u32>> {
    let mut cases: BTreeMap<TileId, Vec<u32>> = BTreeMap::new();
    for (tile, k) in emprise.cases() {
        cases.entry(tile).or_default().push(k as u32);
    }
    cases
}

/// Pièces que laissent les épaves prises sous ces cases.
fn pieces<'a>(
    catalogue: &Catalogue,
    cases: &BTreeMap<TileId, Vec<u32>>,
    terrain: impl Fn(TileId) -> Option<&'a Terrain>,
) -> Option<(IdRessource, f32)> {
    let sous = |(t, cases): (&TileId, &Vec<u32>)| {
        terrain(*t).map_or(0, |x| x.epaves_sous(cases).map(|e| u32::from(e.pieces)).sum::<u32>())
    };
    Some((catalogue.epaves()?.ressource, cases.iter().map(sous).sum::<u32>() as f32))
}
