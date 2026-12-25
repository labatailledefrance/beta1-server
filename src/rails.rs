//! Voies ferrées (D-03) : le réseau national où roulent les trains ([`crate::trains`]), ses gares et ses coupures.
//!
//! - Le **réseau** ([`Reseau`]) vient de la publication (`rails.bin`), et ne change jamais : ses voies, leur
//!   longueur, où elles mènent, d'où vient leur courant (G-04), et le quai de chaque gare. Sans ce fichier, il n'y a
//!   ni voie ni train.
//! - Les **coupures** ([`VoiesCoupees`]) sont son état : un cratère coupe les voies au sol qu'il touche, le régiment
//!   de chemin de fer les répare (B-05).
//! - Le **chemin** d'un train d'une gare à l'autre s'y cherche ([`chemin`]), et dit ce qui l'empêche de passer.
//!
//! Encore simplifié : les ponts ferrés ne se détruisent pas, et l'électrification réelle ne compte pas (décision).

pub mod chemin;
mod coupures;
mod reseau;

use bevy::prelude::*;

pub use coupures::{Coupure, VoiesCoupees};
pub use reseau::{Convoi, Halte, Passage, Reseau};

use crate::app::Phase;
use crate::catalogue::Catalogue;
use crate::energie::Source;
use crate::etat::Inscrire;
use crate::lieux::Lieux;
use crate::tiles::Donnees;

/// Réparation des voies (phase Nettoyage) : qui en lit les coupures se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reparations;

/// Plugin des voies ferrées.
pub struct RailsPlugin;

impl Plugin for RailsPlugin {
    fn build(&self, app: &mut App) {
        let reseau = lire(app.world());
        app.inscrire_ressource::<VoiesCoupees>("rails.coupees");
        app.insert_resource(reseau)
            .init_resource::<VoiesCoupees>()
            .add_systems(FixedUpdate, coupures::creuser.in_set(crate::explosions::Effets))
            .add_systems(FixedUpdate, coupures::reparer.in_set(Phase::Nettoyage).in_set(Reparations));
    }
}

/// Le réseau de la publication, et les quais de ses gares.
fn lire(world: &World) -> Reseau {
    let debut = std::time::Instant::now();
    let Some(publication) = world.get_resource::<Donnees>().and_then(|d| d.0.clone()) else { return Reseau::default() };
    let Some(rails) = publication.rails() else {
        warn!("rails.bin absent ou illisible : ni voie ferrée, ni train");
        return Reseau::default();
    };
    let communes = publication.communes().unwrap_or_default();
    let mut reseau = Reseau::new(rails, |p| Source::en(&communes, p));
    let (lieux, catalogue) = (world.resource::<Lieux>(), world.resource::<Catalogue>());
    let gares = lieux.types(catalogue).filter_map(|(k, t)| {
        let escale = t.escale.filter(|e| e.rail)?;
        Some((k, lieux.position(k)?, escale.portee))
    });
    let gares: Vec<_> = gares.collect();
    let toutes = gares.len();
    reseau.rattacher(gares.into_iter());
    info!(
        "voies ferrées : {} voies, {} gares sur {toutes} ont un quai, prêt en {:.1} s",
        reseau.voies(),
        reseau.haltes().len(),
        debut.elapsed().as_secs_f32()
    );
    reseau
}

#[cfg(test)]
mod tests;
