//! Télémétrie (H-08) : journal, métriques et traces du serveur, en OpenTelemetry.
//!
//! **Éteinte par défaut** : `LBDF_OTEL=1` (ou `--otel`) l'allume. La destination et les réglages
//! sont ceux des variables standard d'OpenTelemetry, au choix de l'administrateur :
//! `OTEL_EXPORTER_OTLP_ENDPOINT` (sinon `http://localhost:4318`), `OTEL_EXPORTER_OTLP_HEADERS`,
//! `OTEL_RESOURCE_ATTRIBUTES`, `OTEL_SERVICE_NAME` (sinon `lbdf-serveur`),
//! `OTEL_METRIC_EXPORT_INTERVAL` (sinon 10 s). Export en OTLP HTTP (protobuf), sans TLS, comme
//! le WebSocket : vers un collecteur proche, qui porte le reste.
//!
//! **Hors de la simulation** : rien ici n'écrit l'état du monde ni n'entre dans le hash d'état
//! (A-12). Les systèmes notent des durées et des comptes, dans des atomiques ([`JAUGES`]) ou des
//! instruments d'OpenTelemetry ([`instruments`]) ; l'export tourne dans les threads du SDK, hors
//! du tick, comme un agent de supervision lit les compteurs d'un service sans le ralentir.
//! Éteinte, les instruments sont ceux du fournisseur par défaut, qui ne font rien.
//!
//! **Journal** : installé ici, avant tout le reste ([`installer`]). Sur la sortie d'erreur,
//! chaque ligne porte l'heure et le tick (`t1234`) ; télémétrie allumée, les mêmes événements
//! partent aussi en journaux OpenTelemetry, le tick en attribut (`lbdf.tick`). Niveau : `info`,
//! ou `RUST_LOG`, ou un fichier relu à chaud ([`filtre`]). Le numéro de l'entité dont parle une
//! ligne est dans le champ `numero` : une seule suite pour les unités, les aéronefs, les navires,
//! les trains et les constructions, donc un seul champ à chercher pour suivre l'une d'elles.
//!
//! **Domaines** : ce que contient le monde (zombies, unités, stocks, feux…), relevé toutes les
//! 10 s ([`domaines`], [`crate::releve`]).
//!
//! **Traces** : celles des ticks qui dépassent leur budget, et d'eux seuls ([`traces`]).

pub mod domaines;
pub mod filtre;
pub mod traces;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bevy::log::tracing_subscriber::fmt::format::Writer;
use bevy::log::tracing_subscriber::fmt::time::FormatTime;
use bevy::log::tracing_subscriber::layer::SubscriberExt;
use bevy::log::tracing_subscriber::util::SubscriberInitExt;
use bevy::log::tracing_subscriber::{Layer, filter::filter_fn, fmt, registry, reload};
use opentelemetry::logs::LogRecord;
use opentelemetry::metrics::{Counter, Histogram, Meter};
use opentelemetry::{InstrumentationScope, KeyValue, global};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::{LogExporter, MetricExporter, SpanExporter};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::logs::{LogProcessor, SdkLogRecord, SdkLoggerProvider};
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::SdkTracerProvider;

use beta1_common::messages;

use crate::app::Phase;

/// Variable d'environnement qui allume la télémétrie.
pub const VARIABLE: &str = "LBDF_OTEL";
/// Nom du service, si l'administrateur n'en donne pas.
const SERVICE: &str = "lbdf-serveur";
/// Période d'export des métriques, si l'administrateur n'en donne pas : assez fine pour
/// voir la cadence bouger.
const PERIODE: Duration = Duration::from_secs(10);

/// Tick en cours, pour le journal : posé au début de chaque tick.
static TICK: AtomicU64 = AtomicU64::new(0);

/// Note le tick qui commence.
pub fn poser_tick(tick: u64) {
    TICK.store(tick, Ordering::Relaxed);
}

/// Les métriques s'exportent.
static ALLUMEE: AtomicBool = AtomicBool::new(false);

