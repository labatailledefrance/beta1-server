//! Unités : déploiement du scénario, ordre comme état désiré, but lointain lu sans activer sa
//! tile, déterminisme.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_server::app::{self, Monde, Tick};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::{Construction, cases_fermees};
use beta1_server::routes::grille::Grille;
use beta1_server::sauvegarde::reprise::Reprise;
use beta1_server::tiles::lecture::{DELAI_OUBLI, TERRAINS_LUS_MAX};
use beta1_server::tiles::terrain::{Obstacle, P_EAU, P_PIETON, case};
use beta1_server::tiles::{
    Bloquer, DELAI_ACTIVATION, Debloquer, Fermeture, LireTile, Publication, Rouverture, TerrainsLus, TileActive,
    TilesActives,
};
use beta1_server::unites::{DELAI_CHEMIN, Mobile, Ordre, Trajet, Unite};

/// Tile du groupe du scénario officiel (Saint-Martin), et sa voisine à l'est.
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };

/// Monde du scénario officiel sur deux tiles d'essai (bâti à l'ouest, rivière, mer
/// au sud) ; le groupe est à (-100, 100) dans `T`, sur la terre.
fn monde(threads: usize) -> App {
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = beta1_server::app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    // Activation de la tile du groupe, puis déploiement.
    app::avancer_de(&mut a, 40);
    a
}

fn unites(a: &mut App) -> Vec<(Unite, Mobile, Ordre)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, m, o)| (*u, *m, *o)).collect();
    v.sort_by_key(|(u, _, _)| u.numero);
    v
}

fn donner(a: &mut App, numero: u32, ordre: Ordre) {
    let mut q = a.world_mut().query::<(&Unite, &mut Ordre)>();
    for (u, mut o) in q.iter_mut(a.world_mut()) {
        if u.numero == numero {
            *o = ordre;
        }
    }
}

fn pousser(a: &mut App, numero: u32, d: [f32; 2]) {
    let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
    for (u, mut m) in q.iter_mut(a.world_mut()) {
        if u.numero == numero {
            m.pos = m.pos.offset(d);
        }
    }
}

#[test]
fn groupe_du_scenario_deploye() {
    let mut a = monde(1);
    let u = unites(&mut a);
    let membres = commun::brest().scenario("officiel").unwrap().groupes[0].membres.clone();
    assert_eq!(u.len(), membres.len());
    for (k, (unite, _, ordre)) in u.iter().enumerate() {
        assert_eq!((unite.numero, unite.rang, unite.formation, unite.genre), (k as u32, k as u16, 0, membres[k]));
        // Sans ordre, il tient sa position.
        assert_eq!(*ordre, Ordre::Tenir);
    }
}

#[test]
fn sans_ordre_on_ne_bouge_pas() {
    let mut a = monde(1);
    let avant = unites(&mut a);
    app::avancer_de(&mut a, 100);
    let apres = unites(&mut a);
    for (x, y) in avant.iter().zip(&apres) {
        assert_eq!(x.1.pos, y.1.pos);
    }
}

#[test]
fn rejoindre_a_la_vitesse_de_marche_puis_y_rester() {
    let mut a = monde(1);
    let depart = unites(&mut a)[0].1.pos;
    let but = depart.offset([14.0, 0.0]);
    donner(&mut a, 0, Ordre::Rejoindre { but });
    // Itinéraire repris après DELAI_CHEMIN, puis 14 m à 1,4 m/s : 10 s, soit 200 ticks.
    app::avancer_de(&mut a, DELAI_CHEMIN);
    assert_eq!(unites(&mut a)[0].1.pos, depart, "immobile pendant le calcul");
    app::avancer_de(&mut a, 180);
    let d = unites(&mut a)[0].1.pos.distance(but);
    assert!((1.0..2.0).contains(&d), "à 9 s : {d} m du but");
    app::avancer_de(&mut a, 30);
    let u = unites(&mut a)[0];
    assert!(u.1.pos.distance(but) < 0.06, "à 10,5 s : {} m du but", u.1.pos.distance(but));
    assert!(u.1.cap.abs() < 1e-3, "cap vers l'est : {}", u.1.cap);
    // L'état désiré reste : poussée de 5 m, l'unité refait son itinéraire et revient.
    pousser(&mut a, 0, [0.0, 5.0]);
    app::avancer_de(&mut a, 140);
    assert!(unites(&mut a)[0].1.pos.distance(but) < 0.06);
    // Les autres n'ont pas bougé.
    assert_eq!(unites(&mut a)[1].2, Ordre::Tenir);
}

#[test]
fn le_dernier_ordre_l_emporte() {
    let mut a = monde(1);
    let depart = unites(&mut a)[0].1.pos;
    donner(&mut a, 0, Ordre::Rejoindre { but: depart.offset([100.0, 0.0]) });
    app::avancer_de(&mut a, DELAI_CHEMIN + 20);
    let ici = unites(&mut a)[0].1.pos;
    donner(&mut a, 0, Ordre::Tenir);
    app::avancer_de(&mut a, 20);
    assert_eq!(unites(&mut a)[0].1.pos, ici);
}

fn trajet(a: &mut App, numero: u32) -> Trajet {
    let mut q = a.world_mut().query::<(&Unite, &Trajet)>();
    q.iter(a.world()).find(|(u, _)| u.numero == numero).map(|(_, t)| t.clone()).unwrap()
}

fn grille(a: &mut App) -> Grille {
    let actives = a.world().resource::<TilesActives>().0.clone();
    let tiles = actives.iter().map(|(id, &e)| (*id, a.world().get::<TileActive>(e).unwrap().terrain.clone()));
    Grille::new(tiles.collect())
}

#[test]
fn but_dans_le_bati_ramene_a_la_lisiere() {
    let mut a = monde(1);
    // Bâti à l'ouest de i = 100 (x < -300) : le but est ramené sur la case praticable la plus proche.
    let but = Pos { tile: T, local: [-450.0, 100.0] };
    donner(&mut a, 0, Ordre::Rejoindre { but });
    app::avancer_de(&mut a, DELAI_CHEMIN + 200);
    let t = trajet(&mut a, 0);
    assert!(!t.echec && t.pour == Some(but));
    let fin = t.arrivee.unwrap();
    assert!((fin.local[0] + 299.0).abs() < 0.01 && (fin.local[1] - 101.0).abs() < 1.01, "{fin:?}");
    let g = grille(&mut a);
    assert!(g.passe(unites(&mut a)[0].1.pos, P_PIETON));
}

#[test]
fn trajet_repris_au_tick_fixe_et_mur_infranchissable() {
    let mut a = monde(1);
    let depart = unites(&mut a)[2].1.pos;
    // Tiles d'essai : bâti à l'ouest de chaque tile, la voisine de l'est est derrière un mur.
    let but = Pos { tile: EST, local: [-200.0, 100.0] };
    donner(&mut a, 2, Ordre::Rejoindre { but });
    // Lancé au tick suivant l'ordre, repris DELAI_CHEMIN ticks plus tard.
    app::avancer_de(&mut a, DELAI_CHEMIN);
    assert_eq!(trajet(&mut a, 2).pour, None, "pas avant le tick fixé");
    app::avancer_de(&mut a, 1);
    let t = trajet(&mut a, 2);
    assert_eq!((t.pour, t.echec), (Some(but), true));
    app::avancer_de(&mut a, 40);
    assert_eq!(unites(&mut a)[2].1.pos, depart);
}

