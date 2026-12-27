//! Enregistre ce qu'un joueur reçoit au début d'une partie : le vrai catalogue, les vraies unités, leurs cargaisons et leurs
//! passagers, l'organigramme, les transports ; et ce qu'il reçoit d'un combat dans Brest, celui du banc. Les essais du
//! client le rejouent sans avoir de serveur.
//!
//! ```text
//! cargo run --release --example partie -- [--tiles PUBLICATION] --sortie DOSSIER
//! ```
//!
//! Un fichier par scène, `<scène>.partie` : le fingerprint du protocole (32 octets), puis chaque message du serveur,
//! précédé de sa longueur (u32, petit-boutiste). `cle` nomme ce protocole et ce contenu : une partie d'une autre clé est à
//! refaire. La publication est celle de l'essai de beta1-datachain (`essai-brest.tar.zst`) ; l'outre-mer, dont elle n'a pas
//! les tiles, est retiré des scénarios.

#[path = "banc/combat.rs"]
mod combat;

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use clap::Parser;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use beta1_common::geo::Pos;
use beta1_common::messages::{self, SERVEUR};
use beta1_common::protocol::{ClientMessage, FINGERPRINT, MAX_SUIVIES, RAYON_MAX};
use beta1_server::aeronefs::Aeronef;
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::meteo::Horloge;
use beta1_server::navires::{Nage, Navire};
use beta1_server::reseau::etat::PERIODE_ETAT;
use beta1_server::reseau::{self, ReseauPlugin, Shared};
use beta1_server::tiles::Publication;
use beta1_server::unites::Unite;

type Resultat<T> = Result<T, Box<dyn std::error::Error>>;

/// Les scénarios de `base` qui s'enregistrent : la partie officielle, et un exemplaire de chaque unité.
const SCENARIOS: [&str; 2] = ["officiel", "vitrine"];

/// Ce que le joueur regarde.
#[derive(Clone, Copy, PartialEq)]
enum Regard {
    /// La caméra de départ.
    Depart,
    /// La flotte au mouillage.
    Flotte,
    /// Le combat du banc, d'un point à l'autre.
    Combat,
}

/// Les scènes : leur nom, leur scénario, ce que le joueur y regarde.
const SCENES: [(&str, &str, Regard); 4] = [
    ("officiel", "officiel", Regard::Depart),
    ("flotte", "officiel", Regard::Flotte),
    ("vitrine", "vitrine", Regard::Depart),
    ("combat", "brest", Regard::Combat),
];
/// Distance (m) à laquelle deux navires sont de la même flotte : au-delà, le joueur n'en a plus le détail.
const FLOTTE: f32 = 5000.0;
/// Le monde s'installe avant que le joueur n'arrive : tiles, constructions, vue contrôle.
const INSTALLATION: u64 = secondes(12);
/// Ce qu'il regarde ensuite, avant d'en demander le détail.
const DEBUT: u64 = secondes(12);
/// Il regarde chaque point du combat pendant ce temps.
const PAR_POINT: u64 = secondes(15);
/// États qui passent pendant qu'il suit un lot d'unités.
const ETATS_PAR_LOT: u64 = 2;
/// Sans rien recevoir pendant ce temps, il a tout ce qu'un état lui apporte.
const SILENCE: Duration = Duration::from_millis(15);
/// Lecture d'un état, au plus : les échos du serveur n'en finissent pas.
const LECTURE: Duration = Duration::from_millis(200);

#[derive(Parser)]
struct Args {
    /// Publication des tiles de Brest et d'Ouessant.
    #[arg(long, default_value = "../data/generated/essai-ci/publication")]
    tiles: PathBuf,
    /// Dossier où écrire les parties.
    #[arg(long)]
    sortie: PathBuf,
}

fn main() -> Resultat<()> {
    let args = Args::parse();
    let threads = std::thread::available_parallelism()?.get();
    let publication = Arc::new(Publication::ouvrir(&args.tiles, threads)?);
    let (catalogue, du_banc) = (catalogue()?, combat::catalogue()?);
    std::fs::create_dir_all(&args.sortie)?;
    for (nom, scenario, regard) in SCENES {
        let c = if regard == Regard::Combat { &du_banc } else { &catalogue };
        let monde = Monde::new(c.clone(), Some(publication.clone()), scenario)?;
        let partie = enregistrer(monde, threads, regard)?;
        eprintln!("{nom} : {}", partie.bilan());
        std::fs::write(args.sortie.join(format!("{nom}.partie")), partie.octets)?;
    }
    let mut cle = blake3::Hasher::new();
    cle.update(&FINGERPRINT);
    for c in [&catalogue, &du_banc] {
        cle.update(c.octets()).update(c.affichage.octets());
    }
    let cle: String = cle.finalize().to_hex().chars().take(12).collect();
    std::fs::write(args.sortie.join("cle"), cle)?;
    Ok(())
}

/// `base`, ses scénarios réduits à la métropole.
fn catalogue() -> Resultat<Catalogue> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base");
    let d = std::env::temp_dir().join(format!("lbdf-partie-{}", std::process::id()));
    let scenarios = d.join("metropole/scenarios");
    std::fs::create_dir_all(&scenarios)?;
    std::os::unix::fs::symlink(&base, d.join("base"))?;
    std::fs::write(
        d.join("metropole/mod.toml"),
        "id = \"metropole\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )?;
    for s in SCENARIOS {
        let fichier = format!("{s}.toml");
        let mut t: toml::Table = std::fs::read_to_string(base.join("scenarios").join(&fichier))?.parse()?;
        let listes = t.get_mut("scenario").and_then(toml::Value::as_table_mut).ok_or("pas de scénario")?;
        for liste in listes.iter_mut().filter_map(|(_, v)| v.as_array_mut()) {
            liste.retain(|x| x.get("zone").and_then(toml::Value::as_str).is_none_or(|z| z == "LAMB93"));
        }
        std::fs::write(scenarios.join(&fichier), toml::to_string(&t)?)?;
    }
    let c = catalogue::charger(&d, &["base".to_owned(), "metropole".to_owned()]);
    std::fs::remove_dir_all(&d)?;
    Ok(c?)
}

