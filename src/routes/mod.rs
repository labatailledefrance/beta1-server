//! Routes : réseau routier national et recherche de chemin (A-07, B-03, P-09).
//!
//! Le graphe de la publication (`graphe.bin`) se charge **dans un thread à
//! part** ([`Chargement`]). Le serveur le lance au tout début de son démarrage,
//! avant l'index des tiles et la carte marine, qui se font pendant ce temps, et
//! le premier tick l'attend ([`Chargement::attendre`]) : les ticks qui tournaient
//! pendant le chargement calaient par moments (200 à 300 ms, sans doute ses
//! allocations de plusieurs Go). Le
//! réseau entre en service au tick [`EN_SERVICE`], fixé d'avance, que le tick
//! attend si le chargement n'est pas fini (`--check`, `--determinism`) : le monde à
//! un tick donné ne dépend pas de la vitesse de la machine (A-12). Sur srv, France
//! entière, il prend environ 36 s, dont 13 s de décodage du graphe (la section des
//! points, décompressée d'un tenant, en fait 11), 5 s de lecture de la structure CCH
//! et 2 s de personnalisation par classe d'itinéraire.
//!
//! Sans publication de tiles, pas de réseau ([`Routes`] reste vide).
//!
//! Le réseau se coupe en cours de partie ([`coupures`]) : ponts endommagés ou détruits par le
//! souffle des explosions ([`ponts`]), cratères (B-05), gravats des bâtiments effondrés
//! ([`gravats`]), constructions bâties en travers ([`barrages`]).

pub mod barrages;
pub mod classes;
pub mod coupures;
mod enclaves;
mod gravats;
pub mod grille;
pub mod itineraire;
pub mod partielle;
pub mod poids;
pub mod ponts;
pub mod requete;
pub mod reseau;
pub mod vue;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use bevy::prelude::*;

use crate::app::{Phase, Tick};
use crate::catalogue::{Catalogue, ChargePont, ClasseItineraire};
use crate::etat::Inscrire;
pub use coupures::{Coupures, ReseauModifie};
pub use reseau::{Accroche, Chemin, PointRoute, Reseau};

/// Tick de mise en service du réseau : 60 s après le démarrage.
pub const EN_SERVICE: u64 = crate::app::secondes(60);

/// Réseau routier, une fois en service.
#[derive(Resource, Default, Clone)]
pub struct Routes(pub Option<Arc<Reseau>>);

/// Chargement du réseau en cours, dans un thread à part.
#[derive(Resource, Default)]
pub struct Chargement(Mutex<Option<JoinHandle<Result<Reseau, String>>>>);

impl Chargement {
    /// Lance le chargement de `graphe` (et du `cch.bin` d'à côté) pour les classes d'itinéraires
    /// et avec les charges de ponts du `catalogue`, dans un thread à part.
    pub fn lancer(graphe: PathBuf, catalogue: &Catalogue) -> Chargement {
        let (classes, charges) = (catalogue.itineraires().to_vec(), catalogue.charges_ponts().to_vec());
        match std::thread::Builder::new().name("routes".into()).spawn(move || charger(&graphe, &classes, &charges)) {
            Ok(t) => Chargement(Mutex::new(Some(t))),
            Err(e) => {
                error!("routes : thread de chargement impossible : {e}");
                Chargement::default()
            }
        }
    }

    /// Confie à `app` un chargement lancé avant elle ([`Chargement::lancer`]), avant que ses
    /// plugins finissent leur construction : le plugin n'en lance pas d'autre.
    pub fn confier(self, app: &mut App) {
        let tache = self.prendre();
        if tache.is_some() {
            *app.world().resource::<Chargement>().verrou() = tache;
        }
    }

    /// Attend la fin du chargement lancé, sans le prendre : [`mettre_en_service`] le reprend à
    /// son tick. Rend la durée de l'attente.
    pub fn attendre(&self) -> std::time::Duration {
        let debut = std::time::Instant::now();
        while self.verrou().as_ref().is_some_and(|t| !t.is_finished()) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        debut.elapsed()
    }

    fn prendre(&self) -> Option<JoinHandle<Result<Reseau, String>>> {
        self.verrou().take()
    }

