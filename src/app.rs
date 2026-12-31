//! L'`App` de simulation et le flux d'un tick : le seul endroit où le lire (F-01).
//!
//! Bevy sans rendu (`MinimalPlugins`), 20 Hz, les systèmes l'un après l'autre, leurs
//! boucles sur tous les threads ([`ALaFilePlugin`]). Un tick parcourt toujours les mêmes
//! [`Phase`], dans le même ordre, comme un paquet traverse une chaîne netfilter. Chaque
//! plugin range ses systèmes dans une phase ; dans une phase, deux systèmes qui touchent la même
//! donnée doivent déclarer leur ordre : la détection d'ambiguïté de Bevy est
//! en **erreur**, le serveur refuse de démarrer sinon (A-12).
//!
//! **Cadence** (A-02) : quand les ticks prennent plus que leur budget, le temps du jeu
//! ralentit pour tous, par paliers ([`PALIERS`] : de dixième en dixième), au lieu de
//! rattraper son retard par rafales de ticks. Comme un serveur qui freine ses clients pour ne
//! pas tomber, et pas plus qu'il ne faut : il va droit au premier palier qui suffit, dans un sens
//! comme dans l'autre. Le palier se règle sur la durée mesurée des ticks : il n'entre ni dans le hash
//! d'état ni dans l'instantané (la simulation ne change pas, seul son rythme). Le retard pris
//! sur l'heure réelle reste, comme pendant un arrêt (A-13) ; la reprise suivante le recale.
//! Un tick très long mais isolé ne compte que pour [`PLAFOND`] fois son budget : il ne fait pas
//! ralentir le temps à lui seul. Il laisse une trace au journal, phase par phase ([`LONG`]).
//!
//! **Bilan** : chaque minute ([`BILAN`]), une ligne du journal donne la durée des ticks
//! (médiane, 99ᵉ centile, maximum) et, phase par phase, sa part du tick, ses durées et les
//! cœurs qu'elle occupe en moyenne (temps de calcul du processus ÷ temps réel). Comme la latence
//! par endpoint d'un service : une phase à 1 cœur est séquentielle, quel que soit le nombre de
//! threads. Le temps de calcul compte tous les threads du processus, réseau et tâches de fond
//! compris.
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
use bevy::ecs::entity::Entities;
use bevy::ecs::schedule::{LogLevel, ScheduleBuildSettings, ScheduleLabel, SingleThreadedExecutor};
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Depart, TICKS_PER_SECOND};
use beta1_common::surcharges::Retouches;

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
use crate::sauvegarde::Saison;
use crate::sauvegarde::reprise::{Reprise, ReprisePlugin};
use crate::telemetrie::traces::TickFini;
use crate::tiles::{Publication, ReglesTerrain, TilesPlugin};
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

/// Durée d'un tick (s).
pub const DT: f32 = 1.0 / TICKS_PER_SECOND as f32;

/// Paliers de la cadence du temps, en pour cent du temps réel (A-02).
pub const PALIERS: [u8; 10] = [100, 90, 80, 70, 60, 50, 40, 30, 20, 12];

/// Ticks de `n` secondes. Toute durée en ticks s'écrit ainsi, ou par [`fraction`] et
/// [`ticks_de`], jamais en nombre de ticks : la cadence ne s'écrit qu'une fois, dans
/// `TICKS_PER_SECOND` (règle `duree-en-ticks` d'analyse.toml).
pub const fn secondes(n: u64) -> u64 {
    n * TICKS_PER_SECOND as u64
}

/// C'est le tour, au tick `tick`, d'un travail fait tous les `periode` ticks, `decalage` ticks après ceux qui se font à la
/// seconde ronde. Les travaux lourds qui n'attendent rien les uns des autres se décalent ainsi, chacun à son tick : tous
/// au même, ils le faisaient durer deux fois son budget, chaque seconde.
pub const fn a_son_tour(tick: u64, periode: u64, decalage: u64) -> bool {
    tick % periode == decalage % periode
}