#[test]
fn sans_chemin_on_attend() {
    let mut a = monde(1);
    let depart = unites(&mut a)[1].1.pos;
    // En mer, hors des tiles actives : aucun chemin.
    donner(&mut a, 1, Ordre::Rejoindre { but: Pos { tile: TileId { ix: 100, iy: 6000 }, local: [0.0; 2] } });
    app::avancer_de(&mut a, DELAI_CHEMIN + 40);
    assert!(trajet(&mut a, 1).echec);
    assert_eq!(unites(&mut a)[1].1.pos, depart);
}

/// Deux tiles au nord de `T` : hors des tiles que le groupe garde actives (la sienne et ses
/// voisines), à portée de marche.
const LOIN: TileId = TileId { ix: 146, iy: 6839 };
/// But dans `LOIN`, à 1 600 m du groupe.
const BUT: Pos = Pos { tile: LOIN, local: [51.0, -299.0] };

/// Tiles toutes praticables, de celle du groupe à la voisine au nord de `LOIN`.
fn plaine() -> Arc<Publication> {
    let d = commun::dossier();
    let tiles: Vec<TileId> = (0..4).map(|k| TileId { ix: T.ix, iy: T.iy + k }).collect();
    commun::publication_de(&d, &[&tiles], |t| commun::tile_foret(t, 0));
    Arc::new(Publication::ouvrir(&d, 4).unwrap())
}

/// Le groupe seul, sans zombie, dans la plaine `p` : au départ, ou repris d'un instantané.
fn monde_en_plaine(p: &Arc<Publication>, threads: usize, reprise: Option<Arc<Reprise>>) -> App {
    let catalogue = commun::brest();
    let mut s = catalogue.scenario("officiel").unwrap().clone();
    (s.tiles_actives, s.densite_zombies) = (vec![T], 0.0);
    app::app(
        Monde { catalogue, publication: Some(p.clone()), scenario: Some(s), saison: Default::default(), reprise },
        threads,
        false,
    )
}

fn active(a: &App, t: TileId) -> bool {
    a.world().resource::<TilesActives>().0.contains_key(&t)
}

fn lue(a: &App, t: TileId) -> bool {
    a.world().resource::<TerrainsLus>().connu(t)
}

/// Un mur bâti pendant qu'un itinéraire se calcule : le calcul ne l'a pas vu, il est refait à sa reprise.
#[test]
fn un_mur_bati_pendant_le_calcul_fait_refaire_l_itineraire() {
    let mut a = monde_en_plaine(&plaine(), 1, None);
    app::avancer_de(&mut a, 40);
    let depart = unites(&mut a)[2].1.pos;
    donner(&mut a, 2, Ordre::Rejoindre { but: depart.offset([0.0, 120.0]) });
    app::avancer_de(&mut a, 10);
    // Quatre-vingts mètres de mur, en travers du chemin.
    let mur = (-20..20).map(|i| depart.offset([2.0 * i as f32, 60.0]));
    let cases = mur.map(|p| case(p.local).unwrap() as u32).collect();
    let par = Fermeture::Construction(Obstacle { vue: true, hauteur: 250, cout: 10, allure: 0, porte: false });
    a.world_mut().write_message(Bloquer { tile: depart.tile, cases, par });
    app::avancer_de(&mut a, DELAI_CHEMIN - 9);
    assert_eq!(trajet(&mut a, 2).pour, None, "l'itinéraire traverse le mur");
    app::avancer_de(&mut a, DELAI_CHEMIN);
    let t = trajet(&mut a, 2);
    assert!(t.pour.is_some() && !t.echec);
    let g = grille(&mut a);
    let mut de = unites(&mut a)[2].1.pos;
    for p in &t.pas {
        assert!(g.segment_ok(de, p.pos, P_PIETON, 0), "de {de:?} à {:?}", p.pos);
        de = p.pos;
    }
}

/// Pose un gabion bâti en `BUT` ; rend ses cases dans `LOIN`.
fn gabion(a: &mut App) -> Vec<u32> {
    let c = a.world().resource::<Catalogue>();
    let genre = c.id_construction("hesco").unwrap();
    let t = c.construction(genre).unwrap();
    let mur = Construction::nouvelle(1000, (genre, t), (BUT, 0, 0), true);
    let cases = cases_fermees(&mur, t).unwrap().1.into_iter().map(|(tile, k)| {
        assert_eq!(tile, LOIN);
        k as u32
    });
    let cases = cases.collect();
    a.world_mut().spawn(mur);
    cases
}

/// Un but lointain donne un itinéraire sans que sa tile soit activée ; son terrain est oublié
/// quand plus rien ne le demande (A-01, H-02).
#[test]
fn un_but_lointain_est_lu_sans_activer_sa_tile() {
    let mut a = monde_en_plaine(&plaine(), 1, None);
    app::avancer_de(&mut a, 40);
    donner(&mut a, 2, Ordre::Rejoindre { but: BUT });
    let mut vue = false;
    for _ in 0..DELAI_ACTIVATION + DELAI_CHEMIN + 5 {
        app::avancer_de(&mut a, 1);
        vue |= lue(&a, LOIN);
        assert!(!active(&a, LOIN), "le but est lu, pas activé");
    }
    assert!(vue);
    let t = trajet(&mut a, 2);
    assert_eq!((t.pour, t.echec), (Some(BUT), false));
    assert!(t.arrivee.unwrap().distance(BUT) < 3.0, "{:?}", t.arrivee);
    app::avancer_de(&mut a, DELAI_OUBLI);
    assert!(!lue(&a, LOIN) && !active(&a, LOIN), "oublié");
}

/// Au plus [`TERRAINS_LUS_MAX`] à la fois ; un ordre qui n'a pas de place attend son tour.
#[test]
fn les_terrains_lus_sont_bornes() {
    let mut a = monde_en_plaine(&plaine(), 1, None);
    app::avancer_de(&mut a, 40);
    for k in 0..TERRAINS_LUS_MAX as i32 + 50 {
        a.world_mut().write_message(LireTile(TileId { ix: 200 + k, iy: 6500 }));
    }
    donner(&mut a, 2, Ordre::Rejoindre { but: BUT });
    app::avancer_de(&mut a, 5);
    assert_eq!(a.world().resource::<TerrainsLus>().places(), 0);
    assert!(lue(&a, TileId { ix: 200, iy: 6500 }) && !lue(&a, LOIN), "l'ordre attend une place");
    app::avancer_de(&mut a, 2 * DELAI_ACTIVATION + DELAI_OUBLI + DELAI_CHEMIN + 5);
    let t = trajet(&mut a, 2);
    assert_eq!((t.pour, t.echec), (Some(BUT), false));
}

/// Un terrain lu porte les constructions bâties, et les perd avec elles.
#[test]
fn un_terrain_lu_porte_les_constructions_baties() {
    let mut a = monde_en_plaine(&plaine(), 1, None);
    app::avancer_de(&mut a, 40);
    let cases = gabion(&mut a);
    let ouvertes = |a: &App| {
        let t = a.world().resource::<TerrainsLus>().terrain(LOIN, a.world().resource::<Tick>().0).unwrap();
        cases.iter().filter(|&&k| t.passage[k as usize] & P_PIETON != 0).count()
    };
    a.world_mut().write_message(LireTile(LOIN));
    app::avancer_de(&mut a, DELAI_ACTIVATION + 3);
    assert_eq!(ouvertes(&a), 0);
    a.world_mut().write_message(Debloquer { tile: LOIN, cases: cases.clone(), de: Rouverture::Constructions });
    app::avancer_de(&mut a, 2);
    assert_eq!(ouvertes(&a), cases.len());
}

