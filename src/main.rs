//! Serveur de La Bataille de France (beta 1).

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::log::{info, warn};
use clap::Parser;

use beta1_server::admin::{self, AdminPlugin, Ecoute};
use beta1_server::app;
use beta1_server::arret::{Arret, ArretPlugin};
use beta1_server::catalogue;
use beta1_server::determinisme::{HashParTick, StateHash};
use beta1_server::enregistrement::rejeu::{self, Partie};
use beta1_server::enregistrement::{self, EnregistrementPlugin};
use beta1_server::identite::Proxy;
use beta1_server::meteo::{self, Horloge};
use beta1_server::reseau::{self, ReseauPlugin, Shared};
use beta1_server::routes;
use beta1_server::sauvegarde;
use beta1_server::tiles::Publication;

#[derive(Parser)]
#[command(version, about = "Serveur de simulation de La Bataille de France (beta 1)")]
struct Args {
    /// Adresse d'écoute du WebSocket.
    #[arg(long, default_value = "0.0.0.0:7425")]
    listen: String,
    /// Adresse du panneau d'administration, une page web : sur cette machine seulement (127.0.0.1 ou [::1]), à
    /// atteindre par `kubectl port-forward`. `off` : pas de panneau.
    #[arg(long, env = "LBDF_ADMIN", value_name = "ADRESSE", default_value = "127.0.0.1:7426")]
    admin: Ecoute,
    /// Threads de la simulation.
    #[arg(long, default_value_t = 16)]
    threads: usize,
    /// Dossier des mods (un sous-dossier par mod).
    #[arg(long, env = "MODS", default_value = "mods")]
    mods: PathBuf,
    /// Mods à charger, dans l'ordre déclaré (les dépendances passent avant).
    #[arg(long = "mod", value_name = "ID", value_delimiter = ',', default_value = "base")]
    liste: Vec<String>,
    /// Publication de tiles (dossier qui contient COMPLET et MANIFESTE) ; sans elle, tout est mer.
    #[arg(long, env = "TILES")]
    tiles: Option<PathBuf>,
    /// Prévisions météo (`meteo.bin` du CronJob `meteo`), relues quand elles changent ; sans elles, météo calme.
    #[arg(long, env = "METEO")]
    meteo: Option<PathBuf>,
    /// Dossier des instantanés du monde (un volume persistant), écrits toutes les 5 min.
    #[arg(long, env = "SAUVEGARDES", value_name = "DOSSIER")]
    sauvegardes: Option<PathBuf>,
    /// Scénario du catalogue à jouer ; un autre remet le monde à zéro.
    #[arg(long, default_value = "officiel")]
    scenario: String,
    /// Saison de la partie, un nom au choix (H-07) : la changer remet le monde à zéro et archive la partie
    /// finie ; redémarrer sans la changer la reprend.
    #[arg(long, env = "LBDF_SAISON", value_name = "NOM", default_value = "1")]
    saison: String,
    /// Valide le catalogue et l'ordre des systèmes (ambiguïtés), puis sort.
    #[arg(long)]
    check: bool,
    /// Écrit les JSON Schemas des fichiers de mods dans ce dossier, puis sort.
    #[arg(long, value_name = "DOSSIER")]
    schema: Option<PathBuf>,
    /// Essais seulement : heure UTC du tick 0 (ms depuis 1970), par exemple midi pour y
    /// voir clair ; par défaut, maintenant (temps réel, A-02). Le temps s'écoule ensuite
    /// au rythme réel.
    #[arg(long, value_name = "MS_UTC")]
    depart: Option<i64>,
    /// Vitesse du temps (de 1 à 16), pour sauter les transits en tournage : essai local
    /// seulement (écoute sur 127.0.0.1 ou ::1, sans instantanés), jamais en partie (A-02).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=16))]
    vitesse: u8,
    /// Avant une mise à jour : reprend la partie de `--sauvegardes` sans la jouer, dit si elle est gardée, puis sort ; en
    /// échec si elle ne l'est pas. N'écrit rien.
    #[arg(long, requires = "sauvegardes")]
    partie_gardee: bool,
    /// Banc d'essai : reprend cet instantané, même d'une autre saison (même catalogue, mêmes
    /// tiles), sans écrire d'instantané ; le bilan des ticks est au journal chaque minute.
    #[arg(long, value_name = "INSTANTANE", conflicts_with = "sauvegardes")]
    banc: Option<PathBuf>,
    /// Rejoue sans joueur ni attente une partie enregistrée (un dossier de `ordres/`, à côté des
    /// instantanés) : même catalogue, mêmes tiles, mêmes ordres aux mêmes ticks. Échoue si le hash
    /// d'état n'est plus celui de la partie ; donne la durée des ticks.
    #[arg(long, value_name = "DOSSIER", conflicts_with_all = ["banc", "determinism"])]
    rejeu: Option<PathBuf>,
    /// En-tête HTTP de l'adresse du client, posé par le proxy de confiance (Traefik : `x-real-ip`) :
    /// l'identité d'un votant (H-04) ; sans lui, l'adresse du pair.
    #[arg(long, value_name = "EN-TETE")]
    entete_ip: Option<String>,
    /// Preuve du proxy de confiance (au moins 32 caractères) : le secret qu'il joint à chaque
    /// connexion dans l'en-tête `x-lbdf-preuve`. Avec elle, `--entete-ip` n'est cru que d'une
    /// connexion qui la porte ; sans elle, de tout pair. À donner par l'environnement : une
    /// ligne de commande se lit dans la liste des processus.
    #[arg(long, env = "LBDF_PREUVE_PROXY", hide_env_values = true, value_name = "SECRET", requires = "entete_ip")]
    preuve_proxy: Option<String>,
    /// Télémétrie (H-08) : exporte journaux et métriques en OpenTelemetry (OTLP HTTP), vers la
    /// destination des variables standard `OTEL_*` (`OTEL_EXPORTER_OTLP_ENDPOINT`…). Éteinte par
    /// défaut.
    #[arg(long, env = beta1_server::telemetrie::VARIABLE, value_parser = clap::builder::BoolishValueParser::new(), default_value_t = false)]
    otel: bool,
    /// Profilage : chronomètre chaque système, au bilan des ticks, aux métriques et aux traces des
    /// ticks lents. Coûte un peu à chaque passage dans chaque système.
    #[arg(long, env = "LBDF_PROFILAGE", value_parser = clap::builder::BoolishValueParser::new(), default_value_t = false)]
    profilage: bool,
    /// Un instantané du monde toutes les N minutes (A-13).
    #[arg(long, env = "LBDF_INSTANTANES_PERIODE", value_name = "MINUTES", default_value_t = 5,
          value_parser = clap::value_parser!(u32).range(1..=1440))]
    instantanes_periode: u32,
    /// Instantanés gardés de ce monde, les plus récents ; l'archive d'une partie finie ne
    /// s'efface jamais (H-07).
    #[arg(long, env = "LBDF_INSTANTANES_GARDES", value_name = "N", default_value_t = beta1_server::sauvegarde::GARDES as u32,
          value_parser = clap::value_parser!(u32).range(1..=1000))]
    instantanes_gardes: u32,
    /// Joueurs connectés au plus ; au-delà, le client reçoit « serveur plein ». 0 : sans limite.
    #[arg(long, env = "LBDF_JOUEURS_MAX", value_name = "N", default_value_t = 0)]
    joueurs_max: u32,
    /// Débit visé par client (octets/s, H-05) : les budgets d'envoi de chaque message en suivent.
    #[arg(long, env = "LBDF_DEBIT_CLIENT", value_name = "OCTETS", default_value_t = beta1_server::reseau::budgets::DEBIT_REFERENCE,
          value_parser = clap::value_parser!(u32).range(10_000..=1_000_000))]
    debit_client: u32,
    /// Test de déterminisme : exécute N ticks sans attente, affiche le hash d'état et sort.
    #[arg(long, value_name = "TICKS")]
    determinism: Option<u64>,
}