/// Ticks de `num`/`den` seconde (`fraction(1, 2)` : une demi-seconde).
pub const fn fraction(num: u64, den: u64) -> u64 {
    num * TICKS_PER_SECOND as u64 / den
}

/// Ticks d'une durée du catalogue en secondes, arrondie vers zéro.
pub fn ticks_de(secondes: f32) -> u64 {
    (secondes * TICKS_PER_SECOND as f32) as u64
}
/// Lissage de la durée des ticks : environ 2 s de ticks.
const LISSAGE: f32 = 1.0 / 40.0;
/// Le palier descend quand les ticks prennent plus de cette part de leur budget.
const SEUIL_BAS: f32 = 0.9;
/// Il remonte quand ils prendraient moins de cette part du budget du palier au-dessus…
const SEUIL_HAUT: f32 = 0.8;
/// … pendant ce nombre de ticks (20 s) : moins que les travaux faits toutes les 30 s, dont l'à-coup le retiendrait en bas.
const TENUE_HAUT: u32 = secondes(20) as u32;
/// Ticks au moins entre deux changements de palier (2 s).
const TENUE: u32 = 2 * TICKS_PER_SECOND;
/// Un tick compte au plus pour tant de fois son budget : un à-coup isolé ne ralentit pas le temps.
const PLAFOND: f32 = 4.0;
/// Durée (ms) au-delà de laquelle un tick est écrit au journal avec celle de ses phases.
const LONG: f32 = 250.0;
/// Ticks au moins entre deux de ces traces (10 s).
const ENTRE_TRACES: u32 = 10 * TICKS_PER_SECOND;
/// Durée de la fenêtre du bilan des ticks au journal.
const BILAN: Duration = Duration::from_secs(60);

/// Un tick sur tant est suivi en temps de calcul : le lire demande au noyau de faire la somme de tous les threads, un par
/// joueur, et chaque fin de phase le lirait. Un de moins qu'il n'y en a dans une seconde : d'un suivi à l'autre, tous les
/// ticks de la seconde y passent.
const SUIVI_CPU: u64 = secondes(1) - 1;

/// Phase finie : durée et, si le tick est suivi, temps de calcul du processus pendant ce temps (ms).
type Finie = (Phase, f32, Option<f32>);

/// Durée des phases du tick en cours et bilan de la fenêtre : hors de la simulation.
#[derive(Resource, Debug, Default)]
struct Phases {
    /// Fin de la phase précédente.
    depuis: Option<Instant>,
    /// Temps de calcul du processus à la fin de la phase précédente, dans un tick suivi.
    cpu_depuis: Option<Duration>,
    /// Temps de calcul du processus au début du tick, s'il est suivi.
    cpu_tick: Option<Duration>,
    /// Ticks chronométrés : un sur [`SUIVI_CPU`] est suivi.
    comptes: u64,
    /// Phases finies.
    finies: Vec<Finie>,
    /// Ticks depuis la dernière trace.
    trace: u32,
    /// Ticks de la fenêtre en cours.
    bilan: Bilan,
}

/// Temps de calcul du processus, tous ses threads confondus.
#[cfg(unix)]
pub(crate) fn temps_cpu() -> Option<Duration> {
    use rustix::time::{ClockId, clock_gettime};
    let t = clock_gettime(ClockId::ProcessCPUTime);
    Some(Duration::new(t.tv_sec as u64, t.tv_nsec as u32))
}

/// Temps de calcul du processus : non mesuré hors d'Unix.
#[cfg(not(unix))]
pub(crate) fn temps_cpu() -> Option<Duration> {
    None
}

/// Temps de calcul (ms) entre deux lectures de [`temps_cpu`].
fn cpu_ms(avant: Option<Duration>, apres: Option<Duration>) -> Option<f32> {
    Some(apres?.saturating_sub(avant?).as_secs_f32() * 1000.0)
}

