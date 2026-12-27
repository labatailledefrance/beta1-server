//! Routes barrées par une construction (A-07, B-05) : un mur, des barbelés, un fossé ou un talus posés sur l'axe d'une
//! chaussée la coupent à tous, comme des gravats ([`super::gravats`]) ; détruits ou démontés, ils la rouvrent.
//!
//! Une cause par tile ([`Cause::Barrage`]), refaite en entier quand les constructions de la tile changent. Les cases qu'elles
//! ferment sont suivies ici : un index, refait à la reprise depuis les constructions.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::emprise::Emprise;
use beta1_common::geo::TileId;

use super::Routes;
use super::coupures::{Cause, Coupures, toutes_classes};
use super::gravats::aretes_sous;
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::tiles::{Bloquer, Debloquer, Fermeture, Rouverture};

/// Cases que ferment les constructions bâties, par tile : une tile qui n'en a plus garde une liste vide.
#[derive(Resource, Debug, Default)]
pub struct Barrages(BTreeMap<TileId, BTreeSet<u32>>);

/// Suit les constructions qui ferment et rouvrent des cases, et coupe les chaussées des tiles touchées. Une construction
/// posée bâtie (scénario, reprise d'un instantané) ne s'annonce pas : elle vient d'apparaître.
pub fn suivre(
    (catalogue, routes): (Res<Catalogue>, Res<Routes>),
    mut rouvertes: MessageReader<Debloquer>,
    mut fermees: MessageReader<Bloquer>,
    neuves: Query<&Construction, Added<Construction>>,
    mut barrages: ResMut<Barrages>,
    mut coupures: ResMut<Coupures>,
) {
    let mut touchees: BTreeSet<TileId> = BTreeSet::new();
    for d in rouvertes.read().filter(|d| d.de == Rouverture::Constructions) {
        let cases = barrages.0.entry(d.tile).or_default();
        for k in &d.cases {
            cases.remove(k);
        }
        touchees.insert(d.tile);
    }
    // Une porte laisse passer les convois.
    for b in fermees.read().filter(|b| matches!(b.par, Fermeture::Construction(o) if !o.porte)) {
        barrages.0.entry(b.tile).or_default().extend(&b.cases);
        touchees.insert(b.tile);
    }
    for c in neuves.iter().filter(|c| c.travail >= c.duree) {
        let Some(t) = catalogue.construction(c.genre).filter(|t| t.arrete_les_notres()) else { continue };
        for (tile, k) in Emprise::de(t, c.pos, c.cap).cases() {
            barrages.0.entry(tile).or_default().insert(k as u32);
            touchees.insert(tile);
        }
    }
    // Écrites à chaque tick, elles passeraient pour changées, et leur vue se referait sans fin.
    if !touchees.is_empty() {
        couper(&catalogue, &routes, &barrages, touchees, &mut coupures);
    }
}

/// Le réseau entre en service : les constructions bâties avant coupent les chaussées.
pub fn couper_au_service(
    catalogue: Res<Catalogue>,
    routes: Res<Routes>,
    barrages: Res<Barrages>,
    mut coupures: ResMut<Coupures>,
) {
    couper(&catalogue, &routes, &barrages, barrages.0.keys().copied(), &mut coupures);
}

/// Refait les coupures des `tiles`.
fn couper(
    catalogue: &Catalogue,
    routes: &Routes,
    barrages: &Barrages,
    tiles: impl IntoIterator<Item = TileId>,
    coupures: &mut Coupures,
) {
    let Some(r) = routes.0.as_ref() else { return };
    let classes = toutes_classes(catalogue);
    for t in tiles {
        let cases = barrages.0.get(&t).into_iter().flatten().copied();
        coupures.poser(Cause::Barrage(t), aretes_sous(r, t, cases).into_iter().map(|e| (e, classes)).collect());
    }
}
