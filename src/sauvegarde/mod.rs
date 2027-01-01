//! Instantanés du monde (A-13, H-01) : toutes les [`PERIODE`] ticks (5 min, par défaut),
//! à un tick de la seconde où rien d'autre ne pèse ([`horaire::INSTANTANE`]), la simulation relève son état ([`Etat`])
//! et un thread l'écrit sur disque, comme la sauvegarde d'une base de données en production.
//!
//! **En-tête** ([`Entete`]) : hash et numérotation du catalogue, publication de tiles, scénario, saison, version
//! du serveur, tick, hash d'état. Un instantané ne se reprend que dans le même
//! monde : mêmes tiles, même scénario, catalogue **compatible** ([`Numerotation`] : chaque numéro y désigne le même
//! objet, de même structure ; les réglages et les textes changent, des objets s'ajoutent) et même **saison** ([`Saison`]) :
//! l'administrateur la change pour finir la partie sans rien changer d'autre (H-07). Le reste est refusé, avec sa raison.
//!
//! **Mise à jour** (H-01) : elle garde la partie. Un instantané d'un format plus ancien passe par les
//! [`migrations`] ; un serveur qui ne peut pas reprendre la partie de sa saison **ne démarre pas** ([`verifier_neuve`]), au
//! lieu d'en commencer une autre par-dessus.
//!
//! **Écriture** : fichier temporaire, `fsync`, renommage, `fsync` du dossier :
//! un arrêt brutal laisse l'instantané précédent intact, jamais un fichier à
//! moitié écrit. Les derniers **de ce monde** sont gardés ([`GARDES`] par défaut), les plus anciens effacés. Rien
//! d'autre ne s'efface : ce qui n'est pas de cette version de ce monde (une partie finie, H-07 ; un instantané d'avant une
//! mise à jour ; un fichier illisible) est **archivé** dans le dossier [`ARCHIVES`], jamais repris. Le ménage des archives
//! revient à l'opérateur. Une somme BLAKE3 du contenu est vérifiée à la lecture.
//!
//! À l'arrêt demandé ([`crate::arret`]), un dernier instantané est écrit avant de quitter
//! ([`dernier`]).
//!
//! **Contenu** : les sections que les domaines ont inscrites ([`crate::etat`]), flottants au
//! bit près (P-06) ; ce module n'en connaît aucune. Les calculs en tâche de fond en cours
//! (itinéraires, champs de poursuite, chargement des tiles) ne sont pas gardés : ils sont
//! relancés à la reprise.

pub mod migrations;
pub mod reprise;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use bevy::ecs::message::signal_message_update_system;
use bevy::prelude::*;
use crossbeam_channel::{Sender, TrySendError, bounded};

use beta1_common::codec::{Invalid, Reader, Writer};

use crate::app::{Monde, ScenarioEnCours, Tick, a_son_tour};
use crate::catalogue::numerotation::Numerotation;
use crate::catalogue::{Catalogue, Scenario};
use crate::determinisme::{Hachage, StateHash, hacher};
use crate::etat::Etat;
use crate::horaire;
use crate::meteo::Horloge;
use crate::tiles::{Donnees, Publication};

/// Période des instantanés par défaut (ticks) : 5 min (A-13) ; `--instantanes-periode`.
pub const PERIODE: u64 = 5 * 60 * beta1_common::protocol::TICKS_PER_SECOND as u64;
/// Instantanés gardés par défaut ; `--instantanes-gardes`.
pub const GARDES: usize = 3;
/// Sous-dossier des instantanés archivés des parties finies (H-07).
pub const ARCHIVES: &str = "archives";
/// Début de chaque fichier.
pub const MAGIQUE: [u8; 8] = *b"LBDFMOND";
/// Version du format. À changer avec toute section de l'état ([`crate::etat`]) qui apparaît, disparaît ou s'écrit
/// autrement, en écrivant la migration qui y mène ([`migrations`]).
pub const FORMAT: u32 = 100;
/// Octets lus au début d'un fichier pour son en-tête (largement plus que l'en-tête).
const OCTETS_ENTETE: u64 = 1024 * 1024;

