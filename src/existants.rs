//! Les unités qui existent, pour qui tient une liste d'unités : véhicules et aéronefs, de ceux qu'ils portent.

use std::collections::HashSet;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::app::{Tick, secondes};
use crate::unites::Unite;

/// Période où un porteur raye de sa liste ceux qui n'existent plus (ticks) : 1 s.
const PERIODE_RADIATION: u64 = secondes(1);

/// Les unités qui existent. Qui est à bord s'écrit deux fois, sur l'unité ([`crate::unites::ABord`]) et dans la liste de qui la porte :
/// une mort ou un rapatriement à bord n'ôte que la première, et le porteur s'en sert pour tenir la sienne.
#[derive(SystemParam)]
pub struct Existants<'w, 's> {
    tick: Res<'w, Tick>,
    unites: Query<'w, 's, &'static Unite>,
}

impl Existants<'_, '_> {
    /// Leurs numéros, au tick où les listes se tiennent ; `None` aux autres.
    pub fn releve(&self) -> Option<HashSet<u32>> {
        self.tick.0.is_multiple_of(PERIODE_RADIATION).then(|| self.unites.iter().map(|u| u.numero).collect())
    }
}
