//! L'`App` de simulation et le flux d'un tick : le seul endroit où le lire (F-01).
//!
//! Bevy sans rendu (`MinimalPlugins`), exécuteur multi-thread, 20 Hz. Un tick
//! parcourt toujours les mêmes [`Phase`], dans le même ordre, comme un paquet
//! traverse une chaîne netfilter. Chaque plugin range ses systèmes dans une
//! phase ; à l'intérieur d'une phase, deux systèmes qui touchent la même
//! donnée doivent déclarer leur ordre : la détection d'ambiguïté de Bevy est
//! en **erreur**, le serveur refuse de démarrer sinon (A-12).
//!
//! ```text
//! FixedFirst   le tick avance
//! FixedUpdate  Entrees (ordres, chantiers posés, météo) → Tiles (cases bâties fermées) →
//!              Perception → Decision → Mouvement (vols, largages) → Combat (tirs, explosions,
//!              feu, souffle, brûlures) → Logistique (embarquement, plein, bombes, matériaux,
//!              travail des chantiers) → Nettoyage → Sortie
//! ```

use std::sync::Arc;
use std::time::Duration;

use bevy::app::ScheduleRunnerPlugin;
use bevy::ecs::schedule::{LogLevel, ScheduleBuildSettings, ScheduleLabel};
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Depart, TICKS_PER_SECOND};

use crate::aeronefs::{AeronefsPlugin, tiles_des_aeronefs};
use crate::catalogue::{Catalogue, CataloguePlugin, Scenario};
use crate::constructions::ConstructionsPlugin;
use crate::corps::CorpsPlugin;
use crate::determinisme::DeterminismePlugin;
use crate::frappes::FrappesPlugin;
use crate::incendies::IncendiesPlugin;
use crate::largages::LargagesPlugin;
use crate::logistique::LogistiquePlugin;
use crate::meteo::MeteoPlugin;
use crate::navires::{NaviresPlugin, tiles_des_navires};
use crate::routes::RoutesPlugin;
use crate::sauvegarde::reprise::{Reprise, ReprisePlugin};
use crate::tiles::{Publication, TilesPlugin};
use crate::unites::{UnitesPlugin, tiles_des_groupes};
use crate::vehicules::VehiculesPlugin;
use crate::zombies::ZombiesPlugin;

/// Phases d'un tick, dans l'ordre.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Ordres des joueurs, météo et autres entrées, appliqués à ce tick.
    Entrees,
    /// Activation et désactivation des tiles, terrain.
    Tiles,
    /// Ce que chacun voit, entend, sent.
    Perception,
    /// IA des zombies et des unités : buts, réflexes (D-02).
    Decision,
    /// Déplacements.
    Mouvement,
    /// Tirs, morsures, explosions.
    Combat,
    /// Consommation, production, transport.
    Logistique,
    /// Retrait des morts, fin des tâches.
    Nettoyage,
    /// Hash d'état, envoi aux clients.
    Sortie,
}

/// Tick où la partie a (re)démarré : 0, ou celui de l'instantané repris. Ce qui a lieu
/// à un tick fixé après le démarrage (tiles du scénario, mise en service du réseau)
/// se compte à partir de lui.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickDeDepart(pub u64);

/// Tick courant ; seul `app.rs` l'écrit, en `FixedFirst`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick(pub u64);

/// Durée d'un tick.
pub fn tick_duration() -> Duration {
    Duration::from_secs(1) / TICKS_PER_SECOND
}

/// Rend l'ambiguïté fatale dans un schedule du jeu.
fn ambiguite_en_erreur(app: &mut App, label: impl ScheduleLabel) {
    app.edit_schedule(label, |s| {
        s.set_build_settings(ScheduleBuildSettings { ambiguity_detection: LogLevel::Error, ..default() });
    });
}

/// Ce qui définit un monde au démarrage : catalogue, tiles, scénario.
pub struct Monde {
    /// Catalogue chargé et validé.
    pub catalogue: Catalogue,
    /// Publication de tiles ; `None` : tout est mer (tests, CI).
    pub publication: Option<Arc<Publication>>,
    /// Scénario joué ; `None` : rien au départ (tests d'un plugin seul).
    pub scenario: Option<Scenario>,
    /// Instantané repris : le monde repart de son état au lieu du scénario.
    pub reprise: Option<Arc<Reprise>>,
}