/// Saison de la partie (H-07), un nom au choix de l'administrateur (`--saison`) : la changer remet le
/// monde à zéro, comme un autre scénario ; redémarrer sans la changer reprend la partie.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Default)]
pub struct Saison(pub String);

/// Version du serveur, dans l'en-tête : celle du paquet, qui ne change pas d'une mise à jour à
/// l'autre, et l'empreinte BLAKE3 de l'exécutable. Pour mémoire : elle dit quel exécutable a
/// écrit l'instantané, sans décider de sa reprise.
pub fn version_serveur() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let paquet = env!("CARGO_PKG_VERSION");
        let empreinte = std::env::current_exe().and_then(|chemin| {
            let mut h = blake3::Hasher::new();
            h.update_reader(std::fs::File::open(chemin)?)?;
            Ok(h.finalize())
        });
        match empreinte {
            Ok(h) => format!("{paquet}+{}", &h.to_hex()[..16]),
            Err(e) => {
                warn!("exécutable illisible ({e}) : version du serveur sans empreinte");
                paquet.to_owned()
            }
        }
    })
}

/// Ce qui dit de quel monde vient un instantané.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entete {
    /// Hash BLAKE3 du catalogue compilé (mods).
    pub catalogue: [u8; 32],
    /// Hash d'affichage (modèles, styles…), pour mémoire : il ne change pas le monde, un
    /// instantané d'un autre affichage se reprend.
    pub affichage: [u8; 32],
    /// Identifiant de la publication de tiles ; vide sans publication.
    pub publication: String,
    /// Scénario joué ; vide sans scénario.
    pub scenario: String,
    /// Saison de la partie ([`Saison`]).
    pub saison: String,
    /// Version du serveur qui l'a écrit, pour mémoire ([`version_serveur`]).
    pub serveur: String,
    /// Tick de l'instantané.
    pub tick: u64,
    /// Hash d'état à ce tick.
    pub hash: u64,
    /// Heure UTC du tick 0 (ms) de la partie, pour mémoire : la reprise la recale
    /// ([`Horloge::reprise`]).
    pub depart: i64,
    /// L'objet de chaque numéro du catalogue ; vide si elle n'a pas été écrite ([`encoder`] l'écrit à part).
    pub numerotation: Arc<Numerotation>,
}

impl Entete {
    /// Écrit l'en-tête, sans la numérotation.
    pub fn ecrire(&self, w: &mut Writer) {
        w.bytes(&self.catalogue);
        w.bytes(&self.affichage);
        w.string(&self.publication);
        w.string(&self.scenario);
        w.string(&self.saison);
        w.string(&self.serveur);
        w.u64(self.tick);
        w.u64(self.hash);
        w.i64(self.depart);
    }

    /// Lit un en-tête.
    pub fn lire(r: &mut Reader) -> Result<Entete, Invalid> {
        Ok(Entete {
            catalogue: r.bytes()?,
            affichage: r.bytes()?,
            publication: r.string()?,
            scenario: r.string()?,
            saison: r.string()?,
            serveur: r.string()?,
            tick: r.u64()?,
            hash: r.u64()?,
            depart: r.i64()?,
            numerotation: Arc::default(),
        })
    }

    /// L'instantané est-il de ce monde ? Sinon, pourquoi.
    pub fn reprendre_dans(&self, attendu: &Entete) -> Result<(), String> {
        if self.publication != attendu.publication {
            return Err(format!("tiles {} (en cours : {})", self.publication, attendu.publication));
        }
        if self.scenario != attendu.scenario {
            return Err(format!("scénario « {} » (en cours : « {} »)", self.scenario, attendu.scenario));
        }
        if self.saison != attendu.saison {
            return Err(format!("saison « {} » (en cours : « {} »)", self.saison, attendu.saison));
        }
        self.catalogue_compatible(attendu)
    }

    /// Les numéros de l'état désignent-ils les mêmes objets dans le catalogue `attendu` ?
    fn catalogue_compatible(&self, attendu: &Entete) -> Result<(), String> {
        if self.catalogue == attendu.catalogue {
            return Ok(());
        }
        let hash = blake3::Hash::from(self.catalogue).to_hex();
        if !self.numerotation.est_vide() {
            return self
                .numerotation
                .reprise_dans(&attendu.numerotation)
                .map_err(|e| format!("catalogue {hash} : {e}"));
        }
        let connu = hash.as_str() == migrations::CATALOGUE_99;
        if connu && attendu.numerotation.empreinte() == migrations::NUMEROTATION_99 {
            return Ok(());
        }
        Err(format!("catalogue {hash} (en cours : {}), sans numérotation", blake3::Hash::from(attendu.catalogue)))
    }

