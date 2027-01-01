//! Panneau d'administration : qui peut lui parler, ce qu'il change à la partie, qui il en exclut.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use serde_json::{Value, json};
use tungstenite::Message as Trame;

use crate::commun;
use crate::commun::joueur::Joueur;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{ClientMessage, FINGERPRINT, Parole, RejectReason, ServerMessage};
use beta1_server::admin::{self, AdminPlugin, ENTETE_JETON};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::enregistrement::rejeu::{self, Partie};
use beta1_server::enregistrement::{self, EnregistrementPlugin};
use beta1_server::logistique::Depot;
use beta1_server::reseau::{ReseauPlugin, Shared, listen};
use beta1_server::sante::{Blessure, Sante};
use beta1_server::tiles::Publication;

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Attente au plus de ce qui doit arriver.
const PATIENCE: Duration = Duration::from_secs(20);

/// Un dépôt de 1 000 L de gazole, que personne n'entame.
const SCENARIO: &str = r#"[scenario]
graine = 2030
densite_zombies = 1.0
type_zombie = "ordinaire"
zones_peuplees = ["LAMB93"]
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837500.0
rayon = 30.0
stocks = { "gazole-routier" = 1000.0 }
"#;

/// Le même, avec un groupe d'infanterie.
fn avec_un_groupe() -> String {
    format!(
        r#"{SCENARIO}[[scenario.groupes]]
zone = "LAMB93"
x = 146520.0
y = 6837520.0
espacement = 3.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "fusilier"]
"#
    )
}

fn monde(p: &Arc<Publication>, scenario: &str) -> Monde {
    Monde::new(commun::avec_scenario("essai-admin", scenario), Some(p.clone()), "officiel").unwrap()
}

/// Une partie, son port du jeu et son panneau.
struct Essai {
    app: App,
    url: String,
    page: Page,
}

fn lancer(p: &Arc<Publication>) -> Essai {
    lancer_avec(p, SCENARIO)
}

fn lancer_avec(p: &Arc<Publication>, scenario: &str) -> Essai {
    let m = monde(p, scenario);
    let (catalogue, affichage) = (m.catalogue.octets().to_vec(), m.catalogue.affichage.octets().to_vec());
    let shared = Arc::new(Shared::new(m.camera(), m.depart(), catalogue, affichage));
    let ici = || TcpListener::bind("127.0.0.1:0").unwrap();
    let (jeu, panneau) = (ici(), ici());
    let url = format!("ws://{}", jeu.local_addr().unwrap());
    let adresse = panneau.local_addr().unwrap();
    listen(jeu, shared.clone());
    let mut a = app::app(m, 2, false);
    commun::hacher_a_chaque_tick(&mut a);
    a.add_plugins((ReseauPlugin(shared.clone()), AdminPlugin(shared), EnregistrementPlugin));
    app::verifier(&mut a).unwrap();
    assert!(admin::ecouter(panneau, &a));
    Essai { app: a, url, page: Page::ouvrir(adresse) }
}

/// La page du panneau, telle qu'un navigateur la tient.
struct Page {
    adresse: SocketAddr,
    jeton: String,
}

impl Page {
    fn ouvrir(adresse: SocketAddr) -> Page {
        let (statut, texte) = envoyer(adresse, "GET", "/", &[("Host", &adresse.to_string())], "");
        assert_eq!(statut, 200, "{texte}");
        let jeton = texte.split("name=\"jeton\" content=\"").nth(1).and_then(|t| t.split('"').next()).unwrap();
        assert_eq!(jeton.len(), 48, "{jeton}");
        Page { adresse, jeton: jeton.to_owned() }
    }

    /// Une demande comme la page les fait ; ce que le panneau répond.
    fn demander(&self, methode: &str, chemin: &str, corps: &str) -> (u16, Value) {
        let hote = self.adresse.to_string();
        let origine = format!("http://{hote}");
        let entetes = [
            ("Host", hote.as_str()),
            ("Origin", origine.as_str()),
            ("Content-Type", "application/json"),
            (ENTETE_JETON, self.jeton.as_str()),
        ];
        let (statut, texte) = envoyer(self.adresse, methode, chemin, &entetes, corps);
        let (_, corps) = texte.split_once("\r\n\r\n").unwrap();
        (statut, serde_json::from_str(corps).unwrap())
    }

