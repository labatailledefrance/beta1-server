//! Piles des optiques de nuit (A-11) : une optique use celles que porte son soldat (D-05), et sans elles il ne voit plus
//! la nuit que de ses yeux ([`beta1_common::catalogue::TypeUnite::nuit`]).
//!
//! - Elle ne sert que la nuit, au sol : à bord, ou au repos dans une tile sûre, elle est éteinte.
//! - À l'arrêt là où il y a du **courant** (sa région, un groupe électrogène en marche), les piles se rechargent peu à
//!   peu ; un groupe proche démarre pour elles ([`Brancher`]).
//! - Ailleurs, à moitié vides, il les change au dépôt à sa portée ([`A_CHANGER`]).

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{ReglesSante, TypeUnite};
use beta1_common::geo::{Pos, TileId};

use super::{Activite, H, plein};
use crate::energie::{Brancher, Courant, GroupesDesBases, Source};
use crate::lumieres::nuit;
use crate::meteo::Ciel;

/// Part de ses piles sous laquelle un soldat en change.
pub const A_CHANGER: f32 = 0.5;
/// Part de ses piles sous laquelle il fait démarrer un groupe : pas à chaque goutte de courant.
const A_BRANCHER: f32 = 0.95;

/// D'où vient le courant.
#[derive(SystemParam)]
pub(super) struct Prises<'w, 's> {
    courant: Courant<'w>,
    groupes: Res<'w, GroupesDesBases>,
    branches: MessageWriter<'w, Brancher>,
    /// Source de chaque tile où un soldat a rechargé : les régions ne bougent pas.
    sources: Local<'s, BTreeMap<TileId, Source>>,
}

impl Prises<'_, '_> {
    /// Il y a du courant en `p` ; `demarrer` : sinon, un groupe proche devrait se mettre en marche.
    fn en(&mut self, p: Pos, demarrer: bool) -> bool {
        let centre = Pos { tile: p.tile, local: [0.0; 2] };
        let source = *self.sources.entry(p.tile).or_insert_with(|| self.courant.source(centre));
        if self.courant.donne(source) {
            return true;
        }
        if demarrer {
            self.branches.write(Brancher(p));
        }
        self.groupes.portent(p)
    }
}

/// Ce que les optiques trouvent à ce tick : où il fait nuit, où l'on recharge.
pub(super) struct Optiques<'a, 'w, 's> {
    r: ReglesSante,
    ciel: Ciel<'a>,
    prises: Prises<'w, 's>,
    /// Tiles déjà vues : il y fait nuit.
    nuits: BTreeMap<TileId, bool>,
}

impl<'a, 'w, 's> Optiques<'a, 'w, 's> {
    pub(super) fn new(r: ReglesSante, ciel: Ciel<'a>, prises: Prises<'w, 's>) -> Self {
        Optiques { r, ciel, prises, nuits: BTreeMap::new() }
    }

    /// Les `piles` d'un soldat de type `ty`, une période plus tard ; `sure` : il se repose dans une tile sûre.
    pub(super) fn suivre(&mut self, ty: &TypeUnite, a: &Activite, sure: bool, piles: f32) -> f32 {
        let Some(p) = a.pos.filter(|_| ty.optique && a.a_bord.is_none()) else { return piles };
        let plein = plein(Some(ty)).piles;
        let sert = !sure && *self.nuits.entry(p.tile).or_insert_with(|| nuit(self.ciel.conditions(p.tile)));
        let reste = if sert { (piles - self.r.piles_par_heure * H).max(0.0) } else { piles };
        if a.arret && reste < plein && self.prises.en(p, reste < plein * A_BRANCHER) {
            return (reste + self.r.recharge_par_heure * H).min(plein);
        }
        reste
    }
}