    /// Banc d'essai (`--banc`) : le même monde (catalogue, tiles, scénario), mais d'une saison
    /// quelconque, pour mesurer une version du code sur un monde réel.
    pub fn reprendre_au_banc(&self, attendu: &Entete) -> Result<(), String> {
        Entete { saison: attendu.saison.clone(), ..self.clone() }.reprendre_dans(attendu)
    }
}

/// Encode un instantané : magique, format, en-tête, numérotation, somme BLAKE3 et longueur du contenu, contenu.
pub fn encoder(e: &Entete, etat: &Etat) -> Vec<u8> {
    let mut corps = Writer::default();
    etat.ecrire(&mut corps);
    let mut w = Writer::default();
    w.bytes(&MAGIQUE);
    w.u32(FORMAT);
    e.ecrire(&mut w);
    e.numerotation.ecrire(&mut w);
    w.bytes(blake3::hash(&corps.buf).as_bytes());
    w.u64(corps.buf.len() as u64);
    w.bytes(&corps.buf);
    w.buf
}

/// Lit l'en-tête seul (sans vérifier le contenu).
pub fn lire_entete(octets: &[u8]) -> Result<Entete, String> {
    lire_debut(&mut Reader::new(octets)).map(|(_, e)| e)
}

/// Lit le format et l'en-tête.
fn lire_debut(r: &mut Reader) -> Result<(u32, Entete), String> {
    let invalide = |_| "en-tête illisible".to_owned();
    if r.bytes::<8>().map_err(invalide)? != MAGIQUE {
        return Err("pas un instantané".into());
    }
    let format = r.u32().map_err(invalide)?;
    if !(migrations::PREMIER..=FORMAT).contains(&format) {
        return Err(format!("format {format} (repris : {} à {FORMAT})", migrations::PREMIER));
    }
    let mut e = Entete::lire(r).map_err(invalide)?;
    if format >= 100 {
        e.numerotation = Arc::new(Numerotation::lire(r).map_err(invalide)?);
    }
    Ok((format, e))
}

/// Décode un instantané entier, mené au format du jour ; vérifie la somme du contenu.
pub fn decoder(octets: &[u8]) -> Result<(Entete, Etat), String> {
    let mut r = Reader::new(octets);
    let (format, e) = lire_debut(&mut r)?;
    let illisible = |_: Invalid| "contenu illisible".to_owned();
    let somme: [u8; 32] = r.bytes().map_err(illisible)?;
    let n = usize::try_from(r.u64().map_err(illisible)?).map_err(|_| "contenu illisible".to_owned())?;
    let corps = r.slice(n).map_err(illisible)?;
    r.finish().map_err(illisible)?;
    if blake3::hash(corps).as_bytes() != &somme {
        return Err("somme du contenu fausse".into());
    }
    let mut c = Reader::new(corps);
    let mut etat = Etat::lire(&mut c).map_err(illisible)?;
    c.finish().map_err(illisible)?;
    migrations::migrer(&mut etat, format)?;
    Ok((e, etat))
}

/// Nom du fichier de l'instantané du tick `tick` : triés par nom, ils le sont par tick.
pub fn nom(tick: u64) -> String {
    format!("monde-{tick:016}.lbdf")
}

/// Instantanés du dossier, du plus récent au plus ancien.
pub fn instantanes(dossier: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dossier)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("monde-") && n.ends_with(".lbdf"))
        })
        .collect();
    v.sort();
    v.reverse();
    v
}

/// En-tête du fichier `chemin`, lu sans le reste.
pub fn entete_du_fichier(chemin: &Path) -> Result<Entete, String> {
    use std::io::Read;
    let mut debut = Vec::new();
    std::fs::File::open(chemin)
        .and_then(|f| f.take(OCTETS_ENTETE).read_to_end(&mut debut))
        .map_err(|e| e.to_string())?;
    lire_entete(&debut)
}

