//! Handshake, état et zombies vus, sur un vrai socket ; sélection des zombies.

use beta1_common::protocol::MeteoLocale;
use beta1_server::identite::{ENTETE_PREUVE, Proxy};
use beta1_server::meteo::{HEURE_FIXE, Horloge};
use std::collections::BTreeMap;
use std::net::TcpListener;
use std::sync::Arc;

use tungstenite::{Message, connect};

use beta1_common::geo::{Pos, TERRITOIRES, TileId};
use beta1_common::protocol::{
    BUDGET_ZOMBIES, Bilan, ClientMessage, Depart, Ecarts, Estime, EtatCommune, FINGERPRINT, Hygiene, RejectReason,
    ServerMessage,
};
use beta1_server::controle::EtatControle;
use beta1_server::reseau::{Instantane, Shared, Suivi, ZombieInst, listen};

type Ws = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

const BREST: TileId = TileId { ix: 146, iy: 6839 };
const CAMERA: Pos = Pos { tile: BREST, local: [0.0, 0.0] };

fn depart() -> Depart {
    Depart { publication: "abcd".into(), densite: 0.75, zones: 1, sans_zombie: Vec::new() }
}

fn catalogue() -> beta1_server::catalogue::Catalogue {
    let mods = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mods");
    beta1_server::catalogue::charger(&mods, &["base".to_owned()]).unwrap()
}

fn server() -> (String, Arc<Shared>) {
    server_derriere(None)
}

/// Serveur derrière un reverse proxy de confiance.
fn server_derriere(proxy: Option<Proxy>) -> (String, Arc<Shared>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    let mut s = Shared::new(CAMERA, depart(), catalogue().octets().to_vec(), catalogue().affichage.octets().to_vec());
    s.proxy = proxy;
    let s = Arc::new(s);
    s.publish_tick(5);
    s.fixer_horloge(Horloge::default());
    listen(l, s.clone());
    (url, s)
}

fn read(ws: &mut Ws) -> ServerMessage {
    loop {
        if let Message::Binary(b) = ws.read().unwrap() {
            return ServerMessage::decode(&b).unwrap();
        }
    }
}

fn bonjour(url: &str, s: &Shared) -> Ws {
    let (mut ws, _) = connect(url).unwrap();
    ws.send(Message::Binary(ClientMessage::Hello { fingerprint: FINGERPRINT }.encode().into())).unwrap();
    let c = catalogue();
    assert_eq!(
        read(&mut ws),
        ServerMessage::Welcome {
            tick: 5,
            heure: HEURE_FIXE + 250,
            vitesse: 1,
            camera: CAMERA,
            depart: depart(),
            catalogue: c.octets().to_vec(),
            affichage: c.affichage.octets().to_vec()
        }
    );
    // Le client décode le catalogue du serveur à l'identique.
    assert_eq!(beta1_common::catalogue::Catalogue::decode(c.octets()).unwrap().hash(), c.hash());
    while s.client_count() == 0 {
        std::thread::yield_now();
    }
    ws
}

/// Zombie immobile.
fn immobile(id: u32, local: [f32; 2]) -> ZombieInst {
    ZombieInst::new(id, local, 0.0, [0.0; 2], false)
}

/// Instantané : une ligne de zombies immobiles tous les 10 m vers l'est, depuis le centre de Brest.
fn ligne(n: usize) -> Instantane {
    let mut tiles = BTreeMap::new();
    for k in 0..n {
        let p = CAMERA.offset([k as f32 * 10.0, 0.0]);
        tiles.entry(p.tile).or_insert_with(Vec::new).push(immobile(k as u32, p.local));
    }
    Instantane { tick: 8, tiles, ..Default::default() }
}

/// Miroir du client : applique les messages comme lui, et estime les positions.
#[derive(Default)]
struct Miroir {
    z: BTreeMap<u16, Estime>,
}

impl Miroir {
    fn appliquer(&mut self, m: &ServerMessage) {
        let ServerMessage::Zombies { tick, ancre, retraits, poses, corrections, .. } = m else { panic!("{m:?}") };
        for n in retraits {
            assert!(self.z.remove(n).is_some(), "retrait d'un numéro inconnu {n}");
        }
        for p in poses {
            self.z.insert(p.n, Estime { pos: p.pos(*ancre), tick: *tick, cap: p.cap, ve: p.ve });
        }
        for c in corrections {
            let e = self.z.get_mut(&c.n).expect("correction d'un numéro inconnu");
            *e = Estime { pos: c.pos(e.a(*tick)), tick: *tick, cap: c.cap, ve: c.ve };
        }
    }
}

#[test]
fn bon_fingerprint_puis_etats() {
    let (url, s) = server();
    let mut ws = bonjour(&url, &s);
    s.broadcast(ServerMessage::State { tick: 6, joueurs: 0, cadence: 100 }.encode());
    assert_eq!(read(&mut ws), ServerMessage::State { tick: 6, joueurs: 0, cadence: 100 });
}

#[test]
fn vue_puis_zombies() {
    let (url, s) = server();
    let mut ws = bonjour(&url, &s);
    ws.send(Message::Binary(ClientMessage::Vue { centre: CAMERA, rayon: 95.0 }.encode().into())).unwrap();
    // La vue arrive avant l'état suivant : on réessaie jusqu'à recevoir des zombies.
    let inst = Arc::new(ligne(50));
    loop {
        s.broadcast_etat(ServerMessage::State { tick: 8, joueurs: 0, cadence: 100 }.encode(), inst.clone());
        assert_eq!(read(&mut ws), ServerMessage::State { tick: 8, joueurs: 0, cadence: 100 });
        // Tant que le serveur n'a pas lu la vue, il n'envoie que l'état : on en renvoie un. Les alertes communes
        // passent devant les zombies (H-05).
        let ServerMessage::Alertes { .. } = read_ou_rien(&mut ws) else { continue };
        let ServerMessage::Zombies { total, poses, .. } = read(&mut ws) else { panic!("zombies attendus") };
        // Zombies à 0, 10, … 90 m : 10 dans le rayon de 95 m, tous posés.
        assert_eq!((total, poses.len()), (10, 10));
        break;
    }
}