/// Population de départ des tiles, telle que le `Welcome` la donne aux clients.
#[derive(Resource, Debug, Clone)]
pub struct DepartEnCours(pub Depart);

/// Scénario joué, en lecture seule pendant la partie.
#[derive(Resource, Debug, Clone, Default)]
pub struct ScenarioEnCours(pub Option<Scenario>);

impl Monde {
    /// Monde du scénario `scenario` du catalogue.
    pub fn new(catalogue: Catalogue, publication: Option<Arc<Publication>>, scenario: &str) -> Result<Monde, String> {
        let s = catalogue.scenario(scenario).ok_or_else(|| {
            let ids: Vec<&str> = catalogue.scenarios().iter().map(|s| s.id.as_str()).collect();
            format!("scénario « {scenario} » absent du catalogue (scénarios : {})", ids.join(", "))
        })?;
        let scenario = Some(s.clone());
        Ok(Monde { catalogue, publication, scenario, reprise: None })
    }

    /// Population de départ des tiles (protocole) : publication, densité, zones peuplées.
    pub fn depart(&self) -> Depart {
        let publication = self.publication.as_ref().map_or_else(|| "0".to_owned(), |p| p.id.clone());
        match &self.scenario {
            Some(s) => Depart {
                publication,
                densite: s.densite_zombies,
                zones: s.zones_peuplees.iter().filter(|&&z| z < 8).fold(0u8, |m, &z| m | 1 << z),
                sans_zombie: s.sans_zombie.clone(),
            },
            None => Depart { publication, densite: 0.0, zones: 0, sans_zombie: Vec::new() },
        }
    }

    /// Caméra de départ des clients : le premier groupe du scénario, sinon la
    /// tile au milieu des tiles actives.
    pub fn camera(&self) -> Pos {
        if let Some(g) = self.scenario.as_ref().and_then(|s| s.groupes.first()) {
            return g.position;
        }
        let tiles = self.scenario.as_ref().map(|s| s.tiles_actives.as_slice()).unwrap_or_default();
        let n = tiles.len().max(1) as i64;
        let ix = tiles.iter().map(|t| t.ix as i64).sum::<i64>() / n;
        let iy = tiles.iter().map(|t| t.iy as i64).sum::<i64>() / n;
        Pos { tile: TileId { ix: ix as i32, iy: iy as i32 }, local: [0.0, 0.0] }
    }
}

/// Monde sans données ni tile active : celui des tests d'un plugin seul.
impl From<Catalogue> for Monde {
    fn from(catalogue: Catalogue) -> Monde {
        Monde { catalogue, publication: None, scenario: None, reprise: None }
    }
}

/// Temps accéléré (essai local, tournage) : le temps virtuel va `vitesse` fois plus vite,
/// la boucle enchaîne autant de ticks par tick de 50 ms réelles ; les ticks eux-mêmes ne
/// changent pas (A-02).
pub fn accelerer(app: &mut App, vitesse: u8) {
    let vitesse = vitesse.max(1);
    let mut temps = app.world_mut().resource_mut::<Time<Virtual>>();
    temps.set_relative_speed(f32::from(vitesse));
    // Bevy borne le pas virtuel *après* l'accélération (250 ms par mise à jour) : sans ce
    // relèvement, le temps n'irait pas plus vite que ×5.
    temps.set_max_delta(Duration::from_millis(250) * u32::from(vitesse));
}

