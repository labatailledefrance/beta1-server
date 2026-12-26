//! Garnisons des lieux (LOCATIONS, règles communes) : une fois par seconde, combien de personnes gardent
//! chaque lieu de la carte. Comptent celles qui sont à terre dans son emprise, en état de travailler, d'un métier
//! et d'un régiment que son type admet ([`Catalogue::garde`]) ; ni celles d'un véhicule, ni celles d'un navire.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::{Mobile, Unite};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::lieux::Lieux;
use crate::sante::Sante;

/// Période du compte (ticks) : 1 s.
const PERIODE: u64 = secondes(1);

/// Garnison des lieux qui en ont une.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Garnisons {
    /// Personnes par lieu (son indice, [`Lieux`]), jamais 0.
    pub nombres: BTreeMap<u32, u16>,
    /// Change à chaque changement (le réseau le suit).
    pub version: u64,
}

crate::etat::format::sauver_struct!(Garnisons { nombres, version });

/// Le compte des garnisons (phase Perception) : qui lit [`Garnisons`] dans cette phase se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Comptage;

/// Branche le compte des garnisons sur le plugin des unités.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_ressource::<Garnisons>("unites.garnisons")
        .init_resource::<Garnisons>()
        .add_systems(FixedUpdate, compter.in_set(Phase::Perception).in_set(Comptage));
}

/// Les lieux que garde cette unité, là où elle est (`p`) : ni malade, ni d'un métier ou d'un régiment que leur type n'admet pas.
pub(super) fn gardes<'a>(
    (catalogue, lieux): (&'a Catalogue, &'a Lieux),
    u: &'a Unite,
    p: Pos,
    sante: Option<&Sante>,
) -> impl Iterator<Item = u32> + 'a {
    let regiment = sante.and_then(|s| s.regiment);
    let ici = sante.is_none_or(Sante::peut_travailler).then(|| lieux.autour(p)).into_iter().flatten();
    ici.map(|(k, _)| k).filter(move |&k| {
        lieux.exigee(k) > 0 && lieux.genre(catalogue, k).is_some_and(|t| catalogue.garde(t, u.genre, regiment))
    })
}

/// Compte les gardes, et dit au journal quel lieu ouvre ou ferme.
fn compter(
    (tick, catalogue, lieux): (Res<Tick>, Res<Catalogue>, Res<Lieux>),
    // À bord, une unité n'a pas de `Mobile`.
    unites: Query<(&Unite, &Mobile, Option<&Sante>)>,
    mut garnisons: ResMut<Garnisons>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut nombres: BTreeMap<u32, u16> = BTreeMap::new();
    for (u, m, sante) in &unites {
        for k in gardes((&catalogue, &lieux), u, m.pos, sante) {
            let n = nombres.entry(k).or_default();
            *n = n.saturating_add(1);
        }
    }
    if garnisons.nombres == nombres {
        return;
    }
    let tenu = |de: &BTreeMap<u32, u16>, k: u32| de.get(&k).is_some_and(|n| *n >= lieux.exigee(k));
    for (&k, n) in &nombres {
        if tenu(&nombres, k) && !tenu(&garnisons.nombres, k) {
            info!("lieu tenu : {} ({n} personnes)", lieux.nom(k));
        }
    }
    for &k in garnisons.nombres.keys() {
        if tenu(&garnisons.nombres, k) && !tenu(&nombres, k) {
            info!("lieu perdu : {}", lieux.nom(k));
        }
    }
    *garnisons = Garnisons { nombres, version: tick.0 };
}