/// Le message suivant s'il arrive vite, sinon un état factice (pour réessayer).
fn read_ou_rien(ws: &mut Ws) -> ServerMessage {
    if let tungstenite::stream::MaybeTlsStream::Plain(t) = ws.get_mut() {
        t.set_read_timeout(Some(std::time::Duration::from_millis(200))).unwrap();
    }
    loop {
        match ws.read() {
            Ok(Message::Binary(b)) => return ServerMessage::decode(&b).unwrap(),
            // Les échos du serveur (H-05) ne sont pas des messages du jeu.
            Ok(_) => {}
            Err(_) => return ServerMessage::State { tick: 0, joueurs: 0, cadence: 100 },
        }
    }
}

#[test]
fn suivi_pose_puis_se_tait_puis_corrige_puis_retire() {
    let mut suivi = Suivi::default();
    let mut miroir = Miroir::default();
    let mut inst = ligne(50);
    let m = suivi.maj(&inst, CAMERA, 95.0, BUDGET_ZOMBIES);
    miroir.appliquer(&m);
    let ServerMessage::Zombies { total, ref poses, .. } = m else { panic!() };
    assert_eq!((total, poses.len(), suivi.suivis()), (10, 10, 10));
    // Rien n'a bougé : message vide.
    inst.tick = 10;
    let m = suivi.maj(&inst, CAMERA, 95.0, BUDGET_ZOMBIES);
    let ServerMessage::Zombies { ref retraits, ref poses, ref corrections, .. } = m else { panic!() };
    assert!(retraits.is_empty() && poses.is_empty() && corrections.is_empty(), "{m:?}");
    // Le zombie 3 a fait 2 m vers le nord : une correction, et le miroir le voit au bon endroit.
    inst.tick = 12;
    let z3 = inst.tiles.values_mut().flatten().find(|z| z.id == 3).unwrap();
    z3.local[1] += 2.0;
    let vrai = Pos { tile: BREST, local: z3.local };
    let m = suivi.maj(&inst, CAMERA, 95.0, BUDGET_ZOMBIES);
    miroir.appliquer(&m);
    let ServerMessage::Zombies { ref corrections, .. } = m else { panic!() };
    assert_eq!(corrections.len(), 1);
    assert!(miroir.z[&corrections[0].n].a(12).distance(vrai) < 0.08);
    // La vue part vers l'ouest : les zombies au-delà de 108 % du rayon sont retirés.
    inst.tick = 14;
    let m = suivi.maj(&inst, CAMERA.offset([-60.0, 0.0]), 95.0, BUDGET_ZOMBIES);
    miroir.appliquer(&m);
    let ServerMessage::Zombies { ref retraits, .. } = m else { panic!() };
    // Restent les zombies à 0 … 40 m (à 60 … 100 m de la vue : l'hystérésis garde jusqu'à 102,6 m).
    assert_eq!((retraits.len(), suivi.suivis(), miroir.z.len()), (5, 5, 5));
}

#[test]
fn estime_fidele_sous_budget() {
    // 12 000 zombies sur 1 km autour de la vue, qui avancent en tournant : chacun à 0,5 m/s,
    // cap qui change toutes les 4 s, comme l'errance. Le miroir doit les voir presque tous
    // à moins de 0,3 m + 1,2 m/km de leur vraie position, une fois tous posés.
    let mut suivi = Suivi::default();
    let mut miroir = Miroir::default();
    let n = 12_000u32;
    let depart: Vec<(u32, Pos, f32)> = (0..n)
        .map(|k| {
            let (a, r) = (k as f32 * 2.399_963, 990.0 * ((k as f32 + 0.5) / n as f32).sqrt());
            (k, CAMERA.offset([r * a.cos(), r * a.sin()]), k as f32)
        })
        .collect();
    let mut pos: Vec<Pos> = depart.iter().map(|d| d.1).collect();
    let mut tailles = Vec::new();
    let mut ecarts_finaux = Vec::new();
    for etat in 0..300u64 {
        let tick = etat * 2;
        let mut inst = Instantane { tick, ..Default::default() };
        for (k, p) in pos.iter_mut().enumerate() {
            let cap = depart[k].2 + (tick / 80) as f32 * 1.3;
            let v = [cap.cos() * 0.5, cap.sin() * 0.5];
            if etat > 0 {
                *p = p.offset([v[0] * 0.1, v[1] * 0.1]);
            }
            inst.tiles.entry(p.tile).or_default().push(ZombieInst::new(k as u32, p.local, cap, v, false));
        }
        let m = suivi.maj(&inst, CAMERA, 1000.0, BUDGET_ZOMBIES);
        tailles.push(m.encode().len());
        miroir.appliquer(&m);
        if etat == 299 {
            let suivis: BTreeMap<u32, Pos> = pos.iter().enumerate().map(|(k, p)| (k as u32, *p)).collect();
            // Le miroir n'a pas les identifiants : on compare chaque estime au zombie vrai le plus proche.
            for e in miroir.z.values() {
                let p = e.a(tick);
                let tol = 0.3 + 1.2 * CAMERA.distance(p) / 1000.0;
                let plus_proche = suivis.values().map(|q| q.distance(p)).fold(f32::MAX, f32::min);
                ecarts_finaux.push(plus_proche / tol);
            }
        }
    }
    let max = *tailles.iter().max().unwrap();
    assert!(max <= BUDGET_ZOMBIES + 100, "message de {max} octets");
    assert_eq!(suivi.suivis(), 12_000, "tous suivis au bout de 30 s");
    ecarts_finaux.sort_by(f32::total_cmp);
    let p99 = ecarts_finaux[ecarts_finaux.len() * 99 / 100];
    eprintln!("tailles : max {max} o, régime {} o ; écart/tolérance au 99e centile : {p99:.2}", tailles[290]);
    assert!(p99 <= 1.5, "estimes trop fausses : {p99}");
}