/// Les métriques s'exportent : le relevé des domaines sert à quelque chose.
pub fn allumee() -> bool {
    ALLUMEE.load(Ordering::Relaxed)
}

/// Types de messages comptés au plus.
const TYPES: usize = 64;
const _: () = assert!(messages::SERVEUR.len() <= TYPES && messages::CLIENT.len() <= TYPES);

/// Octets et messages d'un type de message.
struct Flux {
    octets: [AtomicU64; TYPES],
    messages: [AtomicU64; TYPES],
}

impl Flux {
    const fn new() -> Flux {
        Flux { octets: [const { AtomicU64::new(0) }; TYPES], messages: [const { AtomicU64::new(0) }; TYPES] }
    }

    /// Compte un message encodé, au rang de son type dans la table `noms`.
    fn compter(&self, message: &[u8], noms: &[&str]) {
        let k = messages::rang(message, noms);
        self.octets[k].fetch_add(message.len() as u64, Ordering::Relaxed);
        self.messages[k].fetch_add(1, Ordering::Relaxed);
    }

    /// Comptes non nuls, avec le nom de leur type.
    fn comptes(&self, noms: &'static [&'static str]) -> impl Iterator<Item = (&'static str, u64, u64)> + '_ {
        noms.iter().enumerate().filter_map(|(k, &nom)| {
            let m = self.messages[k].load(Ordering::Relaxed);
            (m > 0).then(|| (nom, self.octets[k].load(Ordering::Relaxed), m))
        })
    }
}

/// Valeurs lues à chaque export : posées par la simulation et les threads réseau, sans verrou.
pub struct Jauges {
    /// Cadence du temps, en pour cent (0 : pas encore mesurée).
    pub cadence: AtomicU64,
    /// Retard du monde sur l'heure réelle (ms) : ralentissements et arrêts depuis la reprise.
    pub retard_ms: AtomicI64,
    /// Entités du monde.
    pub entites: AtomicU64,
    /// Tiles actives.
    pub tiles_actives: AtomicU64,
    /// Joueurs connectés.
    pub joueurs: AtomicI64,
    /// Messages perdus parce que la file d'envoi d'un client était pleine.
    pub envois_perdus: AtomicU64,
    /// Ordres et demandes perdus (rate limit d'un client, ou file pleine).
    pub ordres_perdus: AtomicU64,
    /// Dernier instantané écrit (secondes depuis 1970 ; 0 : aucun).
    pub instantane_dernier: AtomicU64,
    /// Taille du dernier instantané écrit (octets).
    pub instantane_octets: AtomicU64,
    emis: Flux,
    recus: Flux,
}

/// Les jauges du processus.
pub static JAUGES: Jauges = Jauges {
    cadence: AtomicU64::new(0),
    retard_ms: AtomicI64::new(0),
    entites: AtomicU64::new(0),
    tiles_actives: AtomicU64::new(0),
    joueurs: AtomicI64::new(0),
    envois_perdus: AtomicU64::new(0),
    ordres_perdus: AtomicU64::new(0),
    instantane_dernier: AtomicU64::new(0),
    instantane_octets: AtomicU64::new(0),
    emis: Flux::new(),
    recus: Flux::new(),
};

impl Jauges {
    /// Compte un message envoyé à un client.
    pub fn emis(&self, message: &[u8]) {
        self.emis.compter(message, &messages::SERVEUR);
    }

    /// Compte un message reçu d'un client.
    pub fn recu(&self, message: &[u8]) {
        self.recus.compter(message, &messages::CLIENT);
    }
}

/// Un joueur connecté, compté tant qu'il l'est ; sa raison de partir, comptée à son départ. Le
/// journal dit son arrivée et son départ, sous son pseudonyme.
pub struct Present {
    /// Son pseudonyme du jour ([`crate::identite::pseudonyme`]), jamais son adresse.
    joueur: String,
    depuis: Instant,
    /// Raison du départ : `erreur` tant qu'une autre n'est pas posée.
    pub raison: &'static str,
}