fn main() -> ExitCode {
    match lancer(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e.to_string().trim_end());
            ExitCode::FAILURE
        }
    }
}

fn lancer(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(dossier) = args.schema {
        std::fs::create_dir_all(&dossier)?;
        for (nom, contenu) in catalogue::schemas() {
            std::fs::write(dossier.join(nom), contenu)?;
        }
        return Ok(());
    }
    // Journal et télémétrie avant l'`App`, dont les systèmes créent leurs spans au profilage.
    let _telemetrie = beta1_server::telemetrie::installer(args.otel, args.profilage, &args.scenario);
    let catalogue = catalogue::charger(&args.mods, &args.liste)?;
    let routes = lancer_routes(&args, &catalogue);
    let hash = blake3::Hash::from(catalogue.hash());
    let publication = ouvrir_tiles(args.tiles.as_deref(), args.threads, &catalogue)?;
    let partie = args.rejeu.as_deref().map(Partie::lire).transpose().map_err(|e| format!("--rejeu : {e}"))?;
    let scenario = partie.as_ref().map_or(&args.scenario, |p| &p.entete.scenario);
    let mut monde = app::Monde::new(catalogue, publication, scenario)?;
    monde.saison = sauvegarde::Saison(args.saison.clone());
    let initiales = monde.scenario.as_ref().map_or(0, |s| s.tiles_actives.len());
    let affichage = blake3::Hash::from(monde.catalogue.affichage.hash());
    let styles = monde.catalogue.affichage.contenu().styles.len();
    let modeles = monde.catalogue.affichage.contenu().modeles.len();
    if args.check {
        let shared = Arc::new(partager(&args, &monde)?);
        drop(monter(&args, monde, routes, shared, Arret::default())?);
        println!(
            "catalogue {hash} : valide ; affichage {affichage} ({styles} styles, {modeles} modèles) ; scénario « {} » ({initiales} tiles) ; ordre des systèmes : sans ambiguïté",
            args.scenario
        );
        return Ok(());
    }
    if let Some(d) = args.sauvegardes.as_ref().filter(|_| args.partie_gardee) {
        match sauvegarde::partie_gardee(d, &sauvegarde::entete_de(&monde)) {
            Ok(Some(r)) => {
                let tick = r.entete.tick;
                sauvegarde::reprise::essayer(monde, r, args.threads).map_err(|e| format!("partie non gardée : {e}"))?;
                println!("partie gardée : reprise au tick {tick}");
            }
            Ok(None) => println!("aucune partie en cours dans {}", d.display()),
            Err(raison) => return Err(format!("partie non gardée : {raison}").into()),
        }
        return Ok(());
    }
    if let Some(n) = args.determinism {
        let mut app = app::app(monde, args.threads, false);
        app.insert_resource(HashParTick(true));
        app::avancer_de(&mut app, n);
        println!("{:016x}", app.world().resource::<StateHash>().0);
        return Ok(());
    }
    if let Some(p) = partie {
        return rejouer(&args, p, monde, routes);
    }
    info!(
        "catalogue {hash} ; affichage {affichage} ({styles} styles, hors du hash d'état) ; scénario « {} » : {initiales} tiles actives au démarrage",
        args.scenario
    );
    let arret = Arret::installer();
    reprendre(&args, &mut monde)?;
    if args.vitesse > 1 {
        let local = args.listen.parse::<std::net::SocketAddr>().is_ok_and(|a| a.ip().is_loopback());
        if !local || args.sauvegardes.is_some() {
            return Err("--vitesse : essai local seulement (--listen sur 127.0.0.1 ou ::1, sans --sauvegardes)".into());
        }
        warn!("essai : temps ×{} (--vitesse)", args.vitesse);
    }
    let shared = Arc::new(partager(&args, &monde)?);
    // Adresse prise dès maintenant (une erreur arrête le serveur avant le long démarrage) ;
    // les clients ne sont accueillis qu'au premier tick, l'horloge fixée.
    let ecoute = TcpListener::bind(&args.listen)?;
    let reprise = monde.reprise.as_ref().map(|r| r.entete.tick);
    let mut app = monter(&args, monde, routes, shared.clone(), arret.clone())?;
    // Le premier tick attend le réseau routier : les ticks qui tournaient pendant son
    // chargement calaient par moments (200 à 300 ms).
    let attente = app.world().resource::<routes::Chargement>().attendre();
    if attente.as_millis() > 0 {
        info!("premier tick après le chargement du réseau routier : {:.1} s d'attente", attente.as_secs_f32());
    }
    let horloge = horloge(args.depart, reprise);
    shared.fixer_horloge(horloge);
    app.insert_resource(horloge);
    if let Some(d) = &args.sauvegardes {
        // La partie se joue aussi sans l'enregistrement de ses ordres (A-12).
        match enregistrement::commencer(app.world_mut(), d) {
            Ok(partie) => info!("ordres enregistrés dans {}", partie.display()),
            Err(e) => warn!("ordres non enregistrés : {e}"),
        }
    }
    reseau::listen(ecoute, shared);
    admin::ouvrir(args.admin, &app);
    arret.commencer();
    // Arrêt sur erreur (tile illisible, construction du scénario refusée…) : code d'échec.
    if app.run().is_error() {
        return Err("arrêt sur erreur (voir le journal)".into());
    }
    Ok(())
}

