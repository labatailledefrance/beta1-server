//! Le programme lui-même, comme la production le lance : ses options, tous ses plugins, un joueur au bout d'un vrai socket,
//! l'arrêt au signal, la reprise de la partie, son rejeu, puis une saison neuve (A-12, A-13, H-07) ; sa télémétrie, reçue
//! par un collecteur (H-08).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::commun;
use crate::commun::joueur::Joueur;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{ClientMessage, Consigne, TICKS_PER_SECOND};
use beta1_server::enregistrement::DOSSIER;
use beta1_server::sauvegarde::{ARCHIVES, entete_du_fichier, instantanes};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Attente au plus de ce que le programme doit faire.
const PATIENCE: Duration = Duration::from_secs(60);

/// Quatre fusiliers au centre de [`T`], sans un zombie.
const SCENARIO: &str = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837500.0
membres = ["fusilier", "fusilier", "fusilier", "fusilier"]
"#;

/// Le programme, sur les mods et les tiles du dossier `d`.
fn programme(d: &Path) -> Command {
    // nextest dit où il l'a mis : les essais tournent aussi depuis une archive, sur une autre machine.
    let exe = std::env::var_os("NEXTEST_BIN_EXE_beta1-server");
    let mut c = Command::new(exe.unwrap_or_else(|| env!("CARGO_BIN_EXE_beta1-server").into()));
    c.args(["--threads", "2", "--mod", "base,programme", "--mods"]).arg(d.join("mods"));
    c.arg("--tiles").arg(d.join("tiles"));
    c
}

/// Ce que le programme répond, une fois fini.
fn repond(c: &mut Command) -> (bool, String) {
    let Output { status, stdout, stderr } = c.output().unwrap();
    (status.success(), [stdout, stderr].map(|x| String::from_utf8_lossy(&x).into_owned()).concat())
}

/// Les mods et les tiles des essais.
fn preparer() -> PathBuf {
    let d = commun::dossier();
    std::fs::create_dir_all(d.join("mods")).unwrap();
    commun::ecrire_mods(&d.join("mods"), "programme", SCENARIO, &[]);
    commun::publication_de(&d.join("tiles"), &[&[T]], commun::tile_essai);
    d
}

/// Un serveur en marche ; arrêté net si l'essai échoue.
struct Serveur {
    processus: Child,
    url: String,
}

impl Serveur {
    /// Lance la partie, ses instantanés dans `d/monde`.
    fn lancer(d: &Path, options: &[&str]) -> Serveur {
        Serveur::lancer_avec(d, options, &[])
    }

    /// La même, avec ces variables d'environnement.
    fn lancer_avec(d: &Path, options: &[&str], variables: &[(&str, &str)]) -> Serveur {
        // Un port que le système vient de donner, et qu'on lui rend.
        let adresse = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let mut c = programme(d);
        c.args(["--listen", &adresse, "--sauvegardes"]).arg(d.join("monde")).args(options);
        c.envs(variables.iter().copied());
        Serveur { processus: c.stdin(Stdio::null()).spawn().unwrap(), url: format!("ws://{adresse}") }
    }

    /// Un joueur le rejoint dès qu'il répond, et voit les fusiliers.
    fn rejoindre(&mut self) -> Joueur {
        let debut = Instant::now();
        let mut j = loop {
            match Joueur::connecter(&self.url, Pos { tile: T, local: [0.0; 2] }) {
                Ok(j) => break j,
                Err(e) => assert!(debut.elapsed() < PATIENCE, "pas de réponse : {e}"),
            }
            let fin = self.processus.try_wait().unwrap();
            assert!(fin.is_none(), "le serveur s'est arrêté : {fin:?}");
            std::thread::sleep(Duration::from_millis(100));
        };
        voir(&mut j, "les fusiliers", |j| j.unites.len() == 4);
        j
    }