/// Format d'un fichier qui commence comme un instantané, quel que soit ce format.
fn format_du_fichier(chemin: &Path) -> Option<u32> {
    use std::io::Read;
    let mut debut = [0u8; 12];
    std::fs::File::open(chemin).ok()?.read_exact(&mut debut).ok()?;
    let mut r = Reader::new(&debut);
    (r.bytes::<8>().ok()? == MAGIQUE).then(|| r.u32().ok())?
}

/// Range `fichier` dans les archives, sous `nom`.
fn archiver(dossier: &Path, fichier: &Path, nom: &str) -> std::io::Result<()> {
    let a = dossier.join(ARCHIVES);
    std::fs::create_dir_all(&a)?;
    // Une archive n'en remplace jamais une autre.
    let libre = |n: &String| !a.join(n).exists();
    let nom =
        std::iter::once(nom.to_owned()).chain((2..).map(|k| format!("{k}-{nom}"))).find(libre).unwrap_or_default();
    std::fs::rename(fichier, a.join(&nom))?;
    std::fs::File::open(&a)?.sync_all()?;
    info!("instantané archivé : {ARCHIVES}/{nom}");
    Ok(())
}

/// Écrit l'instantané `e` (`octets`, son encodage) dans `dossier` sans jamais laisser de
/// fichier à moitié écrit, puis ne garde que les `gardes_max` plus récents de son monde, lui compris. Seuls les plus
/// anciens **de la même version** s'effacent ; tout le reste est archivé ([`ARCHIVES`]) : un autre monde, un instantané
/// d'avant une mise à jour, un plus avancé que lui (d'une partie remontée à un instantané plus ancien), un illisible.
pub fn ecrire(dossier: &Path, e: &Entete, octets: &[u8], gardes_max: usize) -> std::io::Result<()> {
    use std::io::Write;
    let nom = nom(e.tick);
    std::fs::create_dir_all(dossier)?;
    let tmp = dossier.join(format!("{nom}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(octets)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, dossier.join(&nom))?;
    std::fs::File::open(dossier)?.sync_all()?;
    let mut gardes = 1;
    for f in instantanes(dossier).into_iter().filter(|f| !f.ends_with(&nom)) {
        let tronc = f.file_stem().and_then(|n| n.to_str()).unwrap_or("monde");
        let format = format_du_fichier(&f);
        let archive = match (entete_du_fichier(&f), format) {
            (Ok(x), _) if x.tick < e.tick && x.reprendre_dans(e).is_ok() => {
                if gardes < gardes_max {
                    gardes += 1;
                    continue;
                }
                if format == Some(FORMAT) && x.catalogue == e.catalogue {
                    std::fs::remove_file(&f)?;
                    continue;
                }
                format!("{tronc}-{:016x}.lbdf", x.hash)
            }
            (Ok(x), _) => format!("{tronc}-{:016x}.lbdf", x.hash),
            (Err(_), Some(format)) => format!("{tronc}-format{format}.lbdf"),
            (Err(_), None) => format!("{tronc}-illisible.lbdf"),
        };
        archiver(dossier, &f, &archive)?;
    }
    Ok(())
}

/// En-tête attendu d'un instantané de la partie en cours (tick et hash à zéro).
pub fn entete_du_monde(world: &World) -> Entete {
    let (donnees, scenario) = (world.resource::<Donnees>(), world.resource::<ScenarioEnCours>());
    entete(world.resource(), donnees.0.as_deref(), scenario.0.as_ref(), world.resource())
}

/// En-tête attendu d'un instantané du monde `m`, avant de le lancer.
pub fn entete_de(m: &Monde) -> Entete {
    entete(&m.catalogue, m.publication.as_deref(), m.scenario.as_ref(), &m.saison)
}

fn entete(
    catalogue: &Catalogue,
    publication: Option<&Publication>,
    scenario: Option<&Scenario>,
    saison: &Saison,
) -> Entete {
    Entete {
        catalogue: catalogue.hash(),
        affichage: catalogue.affichage.hash(),
        publication: publication.map(|p| p.id.clone()).unwrap_or_default(),
        scenario: scenario.map(|s| s.id.clone()).unwrap_or_default(),
        saison: saison.0.clone(),
        serveur: version_serveur().to_owned(),
        tick: 0,
        hash: 0,
        depart: 0,
        numerotation: catalogue.numerotation.clone(),
    }
}

/// Plugin des instantanés : écrits dans `dossier` toutes les `periode` ticks.
pub struct SauvegardePlugin {
    /// Dossier des instantanés (un volume persistant) ; `None` : aucun.
    pub dossier: Option<PathBuf>,
    /// Période (ticks) : [`PERIODE`] par défaut, plus courte en essai.
    pub periode: u64,
    /// Instantanés gardés de ce monde : [`GARDES`] par défaut.
    pub gardes: usize,
}

/// Période des instantanés de cette partie.
#[derive(Resource)]
struct Periode(u64);

/// File vers le thread d'écriture (un instantané en attente au plus : si le disque ne
/// suit pas, le suivant est sauté plutôt que de faire attendre la simulation).
#[derive(Resource)]
struct Ecrivain(Sender<Demande>);

/// Ce qu'on demande au thread d'écriture, dans l'ordre.
enum Demande {
    Ecrire(Box<(Entete, Etat)>),
    /// Prévenir quand tout ce qui précède est écrit.
    Prevenir(Sender<()>),
}

/// Relevé des instantanés, en fin de tick.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Instantanes;

impl Plugin for SauvegardePlugin {
    fn build(&self, app: &mut App) {
        let Some(dossier) = self.dossier.clone() else { return };
        let (envoi, file) = bounded::<Demande>(1);
        let gardes = self.gardes;
        let lance = std::thread::Builder::new().name("sauvegarde".into()).spawn(move || {
            crate::priorite::en_retrait(crate::priorite::Retrait::Fond);
            for d in file.iter() {
                match d {
                    Demande::Ecrire(x) => compter_instantane(ecrire_et_mesurer(&dossier, &x.0, &x.1, gardes)),
                    Demande::Prevenir(fait) => {
                        // Une erreur : plus personne n'attend.
                        let _ = fait.send(());
                    }
                }
            }
        });
        if let Err(e) = lance {
            error!("sauvegarde : thread impossible : {e}");
            return;
        }
        app.insert_resource(Ecrivain(envoi)).insert_resource(Periode(self.periode.max(1))).add_systems(
            FixedPostUpdate,
            photographier
                .in_set(Instantanes)
                .after(Hachage)
                .before(signal_message_update_system)
                .run_if(au_tick_d_instantane),
        );
    }
}

fn au_tick_d_instantane(tick: Res<Tick>, periode: Res<Periode>) -> bool {
    tick.0 >= periode.0 && a_son_tour(tick.0, periode.0, horaire::INSTANTANE)
}

/// Écrit un instantané ; son issue, pour la télémétrie.
fn ecrire_et_mesurer(dossier: &Path, e: &Entete, etat: &Etat, gardes: usize) -> &'static str {
    let debut = std::time::Instant::now();
    let octets = encoder(e, etat);
    if let Err(err) = ecrire(dossier, e, &octets, gardes) {
        error!("instantané du tick {} : {err}", e.tick);
        return "erreur";
    }
    let duree = debut.elapsed().as_secs_f64();
    info!("instantané du tick {} : {} Mo en {:.0} ms", e.tick, octets.len() / 1_000_000, duree * 1000.0);
    let j = &crate::telemetrie::JAUGES;
    j.instantane_dernier.store(crate::telemetrie::maintenant_s(), Ordering::Relaxed);
    j.instantane_octets.store(octets.len() as u64, Ordering::Relaxed);
    crate::telemetrie::instruments().instantane.record(duree, &[]);
    "ecrit"
}

/// L'état de ce tick, avec son hash.
fn relever(world: &mut World) -> Box<(Entete, Etat)> {
    let etat = hacher(world);
    let e = Entete {
        tick: world.resource::<Tick>().0,
        hash: world.resource::<StateHash>().0,
        depart: world.resource::<Horloge>().depart,
        ..entete_du_monde(world)
    };
    Box::new((e, etat))
}

/// Relève l'état de ce tick et le confie au thread d'écriture.
fn photographier(world: &mut World) {
    let releve = relever(world);
    let tick = releve.0.tick;
    match world.resource::<Ecrivain>().0.try_send(Demande::Ecrire(releve)) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => {
            warn!("instantané du tick {tick} sauté : le précédent s'écrit encore");
            compter_instantane("saute");
        }
        Err(TrySendError::Disconnected(_)) => error!("instantané du tick {tick} : thread d'écriture arrêté"),
    }
}

