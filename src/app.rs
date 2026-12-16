//! L'`App` de simulation et le flux d'un tick : le seul endroit où le lire (F-01).
//!
//! Bevy sans rendu (`MinimalPlugins`), exécuteur multi-thread, 20 Hz. Un tick
//! parcourt toujours les mêmes [`Phase`], dans le même ordre, comme un paquet
//! traverse une chaîne netfilter. Chaque plugin range ses systèmes dans une
//! phase ; à l'intérieur d'une phase, deux systèmes qui touchent la même
//! donnée doivent déclarer leur ordre : la détection d'ambiguïté de Bevy est
//! en **erreur**, le serveur refuse de démarrer sinon (A-12).
//!
//! **Cadence** (A-02) : quand les ticks prennent plus que leur budget, le temps du jeu
//! ralentit pour tous, par paliers ([`PALIERS`] : ×1, ×0,5, ×0,25, ×0,125), au lieu de
//! rattraper son retard par rafales de ticks. Comme un serveur qui freine ses clients pour ne
//! pas tomber. Le palier se règle sur la durée mesurée des ticks : il n'entre ni dans le hash
//! d'état ni dans l'instantané (la simulation ne change pas, seul son rythme). Le retard pris
//! sur l'heure réelle reste, comme pendant un arrêt (A-13) ; la reprise suivante le recale.
//! Un tick très long mais isolé ne compte que pour [`PLAFOND`] fois son budget : il ne fait pas
//! ralentir le temps à lui seul. Il laisse une trace au journal, phase par phase ([`LONG`]).
//!
//! ```text
//! FixedFirst   le tick avance
//! FixedUpdate  Entrees (ordres, chantiers posés, météo) → Tiles (cases bâties fermées) →
//!              Perception → Decision → Mouvement (vols, largages) → Combat (tirs, explosions,
//!              feu, souffle, brûlures) → Logistique (embarquement, plein, bombes, matériaux,
//!              travail des chantiers) → Nettoyage → Sortie
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// Paliers de la cadence du temps, en pour cent du temps réel (A-02).
pub const PALIERS: [u8; 4] = [100, 50, 25, 12];
/// Lissage de la durée des ticks : environ 2 s de ticks.
const LISSAGE: f32 = 1.0 / 40.0;
/// Le palier descend quand les ticks prennent plus de cette part de leur budget.
const SEUIL_BAS: f32 = 0.9;
/// Il remonte quand ils prendraient moins de cette part du budget du palier au-dessus…
const SEUIL_HAUT: f32 = 0.6;
/// … pendant ce nombre de ticks (30 s).
const TENUE_HAUT: u32 = 30 * TICKS_PER_SECOND;
/// Ticks au moins entre deux changements de palier (2 s).
const TENUE: u32 = 2 * TICKS_PER_SECOND;
/// Un tick compte au plus pour tant de fois son budget : un à-coup isolé ne ralentit pas le temps.
const PLAFOND: f32 = 4.0;
/// Durée (ms) au-delà de laquelle un tick est écrit au journal avec celle de ses phases.
const LONG: f32 = 250.0;
/// Ticks au moins entre deux de ces traces (10 s).
const ENTRE_TRACES: u32 = 10 * TICKS_PER_SECOND;

/// Durée des phases du tick en cours : hors de la simulation.
#[derive(Resource, Debug, Default)]
struct Phases {
    /// Fin de la phase précédente.
    depuis: Option<Instant>,
    /// Phases finies et leur durée (ms).
    finies: Vec<(Phase, f32)>,
    /// Ticks depuis la dernière trace.
    trace: u32,
}

/// Note la fin de la phase `phase`.
fn finir_phase(phase: Phase) -> impl FnMut(ResMut<Phases>) {
    move |mut p: ResMut<Phases>| {
        let maintenant = Instant::now();
        if let Some(d) = p.depuis.replace(maintenant) {
            p.finies.push((phase, (maintenant - d).as_secs_f32() * 1000.0));
        }
    }
}

/// Phases qui ont pris au moins 5 % d'un tick de `ms`, les plus longues d'abord.
fn detail(finies: &[(Phase, f32)], ms: f32) -> String {
    let mut l: Vec<_> = finies.iter().filter(|x| x.1 >= ms * 0.05).collect();
    l.sort_by(|a, b| b.1.total_cmp(&a.1));
    l.iter().map(|(p, d)| format!("{p:?} {d:.0} ms")).collect::<Vec<_>>().join(", ")
}