/// Ce que la partie partage avec les threads des clients.
fn partager(args: &Args, monde: &app::Monde) -> Result<Shared, String> {
    let mut shared = Shared::new(
        monde.camera(),
        monde.depart(),
        monde.catalogue.octets().to_vec(),
        monde.catalogue.affichage.octets().to_vec(),
    );
    shared.proxy = args.entete_ip.as_deref().map(|e| Proxy::new(e, args.preuve_proxy.as_deref())).transpose()?;
    if shared.proxy.is_some() && args.preuve_proxy.is_none() {
        warn!("--entete-ip sans preuve du proxy (LBDF_PREUVE_PROXY) : l'adresse d'un joueur est crue de tout pair");
    }
    shared.joueurs_max = args.joueurs_max as usize;
    reseau::budgets::fixer(args.debit_client);
    match args.joueurs_max {
        0 => info!("joueurs : sans limite ; débit visé par client : {} ko/s", args.debit_client / 1000),
        n => info!("joueurs : {n} au plus ; débit visé par client : {} ko/s", args.debit_client / 1000),
    }
    shared.fixer_vitesse(args.vitesse);
    shared.fixer_scenario(&args.scenario);
    Ok(shared)
}

/// La partie telle qu'elle se joue : la simulation, sa météo, son réseau, ses instantanés, l'enregistrement de ses ordres et
/// son arrêt ; refusée si deux de leurs systèmes n'ont pas d'ordre entre eux. `--check` la monte donc en entier, sans la
/// jouer.
fn monter(
    args: &Args,
    monde: app::Monde,
    routes: routes::Chargement,
    shared: Arc<Shared>,
    arret: Arret,
) -> Result<bevy::app::App, String> {
    let mut app = app::app(monde, args.threads, true);
    routes.confier(&mut app);
    app::accelerer(&mut app, args.vitesse);
    match &args.meteo {
        Some(f) => {
            info!("météo : {}", f.display());
            meteo::brancher(&mut app, f.clone());
        }
        None if args.check => drop(meteo::alimenter(&mut app)),
        None => warn!("aucun fichier météo (--meteo ou METEO) : météo calme"),
    }
    if let Some(d) = &args.sauvegardes {
        info!(
            "instantanés : {} toutes les {} min, {} gardés",
            d.display(),
            args.instantanes_periode,
            args.instantanes_gardes
        );
    }
    app.add_plugins((
        ReseauPlugin(shared.clone()),
        AdminPlugin(shared),
        EnregistrementPlugin,
        sauvegarde::SauvegardePlugin {
            // Rien ne s'y écrit au contrôle : aucun tick ne se joue.
            dossier: args.sauvegardes.clone().or_else(|| args.check.then(std::env::temp_dir)),
            periode: u64::from(args.instantanes_periode) * 60 * u64::from(beta1_common::protocol::TICKS_PER_SECOND),
            gardes: args.instantanes_gardes as usize,
        },
        ArretPlugin(arret),
    ));
    app::verifier(&mut app)?;
    Ok(app)
}

