//! Reprise d'un instantané au démarrage.
//!
//! Le monde repart de l'état de l'instantané au lieu du scénario : même tick,
//! même hash d'état. L'heure du tick 0 est recalée par l'appelant
//! ([`crate::meteo::Horloge::reprise`]) : le tick repris est maintenant. Chaque domaine remet
//! les sections qu'il a inscrites ([`crate::etat`]), une fois, avant le premier tick, comme
//! une restauration de base de données, qui passe sous l'application.

use std::sync::Arc;

use bevy::prelude::*;

use super::Entete;
use crate::app::{Tick, TickDeDepart};
use crate::etat::{self, Etat};

/// Instantané à reprendre.
#[derive(Debug)]
pub struct Reprise {
    /// En-tête (tick, hash d'état).
    pub entete: Entete,
    /// État.
    pub etat: Etat,
}

/// Remplace, après tous les autres plugins, ce qu'ils ont posé d'après le scénario.
pub struct ReprisePlugin(pub Arc<Reprise>);

impl Plugin for ReprisePlugin {
    fn build(&self, _app: &mut App) {}

    fn finish(&self, app: &mut App) {
        if let Err(e) = reprendre(app.world_mut(), &self.0) {
            error!("reprise : {e}");
            app.world_mut().write_message(AppExit::error());
        }
    }
}

/// Pose l'état de `r` dans `world`.
fn reprendre(world: &mut World, r: &Reprise) -> Result<(), String> {
    let e = &r.entete;
    world.insert_resource(Tick(e.tick));
    world.insert_resource(TickDeDepart(e.tick));
    crate::determinisme::reprendre(world, e.tick, e.hash);
    etat::reprendre(world, &r.etat)?;
    info!("reprise du tick {} : {} sections, {} entités", e.tick, r.etat.len(), world.entities().count_spawned());
    Ok(())
}