/// Cadence du temps (A-02) et durée mesurée des ticks : hors de la simulation.
#[derive(Resource, Debug, Clone)]
pub struct Cadence {
    /// Rang du palier en vigueur dans [`PALIERS`].
    palier: usize,
    /// Durée d'un tick (ms), lissée.
    pub charge_ms: f32,
    /// Vitesse de l'essai local (`--vitesse`), que la cadence multiplie.
    vitesse: u8,
    debut: Option<Instant>,
    /// Ticks depuis le dernier changement de palier.
    depuis: u32,
    /// Ticks de suite où le palier au-dessus tiendrait.
    marge: u32,
}

impl Default for Cadence {
    fn default() -> Self {
        Cadence { palier: 0, charge_ms: 0.0, vitesse: 1, debut: None, depuis: 0, marge: 0 }
    }
}

impl Cadence {
    /// Cadence en vigueur, en pour cent du temps réel.
    pub fn pourcent(&self) -> u8 {
        PALIERS[self.palier]
    }

    /// Budget d'un tick (ms) au palier `k` : 50 ms à ×1, le double à ×0,5…
    fn budget(k: usize) -> f32 {
        tick_duration().as_secs_f32() * 1000.0 * 100.0 / f32::from(PALIERS[k])
    }

    /// Compte un tick de `ms` millisecondes ; rend le palier s'il change.
    pub fn compter(&mut self, ms: f32) -> Option<u8> {
        let ms = ms.min(PLAFOND * Cadence::budget(self.palier));
        self.charge_ms = if self.charge_ms == 0.0 { ms } else { self.charge_ms + (ms - self.charge_ms) * LISSAGE };
        self.depuis = self.depuis.saturating_add(1);
        let avant = self.palier;
        if self.palier > 0 && self.charge_ms < SEUIL_HAUT * Cadence::budget(self.palier - 1) {
            self.marge += 1;
        } else {
            self.marge = 0;
        }
        if self.depuis >= TENUE {
            if self.charge_ms > SEUIL_BAS * Cadence::budget(self.palier) && self.palier + 1 < PALIERS.len() {
                self.palier += 1;
            } else if self.marge >= TENUE_HAUT {
                self.palier -= 1;
            }
        }
        (self.palier != avant).then(|| {
            (self.depuis, self.marge) = (0, 0);
            self.pourcent()
        })
    }

    /// Vitesse relative du temps virtuel : la vitesse de l'essai, à la cadence en vigueur.
    fn relative(&self) -> f32 {
        f32::from(self.vitesse.max(1)) * f32::from(self.pourcent()) / 100.0
    }
}

fn chronometrer(mut cadence: ResMut<Cadence>, mut phases: ResMut<Phases>) {
    let maintenant = Instant::now();
    cadence.debut = Some(maintenant);
    phases.depuis = Some(maintenant);
    phases.finies.clear();
}