impl Present {
    /// Compte un joueur de plus, connu du journal par son pseudonyme `joueur`.
    pub fn arrive(joueur: String) -> Present {
        JAUGES.joueurs.fetch_add(1, Ordering::Relaxed);
        bevy::log::info!(joueur, "joueur arrivé");
        Present { joueur, depuis: Instant::now(), raison: "erreur" }
    }
}

impl Drop for Present {
    fn drop(&mut self) {
        JAUGES.joueurs.fetch_sub(1, Ordering::Relaxed);
        instruments().deconnexions.add(1, &[KeyValue::new("raison", self.raison)]);
        let (joueur, raison, duree_s) = (self.joueur.as_str(), self.raison, self.depuis.elapsed().as_secs());
        bevy::log::info!(joueur, raison, duree_s, "joueur parti");
    }
}

/// Instruments notés au fil de l'eau.
pub struct Instruments {
    /// Durée d'un tick (s).
    pub tick: Histogram<f64>,
    /// Durée d'une phase du tick (s), attribut `phase`.
    pub phase: Histogram<f64>,
    /// Temps de calcul du processus pendant une phase (s), attribut `phase` : son taux est le
    /// nombre de cœurs qu'elle occupe.
    pub phase_cpu: Counter<f64>,
    /// Temps passé dans un système (s), attribut `systeme` ; au profilage seulement, ajouté chaque minute.
    pub systeme: Counter<f64>,
    /// Attente d'une tâche de fond au tick de son résultat (s), attribut `tache`.
    pub attente: Histogram<f64>,
    /// Écriture d'un instantané (s).
    pub instantane: Histogram<f64>,
    /// Instantanés, attribut `issue` : `ecrit`, `erreur`, `saute`.
    pub instantanes: Counter<u64>,
    /// Débit envoyé à un client, mesuré chaque seconde (octets par seconde).
    pub debit: Histogram<f64>,
    /// Messages en attente dans la file d'envoi d'un client, mesurés chaque seconde.
    pub file: Histogram<u64>,
    /// Retard d'un client : ce que son lien garde en file, mesuré chaque seconde (s).
    pub retard: Histogram<f64>,
    /// Secondes passées par les clients à chaque niveau de liaison (H-05), attribut `niveau`.
    pub liaisons: Counter<u64>,
    /// Handshakes, attribut `issue` : `accepte`, `refuse`.
    pub connexions: Counter<u64>,
    /// Départs de joueurs, attribut `raison` : `fermeture`, `coupure`, `lent`, `protocole`, `retire`, `erreur`.
    pub deconnexions: Counter<u64>,
    /// Requêtes HTTP, attribut `route` : `etat`, `catalogue`.
    pub http: Counter<u64>,
}

/// Bornes des durées (s) : fines autour du budget d'un tick (50 ms).
fn bornes_durees() -> Vec<f64> {
    vec![
        0.0005, 0.001, 0.002, 0.005, 0.01, 0.02, 0.03, 0.04, 0.05, 0.075, 0.1, 0.15, 0.2, 0.3, 0.5, 1.0, 2.0, 5.0, 10.0,
    ]
}

fn meter() -> Meter {
    global::meter("lbdf")
}