    fn lire(&self, chemin: &str) -> Value {
        let (statut, v) = self.demander("GET", chemin, "");
        assert_eq!(statut, 200, "{v}");
        v
    }

    /// Une action faite.
    fn agir(&self, chemin: &str, corps: Value) -> Value {
        let (statut, v) = self.demander("POST", chemin, &corps.to_string());
        assert_eq!(statut, 200, "{chemin} {corps} : {v}");
        v
    }

    /// Une action refusée, et le statut de la réponse.
    fn refus(&self, chemin: &str, corps: &str) -> u16 {
        let (statut, v) = self.demander("POST", chemin, corps);
        assert!(v["erreur"].as_str().is_some_and(|e| !e.is_empty()), "{chemin} {corps} : {v}");
        statut
    }
}

/// Envoie une requête, ces seuls en-têtes et la longueur du corps ; le statut et toute la réponse.
fn envoyer(a: SocketAddr, methode: &str, chemin: &str, entetes: &[(&str, &str)], corps: &str) -> (u16, String) {
    let entetes: String = entetes.iter().map(|(nom, valeur)| format!("{nom}: {valeur}\r\n")).collect();
    let mut s = TcpStream::connect(a).unwrap();
    s.set_read_timeout(Some(PATIENCE)).unwrap();
    write!(s, "{methode} {chemin} HTTP/1.1\r\n{entetes}Content-Length: {}\r\n\r\n{corps}", corps.len()).unwrap();
    let mut texte = String::new();
    s.read_to_string(&mut texte).unwrap();
    (texte.split(' ').nth(1).unwrap().parse().unwrap(), texte)
}

/// Le seul dépôt : son numéro, et ce qu'il a de la ressource `r`.
fn stock(a: &mut App, r: &str) -> (u32, f32) {
    let id = a.world().resource::<Catalogue>().id_ressource(r).unwrap();
    let d = a.world_mut().query::<&Depot>().single(a.world()).unwrap();
    (d.numero, d.quantite(id))
}

/// Numéro d'une ressource au catalogue.
fn ressource(a: &App, r: &str) -> u16 {
    a.world().resource::<Catalogue>().id_ressource(r).unwrap().0
}

#[test]
fn seule_la_page_commande() {
    let Essai { mut app, page, .. } = lancer(&commun::ouvrir(&[&[T]]));
    app::avancer_de(&mut app, 40);
    let (a, hote) = (page.adresse, page.adresse.to_string());
    let (_, texte) = envoyer(a, "GET", "/", &[("Host", &hote)], "");
    for entete in ["X-Frame-Options: DENY", "Cache-Control: no-store", "Content-Security-Policy: default-src 'none'; "]
    {
        assert!(texte.contains(entete), "{entete} : {texte}");
    }
    let nonce = texte.split("script-src 'nonce-").nth(1).and_then(|t| t.split('\'').next()).unwrap();
    assert!(texte.contains(&format!("<script nonce=\"{nonce}\">")) && !texte.contains("{{"));

    let (depot, _) = stock(&mut app, "gazole-routier");
    let gazole = ressource(&app, "gazole-routier");
    let vol = ajustement(depot, gazole, "fixer", 0.0).to_string();
    let (hote, jeton) = (("Host", hote.as_str()), (ENTETE_JETON, page.jeton.as_str()));
    let genre = ("Content-Type", "application/json");
    let faux = "0".repeat(page.jeton.len());
    for (entetes, statut) in [
        (vec![genre, jeton], 403),
        (vec![("Host", "exemple.fr"), genre, jeton], 403),
        (vec![("Host", "127.0.0.1.exemple.fr:7426"), genre, jeton], 403),
        (vec![hote, ("Origin", "https://exemple.fr"), genre, jeton], 403),
        (vec![hote, ("Origin", "null"), genre, jeton], 403),
        (vec![hote, genre], 403),
        (vec![hote, genre, (ENTETE_JETON, "")], 403),
        (vec![hote, genre, (ENTETE_JETON, faux.as_str())], 403),
        (vec![hote, jeton], 415),
        (vec![hote, ("Content-Type", "text/plain"), jeton], 415),
        (vec![hote, hote, genre, jeton], 400),
    ] {
        let (trouve, texte) = envoyer(a, "POST", "/api/stock", &entetes, &vol);
        assert_eq!(trouve, statut, "{entetes:?} : {texte}");
    }
    // Lire aussi demande le bon nom.
    assert_eq!(envoyer(a, "GET", "/api/etat", &[("Host", "exemple.fr")], "").0, 403);
    assert_eq!(page.demander("PUT", "/api/etat", "").0, 405);
    assert_eq!(page.demander("GET", "/api/stock", "").0, 404);
    assert_eq!((page.refus("/api/inconnu", "{}"), page.refus("/api/stock", "{")), (404, 400));
    app::avancer_de(&mut app, 1);
    assert_eq!(stock(&mut app, "gazole-routier").1, 1000.0, "rien de tout cela n'a compté");
    assert_eq!(page.agir("/api/stock", serde_json::from_str(&vol).unwrap())["fait"], "Stock modifié.");
    app::avancer_de(&mut app, 1);
    assert_eq!(stock(&mut app, "gazole-routier").1, 0.0, "la même, de la page");
}