    /// Kubernetes l'arrête : SIGTERM, puis il finit de lui-même, sans erreur.
    fn arreter(mut self) {
        assert!(Command::new("kill").args(["-TERM", &self.processus.id().to_string()]).status().unwrap().success());
        let debut = Instant::now();
        let fin = loop {
            if let Some(s) = self.processus.try_wait().unwrap() {
                break s;
            }
            assert!(debut.elapsed() < PATIENCE, "toujours en marche");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(fin.success(), "{fin}");
    }
}

impl Drop for Serveur {
    fn drop(&mut self) {
        let _ = self.processus.kill();
        let _ = self.processus.wait();
    }
}

/// Lit ce que le serveur envoie jusqu'à voir `quoi`.
fn voir(j: &mut Joueur, quoi: &str, si: impl Fn(&Joueur) -> bool) {
    let debut = Instant::now();
    while !si(j) {
        assert!(debut.elapsed() < PATIENCE, "jamais vu : {quoi} (tick {:?}, {:?})", j.tick, j.unites);
        j.lire();
    }
}

#[test]
fn une_partie_s_arrete_reprend_et_se_rejoue() {
    let d = preparer();
    let monde = d.join("monde");
    let but = Pos { tile: T, local: [0.0, 60.0] };

    // Le joueur envoie les fusiliers à 60 m ; la partie s'arrête en route.
    let mut serveur = Serveur::lancer(&d, &[]);
    let mut j = serveur.rejoindre();
    let (unites, depart): (Vec<u32>, Pos) = (j.unites.iter().map(|u| u.numero).collect(), j.unites[0].pos);
    j.envoyer(&ClientMessage::Ordre { unites, consigne: Consigne::Rejoindre { but } });
    voir(&mut j, "en route", |j| j.unites[0].pos.distance(depart) > 10.0);
    serveur.arreter();
    let releves = instantanes(&monde);
    let [releve] = &releves[..] else { panic!("{releves:?}") };
    let arret = entete_du_fichier(releve).unwrap();
    assert!(arret.tick >= j.tick.unwrap(), "relevé au tick {} : le joueur en a vu {:?}", arret.tick, j.tick);

    // Enregistrée, elle se rejoue : même monde jusqu'à son dernier tick.
    let parties: Vec<PathBuf> = std::fs::read_dir(monde.join(DOSSIER)).unwrap().map(|x| x.unwrap().path()).collect();
    let [partie] = &parties[..] else { panic!("{parties:?}") };
    let (bien, texte) = repond(programme(&d).arg("--rejeu").arg(partie));
    assert!(bien, "{texte}");
    assert!(texte.contains(&format!("{} ticks rejoués", arret.tick)), "{texte}");
    assert!(texte.contains("1 ordres, 1 repères retrouvés"), "{texte}");

    // Avant une mise à jour, le programme dit si elle serait gardée, sans toucher au dossier.
    let garder =
        |saison: &str| repond(programme(&d).args(["--partie-gardee", "--saison", saison, "--sauvegardes"]).arg(&monde));
    let (bien, texte) = garder("1");
    assert!(bien && texte.contains(&format!("reprise au tick {}", arret.tick)), "{texte}");
    let (bien, texte) = garder("printemps");
    assert!(!bien && texte.contains("partie non gardée") && texte.contains("saison"), "{texte}");
    assert_eq!(instantanes(&monde), releves);

    // Au redémarrage, elle reprend là où elle s'est arrêtée, et les fusiliers finissent leur marche.
    let vu = j.unites[0].pos;
    let mut serveur = Serveur::lancer(&d, &[]);
    let mut j = serveur.rejoindre();
    let retard = j.tick.unwrap() - arret.tick;
    assert!(retard < 30 * u64::from(TICKS_PER_SECOND), "{retard} ticks après l'arrêt");
    assert!(j.unites[0].pos.distance(depart) > 10.0, "revenu au départ : {:?}, vu en {vu:?}", j.unites[0].pos);
    voir(&mut j, "arrivés", |j| j.unites.iter().all(|u| u.pos.distance(but) < 25.0));
    serveur.arreter();

    // Une saison neuve : tout le monde au départ, et les deux instantanés de la partie finie aux archives.
    let mut serveur = Serveur::lancer(&d, &["--saison", "printemps"]);
    let j = serveur.rejoindre();
    assert!(j.unites[0].pos.distance(depart) < 1.0, "{:?}", j.unites[0].pos);
    serveur.arreter();
    assert_eq!(instantanes(&monde).len(), 1);
    assert_eq!(std::fs::read_dir(monde.join(ARCHIVES)).unwrap().count(), 2);
}

/// `--check` monte la partie entière ; ce qui n'a pas de sens ensemble est refusé avant de commencer.
#[test]
fn les_options_se_verifient_avant_la_partie() {
    let d = preparer();
    let (bien, texte) = repond(programme(&d).arg("--check"));
    assert!(bien && texte.contains("ordre des systèmes : sans ambiguïté"), "{texte}");
    let (bien, texte) = repond(programme(&d).args(["--vitesse", "4", "--listen", "0.0.0.0:0"]));
    assert!(!bien && texte.contains("--vitesse : essai local seulement"), "{texte}");
    let (bien, texte) = repond(programme(&d).args(["--check", "--entete-ip", "x-real-ip", "--preuve-proxy", "court"]));
    assert!(!bien && texte.contains("32"), "{texte}");
    let (bien, texte) = repond(programme(&d).args(["--check", "--admin", "0.0.0.0:7426"]));
    assert!(!bien && texte.contains("127.0.0.1"), "{texte}");
    let (bien, texte) = repond(programme(&d).args(["--check", "--scenario", "inconnu"]));
    assert!(!bien && texte.contains("inconnu"), "{texte}");
}

/// Un collecteur OTLP : il accepte tout, et garde ce qu'il reçoit, par chemin (`/v1/metrics`…).
struct Collecteur {
    url: String,
    recus: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl Collecteur {
    fn ouvrir() -> Collecteur {
        let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", ecoute.local_addr().unwrap());
        let recus = Arc::<Mutex<BTreeMap<String, Vec<u8>>>>::default();
        let r = recus.clone();
        std::thread::spawn(move || {
            for s in ecoute.incoming().flatten() {
                let r = r.clone();
                // Un envoi coupé par l'arrêt du serveur n'est pas une faute.
                std::thread::spawn(move || recevoir(s, &r));
            }
        });
        Collecteur { url, recus }
    }

    /// Attend de voir passer `texte` au chemin `chemin` : les noms et les journaux y sont en clair.
    fn attendre(&self, chemin: &str, texte: &str) {
        let debut = Instant::now();
        let vu = |o: &Vec<u8>| o.windows(texte.len()).any(|x| x == texte.as_bytes());
        while !self.recus.lock().unwrap().get(chemin).is_some_and(vu) {
            let chemins: Vec<String> = self.recus.lock().unwrap().keys().cloned().collect();
            assert!(debut.elapsed() < PATIENCE, "jamais reçu : {texte} à {chemin} ({chemins:?})");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Lit une requête, garde son corps et répond qu'elle est prise.
fn recevoir(s: TcpStream, recus: &Mutex<BTreeMap<String, Vec<u8>>>) -> std::io::Result<()> {
    let mut lu = BufReader::new(s);
    let (mut chemin, mut taille) = (String::new(), 0);
    loop {
        let mut ligne = String::new();
        if lu.read_line(&mut ligne)? == 0 || ligne.trim().is_empty() {
            break;
        }
        if chemin.is_empty() {
            chemin = ligne.split(' ').nth(1).unwrap_or_default().to_owned();
        } else if let Some((nom, valeur)) = ligne.split_once(':')
            && nom.eq_ignore_ascii_case("content-length")
        {
            taille = valeur.trim().parse().unwrap_or(0);
        }
    }
    let mut corps = vec![0; taille];
    lu.read_exact(&mut corps)?;
    recus.lock().unwrap().entry(chemin).or_default().extend(corps);
    lu.get_mut().write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
}

/// Allumée, la télémétrie part au collecteur que l'administrateur désigne ; le filtre du journal et les entités suivies se
/// changent en cours de partie, par un fichier chacun.
#[test]
fn la_telemetrie_part_au_collecteur() {
    let d = preparer();
    let collecteur = Collecteur::ouvrir();
    let (filtre, suivi) = (d.join("filtre"), d.join("suivi"));
    let variables = [
        ("LBDF_OTEL", "1"),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", collecteur.url.as_str()),
        ("OTEL_METRIC_EXPORT_INTERVAL", "500"),
        ("LBDF_JOURNAL_FILTRE", filtre.to_str().unwrap()),
        ("LBDF_JOURNAL_SUIVI", suivi.to_str().unwrap()),
    ];
    let mut serveur = Serveur::lancer_avec(&d, &[], &variables);
    let mut j = serveur.rejoindre();
    for metrique in ["lbdf.tick", "lbdf.joueurs", "lbdf.reseau.octets_emis", "lbdf.processus.memoire"] {
        collecteur.attendre("/v1/metrics", metrique);
    }
    // Le scénario et la version disent de quelle partie il s'agit.
    collecteur.attendre("/v1/metrics", "lbdf.scenario");

    let (numero, depart) = (j.unites[0].numero, j.unites[0].pos);
    std::fs::write(&suivi, format!("{numero}, quatre")).unwrap();
    collecteur.attendre("/v1/logs", "entités suivies illisibles");
    std::fs::write(&suivi, format!("{numero}\n")).unwrap();
    std::fs::write(&filtre, "info,beta1_server::suivi=debug").unwrap();
    collecteur.attendre("/v1/logs", "filtre du journal : info,beta1_server::suivi=debug");
    collecteur.attendre("/v1/logs", "suivi : ordre : ");
    let but = Pos { tile: T, local: [0.0, 60.0] };
    j.envoyer(&ClientMessage::Ordre { unites: vec![numero], consigne: Consigne::Rejoindre { but } });
    voir(&mut j, "en route", |j| j.unites.iter().any(|u| u.numero == numero && u.pos.distance(depart) > 5.0));
    collecteur.attendre("/v1/logs", "suivi : en marche : false → true");
    serveur.arreter();
}