/// Les instruments : créés au premier usage, après [`installer`] (sinon, ceux qui ne font rien).
pub fn instruments() -> &'static Instruments {
    static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();
    INSTRUMENTS.get_or_init(|| {
        let m = meter();
        let duree = |nom: &'static str, description: &'static str| {
            m.f64_histogram(nom).with_unit("s").with_description(description).with_boundaries(bornes_durees()).build()
        };
        Instruments {
            tick: duree("lbdf.tick.duree", "Durée d'un tick (budget : 50 ms à 100 %)"),
            phase: duree("lbdf.phase.duree", "Durée d'une phase du tick"),
            phase_cpu: m
                .f64_counter("lbdf.phase.cpu")
                .with_unit("s")
                .with_description("Temps de calcul pendant une phase (son taux : les cœurs occupés)")
                .build(),
            systeme: m
                .f64_counter("lbdf.systeme.temps")
                .with_unit("s")
                .with_description("Temps passé dans un système (--profilage)")
                .build(),
            attente: duree("lbdf.tache.attente", "Attente d'une tâche de fond au tick de son résultat"),
            instantane: duree("lbdf.instantane.duree", "Encodage et écriture d'un instantané"),
            instantanes: m.u64_counter("lbdf.instantanes").with_description("Instantanés, par issue").build(),
            debit: m
                .f64_histogram("lbdf.client.debit")
                .with_unit("By/s")
                .with_description("Débit envoyé à un client, chaque seconde (objectif : 60 ko/s, H-05)")
                .with_boundaries(vec![
                    1e3, 5e3, 10e3, 20e3, 30e3, 45e3, 60e3, 80e3, 100e3, 150e3, 250e3, 500e3, 1e6, 5e6,
                ])
                .build(),
            file: m
                .u64_histogram("lbdf.client.file")
                .with_unit("{message}")
                .with_description("Messages en attente dans la file d'envoi d'un client, chaque seconde")
                .with_boundaries(vec![0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0])
                .build(),
            retard: m
                .f64_histogram("lbdf.client.retard")
                .with_unit("s")
                .with_description("Retard des messages d'un client sur son lien, hors distance, chaque seconde (H-05)")
                .with_boundaries(bornes_durees())
                .build(),
            liaisons: m
                .u64_counter("lbdf.client.liaison")
                .with_unit("s")
                .with_description("Temps passé par les clients à chaque niveau de liaison (H-05)")
                .build(),
            connexions: m.u64_counter("lbdf.connexions").with_description("Handshakes, par issue").build(),
            deconnexions: m.u64_counter("lbdf.deconnexions").with_description("Départs de joueurs, par raison").build(),
            http: m.u64_counter("lbdf.http.requetes").with_description("Requêtes HTTP, par route").build(),
        }
    })
}

/// Nom d'une phase, en attribut.
pub fn nom_phase(p: Phase) -> &'static str {
    match p {
        Phase::Entrees => "entrees",
        Phase::Tiles => "tiles",
        Phase::Perception => "perception",
        Phase::Decision => "decision",
        Phase::Mouvement => "mouvement",
        Phase::Combat => "combat",
        Phase::Logistique => "logistique",
        Phase::Nettoyage => "nettoyage",
        Phase::Sortie => "sortie",
    }
}

/// Temps passé à attendre des tâches de fond depuis le démarrage (ns).
static ATTENDU: AtomicU64 = AtomicU64::new(0);

/// Ce temps, pour le banc de référence, qui joue plus vite que le jeu : à 20 Hz, une tâche finit avant son tick.
pub fn attendu() -> Duration {
    Duration::from_nanos(ATTENDU.load(Ordering::Relaxed))
}

/// Attend le résultat d'une tâche de fond `tache` au tick fixé (A-12), et note l'attente.
pub fn attendre<T>(tache: &'static str, f: impl Future<Output = T>) -> T {
    mesurer(tache, || bevy::tasks::block_on(f))
}

/// Le même, pour un calcul dont `f` attend le résultat à sa façon (un thread à part).
pub fn mesurer<T>(tache: &'static str, f: impl FnOnce() -> T) -> T {
    let debut = Instant::now();
    let r = f();
    let duree = debut.elapsed();
    ATTENDU.fetch_add(duree.as_nanos() as u64, Ordering::Relaxed);
    instruments().attente.record(duree.as_secs_f64(), &[KeyValue::new("tache", tache)]);
    traces::noter(|| format!("attente {tache}").into(), debut);
    r
}

/// Secondes depuis 1970.
pub fn maintenant_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Millisecondes depuis 1970.
pub fn maintenant_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Mémoire résidente du processus (octets), lue dans `/proc` (Linux seulement).
fn memoire() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let ligne = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let ko: u64 = ligne.split_whitespace().nth(1)?.parse().ok()?;
    Some(ko * 1024)
}

