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
use crate::app::{self, Monde, Tick, TickDeDepart};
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

/// Reprend vraiment `r` dans `monde`, sans jouer un tick, puis relève l'état obtenu : le même que celui de l'instantané,
/// sinon une section s'est perdue ou s'est lue de travers. La réponse de `--partie-gardee`, avant une mise à jour.
pub fn essayer(mut monde: Monde, r: Reprise, threads: usize) -> Result<(), String> {
    let r = Arc::new(r);
    monde.reprise = Some(r.clone());
    let mut app = app::app(monde, threads, false);
    app::verifier(&mut app)?;
    if app.should_exit().is_some_and(|x| x.is_error()) {
        return Err("l'état de l'instantané est refusé (voir le journal)".to_owned());
    }
    match etat::relever(app.world_mut()).differences(&r.etat) {
        d if d.is_empty() => Ok(()),
        d => Err(format!("une fois repris, l'état n'est plus le même : {}", d.join(", "))),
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
