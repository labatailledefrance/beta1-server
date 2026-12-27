//! Le programme lui-même, comme la production le lance : ses options, tous ses plugins, un joueur au bout d'un vrai socket,
//! l'arrêt au signal, la reprise de la partie, son rejeu, puis une saison neuve (A-12, A-13, H-07).

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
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
        // Un port que le système vient de donner, et qu'on lui rend.
        let adresse = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let mut c = programme(d);
        c.args(["--listen", &adresse, "--sauvegardes"]).arg(d.join("monde")).args(options);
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

    // Au redémarrage, elle reprend là où elle s'est arrêtée, et les fusiliers finissent leur marche.
    let vu = j.unites[0].pos;
    let mut serveur = Serveur::lancer(&d, &[]);
    let mut j = serveur.rejoindre();
    let retard = j.tick.unwrap() - arret.tick;
    assert!(retard < 30 * u64::from(TICKS_PER_SECOND), "{retard} ticks après l'arrêt");
    assert!(j.unites[0].pos.distance(depart) > 10.0, "revenu au départ : {:?}, vu en {vu:?}", j.unites[0].pos);
    voir(&mut j, "arrivés", |j| j.unites.iter().all(|u| u.pos.distance(but) < 25.0));
    serveur.arreter();

    // Une saison neuve : tout le monde au départ, et la partie finie aux archives.
    let mut serveur = Serveur::lancer(&d, &["--saison", "printemps"]);
    let j = serveur.rejoindre();
    assert!(j.unites[0].pos.distance(depart) < 1.0, "{:?}", j.unites[0].pos);
    serveur.arreter();
    assert_eq!(instantanes(&monde).len(), 1);
    assert_eq!(std::fs::read_dir(monde.join(ARCHIVES)).unwrap().count(), 1);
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
    let (bien, texte) = repond(programme(&d).args(["--check", "--scenario", "inconnu"]));
    assert!(!bien && texte.contains("inconnu"), "{texte}");
}