/// À l'arrêt : relève l'état de ce tick et attend qu'il soit écrit, après celui qui s'écrivait
/// peut-être. Sans dossier d'instantanés, rien.
pub fn dernier(world: &mut World) {
    let Some(file) = world.get_resource::<Ecrivain>().map(|e| e.0.clone()) else { return };
    let releve = relever(world);
    let tick = releve.0.tick;
    let (fait, ecrit) = bounded(1);
    let confie = file.send(Demande::Ecrire(releve)).and_then(|()| file.send(Demande::Prevenir(fait)));
    if confie.is_err() || ecrit.recv().is_err() {
        error!("instantané du tick {tick} : thread d'écriture arrêté");
    }
}

/// Compte un instantané selon son issue (télémétrie, H-08).
fn compter_instantane(issue: &'static str) {
    crate::telemetrie::instruments().instantanes.add(1, &[opentelemetry::KeyValue::new("issue", issue)]);
}

/// Banc d'essai : l'instantané `fichier`, même d'une autre saison ([`Entete::reprendre_au_banc`]).
pub fn pour_le_banc(fichier: &Path, attendu: &Entete) -> Result<reprise::Reprise, String> {
    let (entete, etat) = std::fs::read(fichier).map_err(|e| e.to_string()).and_then(|o| decoder(&o))?;
    entete.reprendre_au_banc(attendu)?;
    Ok(reprise::Reprise { entete, etat })
}

