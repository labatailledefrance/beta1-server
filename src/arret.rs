//! Arrêt propre au signal (H-07) : Kubernetes envoie SIGTERM au serveur, PID 1 de son conteneur,
//! puis le tue au bout de son délai de grâce. À la fin du tick en cours, le monde est relevé une
//! dernière fois ([`sauvegarde::dernier`]) et la partie s'arrête : au redémarrage, elle reprend
//! là, pas à l'instantané d'avant.
//!
//! Avant le premier tick, il n'y a rien à sauver : le signal arrête tout de suite. Un second
//! signal n'attend plus.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bevy::ecs::message::signal_message_update_system;
use bevy::prelude::*;

use crate::app::Tick;
use crate::determinisme::Hachage;
use crate::enregistrement::Reperes;
use crate::sauvegarde::{self, Instantanes};

const DEMARRAGE: u8 = 0;
const EN_PARTIE: u8 = 1;
const DEMANDE: u8 = 2;

/// Où en est le serveur, partagé avec le thread des signaux.
#[derive(Resource, Debug, Clone, Default)]
pub struct Arret(Arc<AtomicU8>);

impl Arret {
    /// Écoute SIGTERM, SIGINT et SIGHUP pour le reste du processus.
    pub fn installer() -> Arret {
        let arret = Arret::default();
        let recu = arret.clone();
        if let Err(e) = ctrlc::set_handler(move || recu.signal()) {
            warn!("signaux : {e} ; l'arrêt sera brutal");
        }
        arret
    }

    fn signal(&self) {
        match self.0.compare_exchange(EN_PARTIE, DEMANDE, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => {}
            Err(DEMARRAGE) => std::process::exit(0),
            Err(_) => std::process::exit(1),
        }
    }

    /// Le premier tick va tourner : un signal attend désormais la fin du tick.
    pub fn commencer(&self) {
        self.0.store(EN_PARTIE, Ordering::SeqCst);
    }

    /// Demande l'arrêt à la fin du tick.
    pub fn demander(&self) {
        self.0.store(DEMANDE, Ordering::SeqCst);
    }
}

/// Arrête la partie à la fin du tick où l'arrêt est demandé.
pub struct ArretPlugin(pub Arret);

impl Plugin for ArretPlugin {
    fn build(&self, app: &mut App) {
        // Le dernier instantané calcule le hash d'état : l'enregistrement en fait son dernier repère (A-12).
        app.insert_resource(self.0.clone()).add_systems(
            FixedPostUpdate,
            arreter
                .after(Hachage)
                .after(Instantanes)
                .before(Reperes)
                .before(signal_message_update_system)
                .run_if(demande),
        );
    }
}

fn demande(arret: Option<Res<Arret>>) -> bool {
    arret.is_some_and(|a| a.0.load(Ordering::SeqCst) == DEMANDE)
}

fn arreter(world: &mut World) {
    // Une seule fois, même si plusieurs ticks se rattrapent.
    world.remove_resource::<Arret>();
    info!("arrêt demandé : fin de la partie au tick {}", world.resource::<Tick>().0);
    sauvegarde::dernier(world);
    world.write_message(AppExit::Success);
}