    fn verrou(&self) -> std::sync::MutexGuard<'_, Option<JoinHandle<Result<Reseau, String>>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Mise en service du réseau et coupures du tick appliquées : qui lit [`Routes`] en
/// [`Phase::Entrees`] se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReseauAJour;

/// Plugin des routes : `graphe` est le fichier du graphe, s'il y en a un.
pub struct RoutesPlugin {
    /// `graphe.bin` de la publication.
    pub graphe: Option<PathBuf>,
}

impl Plugin for RoutesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Coupures>("routes.coupures").inscrire_ressource::<ponts::Ponts>("routes.ponts");
        app.init_resource::<Routes>()
            .init_resource::<Chargement>()
            .init_resource::<Coupures>()
            .init_resource::<ponts::Ponts>()
            .init_resource::<barrages::Barrages>()
            .init_resource::<vue::VueCoupures>()
            .add_message::<ReseauModifie>()
            .add_systems(
                FixedUpdate,
                (
                    (mettre_en_service, gravats::couper_au_service, barrages::couper_au_service)
                        .chain()
                        .run_if(au_tick_de_service),
                    coupures::appliquer,
                )
                    .chain()
                    .in_set(Phase::Entrees)
                    .in_set(ReseauAJour),
            )
            // Avec le terrain, qui prend au même tick les cases fermées et rouvertes au précédent.
            .add_systems(FixedUpdate, barrages::suivre.in_set(crate::tiles::Expiration))
            .add_systems(FixedUpdate, (ponts::souffler, coupures::creuser).chain().in_set(crate::explosions::Effets))
            .add_systems(
                FixedUpdate,
                (
                    ponts::remettre.after(crate::explosions::combler),
                    gravats::couper,
                    vue::publier.after(crate::rails::Reparations),
                )
                    .chain()
                    .in_set(Phase::Nettoyage),
            );
    }

    fn finish(&self, app: &mut App) {
        let mut tache = app.world().resource::<Chargement>().verrou();
        // Déjà lancé par le serveur au début de son démarrage ([`Chargement::confier`]).
        if tache.is_some() {
            return;
        }
        let Some(chemin) = self.graphe.clone() else { return };
        *tache = Chargement::lancer(chemin, app.world().resource::<Catalogue>()).prendre();
    }
}

/// Charge le réseau : graphe et charges de ponts écrites à la main, structure CCH (lue à côté, ou
/// construite), personnalisation de chaque classe d'itinéraire, index.
fn charger(chemin: &std::path::Path, classes: &[ClasseItineraire], charges: &[ChargePont]) -> Result<Reseau, String> {
    let debut = std::time::Instant::now();
    let octets = std::fs::read(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
    let mut graphe = beta1_common::graph::RoadGraph::decode(&octets)
        .map_err(|_| format!("{} : graphe illisible", chemin.display()))?;
    drop(octets);
    let limites = ponts::limiter(&mut graphe, charges);
    if !charges.is_empty() {
        info!("routes : charge limite du mod sur {limites} ouvrages du graphe ({} ponts)", charges.len());
    }
    // Structure livrée par la chaîne, à côté du graphe (publications récentes).
    let cch = chemin.with_file_name("cch.bin");
    let cch = cch.exists().then_some(cch);
    let (r, refus) = Reseau::charger(graphe, classes, cch.as_deref());
    match (&cch, refus) {
        (_, Some(e)) => warn!("routes : {e} ; structure CCH construite"),
        (Some(_), None) => info!("routes : structure CCH lue (cch.bin), projetée en mémoire"),
        (None, None) => info!("routes : pas de cch.bin, structure CCH construite"),
    }
    info!(
        "réseau routier : {} nœuds, {} arêtes, {} classes, prêt en {:.1} s",
        r.graphe().node_count(),
        r.graphe().edge_count(),
        r.classes(),
        debut.elapsed().as_secs_f32()
    );
    Ok(r)
}

/// Tick de mise en service : [`EN_SERVICE`] ; à la reprise d'un instantané plus tardif, le
/// premier tick (le réseau était en service avant l'arrêt), que la simulation attend.
fn au_tick_de_service(tick: Res<Tick>, depart: Res<crate::app::TickDeDepart>) -> bool {
    let service = if depart.0 == 0 { EN_SERVICE } else { (depart.0 + 1).max(EN_SERVICE) };
    tick.0 == service
}

/// Met le réseau en service, avec les coupures d'avant l'arrêt s'il y en a ; attend la fin du
/// chargement au besoin.
fn mettre_en_service(
    chargement: Res<Chargement>,
    mut routes: ResMut<Routes>,
    mut coupures: ResMut<Coupures>,
    mut sortie: MessageWriter<AppExit>,
) {
    let Some(t) = chargement.0.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
    match t.join() {
        Ok(Ok(r)) => routes.0 = Some(coupures.mettre_en_service(r)),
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