/// Une partie neuve peut-elle commencer dans `dossier`, où aucun instantané ne se reprend ? Oui s'il n'y en a que d'autres
/// saisons ; sinon elle remplacerait la partie de cette saison, et l'administrateur doit d'abord en décider.
pub fn verifier_neuve(dossier: &Path, attendu: &Entete) -> Result<(), String> {
    for f in instantanes(dossier) {
        let raison = match entete_du_fichier(&f) {
            Ok(e) if e.saison != attendu.saison => continue,
            Ok(e) => e.reprendre_dans(attendu).err().unwrap_or_else(|| "contenu illisible".to_owned()),
            Err(e) => e,
        };
        return Err(format!(
            "la partie de la saison « {} » ne se reprend pas ({} : {raison}). Pour en commencer une autre, changer de saison (--saison) ou vider ce dossier",
            attendu.saison,
            f.display()
        ));
    }
    Ok(())
}

/// L'instantané que ce serveur reprendrait dans `dossier`, `None` s'il n'y en a aucun ; sinon, pourquoi le plus récent
/// serait écarté. Ne change rien au dossier. Reste à l'essayer ([`reprise::essayer`]).
pub fn partie_gardee(dossier: &Path, attendu: &Entete) -> Result<Option<reprise::Reprise>, String> {
    let (reprise, ecartes) = le_plus_recent(dossier, attendu);
    match ecartes.into_iter().next() {
        Some(raison) => Err(raison),
        None => Ok(reprise),
    }
}

/// Le plus récent instantané de `dossier` qui soit de ce monde (`attendu`) et lisible, et
/// pourquoi les plus récents ont été écartés.
pub fn le_plus_recent(dossier: &Path, attendu: &Entete) -> (Option<reprise::Reprise>, Vec<String>) {
    let mut ecartes = Vec::new();
    for f in instantanes(dossier) {
        let lu = std::fs::read(&f).map_err(|e| e.to_string()).and_then(|o| decoder(&o));
        match lu.and_then(|(e, etat)| e.reprendre_dans(attendu).map(|()| (e, etat))) {
            Ok((entete, etat)) => return (Some(reprise::Reprise { entete, etat }), ecartes),
            Err(e) => ecartes.push(format!("{} : {e}", f.display())),
        }
    }
    (None, ecartes)
}