/// Un instantané pris pendant la lecture du but, au tick où son terrain entre en service, puis
/// pendant le calcul de l'itinéraire : la reprise rejoue la même suite.
#[test]
fn reprise_avec_un_but_lointain() {
    let p = plaine();
    for ticks in [5, DELAI_ACTIVATION + 2, DELAI_ACTIVATION + 10] {
        let mut a = monde_en_plaine(&p, 1, None);
        app::avancer_de(&mut a, 40);
        gabion(&mut a);
        donner(&mut a, 2, Ordre::Rejoindre { but: BUT });
        app::avancer_de(&mut a, ticks);
        assert!(lue(&a, LOIN), "après {ticks} ticks");
        let r = commun::instantane(&mut a);
        let mut b = monde_en_plaine(&p, 8, Some(r));
        app::verifier(&mut b).unwrap();
        commun::avancer_ensemble(&mut a, &mut b, DELAI_ACTIVATION + DELAI_CHEMIN + 5);
        let (x, y) = (trajet(&mut a, 2), trajet(&mut b, 2));
        assert_eq!((x.pour, x.echec), (Some(BUT), false));
        assert_eq!((x.pas, x.arrivee), (y.pas, y.arrivee));
    }
}

#[test]
fn hash_d_etat_independant_des_threads_avec_des_unites() {
    let hash = |threads| {
        let mut a = monde(threads);
        commun::hacher_a_chaque_tick(&mut a);
        let depart = unites(&mut a)[3].1.pos;
        donner(&mut a, 3, Ordre::Rejoindre { but: depart.offset([-30.0, 41.5]) });
        app::avancer_de(&mut a, 300);
        assert_eq!(a.world().resource::<Tick>().0, 340);
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(8));
}

/// Monde du scénario officiel sur les vraies tiles de Brest, si elles sont là ;
/// `densite` : zombies par habitant.
fn monde_de_brest(densite: f32) -> Option<App> {
    use beta1_server::app::Monde;

    let p = commun::publication_de_brest()?;
    let mut m = Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    if let Some(s) = m.scenario.as_mut() {
        s.densite_zombies = densite;
    }
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 60);
    Some(a)
}

/// Vraies tiles de Brest, sans zombie : chaque membre sur une case praticable à pied, trajet à pied.
#[test]
fn groupe_de_brest_sur_des_cases_praticables() {
    use beta1_server::tiles::terrain::case;

    let Some(mut a) = monde_de_brest(0.0) else { return };
    let u = unites(&mut a);
    assert_eq!(u.len(), 8);
    let actives = a.world().resource::<TilesActives>().0.clone();
    for (unite, m, _) in &u {
        let e = actives[&m.pos.tile];
        let t = a.world().get::<TileActive>(e).unwrap();
        let k = case(m.pos.local).unwrap();
        let p = t.terrain.passage[k];
        assert!(p & P_PIETON != 0 && p & P_EAU == 0, "unité {} sur une case {p:#x}", unite.numero);
    }
    let centre = commun::brest().scenario("officiel").unwrap().groupes[0].position;
    let loin = u.iter().map(|(_, m, _)| m.pos.distance(centre)).fold(0.0f32, f32::max);
    eprintln!("Brest : groupe posé à {loin:.1} m au plus du point du scénario");
    assert!(loin < 100.0);
    // Ordre à 600 m au nord-est, dans une autre tile : trajet à pied sur des cases praticables.
    let depart = u[0].1.pos;
    let but = depart.offset([450.0, 400.0]);
    donner(&mut a, 0, Ordre::Rejoindre { but });
    app::avancer_de(&mut a, DELAI_CHEMIN + 1);
    let t = trajet(&mut a, 0);
    assert!(!t.echec && t.pour == Some(but), "pas de chemin vers {but:?}");
    let g = grille(&mut a);
    let mut prec = depart;
    let mut longueur = 0.0;
    for p in &t.pas {
        assert!(g.segment_ok(prec, p.pos, P_PIETON, P_EAU), "{prec:?} → {:?}", p.pos);
        longueur += prec.distance(p.pos);
        prec = p.pos;
    }
    eprintln!(
        "Brest : {} pas, {longueur:.0} m pour {:.0} m à vol d'oiseau, arrivée à {:.1} m du but",
        t.pas.len(),
        depart.distance(but),
        t.arrivee.unwrap().distance(but)
    );
    app::avancer_de(&mut a, (longueur / 1.4 * 20.0) as u64 + 100);
    assert!(unites(&mut a)[0].1.pos.distance(t.arrivee.unwrap()) < 0.06);
}

/// Monde servi sur un vrai socket, avec le plugin réseau ; rend l'URL et l'état partagé.
fn monde_en_ligne() -> (App, String, std::sync::Arc<beta1_server::reseau::Shared>) {
    use beta1_server::reseau::{ReseauPlugin, Shared, listen};
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = beta1_server::app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let shared = std::sync::Arc::new(Shared::new(
        m.camera(),
        m.depart(),
        m.catalogue.octets().to_vec(),
        m.catalogue.affichage.octets().to_vec(),
    ));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    listen(l, shared.clone());
    let mut a = app::app(m, 1, false);
    a.add_plugins(ReseauPlugin(shared.clone()));
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, 40);
    (a, url, shared)
}

fn client(url: &str) -> tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>> {
    use beta1_common::protocol::{ClientMessage, FINGERPRINT};
    let (mut ws, _) = tungstenite::connect(url).unwrap();
    ws.send(tungstenite::Message::Binary(ClientMessage::Hello { fingerprint: FINGERPRINT }.encode().into())).unwrap();
    ws
}

fn envoyer(
    ws: &mut tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>,
    unites: Vec<u32>,
    consigne: beta1_common::protocol::Consigne,
) {
    let m = beta1_common::protocol::ClientMessage::Ordre { unites, consigne };
    ws.send(tungstenite::Message::Binary(m.encode().into())).unwrap();
}