#[test]
fn l_adresse_d_un_joueur_n_est_crue_que_du_proxy() {
    use tungstenite::client::IntoClientRequest;
    const PREUVE: &str = "0123456789abcdef0123456789abcdef";
    let (url, s) = server_derriere(Some(Proxy::new("x-real-ip", Some(PREUVE)).unwrap()));
    // Un joueur, avec les en-têtes que porte sa connexion.
    let rejoindre = |entetes: &[(&'static str, &str)]| {
        let mut r = url.as_str().into_client_request().unwrap();
        for (nom, valeur) in entetes {
            r.headers_mut().insert(*nom, valeur.parse().unwrap());
        }
        let (mut ws, _) = connect(r).unwrap();
        ws.send(Message::Binary(ClientMessage::Hello { fingerprint: FINGERPRINT }.encode().into())).unwrap();
        assert!(matches!(read(&mut ws), ServerMessage::Welcome { .. }));
        ws
    };
    let voix = |n: usize| {
        while s.client_count() < n {
            std::thread::yield_now();
        }
        s.adresses().into_iter().collect::<Vec<_>>()
    };
    // Par le proxy : l'adresse qu'il donne.
    let _a = rejoindre(&[("x-real-ip", "203.0.113.7"), (ENTETE_PREUVE, PREUVE)]);
    assert_eq!(voix(1), ["203.0.113.7"]);
    // Sans passer par lui : autant d'adresses inventées que l'on veut, une seule voix.
    let _b = rejoindre(&[("x-real-ip", "198.51.100.1")]);
    let _c = rejoindre(&[("x-real-ip", "198.51.100.2"), (ENTETE_PREUVE, "fedcba9876543210fedcba9876543210")]);
    assert_eq!(voix(3), ["127.0.0.1", "203.0.113.7"]);
}

#[test]
fn une_connexion_muette_est_fermee() {
    let (url, s) = server();
    // La poignée de main du WebSocket faite, puis plus rien : pas même le premier message du jeu.
    let (mut ws, _) = connect(url).unwrap();
    let debut = std::time::Instant::now();
    assert!(!matches!(ws.read(), Ok(Message::Binary(_))));
    assert!(debut.elapsed() < std::time::Duration::from_secs(20), "{:?}", debut.elapsed());
    assert_eq!(s.client_count(), 0);
}

#[test]
fn mauvais_fingerprint_rejete() {
    let (url, s) = server();
    let (mut ws, _) = connect(&url).unwrap();
    ws.send(Message::Binary(ClientMessage::Hello { fingerprint: [0; 32] }.encode().into())).unwrap();
    assert_eq!(read(&mut ws), ServerMessage::Rejected { reason: RejectReason::Version });
    assert_eq!(s.client_count(), 0);
}

#[test]
fn message_trop_long_rejete_sans_abonnement() {
    let (url, s) = server();
    let (mut ws, _) = connect(&url).unwrap();
    let _ = ws.send(Message::Binary(vec![1; 100_000].into()));
    let _ = ws.read();
    assert_eq!(s.client_count(), 0);
}

#[test]
fn message_invalide_apres_handshake_coupe() {
    let (url, s) = server();
    let mut ws = bonjour(&url, &s);
    ws.send(Message::Binary(vec![0xEE, 1, 2].into())).unwrap();
    // Le serveur ferme : la lecture finit par échouer ou rendre Close.
    loop {
        match ws.read() {
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

/// Les tiles hors de la vue ne se lisent pas : personne n'y est oublié pour autant, où que soit la caméra dans la sienne.
#[test]
fn toute_la_vue_est_comptee_au_bord_des_tiles_aussi() {
    for local in [[0.0, 0.0], [499.0, -499.0], [-250.0, 480.0]] {
        let centre = Pos { tile: BREST, local };
        let mut inst = Instantane { tick: 8, ..Default::default() };
        let mut attendus = 0;
        for (rang, (dx, dy)) in (0u32..).zip((-3..=3).flat_map(|x| (-3..=3).map(move |y| (x, y)))) {
            let tile = TileId { ix: BREST.ix + dx, iy: BREST.iy + dy };
            let en = |k: u32| [(k % 20) as f32 * 52.0 - 494.0, (k / 20) as f32 * 52.0 - 494.0];
            let zombies: Vec<ZombieInst> = (0..400).map(|k| immobile(rang * 400 + k, en(k))).collect();
            attendus += zombies.iter().filter(|z| centre.distance(Pos { tile, local: z.local }) <= 1000.0).count();
            inst.tiles.insert(tile, zombies);
        }
        let m = Suivi::default().maj(&inst, centre, 1000.0, BUDGET_ZOMBIES);
        let ServerMessage::Zombies { total, .. } = m else { panic!("{m:?}") };
        assert_eq!(total as usize, attendus, "caméra en {local:?}");
    }
}

#[test]
fn densites_par_case_et_par_distance() {
    use beta1_common::protocol::{BUDGET_DENSITES, de_niveau};
    use beta1_server::reseau::{densite, densites_vues};
    // 100 zombies dans la case sud-ouest de Brest, 1 dans la case nord-est.
    let mut z: Vec<ZombieInst> = (0..100).map(|k| immobile(k, [-480.0 + (k % 10) as f32, -480.0])).collect();
    z.push(immobile(100, [490.0, 490.0]));
    let d = densite(BREST, &z);
    assert!((de_niveau(d.niveaux[0]) - 100.0).abs() < 5.0);
    assert_eq!(d.niveaux[399], 8);
    assert_eq!(d.niveaux.iter().filter(|v| **v != 0).count(), 2);
    // 11 × 11 tiles pleines autour de Brest : les plus proches d'abord, dans le budget.
    let mut inst = Instantane { tick: 40, ..Default::default() };
    let pleine: Vec<ZombieInst> =
        (0..400).map(|k| immobile(k, [(k % 20) as f32 * 50.0 - 475.0, (k / 20) as f32 * 50.0 - 475.0])).collect();
    let mut densites = BTreeMap::new();
    for dx in -5..=5 {
        for dy in -5..=5 {
            let t = TileId { ix: BREST.ix + dx, iy: BREST.iy + dy };
            densites.insert(t, densite(t, &pleine));
        }
    }
    inst.densites = Some(densites.into());
    let Some(m) = densites_vues(&inst, CAMERA) else { panic!() };
    let b = m.encode();
    assert!(b.len() <= BUDGET_DENSITES, "{} octets", b.len());
    let ServerMessage::Densites { tiles, .. } = m else { panic!() };
    assert_eq!(tiles[0].tile, BREST);
    let d: Vec<f32> = tiles.iter().map(|t| CAMERA.distance(Pos { tile: t.tile, local: [0.0, 0.0] })).collect();
    assert!(d.windows(2).all(|w| w[0] <= w[1]));
    // Tiles pleines : 409 octets chacune (encodage plein), 29 dans 12 ko.
    assert!(tiles.len() >= 25, "{} tiles", tiles.len());
    // Sans densités dans l'instantané : pas de message.
    inst.densites = None;
    assert!(densites_vues(&inst, CAMERA).is_none());
}

/// Tiles actives : à la première vue, puis seulement quand elles changent autour d'elle.
#[test]
fn tiles_actives_envoyees_quand_elles_changent() {
    use beta1_server::reseau::actives_vues;
    let t = |dx| TileId { ix: BREST.ix + dx, iy: BREST.iy };
    let mut inst = Instantane { tiles: BTreeMap::from([(BREST, vec![]), (t(2), vec![])]), ..Default::default() };
    let mut envoyees = None;
    let Some(ServerMessage::Actives(v)) = actives_vues(&inst, CAMERA, &mut envoyees) else { panic!() };
    assert_eq!([0, 1, 2, 3].map(|dx| v.active(t(dx))), [true, false, true, false]);
    // Une tile s'éveille : dite au prochain calcul des densités, une fois.
    inst.tiles.insert(t(1), vec![]);
    assert!(actives_vues(&inst, CAMERA, &mut envoyees).is_none());
    inst.densites = Some(BTreeMap::new().into());
    let Some(ServerMessage::Actives(v)) = actives_vues(&inst, CAMERA, &mut envoyees) else { panic!() };
    assert!(v.active(t(1)));
    assert!(actives_vues(&inst, CAMERA, &mut envoyees).is_none());
    // La vue passe à la tile d'à côté : tout de suite.
    inst.densites = None;
    let la = Pos { tile: t(1), local: [0.0; 2] };
    let Some(ServerMessage::Actives(v)) = actives_vues(&inst, la, &mut envoyees) else { panic!() };
    assert_eq!([0, 1, 2, 3].map(|dx| v.active(t(dx))), [true, true, true, false]);
}

/// Comptes : le client ne reçoit que les tiles qui ne sont plus à ce qu'il croit.
#[test]
fn comptes_des_tiles_eloignees() {
    let (url, s) = server();
    let mut ws = bonjour(&url, &s);
    ws.send(Message::Binary(ClientMessage::vue(CAMERA, 500.0).encode().into())).unwrap();
    let loin = TileId { ix: 900, iy: 6300 };
    let mut ecarts = beta1_server::reseau::Ecarts::new();
    ecarts.insert(loin, (40, 32));
    // Tant que le serveur n'a pas lu la vue, il n'envoie ni zombies ni comptes : on republie.
    let inst = Arc::new(Instantane { tick: 40, ecarts: Some(ecarts), ..Default::default() });
    let comptes = loop {
        s.broadcast_etat(ServerMessage::State { tick: 40, joueurs: 0, cadence: 100 }.encode(), inst.clone());
        assert_eq!(read(&mut ws), ServerMessage::State { tick: 40, joueurs: 0, cadence: 100 });
        // D'abord ce qui ne souffre pas de retard (H-05) : les alertes communes, à la connexion aucune.
        let ServerMessage::Alertes { alertes, .. } = read_ou_rien(&mut ws) else { continue };
        assert_eq!(alertes, vec![]);
        // Puis le proche : zombies, unités, et les tiles actives autour de la vue, à la première : aucune.
        assert!(matches!(read(&mut ws), ServerMessage::Zombies { .. }));
        assert!(matches!(read(&mut ws), ServerMessage::Unites { .. }));
        let ServerMessage::Actives(v) = read(&mut ws) else { panic!("tiles actives attendues") };
        assert!(!v.active(BREST));
        // Enfin le lointain.
        let ServerMessage::Comptes { tiles, .. } = read(&mut ws) else { panic!("comptes attendus") };
        // Puis la météo du centre de la vue, une fois : calme, sans prévision.
        assert_eq!(read(&mut ws), ServerMessage::Meteo { tick: 40, meteo: MeteoLocale::CALME });
        break tiles;
    };
    assert_eq!(comptes, [(loin, 40)]);
    // Même écart au tour suivant : rien de plus.
    s.broadcast_etat(ServerMessage::State { tick: 42, joueurs: 0, cadence: 100 }.encode(), inst);
    assert_eq!(read(&mut ws), ServerMessage::State { tick: 42, joueurs: 0, cadence: 100 });
    assert!(matches!(read(&mut ws), ServerMessage::Zombies { .. }));
    assert!(matches!(read(&mut ws), ServerMessage::Unites { .. }));
    assert_eq!(read_ou_rien(&mut ws), ServerMessage::State { tick: 0, joueurs: 0, cadence: 100 }, "pas de comptes");
}

/// La prévision du lieu de la vue suit la météo, une fois ; elle revient à un nouveau run (A-11).
#[test]
fn prevision_au_centre_de_la_vue() {
    use beta1_common::meteo::{Grille, Prevision};
    let (url, s) = server();
    let mut ws = bonjour(&url, &s);
    ws.send(Message::Binary(ClientMessage::vue(CAMERA, 500.0).encode().into())).unwrap();
    const HEURE: i64 = 3_600_000;
    let run = |run| {
        let g = Grille { sud: 46_000, ouest: -7_000, pas: 500, lignes: 8, colonnes: 12 };
        Some(Arc::new(Prevision::new(run, HEURE as u32, 6, vec![g]).unwrap()))
    };
    // Republie jusqu'à recevoir une prévision, cinquante fois au plus ; rend ce qui est arrivé.
    let mut attendre = |tick: u64| {
        let inst = Arc::new(Instantane { tick, ..Default::default() });
        let etat = |tick| ServerMessage::State { tick, joueurs: 0, cadence: 100 };
        for k in 0..50 {
            s.broadcast_etat(etat(tick + k).encode(), inst.clone());
            // Un état sans instantané ferme la série.
            s.broadcast(etat(0).encode());
            loop {
                match read(&mut ws) {
                    ServerMessage::Prevision(p) => return Some(p),
                    m if m == etat(0) => break,
                    _ => {}
                }
            }
        }
        None
    };
    assert_eq!(attendre(40), None, "sans prévision, rien à dire");
    // Deux heures après le run : il reste quatre échéances sur six.
    s.publier_meteo(run(HEURE_FIXE - 2 * HEURE));
    let p = attendre(200).unwrap();
    assert_eq!((p.run, p.debut, p.pas), (HEURE_FIXE - 2 * HEURE, HEURE_FIXE, HEURE as u32));
    assert_eq!(p.echeances, [MeteoLocale::CALME; 4]);
    assert_eq!(attendre(400), None, "inchangée");
    s.publier_meteo(run(HEURE_FIXE));
    assert_eq!(attendre(600).unwrap().echeances.len(), 6);
    // Plus de prévision : dit aussi.
    s.publier_meteo(None);
    assert_eq!(attendre(800), Some(beta1_common::protocol::PrevisionVue::AUCUNE));
}

/// Unités et tirs : seulement ceux proches de la vue.
#[test]
fn unites_et_tirs_proches_de_la_vue() {
    use beta1_common::protocol::{Tache, TirVue, UniteVue};
    use beta1_server::reseau::SuiviUnites;
    let u = |numero, d: f32| UniteVue {
        numero,
        genre: 0,
        pos: CAMERA.offset([d, 0.0]),
        cap: 0,
        drapeaux: 0,
        tache: Tache::Tenir,
        but: None,
        vehicule: None,
        munitions: [None; 4],
        secondee: false,
        tourelle: None,
        sante: None,
    };
    let m = |numero, d| beta1_common::protocol::MunitionVue {
        numero,
        bombe: 0,
        pos: CAMERA.offset([d, 0.0]),
        hauteur: 1000,
        cap: 0,
        tireur: 9,
        but: CAMERA,
        reste: 40,
    };
    let inst = Instantane {
        tick: 12,
        unites: Arc::new(vec![u(1, 10.0), u(2, 4900.0), u(3, 5100.0)]),
        tirs: vec![
            TirVue::new(CAMERA, 0.0, CAMERA.offset([200.0, 0.0]), true, 0, 0).unwrap(),
            TirVue::new(CAMERA.offset([3000.0, 0.0]), 150.0, CAMERA.offset([3100.0, 0.0]), false, 0, 0).unwrap(),
        ],
        munitions: vec![m(30, 100.0), m(31, 5200.0)],
        ..Default::default()
    };
    let mut suivi = SuiviUnites::default();
    let ServerMessage::Unites { tick, unites, tirs, aeronefs, explosions, munitions, batiments, .. } =
        suivi.maj(&inst, CAMERA)
    else {
        panic!()
    };
    // Munitions en vol : seulement celles à portée de la vue.
    assert_eq!(munitions.iter().map(|m| m.numero).collect::<Vec<_>>(), [30]);
    assert!(explosions.is_empty() && batiments.is_none());
    assert_eq!(aeronefs, Ecarts::default());
    assert_eq!(tick, 12);
    let mut vues = Vec::new();
    unites.recevoir(&mut vues);
    assert_eq!(vues.iter().map(|u| u.numero).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(tirs.len(), 1);
    assert!(tirs[0].abat);
    // La vue part à l'est : la première sort, la troisième entre, celle qui n'a pas bougé ne repart pas.
    let ServerMessage::Unites { unites, .. } = suivi.maj(&inst, CAMERA.offset([5050.0, 0.0])) else { panic!() };
    assert_eq!((unites.partis.clone(), unites.changes.len()), (vec![1], 1));
    unites.recevoir(&mut vues);
    assert_eq!(vues.iter().map(|u| u.numero).collect::<Vec<_>>(), [2, 3]);
}

/// Plus d'unités à portée que le message n'en porte : celles qui manquent sont les plus lointaines, quel que soit leur numéro.
#[test]
fn les_unites_sous_la_camera_d_abord() {
    use beta1_common::protocol::{MAX_UNITES_VUES, Tache, UniteVue};
    use beta1_server::reseau::SuiviUnites;
    let max = MAX_UNITES_VUES as u32;
    // Les plus petits numéros au loin, les dernières arrivées sous la caméra.
    let u = |numero: u32| UniteVue {
        numero,
        genre: 0,
        pos: CAMERA.offset([(2 * max - numero) as f32, 0.0]),
        cap: 0,
        drapeaux: 0,
        tache: Tache::Tenir,
        but: None,
        vehicule: None,
        munitions: [None; 4],
        secondee: false,
        tourelle: None,
        sante: None,
    };
    let inst = Instantane { unites: Arc::new((1..=2 * max).map(u).collect()), ..Default::default() };
    let (mut suivi, mut vues) = (SuiviUnites::default(), Vec::new());
    let mut vus_de = |camera| {
        let ServerMessage::Unites { unites, .. } = suivi.maj(&inst, camera) else { panic!() };
        unites.recevoir(&mut vues);
        vues.iter().map(|u| u.numero).collect::<Vec<_>>()
    };
    assert_eq!(vus_de(CAMERA), (max + 1..=2 * max).collect::<Vec<_>>());
    // La caméra va vers les autres : elles entrent, celles qu'elle quitte sortent.
    assert_eq!(vus_de(CAMERA.offset([2.0 * max as f32, 0.0])), (1..=max).collect::<Vec<_>>());
}

#[test]
fn constructions_et_depots_envoyes_quand_ils_changent() {
    use beta1_common::protocol::{ConstructionVue, ConstructionsTile, DepotVue};
    use beta1_server::reseau::{DepotsVus, constructions_vues, depots_vus};
    let c = |numero, avancement| ConstructionVue {
        numero,
        genre: 0,
        local: [10.0, -20.0],
        cap: 0,
        niveau: 0,
        avancement,
        drapeaux: 0,
        vie: beta1_common::protocol::INTACTE,
    };
    let tile = |t: TileId, v: u64, liste| (t, (v, Arc::new(ConstructionsTile { tile: t, liste, manques: vec![] })));
    let loin = TileId { ix: BREST.ix + 20, iy: BREST.iy };
    let voisine = TileId { ix: BREST.ix + 1, iy: BREST.iy };
    let mut inst = Instantane { tick: 10, ..Default::default() };
    inst.constructions = Arc::new(BTreeMap::from([
        tile(BREST, 4, vec![c(7, 12)]),
        tile(voisine, 4, vec![c(8, 255)]),
        tile(loin, 4, vec![c(9, 255)]),
    ]));
    let mut envoyees = BTreeMap::new();
    let Some(ServerMessage::Constructions { tiles, .. }) = constructions_vues(&inst, CAMERA, &mut envoyees) else {
        panic!("constructions proches attendues")
    };
    assert_eq!(
        tiles.iter().map(|t| t.tile).collect::<Vec<_>>(),
        vec![BREST, voisine],
        "la tile à 20 km n'est pas envoyée"
    );
    assert!(constructions_vues(&inst, CAMERA, &mut envoyees).is_none(), "rien de changé");
    inst.constructions = Arc::new(BTreeMap::from([tile(BREST, 30, vec![c(7, 40)]), tile(voisine, 4, vec![c(8, 255)])]));
    let Some(ServerMessage::Constructions { tiles, .. }) = constructions_vues(&inst, CAMERA, &mut envoyees) else {
        panic!("tile changée attendue")
    };
    assert_eq!(tiles.len(), 1);
    assert_eq!(tiles[0].liste[0].avancement, 40);

    let depot = |q| DepotVue {
        numero: 0,
        pos: CAMERA,
        rayon: 600.0,
        stocks: vec![(0, q)],
        emballes: vec![],
        conteneurs: vec![],
        mairie: false,
        ferme: false,
        navire: None,
        fosse: None,
        ruine: None,
    };
    let mut envoyes = None;
    assert!(depots_vus(&inst, CAMERA, &mut envoyes).is_none(), "pas de dépôts dans cet instantané");
    inst.depots = Some(DepotsVus::new(vec![depot(100.0)]));
    assert!(matches!(depots_vus(&inst, CAMERA, &mut envoyes), Some(ServerMessage::Depots { .. })));
    assert!(depots_vus(&inst, CAMERA, &mut envoyes).is_none(), "inchangés");
    inst.depots = Some(DepotsVus::new(vec![depot(90.0)]));
    assert!(depots_vus(&inst, CAMERA, &mut envoyes).is_some(), "stock changé");
    let loin = Pos { tile: TileId { ix: BREST.ix + 30, iy: BREST.iy }, local: [0.0; 2] };
    let Some(ServerMessage::Depots { depots, .. }) = depots_vus(&inst, loin, &mut envoyes) else {
        panic!("liste vide attendue : le client oublie le dépôt")
    };
    assert!(depots.is_empty());
}

/// Où il reste d'une ressource (D-05) : dépôts ouverts ou fermés, conteneurs, véhicules, cales ; à la demande, puis
/// quand cela change.
#[test]
fn recherche_d_une_ressource_dans_le_monde() {
    use beta1_common::protocol::{CaleVue, CargaisonVue, ConteneurVue, DepotVue, EndroitVu, Garde};
    use beta1_server::reseau::recherche::PERIODE_RECHERCHE;
    use beta1_server::reseau::{DepotsVus, SuiviRecherche};
    let loin = Pos { tile: TileId { ix: BREST.ix + 300, iy: BREST.iy - 200 }, local: [5.0, 5.0] };
    let depot = |numero, pos, q, conteneurs, mairie| DepotVue {
        numero,
        pos,
        rayon: 60.0,
        stocks: vec![(3, 1.0), (7, q)],
        emballes: vec![],
        conteneurs,
        mairie,
        ferme: mairie,
        navire: None,
        fosse: None,
        ruine: None,
    };
    let conteneur = |nombre, q| ConteneurVue { nombre, contenu: vec![(7, q)] };
    let soute = DepotVue { navire: Some(20), ..depot(3, CAMERA, 50.0, vec![], false) };
    let depots = |q| {
        let pres = depot(0, CAMERA, q, vec![conteneur(2, 15.0), conteneur(1, 20.0)], false);
        Some(DepotsVus::new(vec![
            pres,
            depot(1, loin, 900.0, vec![], true),
            depot(2, loin, 0.0, vec![], false),
            soute.clone(),
        ]))
    };
    let cargaison = |numero, q| {
        (numero, CargaisonVue { numero, lots: vec![(7, q)], emballes: vec![], conteneurs: vec![conteneur(1, 1.0)] })
    };
    let mut inst = Instantane { tick: 100, ..Default::default() };
    // Le navire 20 est en haute mer ; à bord, un engin de débarquement, et dans l'engin un camion chargé.
    let cale =
        CaleVue { numero: 20, lots: vec![(7, 390.0)], conteneurs: vec![conteneur(2, 5.0)], ..CaleVue::default() };
    inst.cales = Arc::new((90, vec![cale]));
    inst.cargaisons = Arc::new(BTreeMap::from([cargaison(5, 9.0)]));
    inst.embarques = Arc::new(BTreeMap::from([(5, 21), (21, 20)]));
    let mut suivi = SuiviRecherche::default();
    inst.depots = depots(100.0);
    assert!(suivi.maj(&inst).is_none(), "il ne cherche rien");
    suivi.chercher(Some(7));
    inst.depots = None;
    assert!(suivi.maj(&inst).is_none(), "cet instantané est sans les dépôts");
    inst.depots = depots(100.0);
    let Some(ServerMessage::Trouvailles { tick: 100, trouvailles: t }) = suivi.maj(&inst) else {
        panic!("des trouvailles attendues")
    };
    let endroit = |garde, pos, quantite, ferme| EndroitVu { garde, pos, quantite, ferme };
    let attendus = [
        endroit(Garde::Cale(20), None, 460.0, false),
        endroit(Garde::Depot(0), Some(CAMERA), 150.0, false),
        endroit(Garde::Mairie(1), Some(loin), 900.0, true),
    ];
    assert_eq!((t.ressource, t.total, t.ferme, t.endroits), (7, 610.0, 900.0, 3));
    assert_eq!(t.gros, attendus);
    // Rien de changé, puis un stock entamé : au plus tôt une période après.
    inst.tick += PERIODE_RECHERCHE;
    assert!(suivi.maj(&inst).is_none(), "inchangé");
    inst.depots = depots(60.0);
    assert!(suivi.maj(&inst).is_some(), "entamé");
    inst.tick += PERIODE_RECHERCHE / 2;
    inst.depots = depots(50.0);
    assert!(suivi.maj(&inst).is_none(), "trop tôt");
    inst.tick += PERIODE_RECHERCHE / 2;
    assert!(suivi.maj(&inst).is_some());
    // Une autre ressource, tout de suite ; puis plus aucune.
    suivi.chercher(Some(4));
    let Some(ServerMessage::Trouvailles { trouvailles, .. }) = suivi.maj(&inst) else {
        panic!("rien trouvé, mais dit")
    };
    assert_eq!((trouvailles.ressource, trouvailles.total, trouvailles.endroits), (4, 0.0, 0));
    suivi.chercher(None);
    inst.tick += PERIODE_RECHERCHE;
    assert!(suivi.maj(&inst).is_none());
}

/// Les transports du monde (D-03) : à qui les regarde seulement, et quand ils changent.
#[test]
fn transports_a_qui_les_regarde() {
    use beta1_common::protocol::{Moyen, ParcVu, TransportsVus};
    use beta1_server::reseau::SuiviTransports;
    let releve = |version, attente| {
        let libres = vec![beta1_common::protocol::Libre { numero: 4, pos: CAMERA }; attente];
        let parc = ParcVu { moyen: Moyen::Train, genre: 0, total: 2, attente: attente as u32, libres };
        Arc::new((version, TransportsVus { parcs: vec![parc], ..Default::default() }))
    };
    let mut inst = Instantane { tick: 100, transports: releve(80, 1), ..Default::default() };
    let mut suivi = SuiviTransports::default();
    assert!(suivi.maj(&inst).is_none(), "il ne les regarde pas");
    suivi.voir(true);
    let transports = inst.transports.1.clone();
    assert_eq!(suivi.maj(&inst), Some(ServerMessage::Transports { tick: 100, transports }));
    inst.tick = 140;
    suivi.voir(true);
    assert!(suivi.maj(&inst).is_none(), "inchangés, et toujours regardés");
    inst.transports = releve(140, 0);
    assert!(suivi.maj(&inst).is_some());
    // Il ferme l'affichage, puis le rouvre : tout, de nouveau.
    suivi.voir(false);
    assert!(suivi.maj(&inst).is_none());
    suivi.voir(true);
    assert!(suivi.maj(&inst).is_some());
}

#[test]
fn corps_envoyes_quand_ils_changent() {
    use beta1_common::protocol::CorpsTile;
    use beta1_server::reseau::corps_vus;
    let tile = |t: TileId, v: u64, cases| (t, (v, Arc::new(CorpsTile { tile: t, cases })));
    let loin = TileId { ix: BREST.ix + 3, iy: BREST.iy };
    let voisine = TileId { ix: BREST.ix, iy: BREST.iy + 1 };
    let mut inst = Instantane { tick: 40, ..Default::default() };
    let mut envoyes = BTreeMap::new();
    assert!(corps_vus(&inst, CAMERA, &mut envoyes).is_none(), "aucun corps");
    inst.corps = Some(Arc::new(BTreeMap::from([
        tile(BREST, 12, vec![(5_050, 3)]),
        tile(voisine, 20, vec![(0, 1), (99, 2)]),
        tile(loin, 20, vec![(7, 1)]),
    ])));
    let Some(ServerMessage::Corps { tiles, .. }) = corps_vus(&inst, CAMERA, &mut envoyes) else {
        panic!("corps proches attendus")
    };
    assert_eq!(
        tiles.iter().map(|t| t.tile).collect::<Vec<_>>(),
        vec![BREST, voisine],
        "la tile à 3 km n'est pas envoyée"
    );
    assert!(corps_vus(&inst, CAMERA, &mut envoyes).is_none(), "rien de changé");
    // Corps enlevés de la tile de Brest : liste vide envoyée, le client les efface.
    inst.corps = Some(Arc::new(BTreeMap::from([tile(BREST, 80, vec![]), tile(voisine, 20, vec![(0, 1), (99, 2)])])));
    let Some(ServerMessage::Corps { tiles, .. }) = corps_vus(&inst, CAMERA, &mut envoyes) else {
        panic!("tile changée attendue")
    };
    assert_eq!(tiles, vec![CorpsTile { tile: BREST, cases: vec![] }]);
}

/// Positions : toutes les unités et tous les aéronefs, où qu'ils soient, (tile, numéro) croissants.
#[test]
fn positions_de_toutes_les_unites() {
    use beta1_common::protocol::{AeronefVue, PhaseVol, PositionVue, Sorte, Tache, UniteVue};
    use beta1_server::reseau::positions;
    let u = |numero, d: f32| UniteVue {
        numero,
        genre: 2,
        pos: CAMERA.offset([d, 0.0]),
        cap: 0,
        drapeaux: 0,
        tache: Tache::Tenir,
        but: None,
        vehicule: None,
        munitions: [None; 4],
        secondee: false,
        tourelle: None,
        sante: None,
    };
    let a = AeronefVue {
        numero: 4,
        genre: 1,
        pos: CAMERA.offset([-300_000.0, 0.0]),
        hauteur: 3000,
        cap: 0,
        phase: PhaseVol::Croisiere,
        carburant: 200,
        passagers: 0,
        but: None,
        patrouille: None,
        emport: 0,
        chargement: 0,
        frappe: None,
        emplacement: None,
        pont: None,
        munitions: 0,
        potentiel: 255,
        fret: None,
        charge: None,
        perte: 0,
    };
    // Un navire à flot, dans la tile de la caméra.
    let n = beta1_common::protocol::NavireVue {
        numero: 5,
        genre: 0,
        pos: CAMERA.offset([30.0, 0.0]),
        cap: 0,
        echoue: false,
        but: None,
        patrouille: None,
        unites: 0,
        embarcations: 0,
        tonnes: 0,
        rang: 0,
        navette: None,
        colons: 0,
        convoi: None,
        perte: 0,
    };
    // Une unité à 600 km, deux dans la tile de la caméra.
    let ServerMessage::Positions { tick, positions } =
        positions(40, (&[u(1, 600_000.0), u(2, 0.0), u(3, 10.0)], &[a]), (&[n], &[]))
    else {
        panic!()
    };
    assert_eq!(tick, 40);
    assert_eq!(positions.iter().map(|p| p.numero).collect::<Vec<_>>(), [4, 2, 3, 5, 1]);
    assert_eq!(positions[0], PositionVue::new(4, 1, Sorte::Aeronef, a.pos));
    assert_eq!(positions[3], PositionVue::new(5, 0, Sorte::Navire, n.pos));
    assert!([1, 2, 4].iter().all(|&k| positions[k].sorte == Sorte::Unite && positions[k].genre == 2));
    assert!(positions[4].pos().distance(CAMERA.offset([600_000.0, 0.0])) < 3.0);
    let m = ServerMessage::Positions { tick, positions };
    assert_eq!(ServerMessage::decode(&m.encode()), Ok(m));
}

/// `GET /etat` (H-01) : l'état du serveur sans WebSocket ; les poignées de main suivantes
/// passent toujours.
#[test]
fn etat_sans_websocket() {
    use std::io::{Read, Write};
    let (url, s) = server();
    s.fixer_scenario("essai");
    let _ws = bonjour(&url, &s);
    let debut = std::time::Instant::now();
    while s.client_count() < 1 && debut.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let etat = || {
        let mut t = std::net::TcpStream::connect(url.trim_start_matches("ws://")).unwrap();
        t.write_all(b"GET /etat HTTP/1.1\r\nHost: jeu\r\nUser-Agent: essai\r\n\r\n").unwrap();
        let mut r = String::new();
        t.read_to_string(&mut r).unwrap();
        r
    };
    let r = etat();
    let (entete, corps) = r.split_once("\r\n\r\n").unwrap();
    assert!(entete.starts_with("HTTP/1.1 200 OK"), "{entete}");
    assert!(entete.contains("Content-Type: application/json"));
    let v: serde_json::Value = serde_json::from_str(corps).unwrap();
    assert_eq!(
        (v["format"].as_u64(), v["scenario"].as_str(), v["joueurs"].as_u64()),
        (Some(2), Some("essai"), Some(1))
    );
    // Avant le premier état : le temps à 100 %, aucune tile publiée.
    assert_eq!((v["cadence"].as_u64(), v["tiles_actives"].as_u64()), (Some(100), Some(0)));
    // Le tableau public du site (H-08), lu depuis un autre domaine ; rien sans données de communes.
    assert!(entete.contains("Access-Control-Allow-Origin: *"));
    assert!(v["partie"].is_null());
    let commune = |code, zombies, corps, mairie| {
        let vide = Hygiene::default();
        let e = EtatCommune {
            code,
            zombies,
            corps,
            mairie,
            incinerateur: false,
            colons: 0,
            malades: 0,
            hygiene: vide,
            travaillent: 0,
        };
        (e, Pos { tile: BREST, local: [0.0; 2] })
    };
    // Reprise : Brest. Pas encore : des zombies, des corps, une mairie à reprendre (Ajaccio). L'outre-mer n'a
    // rien à reprendre : hors du compte.
    let communes = vec![
        commune(29_019, 0, 0, true),
        commune(29_042, 4, 0, true),
        commune(29_240, 0, 7, true),
        commune(97_411, 0, 0, true),
        commune(1_000_004, 0, 0, false),
    ];
    s.publier_controle(Some(Arc::new(EtatControle {
        tick: 5,
        bilan: Bilan { elimines: 1_200, incineres: 300, restants: 66_000_000, refugies: [0; TERRITOIRES] },
        communes,
    })));
    let r = etat();
    let v: serde_json::Value = serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap();
    let attendu = serde_json::json!({
        "debut": HEURE_FIXE,
        "zombies": { "elimines": 1_200, "incineres": 300, "restants": 66_000_000 },
        "communes": { "reprises": 1, "total": 4 },
    });
    assert_eq!(v["partie"], attendu);
    let empreinte: String = FINGERPRINT[..8].iter().map(|o| format!("{o:02x}")).collect();
    assert_eq!(v["empreinte"].as_str(), Some(empreinte.as_str()));
    // Pas /etats ni une autre route : une poignée de main ratée, la connexion fermée sans réponse.
    let mut t = std::net::TcpStream::connect(url.trim_start_matches("ws://")).unwrap();
    t.write_all(b"GET /etats HTTP/1.1\r\nHost: jeu\r\n\r\n").unwrap();
    let mut r = String::new();
    let _ = t.read_to_string(&mut r);
    assert!(!r.contains("\"empreinte\""));
    bonjour(&url, &s);
}

/// `GET /catalogue` (F-04) : le catalogue et l'affichage du `Welcome`, sans WebSocket.
#[test]
fn catalogue_sans_websocket() {
    use std::io::{Read, Write};
    let (url, _s) = server();
    let mut t = std::net::TcpStream::connect(url.trim_start_matches("ws://")).unwrap();
    t.write_all(b"GET /catalogue HTTP/1.1\r\nHost: jeu\r\n\r\n").unwrap();
    let mut r = Vec::new();
    t.read_to_end(&mut r).unwrap();
    let fin = r.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    assert!(String::from_utf8_lossy(&r[..fin]).starts_with("HTTP/1.1 200 OK"));
    let corps = &r[fin + 4..];
    assert_eq!(&corps[..8], beta1_server::reseau::MAGIQUE_CATALOGUE);
    let n = u32::from_le_bytes(corps[8..12].try_into().unwrap()) as usize;
    let c = catalogue();
    assert_eq!(&corps[12..12 + n], c.octets());
    let m = u32::from_le_bytes(corps[12 + n..16 + n].try_into().unwrap()) as usize;
    assert_eq!(&corps[16 + n..16 + n + m], c.affichage.octets());
    assert_eq!(corps.len(), 16 + n + m);
}

#[test]
fn passagers_envoyes_quand_ils_changent() {
    use beta1_common::protocol::{PassagerVue, PassagersVue};
    use beta1_server::reseau::passagers_vus;
    let p = |numero| PassagerVue { numero, genre: 1, etat: 0 };
    let inst = |liste: Vec<PassagerVue>| {
        let mut m = BTreeMap::new();
        if !liste.is_empty() {
            m.insert(5u32, liste);
        }
        Instantane { tick: 40, passagers: Arc::new(m), ..Default::default() }
    };
    let mut envoyes = BTreeMap::new();
    // Un véhicule vide jamais envoyé ne l'est pas ; le 9 n'a personne.
    assert_eq!(passagers_vus(&inst(vec![]), &[5, 9], &mut envoyes), None);
    let attendu =
        |unites| Some(ServerMessage::Passagers { tick: 40, vehicules: vec![PassagersVue { numero: 5, unites }] });
    assert_eq!(passagers_vus(&inst(vec![p(1), p(2)]), &[5, 9], &mut envoyes), attendu(vec![p(1), p(2)]));
    assert_eq!(passagers_vus(&inst(vec![p(1), p(2)]), &[5, 9], &mut envoyes), None);
    // Vidé : envoyé vide, une fois.
    assert_eq!(passagers_vus(&inst(vec![]), &[5, 9], &mut envoyes), attendu(vec![]));
    assert_eq!(passagers_vus(&inst(vec![]), &[5, 9], &mut envoyes), None);
    // Plus suivi, puis suivi de nouveau : renvoyé.
    assert_eq!(passagers_vus(&inst(vec![p(1)]), &[9], &mut envoyes), None);
    assert_eq!(passagers_vus(&inst(vec![p(1)]), &[5], &mut envoyes), attendu(vec![p(1)]));
    // Un navire suivi, de même.
    let navire =
        Instantane { tick: 40, des_navires: Arc::new(BTreeMap::from([(5, vec![p(3)])])), ..Default::default() };
    assert_eq!(passagers_vus(&navire, &[5], &mut envoyes), attendu(vec![p(3)]));
    assert_eq!(passagers_vus(&navire, &[5], &mut envoyes), None);
}