/// Joue le début de `monde` devant un joueur, et garde tout ce qu'il reçoit.
fn enregistrer(monde: Monde, threads: usize, regard: Regard) -> Resultat<Partie> {
    let (c, affichage) = (monde.catalogue.octets().to_vec(), monde.catalogue.affichage.octets().to_vec());
    let camera = monde.camera();
    let shared = Arc::new(Shared::new(camera, monde.depart(), c, affichage));
    shared.fixer_horloge(Horloge::default());
    let ecoute = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("ws://{}", ecoute.local_addr()?);
    reseau::listen(ecoute, shared.clone());
    let mut a = app::app(monde, threads, false);
    a.add_plugins(ReseauPlugin(shared));
    app::verifier(&mut a)?;
    avancer(&mut a, INSTALLATION, regard)?;

    let mut j = Partie::rejoindre(&url)?;
    if regard == Regard::Combat {
        for (ix, iy, x, y) in combat::VUES {
            j.envoyer(&ClientMessage::vue(Pos::new(ix, iy, x, y), RAYON_MAX))?;
            j.jouer(&mut a, PAR_POINT, regard)?;
        }
        return Ok(j);
    }
    let centre = if regard == Regard::Flotte { au_mouillage(&mut a).ok_or("aucun navire")? } else { camera };
    j.envoyer(&ClientMessage::vue(centre, RAYON_MAX))?;
    j.envoyer(&ClientMessage::VoirTransports { oui: true })?;
    j.jouer(&mut a, DEBUT, regard)?;
    let w = a.world_mut();
    let mut numeros: Vec<u32> = w.query::<&Unite>().iter(w).map(|x| x.numero).collect();
    numeros.extend(w.query::<&Aeronef>().iter(w).map(|x| x.numero));
    numeros.extend(w.query::<&Navire>().iter(w).map(|x| x.numero));
    numeros.sort_unstable();
    for lot in numeros.chunks(MAX_SUIVIES) {
        j.envoyer(&ClientMessage::Suivre { unites: lot.to_vec() })?;
        j.jouer(&mut a, ETATS_PAR_LOT * PERIODE_ETAT, regard)?;
    }
    Ok(j)
}

/// Le navire qui en a le plus d'autres autour de lui.
fn au_mouillage(a: &mut App) -> Option<Pos> {
    let w = a.world_mut();
    let navires: Vec<Pos> = w.query::<&Nage>().iter(w).map(|n| n.pos).collect();
    let voisins = |p: &Pos| navires.iter().filter(|q| q.distance(*p) < FLOTTE).count();
    navires.iter().copied().max_by_key(voisins)
}

/// Fait passer `ticks` ticks, les ordres du combat donnés à leur heure ; une erreur si le serveur s'arrête (scénario refusé).
fn avancer(a: &mut App, ticks: u64, regard: Regard) -> Resultat<()> {
    for _ in 0..ticks {
        if regard == Regard::Combat {
            let suivant = a.world().resource::<Tick>().0 + 1;
            combat::combattre(a, suivant)?;
        }
        app::avancer_de(a, 1);
        if a.should_exit().is_some() {
            return Err("le serveur s'est arrêté".into());
        }
    }
    Ok(())
}

/// Le joueur, et ce qu'il a reçu.
struct Partie {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    /// Le fichier de la partie.
    octets: Vec<u8>,
    /// Messages reçus, par type.
    recus: [usize; SERVEUR.len()],
}

impl Partie {
    fn rejoindre(url: &str) -> Resultat<Partie> {
        let (mut ws, _) = tungstenite::connect(url)?;
        if let MaybeTlsStream::Plain(s) = ws.get_mut() {
            s.set_read_timeout(Some(SILENCE))?;
        }
        let mut j = Partie { ws, octets: FINGERPRINT.to_vec(), recus: [0; SERVEUR.len()] };
        j.envoyer(&ClientMessage::Hello { fingerprint: FINGERPRINT })?;
        Ok(j)
    }

    fn envoyer(&mut self, m: &ClientMessage) -> Resultat<()> {
        Ok(self.ws.send(Message::Binary(m.encode().into()))?)
    }

    /// Fait passer `ticks` ticks, et lit chaque état.
    fn jouer(&mut self, a: &mut App, ticks: u64, regard: Regard) -> Resultat<()> {
        for _ in 0..ticks / PERIODE_ETAT {
            // Lu d'abord : le serveur a reçu ce que le joueur vient de demander.
            self.lire()?;
            avancer(a, PERIODE_ETAT, regard)?;
        }
        self.lire()
    }

    /// Garde tout ce qui est arrivé.
    fn lire(&mut self) -> Resultat<()> {
        let debut = Instant::now();
        while debut.elapsed() < LECTURE {
            match self.ws.read() {
                Ok(Message::Binary(b)) => {
                    self.recus[messages::rang(&b, &SERVEUR)] += 1;
                    self.octets.extend(u32::try_from(b.len())?.to_le_bytes());
                    self.octets.extend_from_slice(&b);
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Ce qu'il a reçu, en une ligne.
    fn bilan(&self) -> String {
        let types = SERVEUR.iter().zip(self.recus).filter(|x| x.1 > 0).map(|(nom, n)| format!("{nom} {n}"));
        format!("{} ko ; {}", self.octets.len() / 1000, types.collect::<Vec<_>>().join(", "))
    }
}