/// Avance tick par tick jusqu'à ce que `f` soit vrai (les ordres arrivent par le réseau, de façon asynchrone).
fn jusqu_a(a: &mut App, mut f: impl FnMut(&mut App) -> bool) {
    let debut = std::time::Instant::now();
    while !f(a) {
        assert!(debut.elapsed().as_secs() < 10, "rien reçu en 10 s");
        app::avancer_de(a, 1);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn ordre_d_un_joueur_par_le_reseau_en_formation() {
    use beta1_common::protocol::Consigne;
    let (mut a, url, _shared) = monde_en_ligne();
    let mut ws = client(&url);
    let but = unites(&mut a)[0].1.pos.offset([20.0, 0.0]);
    // Quatre unités, dont un numéro inconnu (ignoré).
    envoyer(&mut ws, vec![0, 1, 2, 3, 999], Consigne::Rejoindre { but });
    jusqu_a(&mut a, |a| unites(a)[0].2 != Ordre::Tenir);
    let u = unites(&mut a);
    // Formation en carré de 2 × 2 (4 connues) : écarts de 3 m, le premier rang au but.
    let buts: Vec<Pos> = u[..4]
        .iter()
        .map(|(_, _, o)| match o {
            Ordre::Rejoindre { but } => *but,
            _ => panic!("ordre non appliqué"),
        })
        .collect();
    assert_eq!(buts[0], but.offset([-1.5, 0.0]));
    assert_eq!(buts[1], but.offset([1.5, 0.0]));
    assert_eq!(buts[2], but.offset([-1.5, -3.0]));
    assert_eq!(buts[3], but.offset([1.5, -3.0]));
    assert_eq!(u[4].2, Ordre::Tenir, "les autres gardent leur ordre");
    // Le dernier ordre l'emporte.
    envoyer(&mut ws, vec![1], Consigne::Tenir);
    jusqu_a(&mut a, |a| unites(a)[1].2 == Ordre::Tenir);
    assert!(matches!(unites(&mut a)[0].2, Ordre::Rejoindre { .. }));
}

#[test]
fn itineraire_suivi_par_le_reseau() {
    use beta1_common::protocol::{ClientMessage, Consigne, EtatItineraire, ServerMessage};
    let (mut a, url, _shared) = monde_en_ligne();
    let mut ws = client(&url);
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_nonblocking(true).unwrap();
    }
    let suivre = ClientMessage::Suivre { unites: vec![0] };
    ws.send(tungstenite::Message::Binary(suivre.encode().into())).unwrap();
    let vue = ClientMessage::Vue { centre: unites(&mut a)[0].1.pos, rayon: 100.0 };
    ws.send(tungstenite::Message::Binary(vue.encode().into())).unwrap();
    let mut recus: Vec<(EtatItineraire, Vec<Pos>)> = Vec::new();
    let mut lire = |a: &mut App, recus: &mut Vec<(EtatItineraire, Vec<Pos>)>| {
        app::avancer_de(a, 1);
        while let Ok(tungstenite::Message::Binary(b)) = ws.read() {
            if let Ok(ServerMessage::Itineraires { itineraires, .. }) = ServerMessage::decode(&b) {
                for i in itineraires {
                    assert_eq!(i.numero, 0);
                    recus.push((i.etat, i.points.iter().map(|p| p.pos).collect()));
                }
            }
        }
    };
    jusqu_a(&mut a, |a| {
        lire(a, &mut recus);
        !recus.is_empty()
    });
    assert_eq!(recus[0].0, EtatItineraire::Aucun, "sans ordre, pas d'itinéraire");
    let but = unites(&mut a)[0].1.pos.offset([60.0, 0.0]);
    let mut ordre = client(&url);
    envoyer(&mut ordre, vec![0], Consigne::Rejoindre { but });
    jusqu_a(&mut a, |a| {
        // Le calcul dure plus que le sommeil du thread qui envoie : plus vite, on ne le verrait pas passer.
        std::thread::sleep(std::time::Duration::from_millis(10));
        lire(a, &mut recus);
        recus.last().is_some_and(|r| r.0 == EtatItineraire::Pret)
    });
    let etats: Vec<EtatItineraire> = recus.iter().map(|r| r.0).collect();
    assert!(etats.contains(&EtatItineraire::Calcul), "{etats:?}");
    let points = &recus.last().unwrap().1;
    assert!(points.last().unwrap().distance(but) < 3.0, "l'itinéraire finit au but");
    // Rien de plus tant que l'itinéraire ne change pas.
    let n = recus.len();
    for _ in 0..20 {
        lire(&mut a, &mut recus);
    }
    assert_eq!(recus.len(), n);
}

#[test]
fn rafale_d_ordres_limitee() {
    use beta1_common::protocol::{Consigne, RaisonPerdu, ServerMessage};
    let (mut a, url, shared) = monde_en_ligne();
    let mut ws = client(&url);
    let p = unites(&mut a)[0].1.pos;
    // 60 ordres d'un coup : la rafale en laisse passer 20 (et quelques jetons revenus).
    for k in 0..60 {
        envoyer(&mut ws, vec![0], Consigne::Rejoindre { but: p.offset([k as f32, 0.0]) });
    }
    jusqu_a(&mut a, |_| shared.ordres_perdus() >= 35);
    let perdus = shared.ordres_perdus();
    assert!((35..=40).contains(&perdus), "{perdus} ordres perdus");
    // Le joueur l'apprend, sans un message par ordre perdu.
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_nonblocking(true).unwrap();
    }
    let debut = std::time::Instant::now();
    let mut dits = Vec::new();
    jusqu_a(&mut a, |_| {
        while let Ok(tungstenite::Message::Binary(b)) = ws.read() {
            if let Ok(ServerMessage::OrdrePerdu { raison }) = ServerMessage::decode(&b) {
                dits.push(raison);
            }
        }
        !dits.is_empty() && debut.elapsed().as_millis() > 500
    });
    assert!(dits.len() <= 2 && dits.iter().all(|r| *r == RaisonPerdu::Debit), "{dits:?}");
}

#[test]
fn client_en_retard_menage() {
    use beta1_common::protocol::{NiveauLiaison, ServerMessage};
    use tungstenite::Message;
    let (mut a, url, _shared) = monde_en_ligne();
    let mut ws = client(&url);
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_nonblocking(true).unwrap();
    }
    // Il lit : les échos du serveur reviennent (tungstenite y répond seul), rien ne lui est retiré.
    let (mut echos, mut niveaux) = (0, Vec::new());
    let mut lire = |echos: &mut u32| {
        while let Ok(m) = ws.read() {
            match m {
                Message::Ping(_) => *echos += 1,
                Message::Binary(b) => {
                    if let Ok(ServerMessage::Liaison { niveau }) = ServerMessage::decode(&b) {
                        niveaux.push(niveau);
                    }
                }
                _ => {}
            }
        }
        niveaux.last().copied()
    };
    jusqu_a(&mut a, |_| {
        lire(&mut echos);
        echos >= 3
    });
    // Il ne lit plus, comme un lien engorgé : le serveur le voit à l'écho qui ne revient pas.
    std::thread::sleep(std::time::Duration::from_millis(1600));
    jusqu_a(&mut a, |_| lire(&mut echos).is_some_and(|n| n >= NiveauLiaison::LointainRalenti));
}

/// Vraies tiles de Brest, un zombie par habitant : le groupe, sans armes, est perçu,
/// poursuivi, mordu, puis zombifié.
#[test]
fn groupe_de_brest_sans_armes_submerge() {
    use beta1_server::zombies::{Etat, Zombies};
    let Some(mut a) = monde_de_brest(1.0) else { return };
    desarmer(&mut a);
    let chasseurs = |a: &mut App| {
        let mut q = a.world_mut().query::<&Zombies>();
        q.iter(a.world()).map(|z| z.liste.iter().filter(|z| z.etat == Etat::Chasse).count()).sum::<usize>()
    };
    let (mut premier, mut chasse_max) = (None, 0);
    let debut = std::time::Instant::now();
    for s in 0..120 {
        app::avancer_de(&mut a, 20);
        chasse_max = chasse_max.max(chasseurs(&mut a));
        let mut q = a.world_mut().query::<&beta1_server::unites::Mordue>();
        if premier.is_none() && q.iter(a.world()).next().is_some() {
            premier = Some(s + 1);
        }
        if unites(&mut a).is_empty() {
            let ms = debut.elapsed().as_secs_f64() * 1000.0 / (20.0 * (s + 1) as f64);
            eprintln!(
                "Brest : première morsure à {premier:?} s, groupe perdu à {} s, {chasse_max} zombies en chasse au plus, \
                 {ms:.2} ms par tick",
                s + 1
            );
            return;
        }
    }
    panic!("groupe encore là après 120 s ({premier:?}, {chasse_max} en chasse)");
}