/// Note la fin de la phase `phase`.
fn finir_phase(phase: Phase) -> impl FnMut(ResMut<Phases>) {
    move |mut p: ResMut<Phases>| {
        let maintenant = Instant::now();
        let cpu = p.cpu_depuis.and_then(|_| temps_cpu());
        let cpu_avant = std::mem::replace(&mut p.cpu_depuis, cpu);
        if let Some(d) = p.depuis.replace(maintenant) {
            p.finies.push((phase, (maintenant - d).as_secs_f32() * 1000.0, cpu_ms(cpu_avant, cpu)));
        }
    }
}

/// Phases qui ont pris au moins 5 % d'un tick de `ms`, les plus longues d'abord.
fn detail(finies: &[Finie], ms: f32) -> String {
    let mut l: Vec<_> = finies.iter().filter(|x| x.1 >= ms * 0.05).collect();
    l.sort_by(|a, b| b.1.total_cmp(&a.1));
    l.iter().map(|(p, d, _)| format!("{p:?} {d:.0} ms")).collect::<Vec<_>>().join(", ")
}

/// Médiane, 99ᵉ centile et maximum de durées (ms), pour le journal.
fn quantiles(durees: &[f32]) -> String {
    let mut v = durees.to_vec();
    v.sort_by(f32::total_cmp);
    let q = |x: f32| v.get(((v.len().max(1) - 1) as f32 * x).round() as usize).copied().unwrap_or(0.0);
    format!("p50 {:.1}, p99 {:.1}, max {:.1} ms", q(0.5), q(0.99), q(1.0))
}

/// Cœurs occupés en moyenne, pour le journal.
fn coeurs(x: f32) -> String {
    format!("{x:.1} cœur{}", if x >= 2.0 { "s" } else { "" })
}

/// Ticks d'une fenêtre de [`BILAN`] : durées et temps de calcul, phase par phase.
#[derive(Debug, Default)]
struct Bilan {
    /// Début de la fenêtre et temps de calcul du processus à cet instant.
    debut: Option<(Instant, Option<Duration>)>,
    /// Durée de chaque tick (ms).
    ticks: Vec<f32>,
    /// Par phase (`None` : hors des phases, au début et à la fin du tick) : durée à chaque
    /// tick, puis temps de calcul et durée cumulés des ticks suivis (ms).
    phases: Vec<(Option<Phase>, Vec<f32>, [f32; 2])>,
}

impl Bilan {
    /// Compte un tick de `ms`, dont `cpu` ms de calcul, et ses phases finies.
    fn ajouter(&mut self, ms: f32, cpu: Option<f32>, finies: &[Finie]) {
        self.ticks.push(ms);
        let (mut reste, mut reste_cpu) = (ms, cpu);
        for &(p, d, c) in finies {
            self.compter(Some(p), d, c);
            reste -= d;
            reste_cpu = reste_cpu.zip(c).map(|(r, c)| r - c);
        }
        self.compter(None, reste.max(0.0), reste_cpu.map(|c| c.max(0.0)));
    }

    fn compter(&mut self, phase: Option<Phase>, ms: f32, cpu: Option<f32>) {
        let k = self.phases.iter().position(|x| x.0 == phase).unwrap_or_else(|| {
            self.phases.push((phase, Vec::new(), [0.0; 2]));
            self.phases.len() - 1
        });
        let (_, durees, suivis) = &mut self.phases[k];
        durees.push(ms);
        if let Some(c) = cpu {
            *suivis = [suivis[0] + c, suivis[1] + ms];
        }
    }