/// Reprise du plus récent instantané de ce monde, s'il y en a un (A-13), ou de celui du banc d'essai.
fn reprendre(args: &Args, monde: &mut app::Monde) -> Result<(), String> {
    if let Some(d) = &args.sauvegardes {
        let attendu = sauvegarde::entete_de(monde);
        let (reprise, ecartes) = sauvegarde::le_plus_recent(d, &attendu);
        for e in ecartes {
            warn!("instantané écarté : {e}");
        }
        match reprise {
            Some(r) => {
                info!("reprise du tick {} (hash d'état {:016x})", r.entete.tick, r.entete.hash);
                if r.entete.serveur != attendu.serveur {
                    info!("mise à jour : instantané du serveur {} (en cours : {})", r.entete.serveur, attendu.serveur);
                }
                if r.entete.affichage != attendu.affichage {
                    info!("affichage changé depuis l'instantané (il était {})", blake3::Hash::from(r.entete.affichage));
                }
                monde.reprise = Some(Arc::new(r));
            }
            None => {
                sauvegarde::verifier_neuve(d, &attendu)?;
                info!("aucun instantané de cette saison dans {} : partie neuve", d.display());
            }
        }
    }
    if let Some(f) = &args.banc {
        let attendu = sauvegarde::entete_de(monde);
        let r = sauvegarde::pour_le_banc(f, &attendu).map_err(|e| format!("--banc {} : {e}", f.display()))?;
        info!("banc d'essai : tick {} de {} (serveur {})", r.entete.tick, f.display(), r.entete.serveur);
        monde.reprise = Some(Arc::new(r));
    }
    Ok(())
}

