//! **Fumée au sol** (A-06) : ce que les incendies laissent voir et respirer sous leur vent. La loi est
//! dans [`beta1_common::fumee`], que suit aussi le client.
//!
//! Toutes les 10 s, juste après le compte des cases en feu ([`super::tempete`]), chaque tile active que
//! la fumée gagne reçoit un **voile** : la visibilité dans chacune de ses mailles de 250 m. Zombies et
//! tireurs y voient moins loin ; qui la respire à pied s'y intoxique ([`crate::unites::flammes`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::fumee::{Voile, maille, voile};
use beta1_common::geo::{Pos, TileId};
use beta1_common::vue::Conditions;

use super::Incendies;
use super::tempete::PERIODE;
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::tiles::TilesActives;

/// Les voiles se posent (phase Perception) : avant que quiconque n'y regarde.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Voilement;

/// Voile de fumée des tiles actives qui en ont un.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Voiles(BTreeMap<TileId, Voile>);

impl Voiles {
    /// Aucune tile active n'est dans la fumée.
    pub fn est_vide(&self) -> bool {
        self.0.is_empty()
    }

    /// Visibilité (m) que laisse la fumée dans chaque maille de la tile `t`, si elle en a.
    pub fn tile(&self, t: TileId) -> Option<&Voile> {
        self.0.get(&t)
    }

    /// Visibilité (m) que laisse la fumée en `p` ; `None` : pas de fumée.
    pub fn en(&self, p: Pos) -> Option<f32> {
        let p = p.normalized();
        self.tile(p.tile).map(|v| v[maille(p)])
    }

    /// Conditions de vue `c` en `p`, sa fumée comprise.
    pub fn conditions(&self, c: Conditions, p: Pos) -> Conditions {
        self.en(p).map_or(c, |v| c.enfumees(v))
    }
}

/// Pose les voiles, au tick qui suit le compte des cases en feu.
pub(super) fn voiler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (horloge, meteo): (Res<Horloge>, Res<Meteo>),
    (incendies, actives): (Res<Incendies>, Res<TilesActives>),
    mut voiles: ResMut<Voiles>,
) {
    if !(tick.0 + PERIODE - 1).is_multiple_of(PERIODE) || (incendies.foyers.is_empty() && voiles.0.is_empty()) {
        return;
    }
    let emission = catalogue.feu().map_or(0.0, |r| r.fumee);
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let tiles = actives.0.keys().filter(|_| emission > 0.0 && !incendies.foyers.is_empty());
    voiles.0 = tiles
        .filter_map(|&t| {
            let centre = Pos { tile: t, local: [0.0; 2] };
            let (reel, tempete) = (ciel.meteo(centre).vent_ms(), incendies.tempete.vent(centre));
            let vent = [reel[0] + tempete[0], reel[1] + tempete[1]];
            Some((t, voile(emission, &incendies.foyers, t, vent)?))
        })
        .collect();
}

crate::etat::format::sauver_newtype!(Voiles);