/// Enregistre les instruments lus à chaque export.
fn observer(m: &Meter) {
    domaines::observer(m);
    m.u64_observable_gauge("lbdf.tick")
        .with_description("Tick en cours")
        .with_callback(|o| {
            o.observe(TICK.load(Ordering::Relaxed), &[]);
        })
        .build();
    m.u64_observable_gauge("lbdf.cadence")
        .with_unit("%")
        .with_description("Cadence du temps, en pour cent du temps réel (A-02)")
        .with_callback(|o| match JAUGES.cadence.load(Ordering::Relaxed) {
            0 => {}
            c => o.observe(c, &[]),
        })
        .build();
    m.f64_observable_gauge("lbdf.monde.retard")
        .with_unit("s")
        .with_description("Retard du monde sur l'heure réelle, cumulé par les ralentissements depuis la reprise")
        .with_callback(|o| o.observe(JAUGES.retard_ms.load(Ordering::Relaxed) as f64 / 1000.0, &[]))
        .build();
    m.u64_observable_gauge("lbdf.entites")
        .with_description("Entités du monde")
        .with_callback(|o| o.observe(JAUGES.entites.load(Ordering::Relaxed), &[]))
        .build();
    m.u64_observable_gauge("lbdf.tiles.actives")
        .with_description("Tiles actives")
        .with_callback(|o| o.observe(JAUGES.tiles_actives.load(Ordering::Relaxed), &[]))
        .build();
    m.i64_observable_gauge("lbdf.joueurs")
        .with_description("Joueurs connectés")
        .with_callback(|o| o.observe(JAUGES.joueurs.load(Ordering::Relaxed), &[]))
        .build();
    m.u64_observable_counter("lbdf.reseau.octets_emis")
        .with_unit("By")
        .with_description("Octets envoyés aux clients, par type de message")
        .with_callback(|o| {
            for (nom, octets, _) in JAUGES.emis.comptes(&messages::SERVEUR) {
                o.observe(octets, &[KeyValue::new("message", nom)]);
            }
        })
        .build();
    m.u64_observable_counter("lbdf.reseau.messages_emis")
        .with_unit("{message}")
        .with_description("Messages envoyés aux clients, par type")
        .with_callback(|o| {
            for (nom, _, n) in JAUGES.emis.comptes(&messages::SERVEUR) {
                o.observe(n, &[KeyValue::new("message", nom)]);
            }
        })
        .build();
    m.u64_observable_counter("lbdf.reseau.octets_recus")
        .with_unit("By")
        .with_description("Octets reçus des clients, par type de message")
        .with_callback(|o| {
            for (nom, octets, _) in JAUGES.recus.comptes(&messages::CLIENT) {
                o.observe(octets, &[KeyValue::new("message", nom)]);
            }
        })
        .build();
    m.u64_observable_counter("lbdf.reseau.messages_recus")
        .with_unit("{message}")
        .with_description("Messages reçus des clients, par type")
        .with_callback(|o| {
            for (nom, _, n) in JAUGES.recus.comptes(&messages::CLIENT) {
                o.observe(n, &[KeyValue::new("message", nom)]);
            }
        })
        .build();
    m.u64_observable_counter("lbdf.reseau.envois_perdus")
        .with_unit("{message}")
        .with_description("Messages perdus : file d'envoi d'un client pleine")
        .with_callback(|o| o.observe(JAUGES.envois_perdus.load(Ordering::Relaxed), &[]))
        .build();
    m.u64_observable_counter("lbdf.ordres.perdus")
        .with_description("Ordres et demandes perdus : rate limit d'un client, ou file pleine")
        .with_callback(|o| o.observe(JAUGES.ordres_perdus.load(Ordering::Relaxed), &[]))
        .build();
    m.f64_observable_gauge("lbdf.instantane.age")
        .with_unit("s")
        .with_description("Âge du dernier instantané écrit (toutes les 5 min)")
        .with_callback(|o| match JAUGES.instantane_dernier.load(Ordering::Relaxed) {
            0 => {}
            t => o.observe(maintenant_s().saturating_sub(t) as f64, &[]),
        })
        .build();
    m.u64_observable_gauge("lbdf.instantane.taille")
        .with_unit("By")
        .with_description("Taille du dernier instantané écrit")
        .with_callback(|o| match JAUGES.instantane_octets.load(Ordering::Relaxed) {
            0 => {}
            n => o.observe(n, &[]),
        })
        .build();
    m.f64_observable_counter("lbdf.processus.cpu")
        .with_unit("s")
        .with_description("Temps de calcul du processus, tous ses threads (son taux : les cœurs occupés)")
        .with_callback(|o| {
            if let Some(t) = crate::app::temps_cpu() {
                o.observe(t.as_secs_f64(), &[]);
            }
        })
        .build();
    m.u64_observable_gauge("lbdf.processus.memoire")
        .with_unit("By")
        .with_description("Mémoire résidente du processus")
        .with_callback(|o| {
            if let Some(n) = memoire() {
                o.observe(n, &[]);
            }
        })
        .build();
}

