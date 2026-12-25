//! Épaves des routes (B-05, SYSTEMES.md, véhicules) : celles que le génie a dégagées, et celles qui barrent une chaussée
//! et qu'on a vues.
//!
//! Une tile sème ses épaves en se lisant ([`beta1_common::epaves`]) : toujours les mêmes, au même rang. Rien n'en est
//! donc gardé, sauf ce qui change : les rangs dégagés, retirés de toute tile qui entre en service ([`Epaves::poser`]),
//! comme ses gravats y tombent.
//!
//! Une épave en travers coupe la route de tous ([`crate::routes`]), mais seulement une fois sa tile entrée en service :
//! on découvre le barrage en arrivant, et on le garde en mémoire.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::TileId;

use super::terrain::Terrain;
use super::{Debloquer, Rouverture, TileActive};
use crate::app::Tick;

/// Ce qu'on sait des épaves d'une tile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EpavesTile {
    /// Tick du dernier changement.
    pub version: u64,
    /// Rangs des épaves dégagées.
    pub degagees: BTreeSet<u32>,
    /// Épaves en travers d'une route, vues et toujours là, par rang.
    pub barrages: BTreeMap<u32, BarrageDEpave>,
}

/// Une épave en travers d'une route.
#[derive(Debug, Clone, PartialEq)]
pub struct BarrageDEpave {
    /// Son centre, dans le repère de la tile (m).
    pub centre: [f32; 2],
    /// Cases qu'elle ferme.
    pub cases: Vec<u32>,
}

/// Épaves de toutes les tiles où quelque chose est à retenir, actives ou non.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Epaves {
    /// Par tile.
    pub tiles: BTreeMap<TileId, EpavesTile>,
    /// Tick du dernier changement, toutes tiles.
    pub version: u64,
}

impl Epaves {
    /// Retire celles qu'on a dégagées d'un terrain relu dans la publication.
    pub(super) fn poser(&self, terrain: &mut Terrain) {
        if let Some(e) = self.tiles.get(&terrain.id).filter(|e| !e.degagees.is_empty()) {
            terrain.degager(|x| e.degagees.contains(&x.rang));
        }
    }

    /// Une tile entre en service : les épaves en travers de ses routes sont découvertes.
    fn decouvrir(&mut self, tick: u64, terrain: &Terrain) {
        let barrages = || terrain.epaves.iter().filter(|x| x.barre);
        let connues = self.tiles.get(&terrain.id).map(|e| &e.barrages);
        if barrages().all(|x| connues.is_some_and(|b| b.contains_key(&x.rang))) {
            return;
        }
        let e = self.tiles.entry(terrain.id).or_default();
        e.barrages = barrages().map(|x| (x.rang, BarrageDEpave { centre: x.centre, cases: x.cases.clone() })).collect();
        (e.version, self.version) = (tick, tick);
    }

    /// Les épaves de `rangs` de la tile `t` sont dégagées.
    fn degager(&mut self, tick: u64, t: TileId, rangs: impl Iterator<Item = u32>) {
        let mut rangs = rangs.peekable();
        if rangs.peek().is_none() {
            return;
        }
        let e = self.tiles.entry(t).or_default();
        for rang in rangs {
            e.degagees.insert(rang);
            e.barrages.remove(&rang);
        }
        (e.version, self.version) = (tick, tick);
    }
}

/// Retient les épaves que le génie dégage, avant que le terrain ne les perde.
pub(super) fn retenir(
    tick: Res<Tick>,
    actives: Res<super::TilesActives>,
    tiles: Query<&TileActive>,
    mut degagees: MessageReader<Debloquer>,
    mut epaves: ResMut<Epaves>,
) {
    for d in degagees.read().filter(|d| d.de == Rouverture::Epaves) {
        let Some(tile) = actives.0.get(&d.tile).and_then(|&e| tiles.get(e).ok()) else { continue };
        epaves.degager(tick.0, d.tile, tile.terrain.epaves_sous(&d.cases).map(|x| x.rang));
    }
}

/// Découvre les barrages des tiles qui entrent en service.
pub(super) fn decouvrir(tick: Res<Tick>, tiles: Query<&TileActive, Added<TileActive>>, mut epaves: ResMut<Epaves>) {
    for tile in tiles.iter().filter(|t| t.terrain.epaves.iter().any(|x| x.barre)) {
        epaves.decouvrir(tick.0, &tile.terrain);
    }
}

crate::etat::format::sauver_struct!(BarrageDEpave { centre, cases });
crate::etat::format::sauver_struct!(EpavesTile { version, degagees, barrages });
crate::etat::format::sauver_struct!(Epaves { tiles, version });