    /// Ligne du journal d'une fenêtre de `duree`, pendant laquelle le processus a calculé
    /// `cpu` ms, à la cadence `pourcent`, avec `entites` entités dans le monde. Les phases d'au
    /// moins 1 % du temps des ticks, les plus longues d'abord.
    fn texte(&self, duree: Duration, cpu: Option<f32>, pourcent: u8, entites: u32) -> String {
        let fenetre = duree.as_secs_f32() * 1000.0;
        let total: f32 = self.ticks.iter().sum();
        let mut t = format!(
            "bilan de {:.0} s : {} ticks à {pourcent} %, occupation {:.0} %",
            duree.as_secs_f32(),
            self.ticks.len(),
            100.0 * total / fenetre
        );
        if let Some(c) = cpu {
            t += &format!(", {}", coeurs(c / fenetre));
        }
        t += &format!(", {entites} entités ; tick {}", quantiles(&self.ticks));
        let mut l: Vec<_> = self.phases.iter().map(|(p, v, c)| (p, v, c, v.iter().sum::<f32>())).collect();
        l.retain(|x| x.3 > 0.0 && x.3 >= total * 0.01);
        l.sort_by(|a, b| b.3.total_cmp(&a.3));
        for (p, durees, &[calcul, suivie], somme) in l {
            let nom = p.map_or_else(|| "hors phases".to_owned(), |p| format!("{p:?}"));
            t += &format!(" ; {nom} {:.0} % ({}", 100.0 * somme / total, quantiles(durees));
            if suivie > 0.0 {
                t += &format!(", {}", coeurs(calcul / suivie));
            }
            t.push(')');
        }
        t
    }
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