/// Poursuivi, un soldat en route court, plus vite que le plus rapide des zombies ; hors de danger, il marche.
#[test]
fn poursuivi_un_soldat_distance_les_zombies() {
    let mut a = monde_en_plaine(&plaine(), 1, None);
    app::avancer_de(&mut a, 40);
    desarmer(&mut a);
    for (u, m, _) in unites(&mut a) {
        donner(&mut a, u.numero, Ordre::Rejoindre { but: m.pos.offset([0.0, 300.0]) });
    }
    app::avancer_de(&mut a, DELAI_CHEMIN + 20);
    let allure = |a: &mut App| {
        let v = unites(a)[0].1.vitesse;
        v[0].hypot(v[1])
    };
    assert!((allure(&mut a) - 1.4).abs() < 0.1, "au calme, il marche : {}", allure(&mut a));
    // Le plus rapide des zombies (son identifiant le dit), derrière eux et tourné vers eux.
    let dernier = unites(&mut a).iter().map(|u| u.1.pos).min_by(|p, q| p.local[1].total_cmp(&q.local[1])).unwrap();
    poser_zombie_en(&mut a, 1023, dernier.offset([0.0, -8.0]), std::f32::consts::FRAC_PI_2);
    let ecart = |a: &mut App| {
        let z = position_zombie(a, 1023);
        unites(a).iter().map(|u| u.1.pos.distance(z)).fold(f32::MAX, f32::min)
    };
    app::avancer_de(&mut a, 40);
    assert_eq!(zombie(&mut a, 1023).unwrap().etat, beta1_server::zombies::Etat::Chasse);
    let avant = ecart(&mut a);
    assert!(allure(&mut a) > 4.0, "il court : {}", allure(&mut a));
    app::avancer_de(&mut a, 200);
    assert!(ecart(&mut a) > avant + 5.0, "en 10 s, de {avant} m à {} m", ecart(&mut a));
    sans_zombies(&mut a);
    app::avancer_de(&mut a, 40);
    assert!((allure(&mut a) - 1.4).abs() < 0.1, "hors de danger, il marche : {}", allure(&mut a));
}

/// Dans le contenu du jeu, qui court à pied court plus vite que tout zombie.
#[test]
fn a_pied_on_court_plus_vite_que_les_zombies() {
    let c = commun::base();
    let zombie = c.zombies().iter().map(|z| z.vitesse_course * (1.0 + z.ecart_vitesse)).fold(0.0, f32::max);
    let coureurs = c.unites().iter().filter(|t| t.vehicule.is_none() && t.vitesse_course > t.vitesse_marche);
    for t in coureurs {
        assert!(t.vitesse_course > zombie, "{} : {} m/s, un zombie {zombie}", t.id, t.vitesse_course);
    }
}

/// Pose un zombie dans la tile `T`, à `local`, de cap `cap`.
fn poser_zombie(a: &mut App, id: u32, local: [f32; 2], cap: f32) {
    poser_zombie_en(a, id, Pos { tile: T, local }, cap);
}

/// Pose un zombie à `p` (tile active), normalisée.
fn poser_zombie_en(a: &mut App, id: u32, p: Pos, cap: f32) {
    use beta1_server::zombies::{Zombie, Zombies};
    let Pos { tile, local } = p.normalized();
    let e = a.world().resource::<TilesActives>().0[&tile];
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    let k = beta1_server::tiles::terrain::case(local).unwrap();
    z.occupation[k] += 1;
    z.liste.push(Zombie::new(id, genre, local, cap));
}

/// Retire les armes de toutes les unités.
fn desarmer(a: &mut App) {
    let mut q = a.world_mut().query_filtered::<Entity, With<beta1_server::unites::Feu>>();
    let e: Vec<Entity> = q.iter(a.world()).collect();
    for x in e {
        a.world_mut().entity_mut(x).remove::<beta1_server::unites::Feu>();
    }
}

/// Retire tous les zombies des tiles actives.
fn sans_zombies(a: &mut App) {
    let mut q = a.world_mut().query::<&mut beta1_server::zombies::Zombies>();
    for mut z in q.iter_mut(a.world_mut()) {
        z.liste.clear();
        z.occupation.iter_mut().for_each(|o| *o = 0);
    }
    // Les tirs du déploiement ne s'entendent plus.
    a.world_mut().resource_mut::<beta1_server::zombies::chasse::Bruits>().0.clear();
}

/// Position d'un zombie, avec sa tile.
fn position_zombie(a: &mut App, id: u32) -> Pos {
    let mut q = a.world_mut().query::<(&TileActive, &beta1_server::zombies::Zombies)>();
    q.iter(a.world())
        .find_map(|(t, z)| z.liste.iter().find(|z| z.id == id).map(|z| Pos { tile: t.id, local: z.local }))
        .unwrap()
}

fn zombie(a: &mut App, id: u32) -> Option<beta1_server::zombies::Zombie> {
    let mut q = a.world_mut().query::<&beta1_server::zombies::Zombies>();
    q.iter(a.world()).flat_map(|z| z.liste.iter()).find(|z| z.id == id).cloned()
}

/// La tile d'essai a un cinquième de son sol bâti, une ville (A-01) : à 440 m, plus loin que la vue
/// en ville et moins qu'à découvert, un zombie tourné vers le groupe ne le voit pas ; à 360 m, si.
#[test]
fn en_ville_un_zombie_voit_moins_loin() {
    use beta1_server::zombies::Etat;
    let mut a = monde(1);
    sans_zombies(&mut a);
    desarmer(&mut a);
    let u0 = unites(&mut a)[0].1.pos;
    // Identifiants multiples de 20 : tous deux regardent au tick 60.
    for (id, d) in [(1000, 440.0), (1020, 360.0)] {
        poser_zombie(&mut a, id, [u0.local[0] + d, u0.local[1]], std::f32::consts::PI);
    }
    app::avancer_de(&mut a, 20);
    let etats = [1000, 1020].map(|id| zombie(&mut a, id).unwrap().etat);
    assert_eq!(etats, [Etat::Errance, Etat::Chasse]);
}

/// Loin de tout humain, un zombie ne fait qu'un pas par seconde ; dès qu'il en approche un, un par tick (A-01).
#[test]
fn un_humain_qui_approche_tire_un_zombie_de_sa_veille() {
    let mut a = monde(1);
    sans_zombies(&mut a);
    desarmer(&mut a);
    // Tourné vers l'est, il ne verra pas le groupe arriver dans son dos.
    poser_zombie_en(&mut a, 1000, Pos { tile: EST, local: [300.0, 100.0] }, 0.0);
    let pas = |a: &mut App| {
        let mut avant = position_zombie(a, 1000);
        let mut pas = Vec::new();
        for _ in 0..20 {
            app::avancer_de(a, 1);
            let ici = position_zombie(a, 1000);
            pas.push(avant.distance(ici));
            avant = ici;
        }
        pas.retain(|d| *d > 0.0);
        pas
    };
    let endormi = pas(&mut a);
    assert_eq!(endormi.len(), 1, "{endormi:?}");
    for (u, ..) in unites(&mut a) {
        pousser(&mut a, u.numero, [1250.0, 0.0]);
    }
    let eveille = pas(&mut a);
    assert_eq!(eveille.len(), 20, "{eveille:?}");
    let marche: f32 = eveille.iter().sum();
    assert!((marche - endormi[0]).abs() < 0.01, "aussi loin en une seconde : {marche} m, {} m", endormi[0]);
}