/// `App` de simulation, catalogue chargé. `paced` : boucle à 20 Hz réels
/// (sinon les ticks s'enchaînent sans attente, pour les tests et le
/// déterminisme).
pub fn app(monde: impl Into<Monde>, threads: usize, paced: bool) -> App {
    let monde = monde.into();
    let mut app = App::new();
    let wait = if paced { tick_duration() } else { Duration::ZERO };
    app.add_plugins(
        MinimalPlugins
            .set(TaskPoolPlugin { task_pool_options: TaskPoolOptions::with_num_threads(threads) })
            .set(ScheduleRunnerPlugin::run_loop(wait)),
    );
    app.insert_resource(Time::<Fixed>::from_duration(tick_duration()));
    ambiguite_en_erreur(&mut app, FixedFirst);
    ambiguite_en_erreur(&mut app, FixedPreUpdate);
    ambiguite_en_erreur(&mut app, FixedUpdate);
    ambiguite_en_erreur(&mut app, FixedPostUpdate);
    ambiguite_en_erreur(&mut app, FixedLast);
    use Phase::*;
    app.configure_sets(
        FixedUpdate,
        (Entrees, Tiles, Perception, Decision, Mouvement, Combat, Logistique, Nettoyage, Sortie).chain(),
    );
    let depart = monde.reprise.as_ref().map_or(0, |r| r.entete.tick);
    app.insert_resource(Tick(depart)).insert_resource(TickDeDepart(depart)).add_systems(FixedFirst, avancer);
    // Tiles du scénario, et celles où il place des groupes et des aéronefs.
    let mut tiles_initiales: Vec<TileId> = monde
        .scenario
        .as_ref()
        .map(|s| {
            s.tiles_actives
                .iter()
                .copied()
                .chain(tiles_des_groupes(&s.groupes))
                .chain(tiles_des_aeronefs(&s.aeronefs))
                .chain(tiles_des_navires(&s.navires))
                .chain(crate::constructions::tiles_des_constructions(&monde.catalogue, &s.constructions))
                .collect()
        })
        .unwrap_or_default();
    tiles_initiales.sort_unstable();
    tiles_initiales.dedup();
    // Reprise : les tiles de l'instantané sont chargées avant le premier tick ([`ReprisePlugin`]).
    if monde.reprise.is_some() {
        tiles_initiales.clear();
    }
    let graphe = monde.publication.as_ref().map(|p| p.racine.join("graphe.bin")).filter(|f| f.is_file());
    app.insert_resource(DepartEnCours(monde.depart()));
    app.insert_resource(ScenarioEnCours(monde.scenario));
    app.add_plugins((
        CataloguePlugin(monde.catalogue),
        TilesPlugin { publication: monde.publication, scenario: tiles_initiales },
        RoutesPlugin { graphe },
        ZombiesPlugin,
        UnitesPlugin,
        (AeronefsPlugin, NaviresPlugin),
        VehiculesPlugin,
        LogistiquePlugin,
        DeterminismePlugin,
        MeteoPlugin,
        (FrappesPlugin, LargagesPlugin),
        IncendiesPlugin,
        ConstructionsPlugin,
        CorpsPlugin,
        // Le contrôle après les zombies : leurs compteurs de départ.
        (crate::sante::SantePlugin, crate::alertes::AlertesPlugin, crate::controle::ControlePlugin),
    ));
    // Ajoutée la dernière : elle remplace ce que les autres ont posé d'après le scénario.
    if let Some(r) = monde.reprise {
        app.add_plugins(ReprisePlugin(r));
    }
    app
}

fn avancer(mut tick: ResMut<Tick>) {
    tick.0 += 1;
}

/// Construit tous les schedules sans rien exécuter : rend les ambiguïtés et
/// autres erreurs de construction (`--check`, tests de chaque plugin).
pub fn verifier(app: &mut App) -> Result<(), String> {
    preparer(app);
    let world = app.world_mut();
    let labels: Vec<_> = world.resource::<Schedules>().iter().map(|(_, s)| s.label()).collect();
    let mut erreurs = Vec::new();
    for label in labels {
        // Un schedule à la fois : `initialize` a besoin de la ressource `Schedules`.
        world.schedule_scope(label, |world, schedule| {
            if let Err(e) = schedule.initialize(world) {
                erreurs.push(format!("{label:?} : {}", e.to_string(schedule.graph(), world)));
            }
        });
    }
    if erreurs.is_empty() { Ok(()) } else { Err(erreurs.join("\n")) }
}

/// Exécute `ticks` ticks en temps virtuel, sans attente (test de déterminisme).
pub fn avancer_de(app: &mut App, ticks: u64) {
    preparer(app);
    // Exactement un pas de FixedUpdate par update.
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(tick_duration()));
    let fin = app.world().resource::<Tick>().0 + ticks;
    while app.world().resource::<Tick>().0 < fin {
        app.update();
    }
}

/// Termine la construction des plugins (`finish`, `cleanup`), comme le fait `App::run`.
fn preparer(app: &mut App) {
    if app.plugins_state() == bevy::app::PluginsState::Ready {
        app.finish();
        app.cleanup();
    }
}