    /// Le palier le plus rapide dont les ticks prendraient au plus cette part du budget ; à défaut, le plus lent.
    fn premier(&self, part: f32) -> usize {
        let tient = |&k: &usize| self.charge_ms <= part * Cadence::budget(k);
        (0..PALIERS.len()).find(tient).unwrap_or(PALIERS.len() - 1)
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
            if self.charge_ms > SEUIL_BAS * Cadence::budget(self.palier) {
                self.palier = self.premier(SEUIL_BAS);
            } else if self.marge >= TENUE_HAUT {
                self.palier = self.premier(SEUIL_HAUT);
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
    let cpu = phases.comptes.is_multiple_of(SUIVI_CPU).then(temps_cpu).flatten();
    phases.comptes += 1;
    cadence.debut = Some(maintenant);
    phases.depuis = Some(maintenant);
    (phases.cpu_depuis, phases.cpu_tick) = (cpu, cpu);
    phases.finies.clear();
}

/// Mesure le tick qui finit, en fait le bilan chaque minute et règle la cadence : le temps
/// virtuel, qui fait avancer les ticks, va à la vitesse de l'essai multipliée par la cadence.
fn regler_cadence(
    tick: Res<Tick>,
    entites: &Entities,
    horloge: Option<Res<crate::meteo::Horloge>>,
    mut cadence: ResMut<Cadence>,
    mut phases: ResMut<Phases>,
    mut temps: ResMut<Time<Virtual>>,
) {
    let Some(debut) = cadence.debut.take() else { return };
    let maintenant = Instant::now();
    let ms = (maintenant - debut).as_secs_f32() * 1000.0;
    let cpu = phases.cpu_tick.and_then(|_| temps_cpu());
    noter(&phases.finies, ms, entites.count_spawned(), horloge.map(|h| h.heure(tick.0)));
    crate::telemetrie::traces::finir(&TickFini {
        tick: tick.0,
        cadence: cadence.pourcent(),
        debut,
        fin: maintenant,
        phases: phases.finies.iter().map(|&(p, d, _)| (p, Duration::from_secs_f32(d.max(0.0) / 1000.0))).collect(),
    });
    phases.trace = phases.trace.saturating_add(1);
    if ms > LONG && phases.trace >= ENTRE_TRACES {
        phases.trace = 0;
        warn!("tick {} long : {ms:.0} ms ({})", tick.0, detail(&phases.finies, ms));
    }
    let Phases { finies, bilan, cpu_tick, .. } = &mut *phases;
    // La première fenêtre s'ouvre au début de ce tick, le premier, suivi.
    let (ouverture, cpu_ouverture) = *bilan.debut.get_or_insert((debut, *cpu_tick));
    bilan.ajouter(ms, cpu_ms(*cpu_tick, cpu), finies);
    if maintenant - ouverture >= BILAN {
        let (duree, cpu) = (maintenant - ouverture, temps_cpu());
        let texte = bilan.texte(duree, cpu_ms(cpu_ouverture, cpu), cadence.pourcent(), entites.count_spawned());
        info!("{texte}");
        if crate::profilage::allume() {
            info!("systèmes : {}", crate::profilage::bilan(bilan.ticks.iter().sum()));
        }
        *bilan = Bilan { debut: Some((maintenant, cpu)), ..default() };
    }
    if let Some(p) = cadence.compter(ms) {
        if p < 100 {
            warn!("le serveur ne suit plus ({:.0} ms par tick) : temps ralenti à {p} %", cadence.charge_ms);
        } else {
            info!("le serveur suit de nouveau ({:.0} ms par tick) : temps à 100 %", cadence.charge_ms);
        }
        temps.set_relative_speed(cadence.relative());
    }
    crate::telemetrie::JAUGES.cadence.store(u64::from(cadence.pourcent()), std::sync::atomic::Ordering::Relaxed);
}

/// Télémétrie (H-08) d'un tick de `ms` : sa durée et celles de ses phases, les entités, le
/// retard du monde sur l'heure réelle (`heure` : celle du tick, ms UTC). Le temps de calcul d'un tick suivi compte pour
/// tous ceux qui ne le sont pas.
fn noter(finies: &[Finie], ms: f32, entites: u32, heure: Option<i64>) {
    use crate::telemetrie::{JAUGES, instruments, nom_phase};
    use opentelemetry::KeyValue;
    use std::sync::atomic::Ordering::Relaxed;
    let i = instruments();
    i.tick.record(f64::from(ms) / 1000.0, &[]);
    for &(p, d, c) in finies {
        let a = [KeyValue::new("phase", nom_phase(p))];
        i.phase.record(f64::from(d) / 1000.0, &a);
        if let Some(c) = c {
            i.phase_cpu.add(f64::from(c.max(0.0)) / 1000.0 * SUIVI_CPU as f64, &a);
        }
    }
    JAUGES.entites.store(u64::from(entites), Relaxed);
    if let Some(h) = heure {
        JAUGES.retard_ms.store(crate::telemetrie::maintenant_ms() - h, Relaxed);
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
    /// Saison de la partie (H-07).
    pub saison: Saison,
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
        let publication = publication.map(|p| retoucher(p, &catalogue, scenario.as_ref()));
        Ok(Monde { catalogue, publication, scenario, saison: Saison::default(), reprise: None })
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

/// La publication `p`, ses bâtiments retouchés par les mods et le scénario (B-02).
fn retoucher(mut p: Arc<Publication>, catalogue: &Catalogue, scenario: Option<&Scenario>) -> Arc<Publication> {
    let retouches = Retouches::new(catalogue.batiments_changes(scenario));
    if !retouches.est_vide() {
        info!("bâtiments retouchés dans {} tiles", retouches.iter().count());
        for remarque in Arc::make_mut(&mut p).retoucher(retouches) {
            warn!("bâtiments : {remarque}");
        }
    }
    p
}

/// Monde sans données ni tile active : celui des tests d'un plugin seul.
impl From<Catalogue> for Monde {
    fn from(catalogue: Catalogue) -> Monde {
        Monde { catalogue, publication: None, scenario: None, saison: Saison::default(), reprise: None }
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
    app.add_plugins(ALaFilePlugin);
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
    let (organigramme, groupes, ouverture) =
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
    app.insert_resource(monde.saison);
    // Les groupes à bord d'un navire ne dégagent rien : ils ne sont pas à terre.
    let a_terre = groupes.iter().filter(|(_, g)| g.navire.is_none());
    app.insert_resource(crate::zombies::Degages(a_terre.map(|(_, g)| (g.position, g.rayon_degage)).collect()));
    app.insert_resource(organigramme).insert_resource(ouverture);
    app.insert_resource(crate::unites::GroupesEnAttente(groupes));
    let regles = ReglesTerrain {
        gue: monde.catalogue.eaux().map(|e| e.gue),
        epaves: monde.catalogue.epaves().map(|r| (r.clone(), app.world().resource::<DepartEnCours>().0.clone())),
    };
    app.add_plugins((
        CataloguePlugin(monde.catalogue),
        (
            TilesPlugin { publication: monde.publication, regles, scenario: tiles_initiales },
            crate::lieux::LieuxPlugin,
            crate::energie::EnergiePlugin,
            crate::production::ProductionPlugin,
        ),
        (RoutesPlugin { graphe }, crate::rails::RailsPlugin),
        ZombiesPlugin,
        (crate::commandement::CommandementPlugin, crate::securite::SecuritePlugin, UnitesPlugin),
        (
            AeronefsPlugin,
            crate::quais::QuaisPlugin,
            crate::navigation::NavigationPlugin,
            NaviresPlugin,
            crate::trains::TrainsPlugin,
        ),
        (VehiculesPlugin, crate::mecaniciens::MecaniciensPlugin),
        LogistiquePlugin,
        DeterminismePlugin,
        (MeteoPlugin, crate::lumieres::LumieresPlugin),
        (FrappesPlugin, LargagesPlugin, crate::dissuasion::DissuasionPlugin),
        (
            IncendiesPlugin,
            crate::explosions::ExplosionsPlugin,
            crate::batiments::BatimentsPlugin,
            crate::arbres::ArbresPlugin,
        ),
        (ConstructionsPlugin, crate::soutien::SoutienPlugin),
        (
            CorpsPlugin,
            crate::colons::ColonsPlugin,
            crate::emplois::EmploisPlugin,
            (crate::colonisation::ColonisationPlugin, crate::refugies::RefugiesPlugin),
            crate::poches::PochesPlugin,
            crate::passants::PassantsPlugin,
            crate::mairies::MairiesPlugin,
        ),
        // Le contrôle après les zombies : leurs compteurs de départ.
        (
            (crate::risque::RisquePlugin, crate::sante::SantePlugin),
            crate::alertes::AlertesPlugin,
            crate::controle::ControlePlugin,
            crate::actions::ActionsPlugin,
            crate::transports::TransportsPlugin,
            crate::releve::RelevePlugin,
            crate::suivi::SuiviPlugin,
        ),
    ));
    // Ajoutée la dernière : elle remplace ce que les autres ont posé d'après le scénario.
    if let Some(r) = monde.reprise {
        app.add_plugins(ReprisePlugin(r));
    }
    app
}

/// Les systèmes l'un après l'autre ; ce sont leurs boucles qui se partagent les threads. De front, ils se disputaient les
/// mêmes threads pour des boucles déjà parallèles, et chacun payait son passage par l'ordonnanceur : à 250 joueurs, le tick
/// médian durait un tiers de plus.
struct ALaFilePlugin;

impl Plugin for ALaFilePlugin {
    fn build(&self, _: &mut App) {}

    /// Une fois tous les plugins ajoutés, avec leurs schedules.
    fn finish(&self, app: &mut App) {
        for (_, schedule) in app.world_mut().resource_mut::<Schedules>().iter_mut() {
            schedule.set_executor(SingleThreadedExecutor::new());
        }
    }
}

fn avancer(mut tick: ResMut<Tick>) {
    tick.0 += 1;
    crate::telemetrie::poser_tick(tick.0);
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
        // 60 ms par tick : au-delà de 90 % des 50 ms, il descend après la tenue, droit au premier palier qui suffit.
        let changements: Vec<u8> = (0..100).filter_map(|_| c.compter(60.0)).collect();
        assert_eq!(changements, [70]);
        // À ×0,7, le budget est de 71 ms : 60 ms tiennent.
        assert!((0..2000).all(|_| c.compter(60.0).is_none()));
        assert!((c.relative() - 0.7).abs() < 1e-6);
        // 20 ms par tick : il remonte, d'un coup, mais seulement après 20 s de marge.
        let mut n = 0;
        let mut remonte = None;
        while remonte.is_none() && n < 2000 {
            remonte = c.compter(20.0);
            n += 1;
        }
        assert_eq!(remonte, Some(100));
        assert!(n > TENUE_HAUT as usize, "{n} ticks");
        // Une partie chargée remonte aussi, avec un à-coup toutes les 30 s, et reste à ×1.
        let mut c = Cadence { palier: 5, charge_ms: 35.0, ..Cadence::default() };
        let tous: Vec<u8> = (0..5000).filter_map(|k| c.compter(if k % 600 == 0 { 300.0 } else { 35.0 })).collect();
        assert_eq!(tous, [100]);
        // Trop près de sa limite, elle s'arrête au palier d'en dessous : à ×1, elle redescendrait aussitôt.
        let mut c = Cadence { palier: 5, charge_ms: 42.0, ..Cadence::default() };
        let tous: Vec<u8> = (0..5000).filter_map(|_| c.compter(42.0)).collect();
        assert_eq!(tous, [90]);
        // Très lent : il descend jusqu'au dernier palier, jamais plus bas.
        let mut c = Cadence { vitesse: 4, ..Cadence::default() };
        let tous: Vec<u8> = (0..1000).filter_map(|_| c.compter(2000.0)).collect();
        assert_eq!(tous, [20, 12]);
        assert!((c.relative() - 0.48).abs() < 1e-6);
    }

    #[test]
    fn la_trace_donne_les_phases_qui_comptent() {
        let finies = [(Phase::Entrees, 2.0, None), (Phase::Decision, 900.0, None), (Phase::Combat, 80.0, None)];
        assert_eq!(detail(&finies, 1000.0), "Decision 900 ms, Combat 80 ms");
    }

    #[test]
    fn le_bilan_donne_les_quantiles_et_les_coeurs_par_phase() {
        let mut b = Bilan::default();
        // 100 ticks de 40 ms : Decision 30 ms sur 1 cœur, Perception 8 ms sur 4 cœurs,
        // Entrees 0,1 ms (sous 1 %), 1,9 ms hors des phases ; un tick à 90 ms : Decision fait 75 % du temps des ticks.
        for k in 0..100 {
            let decision = if k == 50 { 80.0 } else { 30.0 };
            let finies = [
                (Phase::Entrees, 0.1, Some(0.1)),
                (Phase::Perception, 8.0, Some(32.0)),
                (Phase::Decision, decision, Some(decision)),
            ];
            b.ajouter(decision + 10.0, Some(decision + 34.0), &finies);
        }
        let t = b.texte(Duration::from_secs(5), Some(8000.0), 50, 1234);
        assert_eq!(
            t,
            "bilan de 5 s : 100 ticks à 50 %, occupation 81 %, 1.6 cœur, 1234 entités ; \
             tick p50 40.0, p99 40.0, max 90.0 ms ; \
             Decision 75 % (p50 30.0, p99 30.0, max 80.0 ms, 1.0 cœur) ; \
             Perception 20 % (p50 8.0, p99 8.0, max 8.0 ms, 4.0 cœurs) ; \
             hors phases 5 % (p50 1.9, p99 1.9, max 1.9 ms, 1.0 cœur)"
        );
        // Un tick sur trois suivi : les cœurs sont les siens, la durée est celle de tous.
        let mut b = Bilan::default();
        for (ms, cpu) in [(10.0, Some(30.0)), (20.0, None), (30.0, None)] {
            b.ajouter(ms, cpu, &[(Phase::Decision, ms, cpu)]);
        }
        let t = b.texte(Duration::from_secs(1), None, 100, 0);
        assert!(t.ends_with("Decision 100 % (p50 20.0, p99 30.0, max 30.0 ms, 3.0 cœurs)"), "{t}");
        // Sans temps de calcul : ni cœurs du processus, ni cœurs par phase.
        let mut b = Bilan::default();
        b.ajouter(10.0, None, &[(Phase::Decision, 10.0, None)]);
        assert_eq!(
            b.texte(Duration::from_secs(1), None, 100, 0),
            "bilan de 1 s : 1 ticks à 100 %, occupation 1 %, 0 entités ; tick p50 10.0, p99 10.0, max 10.0 ms ; Decision 100 % (p50 10.0, p99 10.0, max 10.0 ms)"
        );
    }
}