/// Ajoute le tick en cours à chaque journal exporté.
#[derive(Debug)]
struct AjoutTick;

impl LogProcessor for AjoutTick {
    fn emit(&self, data: &mut SdkLogRecord, _: &InstrumentationScope) {
        data.add_attribute("lbdf.tick", TICK.load(Ordering::Relaxed) as i64);
    }

    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }
}

/// Heure et tick en tête de chaque ligne de la sortie d'erreur.
struct HeureEtTick;

impl FormatTime for HeureEtTick {
    fn format_time(&self, w: &mut Writer<'_>) -> std::fmt::Result {
        fmt::time::SystemTime.format_time(w)?;
        write!(w, " t{}", TICK.load(Ordering::Relaxed))
    }
}

/// Journaux des bibliothèques d'export : jamais exportés (ils s'exporteraient sans fin).
fn de_l_export(cible: &str) -> bool {
    ["opentelemetry", "hyper", "reqwest", "h2", "tower", "tokio"].iter().any(|p| cible.starts_with(p))
}

/// Ressource décrite au collecteur : service, version (celle des instantanés : un nouvel
/// exécutable est une nouvelle partie, H-01), scénario, et ce que l'administrateur ajoute
/// (`OTEL_RESOURCE_ATTRIBUTES`).
fn ressource(scenario: &str) -> Resource {
    let mut r = Resource::builder().with_attributes([
        KeyValue::new("service.version", crate::sauvegarde::version_serveur()),
        KeyValue::new("lbdf.scenario", scenario.to_owned()),
    ]);
    let nomme = std::env::var_os("OTEL_SERVICE_NAME").is_some()
        || std::env::var("OTEL_RESOURCE_ATTRIBUTES").is_ok_and(|v| v.contains("service.name="));
    if !nomme {
        r = r.with_service_name(SERVICE);
    }
    r.build()
}

/// Fournisseurs à vider et arrêter quand le serveur s'arrête.
#[derive(Default)]
pub struct Garde {
    metriques: Option<SdkMeterProvider>,
    journaux: Option<SdkLoggerProvider>,
    traces: Option<SdkTracerProvider>,
}

impl Drop for Garde {
    fn drop(&mut self) {
        if let Some(p) = self.journaux.take() {
            let _ = p.shutdown();
        }
        if let Some(p) = self.metriques.take() {
            let _ = p.shutdown();
        }
        if let Some(p) = self.traces.take() {
            let _ = p.shutdown();
        }
    }
}

