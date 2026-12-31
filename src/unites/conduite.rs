//! Conduite des véhicules sans équipage : ceux qui n'en ont jamais eu (SYSTEMES.md, véhicules civils trouvés), et les
//! véhicules ouverts dont il a été mordu ([`EquipagesMordus`]). Un de leurs passagers les conduit. Les autres véhicules
//! ont un équipage implicite.
//!
//! Sans passager apte, un tel véhicule ne roule pas et garde son ordre, comme un véhicule à sec : il part dès que quelqu'un
//! monte à bord. Ses armes de bord se taisent.

use std::collections::BTreeSet;

use bevy::prelude::*;

use super::{ABord, EquipagesMordus, Unite};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::paquets::parcourir;
use crate::sante::Sante;
use crate::vehicules::Carburant;

/// Véhicules que personne à bord ne peut conduire, par numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct SansConducteur(pub BTreeSet<u32>);

/// Relève les véhicules sans conducteur (phase Decision, avant que quiconque ne roule).
pub(super) fn relever(
    (tick, catalogue, mordus): (Res<Tick>, Res<Catalogue>, Res<EquipagesMordus>),
    vehicules: Query<&Unite, With<Carburant>>,
    a_bord: Query<(&ABord, Option<&Sante>)>,
    mut sans: ResMut<SansConducteur>,
) {
    let a_conduire = |u: &&Unite| {
        let vehicule = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref());
        vehicule.is_some_and(|v| v.conducteur) || mordus.perdu(u.numero, tick.0)
    };
    let mut arretes: BTreeSet<u32> = vehicules.iter().filter(a_conduire).map(|u| u.numero).collect();
    if !arretes.is_empty() {
        // Presque tous sont à bord de la flotte : les quelques-uns qui conduisent, parmi des dizaines de milliers.
        let conduit = |(a, s): (&ABord, Option<&Sante>)| {
            (arretes.contains(&a.vehicule) && s.is_none_or(Sante::peut_travailler)).then_some(a.vehicule)
        };
        for vehicule in parcourir(&a_bord, conduit) {
            arretes.remove(&vehicule);
        }
    }
    // Écrit s'il change : la vue ne revoit les véhicules qu'à ce moment.
    if sans.0 != arretes {
        sans.0 = arretes;
    }
}

crate::etat::format::sauver_newtype!(SansConducteur);