/// Mesure le tick qui finit et règle la cadence : le temps virtuel, qui fait avancer les
/// ticks, va à la vitesse de l'essai multipliée par la cadence.
fn regler_cadence(
    tick: Res<Tick>,
    mut cadence: ResMut<Cadence>,
    mut phases: ResMut<Phases>,
    mut temps: ResMut<Time<Virtual>>,
) {
    let Some(debut) = cadence.debut.take() else { return };
    let ms = debut.elapsed().as_secs_f32() * 1000.0;
    phases.trace = phases.trace.saturating_add(1);
    if ms > LONG && phases.trace >= ENTRE_TRACES {
        phases.trace = 0;
        warn!("tick {} long : {ms:.0} ms ({})", tick.0, detail(&phases.finies, ms));
    }
    if let Some(p) = cadence.compter(ms) {
        if p < 100 {
            warn!("le serveur ne suit plus ({:.0} ms par tick) : temps ralenti à {p} %", cadence.charge_ms);
        } else {
            info!("le serveur suit de nouveau ({:.0} ms par tick) : temps à 100 %", cadence.charge_ms);
        }
        temps.set_relative_speed(cadence.relative());
    }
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

    /// Caméra de départ des clients : le premier groupe du scénario, sinon sa première
    /// formation, sinon la tile au milieu des tiles actives.
    pub fn camera(&self) -> Pos {
        if let Some(g) = self.scenario.as_ref().and_then(|s| s.groupes.first()) {
            return g.position;
        }
        if let Some(f) = self.scenario.as_ref().and_then(|s| s.formations.first()) {
            return f.position;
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
/// changent pas (A-02). La [`Cadence`] s'y applique encore.
pub fn accelerer(app: &mut App, vitesse: u8) {
    let vitesse = vitesse.max(1);
    let relative = {
        let mut cadence = app.world_mut().resource_mut::<Cadence>();
        cadence.vitesse = vitesse;
        cadence.relative()
    };
    let mut temps = app.world_mut().resource_mut::<Time<Virtual>>();
    temps.set_relative_speed(relative);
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
    // Cadence : réglée sur la durée réelle des ticks, seulement quand la boucle suit l'horloge.
    app.init_resource::<Cadence>();
    if paced {
        app.insert_resource(Phases { trace: ENTRE_TRACES, ..default() });
        app.add_systems(FixedFirst, chronometrer.before(avancer)).add_systems(FixedLast, regler_cadence);
        let phases = [Entrees, Tiles, Perception, Decision, Mouvement, Combat, Logistique, Nettoyage, Sortie];
        for (k, &p) in phases.iter().enumerate() {
            let fin = finir_phase(p).after(p);
            match phases.get(k + 1) {
                Some(&suivante) => app.add_systems(FixedUpdate, fin.before(suivante)),
                None => app.add_systems(FixedUpdate, fin),
            };
        }
    }
    // Organigramme du départ (D-01) : les formations du scénario, et les groupes à déployer.
    let (organigramme, groupes) =
        monde.scenario.as_ref().map(|s| crate::commandement::deplier(&monde.catalogue, s)).unwrap_or_default();
    // Tiles du scénario, et celles où il place des groupes et des aéronefs.
    let mut tiles_initiales: Vec<TileId> = monde
        .scenario
        .as_ref()
        .map(|s| {
            s.tiles_actives
                .iter()
                .copied()
                .chain(tiles_des_groupes(groupes.iter().map(|(_, g)| g)))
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
    // Les groupes à bord d'un navire ne dégagent rien : ils ne sont pas à terre.
    let a_terre = groupes.iter().filter(|(_, g)| g.navire.is_none());
    app.insert_resource(crate::zombies::Degages(a_terre.map(|(_, g)| (g.position, g.rayon_degage)).collect()));
    app.insert_resource(organigramme);
    app.insert_resource(crate::unites::GroupesEnAttente(groupes));
    app.add_plugins((
        CataloguePlugin(monde.catalogue),
        TilesPlugin { publication: monde.publication, scenario: tiles_initiales },
        RoutesPlugin { graphe },
        ZombiesPlugin,
        (crate::commandement::CommandementPlugin, UnitesPlugin),
        (AeronefsPlugin, crate::navigation::NavigationPlugin, NaviresPlugin),
        VehiculesPlugin,
        LogistiquePlugin,
        DeterminismePlugin,
        MeteoPlugin,
        (FrappesPlugin, LargagesPlugin),
        IncendiesPlugin,
        ConstructionsPlugin,
        CorpsPlugin,
        // Le contrôle après les zombies : leurs compteurs de départ.
        (
            crate::sante::SantePlugin,
            crate::alertes::AlertesPlugin,
            crate::controle::ControlePlugin,
            crate::actions::ActionsPlugin,
        ),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_cadence_descend_par_paliers_et_remonte_lentement() {
        let mut c = Cadence::default();
        assert_eq!(c.pourcent(), 100);
        // Un tick lent isolé ne change rien.
        assert_eq!(c.compter(200.0), None);
        // Même de plusieurs secondes, sur un serveur à l'aise ; un à-coup par minute non plus.
        let mut c = Cadence::default();
        for k in 0..5000 {
            assert_eq!(c.compter(if k % 1200 == 600 { 4500.0 } else { 20.0 }), None, "tick {k}");
        }
        let mut c = Cadence::default();
        // 60 ms par tick : au-delà de 90 % des 50 ms, il descend à ×0,5 après la tenue.
        let changements: Vec<u8> = (0..100).filter_map(|_| c.compter(60.0)).collect();
        assert_eq!(changements, [50]);
        // À ×0,5, le budget est de 100 ms : 60 ms tiennent.
        assert!((0..200).all(|_| c.compter(60.0).is_none()));
        assert!((c.relative() - 0.5).abs() < 1e-6);
        // 20 ms par tick : il remonte, mais seulement après 30 s de marge.
        let mut n = 0;
        let mut remonte = None;
        while remonte.is_none() && n < 2000 {
            remonte = c.compter(20.0);
            n += 1;
        }
        assert_eq!(remonte, Some(100));
        assert!(n > TENUE_HAUT as usize, "{n} ticks");
        // Très lent : il descend jusqu'au dernier palier, jamais plus bas.
        let mut c = Cadence { vitesse: 4, ..Cadence::default() };
        let tous: Vec<u8> = (0..1000).filter_map(|_| c.compter(2000.0)).collect();
        assert_eq!(tous, [50, 25, 12]);
        assert!((c.relative() - 0.48).abs() < 1e-6);
    }

    #[test]
    fn la_trace_donne_les_phases_qui_comptent() {
        let finies = [(Phase::Entrees, 2.0), (Phase::Decision, 900.0), (Phase::Combat, 80.0)];
        assert_eq!(detail(&finies, 1000.0), "Decision 900 ms, Combat 80 ms");
    }
}