/// La nuit, ou dans le brouillard, un zombie ne voit plus que de près (A-11).
#[test]
fn la_nuit_et_le_brouillard_cachent_aux_zombies() {
    use beta1_common::protocol::MeteoLocale;
    use beta1_server::zombies::Etat;
    let etats = |prepare: &dyn Fn(&mut App), distances: [f32; 2]| {
        let mut a = monde(1);
        sans_zombies(&mut a);
        desarmer(&mut a);
        prepare(&mut a);
        let u0 = unites(&mut a)[0].1.pos;
        for (id, d) in [1000, 1020].into_iter().zip(distances) {
            poser_zombie(&mut a, id, [u0.local[0] + d, u0.local[1]], std::f32::consts::PI);
        }
        app::avancer_de(&mut a, 20);
        [1000, 1020].map(|id| zombie(&mut a, id).unwrap().etat)
    };
    let attendu = [Etat::Errance, Etat::Chasse];
    // De jour, il verrait à 400 m dans cette tile.
    assert_eq!(etats(&commun::minuit, [200.0, 40.0]), attendu, "nuit");
    let brouillard = MeteoLocale { humidite: 100, ..MeteoLocale::CALME };
    assert_eq!(etats(&|a| commun::meteo(a, brouillard), [200.0, 100.0]), attendu, "brouillard");
}

#[test]
fn zombie_voit_relaie_poursuit_mord_et_zombifie() {
    use beta1_server::unites::Mordue;
    use beta1_server::zombies::Etat;
    let mut a = monde(1);
    // Tiles d'essai : 42 habitants, des zombies errent déjà ; on les retire, et les armes aussi.
    sans_zombies(&mut a);
    desarmer(&mut a);
    assert_eq!(a.world().resource::<Tick>().0, 40);
    let u0 = unites(&mut a)[0].1.pos;
    assert_eq!(u0.tile, T);
    // Z1 à 30 m à l'est, tourné vers l'unité ; Z2 juste à côté, tourné à l'opposé.
    // Identifiants choisis : Z1 regarde au tick 60, aucun ne change de cap avant le tick 120.
    let z1 = [u0.local[0] + 30.0, u0.local[1]];
    poser_zombie(&mut a, 1000, z1, std::f32::consts::PI);
    poser_zombie(&mut a, 1001, [z1[0], z1[1] + 1.5], 0.0);
    app::avancer_de(&mut a, 19);
    assert_eq!(zombie(&mut a, 1000).unwrap().etat, Etat::Errance, "pas encore regardé");
    app::avancer_de(&mut a, 1);
    let (v1, v2) = (zombie(&mut a, 1000).unwrap(), zombie(&mut a, 1001).unwrap());
    assert_eq!((v1.etat, v1.alerte), (Etat::Chasse, 60), "vu au tick 60");
    // Il chasse l'unité la plus proche de lui.
    let plus_proche = unites(&mut a)
        .iter()
        .map(|u| u.1.pos)
        .min_by(|p, q| p.distance(Pos { tile: T, local: z1 }).total_cmp(&q.distance(Pos { tile: T, local: z1 })))
        .unwrap();
    assert_eq!(v1.but, plus_proche);
    // Z2 ne voyait pas (dos tourné, hors de l'odorat) : l'alerte lui est relayée, même but.
    assert_eq!((v2.etat, v2.alerte, v2.but), (Etat::Chasse, 60, v1.but));
    // Poursuite à environ 3 m/s : morsure en une dizaine de secondes.
    let mut mordue = None;
    for t in 0..400 {
        app::avancer_de(&mut a, 1);
        let mut q = a.world_mut().query::<(&Unite, &Mordue)>();
        if let Some((u, m)) = q.iter(a.world()).next() {
            mordue = Some((u.numero, m.depuis, m.au, t));
            break;
        }
    }
    let (numero, depuis, au, t) = mordue.expect("aucune morsure en 20 s");
    eprintln!("morsure de l'unité {numero} {:.1} s après le contact visuel", t as f32 / 20.0);
    assert_eq!(au - depuis, 200, "délai de zombification du zombie ordinaire : 10 s");
    let avant = unites(&mut a).len();
    let maintenant = a.world().resource::<Tick>().0;
    app::avancer_de(&mut a, au - maintenant - 1);
    assert!(unites(&mut a).iter().any(|u| u.0.numero == numero), "encore là jusqu'au tick de zombification");
    app::avancer_de(&mut a, 1);
    let apres = unites(&mut a);
    assert!(apres.len() < avant && apres.iter().all(|u| u.0.numero != numero));
    // Un nouveau zombie, en chasse, là où elle est tombée.
    let mut q = a.world_mut().query::<&beta1_server::zombies::Zombies>();
    let nouveaux = q.iter(a.world()).flat_map(|z| z.liste.iter()).filter(|z| z.id != 1000 && z.id != 1001).count();
    assert!(nouveaux >= 1);
}

/// L'alerte passe d'une tile à l'autre : un chasseur à 1 m du bord est de `T` la relaie à un
/// errant à 1 m de l'autre côté, dans `EST`.
#[test]
fn l_alerte_passe_d_une_tile_a_l_autre() {
    use beta1_server::zombies::{Etat, Zombies};
    let mut a = monde(1);
    sans_zombies(&mut a);
    desarmer(&mut a);
    let y = unites(&mut a)[0].1.pos.local[1];
    // Le chasseur regarde vers l'est, l'errant aussi : il tourne le dos au groupe, à 600 m.
    poser_zombie(&mut a, 1002, [499.0, y], 0.0);
    poser_zombie_en(&mut a, 1003, Pos { tile: EST, local: [-499.0, y] }, 0.0);
    let t = a.world().resource::<Tick>().0;
    let but = Pos { tile: EST, local: [0.0, y] };
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    let c = z.liste.iter_mut().find(|z| z.id == 1002).unwrap();
    (c.etat, c.alerte, c.but, c.fin) = (Etat::Chasse, t, but, t + 1200);
    app::avancer_de(&mut a, 2);
    let (c, v) = (zombie(&mut a, 1002).unwrap(), zombie(&mut a, 1003).unwrap());
    assert_eq!(position_zombie(&mut a, 1003).tile, EST);
    assert_eq!((v.etat, v.alerte, v.but), (Etat::Chasse, c.alerte, c.but), "alerte arrêtée à la frontière");
}