/// Rejoue la partie enregistrée dans `partie` : aucun écart, et tous ces ordres.
fn rejouer(p: &Arc<Publication>, partie: &Path, threads: usize, ordres: usize) -> u64 {
    rejouer_avec(p, SCENARIO, (partie, threads, ordres))
}

fn rejouer_avec(p: &Arc<Publication>, scenario: &str, (partie, threads, ordres): (&Path, usize, usize)) -> u64 {
    let mut partie = Partie::lire(partie).unwrap();
    let mut m = monde(p, scenario);
    m.reprise = partie.depart.take().map(Arc::new);
    let mut a = app::app(m, threads, false);
    rejeu::brancher(&mut a, partie).unwrap();
    app::verifier(&mut a).unwrap();
    let b = rejeu::derouler(&mut a);
    assert_eq!((b.ecart, b.illisible.as_deref(), b.ordres), (None, None, ordres), "{threads} threads");
    commun::hash(&a)
}

/// Ce que la page envoie pour changer un stock.
fn ajustement(depot: u32, ressource: u16, geste: &str, quantite: f64) -> Value {
    json!({ "depot": depot, "ressource": ressource, "geste": geste, "quantite": quantite })
}

#[test]
fn un_stock_ajuste_se_borne_et_se_rejoue() {
    let (p, d) = (commun::ouvrir(&[&[T]]), commun::dossier());
    let Essai { mut app, page, .. } = lancer(&p);
    let partie = enregistrement::commencer(app.world_mut(), &d).unwrap();
    app::avancer_de(&mut app, 40);

    let (depot, _) = stock(&mut app, "gazole-routier");
    let (gazole, cartouches) = (ressource(&app, "gazole-routier"), ressource(&app, "cartouche-5-56x45"));
    let noms = page.lire("/api/ressources");
    assert_eq!(noms[usize::from(gazole)], json!({ "nom": "Gazole routier", "unite": "L", "entiere": false }));
    let cherche = |texte: &str, ressource: Option<u16>| {
        page.agir("/api/depots", json!({ "texte": texte, "ressource": ressource }))["total"].as_u64().unwrap()
    };
    assert_eq!((cherche("", None), cherche("", Some(gazole)), cherche("", Some(cartouches))), (1, 1, 0));
    assert_eq!((cherche(&depot.to_string(), Some(cartouches)), cherche("4000000", None)), (1, 0));
    assert_eq!(cherche("Brest", None), 0, "aucun lieu dans cette publication");

    // Fait au tick suivant, dans l'ordre, et jamais sous zéro.
    let demande = |r: u16, geste: &str, q: f64| ajustement(depot, r, geste, q);
    page.agir("/api/stock", demande(gazole, "ajouter", 500.5));
    app::avancer_de(&mut app, 1);
    assert_eq!(stock(&mut app, "gazole-routier").1, 1500.5);
    page.agir("/api/stock", demande(gazole, "retirer", 9000.0));
    app::avancer_de(&mut app, 1);
    assert_eq!(stock(&mut app, "gazole-routier").1, 0.0);
    page.agir("/api/stock", demande(gazole, "fixer", 300.0));
    page.agir("/api/stock", demande(cartouches, "ajouter", 40.0));
    app::avancer_de(&mut app, 1);
    assert_eq!((stock(&mut app, "gazole-routier").1, stock(&mut app, "cartouche-5-56x45").1), (300.0, 40.0));

    for (corps, statut) in [
        (demande(gazole, "ajouter", -1.0).to_string(), 409),
        (demande(gazole, "ajouter", 1e12).to_string(), 409),
        (demande(cartouches, "ajouter", 1.5).to_string(), 409),
        (demande(u16::MAX, "ajouter", 1.0).to_string(), 409),
        (ajustement(depot + 1, gazole, "ajouter", 1.0).to_string(), 409),
        (demande(gazole, "voler", 1.0).to_string(), 400),
        (demande(gazole, "ajouter", 1.0).to_string().replace("1.0", "1e999"), 400),
        (demande(gazole, "ajouter", 1.0).to_string().replace("1.0", "NaN"), 400),
    ] {
        assert_eq!(page.refus("/api/stock", &corps), statut, "{corps}");
    }
    app::avancer_de(&mut app, 60);
    let vu = page.agir("/api/depots", json!({ "texte": depot.to_string(), "ressource": null }));
    let stocks: Vec<(u16, f32)> = serde_json::from_value(vu["depots"][0]["stocks"].clone()).unwrap();
    assert!(stocks.contains(&(gazole, 300.0)) && stocks.contains(&(cartouches, 40.0)), "{vu}");

    // Enregistrés avec la partie, les quatre ajustements redonnent le même monde.
    let hash = commun::hash(&app);
    drop(app);
    for threads in [1, 8] {
        assert_eq!(rejouer(&p, &partie, threads, 4), hash, "{threads} threads");
    }
}