/// Fournisseurs de la télémétrie du scénario `scenario`, et ce qui n'a pas pu l'être.
fn fournir(scenario: &str) -> (Garde, Vec<String>) {
    let (mut garde, mut erreurs) = (Garde::default(), Vec::new());
    let r = ressource(scenario);
    match LogExporter::builder().with_http().build() {
        Ok(e) => {
            garde.journaux = Some(
                SdkLoggerProvider::builder()
                    .with_log_processor(AjoutTick)
                    .with_batch_exporter(e)
                    .with_resource(r.clone())
                    .build(),
            )
        }
        Err(e) => erreurs.push(format!("journaux non exportés : {e}")),
    }
    match MetricExporter::builder().with_http().build() {
        Ok(e) => {
            let mut lecteur = PeriodicReader::builder(e);
            if std::env::var_os("OTEL_METRIC_EXPORT_INTERVAL").is_none() {
                lecteur = lecteur.with_interval(PERIODE);
            }
            let p = SdkMeterProvider::builder().with_reader(lecteur.build()).with_resource(r.clone()).build();
            global::set_meter_provider(p.clone());
            observer(&meter());
            garde.metriques = Some(p);
            ALLUMEE.store(true, Ordering::Relaxed);
        }
        Err(e) => erreurs.push(format!("métriques non exportées : {e}")),
    }
    match SpanExporter::builder().with_http().build() {
        Ok(e) => {
            let p = SdkTracerProvider::builder().with_batch_exporter(e).with_resource(r).build();
            global::set_tracer_provider(p.clone());
            garde.traces = Some(p);
            traces::allumer();
        }
        Err(e) => erreurs.push(format!("traces non exportées : {e}")),
    }
    (garde, erreurs)
}

/// Installe le journal et, si `allumee`, la télémétrie du scénario `scenario` ; `profilage` : les
/// systèmes sont chronométrés ([`crate::profilage`]). À appeler avant tout le reste : avant
/// l'`App` (dont les systèmes créent leurs spans au profilage) et avant le premier usage des
/// [`instruments`]. Garder la [`Garde`] jusqu'à la fin.
pub fn installer(allumee: bool, profilage: bool, scenario: &str) -> Garde {
    if profilage {
        crate::profilage::allumer();
    }
    let (garde, erreurs) = if allumee { fournir(scenario) } else { Default::default() };
    let (niveaux, poignee) = reload::Layer::new(filtre::du_demarrage());
    // La sortie d'erreur ne montre que les événements : pas de spans des systèmes au profilage.
    // Couleurs dans un terminal seulement : pas de codes ANSI dans `kubectl logs`.
    let sortie = fmt::Layer::default()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_timer(HeureEtTick)
        .with_filter(filter_fn(|m| m.is_event()));
    let export = garde
        .journaux
        .as_ref()
        .map(|p| OpenTelemetryTracingBridge::new(p).with_filter(filter_fn(|m| !de_l_export(m.target()))));
    // Hors du profilage, aucun span : ceux des systèmes de Bevy coûteraient à chaque passage.
    let spans = filter_fn(move |m| profilage || m.is_event());
    let chronometre = profilage.then_some(crate::profilage::Chronometre);
    let abonne = registry().with(niveaux).with(spans).with(sortie).with(export).with(chronometre);
    if abonne.try_init().is_err() {
        eprintln!("journal : un subscriber est déjà installé");
    } else {
        filtre::suivre(poignee);
    }
    for e in erreurs {
        bevy::log::error!("télémétrie : {e}");
    }
    if garde.metriques.is_some() || garde.journaux.is_some() {
        let destination =
            std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").unwrap_or_else(|_| "http://localhost:4318".into());
        bevy::log::info!("télémétrie allumée ({VARIABLE}) : OTLP HTTP vers {destination}");
    }
    garde
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_messages_sont_comptes_par_leur_octet_de_tete() {
        let f = Flux::new();
        f.compter(&[3, 0, 0, 0], &messages::SERVEUR);
        f.compter(&[3, 0], &messages::SERVEUR);
        f.compter(&[200, 0], &messages::SERVEUR);
        f.compter(&[], &messages::SERVEUR);
        let c: Vec<_> = f.comptes(&messages::SERVEUR).collect();
        assert_eq!(c, vec![("autre", 2, 2), ("state", 6, 2)]);
    }
}
