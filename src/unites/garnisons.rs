//! Garnisons des lieux (LOCATIONS, règles communes) : une fois par seconde, combien de personnes gardent
//! chaque lieu de la carte. Comptent celles qui sont à terre dans son emprise, en état de travailler, d'un métier
//! et d'un régiment que son type admet ([`Catalogue::garde`]) ; ni celles d'un véhicule, ni celles d'un navire.

use std::collections::BTreeMap;

use bevy::prelude::*;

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

/// Branche le compte des garnisons sur le plugin des unités.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_ressource::<Garnisons>("unites.garnisons")
        .init_resource::<Garnisons>()
        .add_systems(FixedUpdate, compter.in_set(Phase::Perception));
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
        if sante.is_some_and(|s| !s.peut_travailler()) {
            continue;
        }
        let regiment = sante.and_then(|s| s.regiment);
        for (k, _) in lieux.autour(m.pos) {
            let compte = |t| catalogue.garde(t, u.genre, regiment);
            if lieux.exigee(k) > 0 && lieux.genre(&catalogue, k).is_some_and(compte) {
                let n = nombres.entry(k).or_default();
                *n = n.saturating_add(1);
            }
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