/// Rejoue une partie enregistrée (`--rejeu`) et dit si elle a redonné le même monde.
fn rejouer(
    args: &Args,
    mut partie: Partie,
    mut monde: app::Monde,
    routes: routes::Chargement,
) -> Result<(), Box<dyn std::error::Error>> {
    let attendu = sauvegarde::entete_de(&monde);
    let e = &partie.entete;
    e.reprendre_au_banc(&attendu).map_err(|x| format!("--rejeu : {x}"))?;
    info!("rejeu : scénario « {} », du tick {} (serveur {})", e.scenario, e.tick, e.serveur);
    if e.serveur != attendu.serveur {
        info!("autre version du serveur que celle de la partie : un écart peut venir d'elle");
    }
    monde.reprise = partie.depart.take().map(Arc::new);
    let mut app = app::app(monde, args.threads, false);
    routes.confier(&mut app);
    rejeu::brancher(&mut app, partie)?;
    app::verifier(&mut app)?;
    app.world().resource::<routes::Chargement>().attendre();
    let b = rejeu::derouler(&mut app);
    let total: Duration = b.ticks.iter().sum();
    let ms = |part| b.centile(part).as_secs_f64() * 1000.0;
    println!(
        "{} ticks rejoués en {:.1} s : médiane {:.2} ms, p99 {:.2} ms, maximum {:.2} ms ; {} ordres, {} repères retrouvés",
        b.ticks.len(),
        total.as_secs_f64(),
        ms(0.5),
        ms(0.99),
        ms(1.0),
        b.ordres,
        b.reperes
    );
    if let Some(e) = b.illisible {
        warn!("enregistrement illisible à partir d'ici : {e}");
    }
    match b.ecart {
        Some(e) => Err(format!(
            "écart au tick {} : hash d'état {:016x} au lieu de {:016x} (dernier repère retrouvé : {})",
            e.tick,
            e.trouve,
            e.attendu,
            e.dernier_bon.map_or("aucun".into(), |t| format!("tick {t}"))
        )
        .into()),
        None => Ok(()),
    }
}

/// Horloge du monde, fixée au premier tick (temps réel, A-02) : le tick 0 est maintenant, ou
/// l'heure imposée par un essai (`--depart`) ; à la reprise du tick `reprise`, c'est lui qui est
/// maintenant (le monde a dormi pendant l'arrêt).
fn horloge(depart: Option<i64>, reprise: Option<u64>) -> Horloge {
    match (depart, reprise) {
        (_, Some(tick)) => Horloge::reprise(tick),
        (Some(depart), None) => {
            warn!("essai : tick 0 à {depart} ms UTC (--depart)");
            Horloge { depart }
        }
        (None, None) => Horloge::maintenant(),
    }
}

/// Lance le chargement du réseau routier (~36 s sur srv) dès le début du démarrage, pour qu'il
/// se fasse pendant le reste (index des tiles, carte marine) ; le premier tick l'attend. Pour
/// `--check` et `--determinism`, le plugin des routes le lance lui-même, s'il y a un graphe ;
/// `--partie-gardee` n'en a pas besoin.
fn lancer_routes(args: &Args, catalogue: &catalogue::Catalogue) -> routes::Chargement {
    match (&args.tiles, args.check || args.determinism.is_some() || args.partie_gardee) {
        (Some(d), false) if d.join("graphe.bin").is_file() => {
            routes::Chargement::lancer(d.join("graphe.bin"), catalogue)
        }
        _ => routes::Chargement::default(),
    }
}

/// Ouvre la publication de tiles (`--tiles`), marées surchargées par les mods ; sans elle, tout
/// est mer.
fn ouvrir_tiles(
    tiles: Option<&Path>,
    threads: usize,
    catalogue: &catalogue::Catalogue,
) -> Result<Option<Arc<Publication>>, Box<dyn std::error::Error>> {
    Ok(match tiles {
        Some(d) => {
            let debut = Instant::now();
            let mut p = Publication::ouvrir(d, threads)?;
            p.surcharger_marees(catalogue.surcharges_marees());
            info!(
                "tiles {} : {} départements, {} paquets, {} tiles, {} habitants, {} tiles côtières aux marées, index en {:.1} s",
                p.id,
                p.departements.len(),
                p.nb_paquets(),
                p.len(),
                p.national.tiles().iter().map(|t| u64::from(t.inhabitants)).sum::<u64>(),
                p.marees.as_ref().map_or(0, |m| m.tiles().len()),
                debut.elapsed().as_secs_f32()
            );
            Some(Arc::new(p))
        }
        None => {
            warn!("aucune publication de tiles (--tiles ou TILES) : tout est mer");
            None
        }
    })
}
