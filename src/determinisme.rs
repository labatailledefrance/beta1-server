//! Hash d'état (A-12) : même valeur quel que soit le nombre de threads, ce
//! que la CI vérifie à 1 et 16 threads.
//!
//! C'est une **chaîne** : chaque calcul repart du précédent, comme un checksum de réplication
//! vérifié à chaque transaction, si bien qu'une divergence passagère se voit encore à la fin.
//! Le test de déterminisme et les essais qui comparent deux mondes le calculent à chaque tick
//! ([`HashParTick`]) ; en partie, il ne l'est qu'aux ticks des instantanés, qui le portent.
//!
//! Il part du hash du catalogue et de l'identifiant de la publication de
//! tiles : deux serveurs aux mods ou aux données différents n'ont jamais le
//! même hash d'état. Il prend ensuite, à chaque calcul, la prévision météo en vigueur (une
//! entrée du monde, comme un ordre) et l'empreinte de chaque section de l'état ([`crate::etat`]) :
//! tout ce qu'un instantané garde, octet pour octet, et rien d'autre.

use bevy::ecs::message::signal_message_update_system;
use bevy::prelude::*;

use beta1_common::rng::hash3;

use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::etat::{Etat, relever};
use crate::meteo::Meteo;
use crate::tiles::Donnees;

/// Ensemble du calcul du hash d'état, le tick fini.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hachage;

/// Hash de l'état au dernier tick où il a été calculé.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateHash(pub u64);

/// Tick du dernier calcul : deux relevés du même tick n'avancent la chaîne qu'une fois.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HacheAu(Option<u64>);

impl HacheAu {
    /// Ce tick, s'il y a eu un calcul.
    pub fn tick(self) -> Option<u64> {
        self.0
    }
}

/// Hash d'état calculé à chaque tick ; sinon, comme en partie, seulement avec les instantanés.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HashParTick(pub bool);

/// Plugin du hash d'état ; demande les ressources [`Catalogue`] et [`Donnees`].
pub struct DeterminismePlugin;

impl Plugin for DeterminismePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<StateHash>().init_resource::<HacheAu>().init_resource::<HashParTick>();
        // Avant le signal des messages de Bevy, le seul autre système de la fin du tick.
        app.configure_sets(FixedPostUpdate, Hachage.before(signal_message_update_system)).add_systems(
            FixedPostUpdate,
            (|w: &mut World| drop(hacher(w))).in_set(Hachage).run_if(|x: Res<HashParTick>| x.0),
        );
    }

    fn finish(&self, app: &mut App) {
        let catalogue = app.world().resource::<Catalogue>().hash_court();
        let publication = match &app.world().resource::<Donnees>().0 {
            Some(p) => u64::from_le_bytes(blake3::hash(p.id.as_bytes()).as_bytes()[..8].try_into().unwrap_or([0; 8])),
            None => 0,
        };
        app.insert_resource(StateHash(hash3(catalogue, publication, 0)));
    }
}

/// Relève l'état de ce tick et avance la chaîne jusqu'à lui.
pub fn hacher(world: &mut World) -> Etat {
    let etat = relever(world);
    let tick = world.resource::<Tick>().0;
    if world.resource::<HacheAu>().0 != Some(tick) {
        let h = hash3(world.resource::<StateHash>().0, tick, world.resource::<Meteo>().run() as u64);
        let h = etat.empreintes().zip(0..).fold(h, |h, (e, k)| hash3(h, e, k));
        reprendre(world, tick, h);
    }
    etat
}

/// Condition : le hash d'état a été calculé à ce tick.
pub fn hache_a_ce_tick(tick: Res<Tick>, au: Res<HacheAu>) -> bool {
    au.0 == Some(tick.0)
}

/// Le hash du tick `tick` est `hash` (reprise d'un instantané).
pub fn reprendre(world: &mut World, tick: u64, hash: u64) {
    world.insert_resource(StateHash(hash));
    world.insert_resource(HacheAu(Some(tick)));
}