#[test]
fn le_groupe_abat_un_zombie_qui_charge() {
    use beta1_server::unites::Feu;
    use beta1_server::zombies::chasse::Abattus;
    let mut a = monde(1);
    sans_zombies(&mut a);
    // Les zombies des tiles d'essai ont déjà essuyé des tirs : on compte depuis ici.
    let abattus_avant = a.world().resource::<Abattus>().0;
    let corps_avant = a.world().resource::<beta1_server::corps::Corps>().total();
    let tires_avant: u64 = a.world_mut().query::<&Feu>().iter(a.world()).map(|f| f.total()).sum();
    let u0 = unites(&mut a)[0].1.pos;
    // À 60 m à l'est, tourné vers le groupe : il le voit au tick 60 et charge à 3 m/s.
    poser_zombie(&mut a, 1000, [u0.local[0] + 60.0, u0.local[1]], std::f32::consts::PI);
    app::avancer_de(&mut a, 400);
    assert!(zombie(&mut a, 1000).is_none(), "toujours debout après 20 s");
    assert_eq!(a.world().resource::<Abattus>().0 - abattus_avant, 1);
    // Il laisse un corps, entre le groupe et l'endroit d'où il est parti.
    let corps = a.world().resource::<beta1_server::corps::Corps>();
    assert_eq!(corps.total() - corps_avant, 1);
    let pres = (0..=6).any(|k| corps.en(Pos { local: [u0.local[0] + 10.0 * k as f32, u0.local[1]], ..u0 }) > 0);
    assert!(pres, "corps près de la ligne de charge");
    let mut q = a.world_mut().query::<(&Unite, &beta1_server::unites::Mordue)>();
    assert_eq!(q.iter(a.world()).count(), 0, "personne n'a été mordu");
    // Des coups tirés, décomptés des munitions.
    let mut q = a.world_mut().query::<&Feu>();
    let tires: u64 = q.iter(a.world()).map(|f| f.total()).sum();
    let restants: u64 = q.iter(a.world()).map(|f| f.munitions()).sum();
    assert!(tires > tires_avant);
    assert_eq!(tires + restants, 6 * 300 + 2 * 600);
    eprintln!("zombie abattu en {} coups", tires - tires_avant);
}

/// Tous cherchent leur cible à la fois, puis tirent chacun son tour : une balle qui va toucher un zombie suffit, les
/// autres en visent un autre.
#[test]
fn deux_balles_ne_partent_pas_pour_le_meme_zombie() {
    use beta1_server::unites::CoupsEnVol;
    let mut a = monde(1);
    sans_zombies(&mut a);
    let u0 = unites(&mut a)[0].1.pos;
    for k in 0..12 {
        poser_zombie_en(&mut a, 1000 + k, u0.offset([50.0 + 2.0 * k as f32, k as f32]), std::f32::consts::PI);
    }
    let mut touches = 0;
    for _ in 0..300 {
        app::avancer_de(&mut a, 1);
        let en_vol = &a.world().resource::<CoupsEnVol>().0;
        let mut cibles: Vec<(TileId, u32)> =
            en_vol.iter().filter(|c| c.touche && c.rayon <= 0.0 && !c.incendiaire).map(|c| c.cible).collect();
        let balles = cibles.len();
        cibles.sort_unstable_by_key(|&(t, id)| (t.ix, t.iy, id));
        cibles.dedup();
        assert_eq!(cibles.len(), balles, "deux balles pour le même zombie");
        touches += balles;
    }
    assert!(touches > 0, "personne n'a tiré");
}

/// Le groupe qui tire lève l'alerte « unité attaquée », une seule, sur son chef ; elle tombe
/// 30 s après le dernier coup.
#[test]
fn le_groupe_au_combat_leve_l_alerte_unite_attaquee() {
    use beta1_common::protocol::GenreAlerte;
    use beta1_server::alertes::{Alertes, COMBAT};
    let attaquees = |a: &App| {
        let l = &a.world().resource::<Alertes>().liste;
        l.iter().filter(|x| x.genre == GenreAlerte::Attaquee).map(|x| x.unite).collect::<Vec<_>>()
    };
    let mut a = monde(1);
    sans_zombies(&mut a);
    // Les tirs du déploiement sont oubliés.
    app::avancer_de(&mut a, COMBAT + 40);
    assert!(attaquees(&a).is_empty());
    let u = unites(&mut a);
    let chef = u.iter().min_by_key(|x| (x.0.rang, x.0.numero)).unwrap().0.numero;
    let u0 = u[0].1.pos;
    poser_zombie(&mut a, 1000, [u0.local[0] + 60.0, u0.local[1]], std::f32::consts::PI);
    app::avancer_de(&mut a, 400);
    assert!(zombie(&mut a, 1000).is_none(), "toujours debout après 20 s");
    assert_eq!(attaquees(&a), vec![chef]);
    app::avancer_de(&mut a, COMBAT + 20);
    assert!(attaquees(&a).is_empty(), "alerte encore là 30 s après le combat");
}

/// La nuit, qui n'a pas d'optique ne voit plus l'errant qu'un autre vise encore (A-11).
#[test]
fn la_nuit_sans_optique_on_ne_vise_que_de_pres() {
    use beta1_server::unites::Feu;
    // Seul armé, `numero` vise-t-il, en quatre secondes, un zombie qui erre à 65 m ?
    let vise = |numero: u32, nuit: bool| {
        let mut a = monde(1);
        sans_zombies(&mut a);
        let mut q = a.world_mut().query_filtered::<(Entity, &Unite), With<Feu>>();
        let autres: Vec<Entity> = q.iter(a.world()).filter(|(_, u)| u.numero != numero).map(|(e, _)| e).collect();
        for e in autres {
            a.world_mut().entity_mut(e).remove::<Feu>();
        }
        if nuit {
            commun::minuit(&mut a);
        }
        let u = unites(&mut a).into_iter().find(|(u, ..)| u.numero == numero).unwrap().1.pos;
        poser_zombie_en(&mut a, 1000, u.offset([65.0, 0.0]), 0.0);
        (0..80).any(|_| {
            app::avancer_de(&mut a, 1);
            a.world_mut().query::<&Feu>().iter(a.world()).any(|f| f.armes[0].cible.is_some_and(|(_, id)| id == 1000))
        })
    };
    // Le chef de groupe n'a pas d'optique de nuit, le fusilier si.
    assert!(vise(0, false) && vise(1, false), "de jour");
    assert!(!vise(0, true) && vise(1, true), "de nuit");
}

#[test]
fn on_ne_tire_pas_de_loin_sur_un_zombie_qui_erre() {
    use beta1_server::unites::Feu;
    let mut a = monde(1);
    sans_zombies(&mut a);
    let tires_avant: u64 = a.world_mut().query::<&Feu>().iter(a.world()).map(|f| f.total()).sum();
    let u0 = unites(&mut a)[0].1.pos;
    // À 150 m, dos tourné : il erre, au-delà de la portée sur les errants (80 m).
    poser_zombie(&mut a, 1000, [u0.local[0] + 150.0, u0.local[1]], 0.0);
    app::avancer_de(&mut a, 30);
    let mut q = a.world_mut().query::<&Feu>();
    assert_eq!(q.iter(a.world()).map(|f| f.total()).sum::<u64>(), tires_avant);
    assert!(zombie(&mut a, 1000).is_some());
}

#[test]
fn un_tir_attire_les_zombies_qui_l_entendent() {
    use beta1_server::zombies::Etat;
    use beta1_server::zombies::chasse::{Bruit, Bruits};
    let mut a = monde(1);
    sans_zombies(&mut a);
    // Sans armes : le seul bruit est celui de l'essai, pas un vrai tir sur le premier.
    desarmer(&mut a);
    let u0 = unites(&mut a)[0].1.pos;
    // Dos tourné : il ne voit pas le groupe, il l'entend (le second est hors de portée).
    poser_zombie_en(&mut a, 1000, u0.offset([300.0, 0.0]), 0.0);
    poser_zombie_en(&mut a, 1001, u0.offset([480.0, 20.0]), 0.0);
    let depart = |a: &mut App, id| u0.distance(position_zombie(a, id));
    let d0 = depart(&mut a, 1000);
    let t = a.world().resource::<beta1_server::app::Tick>().0;
    a.world_mut().resource_mut::<Bruits>().0.push(Bruit::new(u0, 350.0, t));
    app::avancer_de(&mut a, 120);
    // Le premier l'entend et court vers le tireur ; le second est trop loin.
    let z = zombie(&mut a, 1000).unwrap();
    assert_ne!(z.etat, Etat::Errance);
    assert!(depart(&mut a, 1000) < d0 - 10.0, "{} → {}", d0, depart(&mut a, 1000));
    assert_eq!(zombie(&mut a, 1001).unwrap().etat, Etat::Errance);
}