/// Ce que dit la santé de chacun.
fn santes(a: &mut App) -> Vec<Sante> {
    a.world_mut().query::<&Sante>().iter(a.world()).copied().collect()
}

/// Un état se restaure pour tous, sans toucher aux autres, et la partie enregistrée se rejoue.
#[test]
fn un_etat_se_restaure_pour_tous() {
    let (p, d) = (commun::ouvrir(&[&[T]]), commun::dossier());
    let Essai { mut app, page, .. } = lancer_avec(&p, &avec_un_groupe());
    let partie = enregistrement::commencer(app.world_mut(), &d).unwrap();
    // De quoi avoir un peu faim et soif.
    app::avancer_de(&mut app, 20 * 60);
    let avant = santes(&mut app);
    assert!(!avant.is_empty() && avant.iter().all(|s| s.faim > 0.0 && s.soif > 0.0), "{avant:?}");

    assert_eq!(page.agir("/api/restaurer", json!({ "etat": "faim" }))["fait"], "Toutes les unités sont restaurées.");
    app::avancer_de(&mut app, 1);
    let apres = santes(&mut app);
    // Une personne mise à jour à ce tick a déjà repris un rien de faim.
    assert!(apres.iter().zip(&avant).all(|(s, a)| s.faim < a.faim / 10.0 && s.soif >= a.soif), "{apres:?}");
    page.agir("/api/restaurer", json!({ "etat": "blessures" }));
    app::avancer_de(&mut app, 1);
    assert!(santes(&mut app).iter().all(|s| s.blessure == Blessure::Aucune));
    for (corps, statut) in
        [(r#"{ "etat": "experience" }"#, 400), (r#"{ "etat": "faim", "unite": 1 }"#, 400), ("{}", 400)]
    {
        assert_eq!(page.refus("/api/restaurer", corps), statut, "{corps}");
    }

    let hash = commun::hash(&app);
    drop(app);
    for threads in [1, 8] {
        assert_eq!(rejouer_avec(&p, &avec_un_groupe(), (&partie, threads, 2)), hash, "{threads} threads");
    }
}

/// Ce que le serveur dit à qui le rejoint.
fn rejoindre(url: &str) -> ServerMessage {
    let (mut ws, _) = tungstenite::connect(url).unwrap();
    ws.send(Trame::Binary(ClientMessage::Hello { fingerprint: FINGERPRINT }.encode().into())).unwrap();
    loop {
        if let Trame::Binary(b) = ws.read().unwrap() {
            return ServerMessage::decode(&b).unwrap();
        }
    }
}

#[test]
fn un_joueur_exclu_l_est_jusqu_a_la_levee() {
    const EXCLU: ServerMessage = ServerMessage::Rejected { reason: RejectReason::Exclu };
    let Essai { mut app, url, page } = lancer(&commun::ouvrir(&[&[T]]));
    app::avancer_de(&mut app, 40);
    let mut j = Joueur::connecter(&url, Pos { tile: T, local: [0.0; 2] }).unwrap();
    j.etat(&mut app);
    j.envoyer(&ClientMessage::Parler { auteur: "<b>Marin</b>".into(), texte: "Bonjour".into(), lieu: None });
    let debut = Instant::now();
    let connexion = loop {
        let etat = page.lire("/api/etat");
        assert_eq!(etat["joueurs"].as_array().map(Vec::len), Some(1), "{etat}");
        assert!(!etat.to_string().contains("127.0.0.1"), "aucune adresse ne sort : {etat}");
        if etat["joueurs"][0]["pseudo"] == "<b>Marin</b>" {
            break etat["joueurs"][0]["connexion"].clone();
        }
        assert!(debut.elapsed() < PATIENCE, "pseudo inconnu : {etat}");
        std::thread::sleep(Duration::from_millis(20));
    };

    // Ce que l'administrateur dit à tous arrive avec l'état suivant.
    page.agir("/api/annonce", json!({ "texte": "Redémarrage à minuit" }));
    assert_eq!(page.refus("/api/annonce", r#"{ "texte": " " }"#), 409);
    let dite = |p: &Parole| (p.auteur.as_str(), p.texte.as_str()) == ("Administrateur", "Redémarrage à minuit");
    let annonce = |m: &ServerMessage| matches!(m, ServerMessage::Paroles { paroles } if paroles.iter().any(dite));
    let debut = Instant::now();
    while !j.recus.iter().any(annonce) {
        assert!(debut.elapsed() < PATIENCE, "annonce jamais reçue");
        j.etat(&mut app);
    }

    assert_eq!(page.refus("/api/exclure", r#"{ "connexion": 999 }"#), 409);
    assert_eq!(page.refus("/api/exclure", &json!({ "connexion": connexion, "minutes": 1_000_000 }).to_string()), 409);
    page.agir("/api/exclure", json!({ "connexion": connexion }));
    // Il apprend pourquoi avant la fermeture.
    let debut = Instant::now();
    while !j.recus.contains(&EXCLU) {
        assert!(debut.elapsed() < PATIENCE, "aucune raison : {:?}", j.recus.last());
        j.lire();
    }
    assert_eq!(rejoindre(&url), EXCLU);
    let etat = page.lire("/api/etat");
    assert_eq!(etat["joueurs"], json!([]));
    let [x] = &etat["exclusions"].as_array().unwrap()[..] else { panic!("{etat}") };
    assert!(x["pseudo"] == "<b>Marin</b>" && x["reste_s"].as_u64().is_some_and(|s| (500..=600).contains(&s)), "{x}");

    page.agir("/api/lever", json!({ "numero": x["numero"] }));
    assert_eq!(page.refus("/api/lever", &json!({ "numero": x["numero"] }).to_string()), 409);
    assert!(matches!(rejoindre(&url), ServerMessage::Welcome { .. }));
    assert_eq!(page.refus("/api/liberer", r#"{ "cible": "groupement", "numero": 1 }"#), 409, "personne ne le tient");
}
