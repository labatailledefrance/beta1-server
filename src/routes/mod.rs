//! Routes : réseau routier national et recherche de chemin (A-07, B-03, P-09).
//!
//! Le graphe de la publication (`graphe.bin`) se charge **dans un thread à
//! part** dès le démarrage (France : environ 50 s, 9 Go) : la simulation tourne
//! pendant ce temps. Le réseau entre en service au tick [`EN_SERVICE`], fixé
//! d'avance, que le tick attend si le chargement n'est pas fini : le monde à un
//! tick donné ne dépend pas de la vitesse du disque (A-12).
//!
//! Sans publication de tiles, pas de réseau ([`Routes`] reste vide).
//!
//! À venir : accroche d'une position au réseau, itinéraires en tâche de fond à
//! tick fixé, coupures par personnalisation partielle (P-09).

pub mod classes;
pub mod grille;
pub mod itineraire;
pub mod requete;
pub mod reseau;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use bevy::prelude::*;

use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
pub use reseau::{Accroche, Chemin, PointRoute, Reseau};

/// Tick de mise en service du réseau : 60 s après le démarrage.
pub const EN_SERVICE: u64 = crate::app::secondes(60);

/// Réseau routier, une fois en service.
#[derive(Resource, Default, Clone)]
pub struct Routes(pub Option<Arc<Reseau>>);

/// Chargement en cours.
#[derive(Resource, Default)]
struct Chargement(Mutex<Option<JoinHandle<Result<Reseau, String>>>>);

/// Plugin des routes : `graphe` est le fichier du graphe, s'il y en a un.
pub struct RoutesPlugin {
    /// `graphe.bin` de la publication.
    pub graphe: Option<PathBuf>,
}

impl Plugin for RoutesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Routes>()
            .init_resource::<Chargement>()
            .add_systems(FixedUpdate, mettre_en_service.in_set(Phase::Entrees).run_if(au_tick_de_service));
    }

    fn finish(&self, app: &mut App) {
        let Some(chemin) = self.graphe.clone() else { return };
        let classes = app.world().resource::<Catalogue>().itineraires().to_vec();
        let tache = std::thread::Builder::new().name("routes".into()).spawn(move || {
            let debut = std::time::Instant::now();
            let octets = std::fs::read(&chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
            let graphe = beta1_common::graph::RoadGraph::decode(&octets)
                .map_err(|_| format!("{} : graphe illisible", chemin.display()))?;
            drop(octets);
            // Structure livrée par la chaîne, à côté du graphe (publications récentes).
            let cch = chemin.with_file_name("cch.bin");
            let cch = cch.exists().then_some(cch);
            let (r, refus) = Reseau::charger(graphe, &classes, cch.as_deref());
            match (&cch, refus) {
                (_, Some(e)) => warn!("routes : {e} ; structure CCH construite"),
                (Some(_), None) => info!("routes : structure CCH lue (cch.bin), projetée en mémoire"),
                (None, None) => info!("routes : pas de cch.bin, structure CCH construite"),
            }
            info!(
                "réseau routier : {} nœuds, {} arêtes, {} classes, prêt en {:.1} s",
                r.graphe.node_count(),
                r.graphe.edge_count(),
                r.classes(),
                debut.elapsed().as_secs_f32()
            );
            Ok(r)
        });
        match tache {
            Ok(t) => *app.world().resource::<Chargement>().0.lock().unwrap_or_else(PoisonError::into_inner) = Some(t),
            Err(e) => error!("routes : thread de chargement impossible : {e}"),
        }
    }
}

/// Tick de mise en service : [`EN_SERVICE`] ; à la reprise d'un instantané plus tardif, le
/// premier tick (le réseau était en service avant l'arrêt), que la simulation attend.
fn au_tick_de_service(tick: Res<Tick>, depart: Res<crate::app::TickDeDepart>) -> bool {
    let service = if depart.0 == 0 { EN_SERVICE } else { (depart.0 + 1).max(EN_SERVICE) };
    tick.0 == service
}

/// Met le réseau en service ; attend la fin du chargement au besoin.
fn mettre_en_service(chargement: Res<Chargement>, mut routes: ResMut<Routes>, mut sortie: MessageWriter<AppExit>) {
    let Some(t) = chargement.0.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
    match t.join() {
        Ok(Ok(r)) => routes.0 = Some(Arc::new(r)),
        Ok(Err(e)) => {
            // Comme une tile illisible : on s'arrête plutôt que de jouer sans le réseau des données.
            error!("routes : {e}");
            sortie.write(AppExit::error());
        }
        Err(_) => {
            error!("routes : le chargement a paniqué");
            sortie.write(AppExit::error());
        }
    }
}