/// Bilan d'un combat du groupe armé du scénario sur les vraies tiles de Brest.
struct Bilan {
    /// Membres encore là à la fin.
    vivants: usize,
    /// Seconde où le dernier membre a été perdu.
    perdu_a: Option<u32>,
    abattus: u64,
    /// Zombies en chasse ou attirés à moins de 300 m du point de départ, à la fin.
    actifs_proches: usize,
}

/// Le groupe armé du scénario tient sa position à Brest pendant 300 s, sans ordre,
/// avec `densite` zombies par habitant (banc d'équilibrage du bruit des tirs).
fn combat_de_brest(densite: f32) -> Option<Bilan> {
    use beta1_server::unites::Feu;
    use beta1_server::zombies::chasse::Abattus;
    use beta1_server::zombies::{Etat, Zombies};
    let mut a = monde_de_brest(densite)?;
    let depart = unites(&mut a)[0].1.pos;
    let debut = std::time::Instant::now();
    let mut perdu_a = None;
    for s in 0..300 {
        app::avancer_de(&mut a, 20);
        if unites(&mut a).is_empty() {
            perdu_a = Some(s + 1);
            break;
        }
    }
    let ms = debut.elapsed().as_secs_f64() * 1000.0 / (20.0 * perdu_a.unwrap_or(300) as f64);
    let abattus = a.world().resource::<Abattus>().0;
    let mut q = a.world_mut().query::<&Feu>();
    let (tires, restants): (u64, u64) = q.iter(a.world()).fold((0, 0), |(t, r), f| (t + f.total(), r + f.munitions()));
    // Coups depuis le rechargement = total modulo le chargeur : chaque chargeur vidé a été rechargé.
    let catalogue = commun::base();
    let mut q = a.world_mut().query::<(&Unite, &Feu)>();
    for (u, f) in q.iter(a.world()) {
        let ty = catalogue.unite(u.genre).unwrap();
        for (d, e) in ty.armes.iter().zip(&f.armes) {
            let arme = catalogue.arme(d.arme).unwrap();
            assert_eq!(u64::from(e.tires), e.total % u64::from(arme.chargeur), "unité {}", u.numero);
        }
    }
    let mut q = a.world_mut().query::<(&TileActive, &Zombies)>();
    let actifs_proches = q
        .iter(a.world())
        .flat_map(|(t, z)| z.liste.iter().map(move |z| (t.id, z)))
        .filter(|(t, z)| z.etat != Etat::Errance && depart.distance(Pos { tile: *t, local: z.local }) < 300.0)
        .count();
    let vivants = unites(&mut a).len();
    eprintln!(
        "Brest, {densite} zombie par habitant, groupe armé : {vivants} sur 8 après {} s, {abattus} zombies abattus, \
         {tires} coups tirés (sans compter les morts), {restants} restants, {actifs_proches} zombies actifs à moins \
         de 300 m, {ms:.2} ms par tick",
        perdu_a.unwrap_or(300)
    );
    Some(Bilan { vivants, perdu_a, abattus, actifs_proches })
}

/// Densité d'une campagne (environ 50 zombies au km²) : le groupe tient, le bruit de
/// ses tirs attire les zombies à 500 m à la ronde, il les abat et dégage la zone (il
/// s'abrite parfois dans un bâtiment quand ils chargent en nombre).
#[test]
fn groupe_de_brest_arme_tient_a_la_densite_d_une_campagne() {
    let Some(b) = combat_de_brest(0.03) else { return };
    assert!(b.vivants >= 6, "{} sur 8 seulement", b.vivants);
    assert!(b.abattus >= 100, "{} abattus", b.abattus);
    assert!(b.actifs_proches <= 15, "{} zombies encore actifs", b.actifs_proches);
}

/// Centre-ville, un zombie par habitant : le bruit des tirs attire des milliers de
/// zombies. Le groupe se met à l'abri dans un bâtiment (réflexe, B-02) : les zombies n'y
/// entrent que par la porte, il tient deux fois plus longtemps qu'à découvert (54 s) et
/// en abat deux fois plus (559) ; il finit submergé quand ses munitions (environ
/// 3 000 coups) ne suffisent plus contre plus de 4 000 zombies : en ville, il faut aussi
/// des véhicules, des constructions et du ravitaillement.
#[test]
fn groupe_de_brest_arme_s_abrite_en_centre_ville() {
    let Some(b) = combat_de_brest(1.0) else { return };
    assert!(b.perdu_a.is_none_or(|s| s >= 90), "perdu à {:?} s", b.perdu_a);
    assert!(b.abattus >= 800, "{} abattus", b.abattus);
}

#[test]
fn le_client_recoit_les_unites_de_sa_vue() {
    use beta1_common::protocol::{ClientMessage, ServerMessage};
    let (mut a, url, _shared) = monde_en_ligne();
    let mut ws = client(&url);
    let u0 = unites(&mut a)[0].1.pos;
    ws.send(tungstenite::Message::Binary(ClientMessage::vue(u0, 500.0).encode().into())).unwrap();
    let debut = std::time::Instant::now();
    let mut recues = Vec::new();
    loop {
        assert!(debut.elapsed().as_secs() < 10, "aucune unité reçue");
        app::avancer_de(&mut a, 2);
        // Lecture non bloquante : le flux tourne pendant que la simulation avance.
        if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
            s.set_nonblocking(true).unwrap();
        }
        let Ok(tungstenite::Message::Binary(b)) = ws.read() else { continue };
        if let Ok(ServerMessage::Unites { unites, .. }) = ServerMessage::decode(&b) {
            unites.recevoir(&mut recues);
            if recues.is_empty() {
                continue;
            }
            assert_eq!(recues.len(), 8);
            assert!(recues.windows(2).all(|w| w[0].numero < w[1].numero));
            assert_eq!(recues[0].pos, u0);
            return;
        }
    }
}

fn mesurer(sans: bool, densites: std::ops::Range<u32>) {
    beta1_server::unites::course::SANS.store(sans, std::sync::atomic::Ordering::Relaxed);
    let bilans: Vec<String> = densites
        .map(|d| {
            let b = combat_de_brest(d as f32 / 1000.0).unwrap();
            format!("densité {d} : {} vivants, {} abattus, {} proches", b.vivants, b.abattus, b.actifs_proches)
        })
        .collect();
    panic!("MESURE sans course {sans} :\n{}", bilans.join("\n"));
}

#[test]
fn mesure_sans_course_a() {
    mesurer(true, 24..30);
}

#[test]
fn mesure_sans_course_b() {
    mesurer(true, 30..36);
}

#[test]
fn mesure_avec_course_a() {
    mesurer(false, 24..30);
}

#[test]
fn mesure_avec_course_b() {
    mesurer(false, 30..36);
}
