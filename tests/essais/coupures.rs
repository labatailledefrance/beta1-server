//! Coupures du réseau routier (A-07, B-05) : personnalisation partielle exacte sur un vrai graphe,
//! pont détruit par une bombe, cratère qui arrête les roues et pas les chenilles, arêtes
//! nouvellement coupées annoncées à la bascule, reprise d'un instantané pendant une application ;
//! remise en état (comblement, réparation de pont) et vue des coupures envoyée aux clients ; gravats
//! d'un bâtiment effondré (B-02) et construction en travers d'une chaussée.

use std::sync::Arc;

use bevy::prelude::*;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use crate::commun::{self, base};
use beta1_common::geo::TileId;
use beta1_common::graph::{RoadAttr, RoadGraph, Structure};
use beta1_common::protocol::{Consigne, ElementPose, GenreAlerte, PONT_DETRUIT, RefusChantier};
use beta1_common::rng::hash3;
use beta1_server::app::{self, Tick};
use beta1_server::catalogue::{Catalogue, IdItineraire};
use beta1_server::constructions::{Construction, PoseJugee};
use beta1_server::explosions::{Crateres, Tir};
use beta1_server::routes::classes::{INFINI, metrique};
use beta1_server::routes::coupures::{Cause, DELAI};
use beta1_server::routes::grille::depuis_absolue;
use beta1_server::routes::ponts::{Ponts, traversee};
use beta1_server::routes::vue::{PERIODE_VUE, VueCoupures};
use beta1_server::routes::{Coupures, EN_SERVICE, Reseau, ReseauModifie, Routes};
use beta1_server::tiles::terrain::{Obstacle, case};
use beta1_server::tiles::{Bloquer, Debloquer, Fermeture, PontsTombes, Publication, Rouverture};
use beta1_server::unites::OrdreJoueur;

fn classe(c: &Catalogue, id: &str) -> IdItineraire {
    c.id_itineraire(id).unwrap()
}

#[test]
fn couper_puis_rouvrir_un_vrai_graphe() {
    let Some(g) = commun::graphe_de_brest() else { return };
    let c = base();
    let r0 = Reseau::construire(g.clone(), c.itineraires());
    let (n, m) = (g.node_count() as u64, g.edge_count() as u64);
    let tous = (1u64 << c.itineraires().len()) - 1;
    let camion = classe(&c, "camion");
    // 300 arêtes coupées à tous, 300 aux camions seuls (une arête une fois).
    let mut changes: Vec<(u32, u64)> =
        (0..600u64).map(|p| ((hash3(3, p, 0) % m) as u32, if p < 300 { tous } else { 1 << camion.0 })).collect();
    changes.sort_unstable_by_key(|x| x.0);
    changes.dedup_by_key(|x| x.0);
    let mut r = r0.clone();
    let debut = std::time::Instant::now();
    let repris = r.couper(&changes);
    eprintln!(
        "{} nœuds, {} coupures : {repris} nœuds de la hiérarchie repris en {:.1} ms",
        n,
        changes.len(),
        debut.elapsed().as_secs_f64() * 1000.0
    );
    // Les chemins de la version coupée sont ceux de Dijkstra sur les poids coupés.
    let mut trouves = 0;
    for (k, cl) in c.itineraires().iter().enumerate() {
        let mut w = metrique(&g, cl);
        for &(e, masque) in &changes {
            if masque >> k & 1 == 1 {
                (w[2 * e as usize], w[2 * e as usize + 1]) = (INFINI, INFINI);
            }
        }
        for p in 0..100u64 {
            let (s, t) = ((hash3(4, p, 0) % n) as u32, (hash3(4, p, 1) % n) as u32);
            let ch = r.chemin(IdItineraire(k as u8), s, t);
            assert_eq!(ch.as_ref().map(|x| x.temps_ms), commun::dijkstra(&g, &w, s, t), "{} : {s} → {t}", cl.id);
            trouves += usize::from(ch.is_some());
        }
    }
    assert!(trouves > 50, "{trouves} chemins");
    // L'ancienne version n'a pas bougé ; rouvertes, les métriques sont celles d'origine, bit à bit.
    let rouvertes: Vec<(u32, u64)> = changes.iter().map(|&(e, _)| (e, 0)).collect();
    r.couper(&rouvertes);
    for k in 0..c.itineraires().len() {
        let k = IdItineraire(k as u8);
        assert!(r.metrique(k) == r0.metrique(k), "classe {k:?} rouverte");
    }
}

/// Deux chemins de 0 à 2 :
///
/// ```text
///         1 ── pont de 80 t ──┐
///        ╱                    ▼
///      0                      2      (le haut est le plus court)
///        ╲                    ▲
///         3 ──────────────────┘
/// ```
fn losange() -> RoadGraph {
    let route = RoadAttr { nature: 2, importance: 3, width_dm: 60, ..Default::default() };
    let noeuds: [[i64; 2]; 4] = [[0, 0], [1000, 300], [2000, 0], [1000, -900]];
    let aretes: [(u32, u32, Option<u32>); 4] = [(0, 1, None), (1, 2, Some(0)), (0, 3, None), (3, 2, None)];
    let pt = |n: u32| noeuds[n as usize].map(|v| v * 16);
    let longueur = |a: u32, b: u32| {
        let (p, q) = (noeuds[a as usize], noeuds[b as usize]);
        (((q[0] - p[0]) as f64).hypot((q[1] - p[1]) as f64) * 1000.0) as u32
    };
    RoadGraph {
        nodes: (0..4).map(pt).collect(),
        u: aretes.iter().map(|a| a.0).collect(),
        v: aretes.iter().map(|a| a.1).collect(),
        length_mm: aretes.iter().map(|a| longueur(a.0, a.1)).collect(),
        ids: (1..=4).collect(),
        first_rank: vec![0; 4],
        attrs: vec![route; 4],
        structure_of: aretes.iter().map(|a| a.2).collect(),
        structures: vec![Structure { bridge: Some(77), load_t: 80, width_dm: 0 }],
        geometry_start: (0..=4).map(|e| 2 * e).collect(),
        points: aretes.iter().flat_map(|a| [pt(a.0), pt(a.1)]).map(|p| p.map(|v| v as i32)).collect(),
        order: vec![3, 0, 1, 2],
    }
}

/// Des ponts, chacun d'une arête droite entre deux nœuds à elle : (pont de la BD TOPO, d'un bout, à l'autre), en m.
fn ponts_separes(ponts: &[(u64, [i64; 2], [i64; 2])]) -> RoadGraph {
    let n = ponts.len() as u32;
    let bouts: Vec<[i64; 2]> = ponts.iter().flat_map(|p| [p.1, p.2]).map(|p| p.map(|v| v * 16)).collect();
    RoadGraph {
        u: (0..n).map(|k| 2 * k).collect(),
        v: (0..n).map(|k| 2 * k + 1).collect(),
        length_mm: ponts.iter().map(|(_, a, b)| (a[0].abs_diff(b[0]) + a[1].abs_diff(b[1])) as u32 * 1000).collect(),
        ids: (1..=u64::from(n)).collect(),
        first_rank: vec![0; ponts.len()],
        attrs: vec![RoadAttr { nature: 2, importance: 3, width_dm: 60, ..Default::default() }; ponts.len()],
        structure_of: (0..n).map(Some).collect(),
        structures: ponts.iter().map(|p| Structure { bridge: Some(p.0), load_t: 80, width_dm: 0 }).collect(),
        geometry_start: (0..=n).map(|e| 2 * e).collect(),
        points: bouts.iter().map(|p| p.map(|v| v as i32)).collect(),
        order: (0..2 * n).collect(),
        nodes: bouts,
    }
}

/// Deux chaussées côte à côte, un tablier par sens, font une seule traversée, comme les morceaux d'un même pont ; un pont plus
/// loin, un autre à la suite et un autre en travers restent à part. La même, d'où qu'on parte (B-05).
#[test]
fn les_tabliers_d_un_ouvrage_font_une_traversee() {
    let g = ponts_separes(&[
        (10, [0, 0], [100, 0]),
        (11, [100, 15], [0, 15]),
        (12, [100, 0], [180, 0]),
        (12, [180, 0], [260, 0]),
        (13, [0, 80], [100, 80]),
        (14, [50, -40], [50, 60]),
    ]);
    let r = Reseau::construire(g, base().itineraires());
    let traversees: Vec<Vec<u32>> = (0..6).map(|e| traversee(&r, e)).collect();
    assert_eq!(traversees, [vec![0, 1], vec![0, 1], vec![2, 3], vec![2, 3], vec![4], vec![5]]);
}

/// Monde avec le losange pour réseau, en service.
fn monde_losange(threads: usize) -> App {
    let mut a = monde_avant_service(threads);
    app::avancer_de(&mut a, EN_SERVICE);
    assert!(a.world().resource::<Routes>().0.is_some());
    a
}

/// Le même, à son premier tick : le réseau n'est pas encore en service.
fn monde_avant_service(threads: usize) -> App {
    let d = commun::dossier();
    commun::publication(&d, &[&[TileId { ix: 145, iy: 6838 }]]);
    let compresser = |b: &[u8]| compress_to_vec(b, CompressionLevel::Fastest);
    std::fs::write(d.join("graphe.bin"), losange().encode(compresser).unwrap()).unwrap();
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    app::app(commun::monde(Some(p), vec![]), threads, false)
}

/// Tire l'arme `bombe` sur le point (x, y) du losange, qui y explose au tick suivant.
fn tirer(a: &mut App, bombe: &str, x: f64, y: f64, id: u64) {
    let b = a.world().resource::<Catalogue>().id_bombe(bombe).unwrap();
    let tick = a.world().resource::<Tick>().0 + 1;
    a.world_mut().write_message(Tir { pos: depuis_absolue(x, y), bombe: b, tick, id });
}

fn noeuds(a: &App, c: IdItineraire) -> Vec<u32> {
    let r = a.world().resource::<Routes>().0.clone().unwrap();
    r.chemin(c, 0, 2).map(|x| x.noeuds).unwrap_or_default()
}

#[test]
fn une_bombe_sur_le_pont_le_detruit_et_le_coupe_a_tous() {
    let mut a = monde_losange(1);
    let c = base();
    let classes = ["camion", "char", "pieton"].map(|id| classe(&c, id));
    for k in classes {
        assert_eq!(noeuds(&a, k), [0, 1, 2], "{k:?} : par le pont");
    }
    // Une AASM à 2 m du tablier.
    tirer(&mut a, "aasm-hammer", 1500.0, 152.0, 1);
    app::avancer_de(&mut a, 3);
    let ponts = a.world().resource::<Ponts>().clone();
    assert_eq!(ponts.0.get(&1).map(|t| (t.aretes.clone(), t.perte)), Some((vec![1], u8::MAX)), "{ponts:?}");
    assert_eq!(a.world().resource::<Coupures>().de(Cause::Pont(1)).len(), 1);
    // Le pont 77 de la BD TOPO est tombé : les tiles rendent à l'eau les cases sous son tablier.
    assert!(a.world().resource::<PontsTombes>().0.contains(&77));
    // Rien ne change avant la bascule, fixée DELAI ticks après le lancement.
    assert_eq!(noeuds(&a, classes[0]), [0, 1, 2]);
    app::avancer_de(&mut a, DELAI);
    for k in classes {
        assert_eq!(noeuds(&a, k), [0, 3, 2], "{k:?} : le pont est détruit");
    }
    assert!(a.world().resource::<Coupures>().appliquees().contains_key(&1));
    // Une alerte le dit à tous (D-04), deux minutes.
    app::avancer_de(&mut a, 20);
    assert!(commun::alertes(&a).contains(&(1, GenreAlerte::PontDetruit)));
    app::avancer_de(&mut a, 2400);
    assert!(!commun::alertes(&a).contains(&(1, GenreAlerte::PontDetruit)), "ce n'est plus une nouvelle");
}

#[test]
fn un_cratere_arrete_les_roues_pas_les_chenilles() {
    let mut a = monde_losange(1);
    let c = base();
    let (camion, char, pieton) = (classe(&c, "camion"), classe(&c, "char"), classe(&c, "pieton"));
    // Une AASM au milieu de la route 0 → 1, loin du pont : un cratère de 3,7 m sur 6 m de chaussée.
    tirer(&mut a, "aasm-hammer", 500.0, 150.0, 2);
    app::avancer_de(&mut a, 3 + DELAI);
    let crateres: Vec<_> = a.world().resource::<Crateres>().iter().copied().collect();
    assert_eq!(crateres.len(), 1);
    assert!((crateres[0].rayon - 3.7).abs() < 1e-6);
    assert!(a.world().resource::<Ponts>().0.is_empty(), "le pont est loin");
    assert_eq!(noeuds(&a, camion), [0, 3, 2], "les roues contournent");
    assert_eq!(noeuds(&a, char), [0, 1, 2], "le char passe");
    assert_eq!(noeuds(&a, pieton), [0, 1, 2], "à pied, on passe");
}

/// Avance jusqu'à la bascule qui coupe l'arête `arete` ; rend ce qu'elle annonce (le dernier
/// [`ReseauModifie`] : une bascule au plus par `DELAI` ticks).
fn jusqu_a_la_bascule(a: &mut App, arete: u32) -> Vec<(u32, u64)> {
    for _ in 0..2 * DELAI {
        app::avancer_de(a, 1);
        if a.world().resource::<Coupures>().appliquees().contains_key(&arete) {
            let messages = a.world().resource::<bevy::ecs::message::Messages<ReseauModifie>>();
            return messages.get_cursor().read(messages).last().map(|m| m.coupees.clone()).unwrap_or_default();
        }
    }
    panic!("l'arête {arete} n'est pas coupée");
}

/// La bascule n'annonce que ce qu'elle vient de couper, et pour les seules classes nouvellement
/// arrêtées : le cratère coupe la route 0 → 1 aux roues, la bombe sur le pont la coupe ensuite
/// aux chenilles et aux piétons aussi ; le pont détruit, lui, est annoncé à tous.
#[test]
fn la_bascule_annonce_les_aretes_nouvellement_coupees() {
    let mut a = monde_losange(1);
    let c = base();
    let bit = |id: &str| 1u64 << classe(&c, id).0;
    let (camion, char, pieton) = (bit("camion"), bit("char"), bit("pieton"));
    tirer(&mut a, "aasm-hammer", 500.0, 150.0, 2);
    let premiere = jusqu_a_la_bascule(&mut a, 0);
    assert_eq!(premiere.len(), 1, "{premiere:?}");
    let (arete, classes) = premiere[0];
    assert_eq!(arete, 0, "la route 0 → 1");
    assert!(classes & camion != 0 && classes & (char | pieton) == 0, "les roues seules : {classes:b}");
    tirer(&mut a, "aasm-hammer", 1500.0, 152.0, 3);
    let seconde = jusqu_a_la_bascule(&mut a, 1);
    assert_eq!(seconde.iter().map(|x| x.0).collect::<Vec<_>>(), [1], "le pont seul, pas la route déjà coupée");
    assert_eq!(seconde[0].1 & (camion | char | pieton), camion | char | pieton);
}

/// Un instantané pris pendant une application des coupures : la reprise la relance pour le même
/// tick et rejoue la même suite, avec les mêmes coupures, fossé en travers d'une route compris.
#[test]
fn reprise_pendant_une_application() {
    use beta1_server::tiles::Donnees;

    let scene = |threads: usize| {
        let mut a = monde_losange(threads);
        commun::hacher_a_chaque_tick(&mut a);
        tirer(&mut a, "aasm-hammer", 500.0, 150.0, 2);
        batie(&mut a, "fosse", 700.0, 210.0);
        app::avancer_de(&mut a, 40);
        tirer(&mut a, "aasm-hammer", 1500.0, 152.0, 3);
        app::avancer_de(&mut a, 5);
        a
    };
    let (a, mut b) = (scene(1), scene(8));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let r = commun::instantane(&mut b);
    let repris: Coupures = r.etat.valeur("routes.coupures").unwrap();
    assert!(repris.en_cours().is_some(), "une application en cours");
    let mut m = commun::monde(b.world().resource::<Donnees>().0.clone(), vec![]);
    m.reprise = Some(r);
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    commun::avancer_ensemble(&mut b, &mut c, 2 * DELAI);
    let camion = classe(&base(), "camion");
    assert_eq!(noeuds(&c, camion), [0, 3, 2]);
    assert_eq!(noeuds(&c, camion), noeuds(&b, camion));
    assert_eq!(c.world().resource::<Coupures>().appliquees(), b.world().resource::<Coupures>().appliquees());
}

/// Pose la construction ou la remise en état `id` en (x, y) du losange, déjà bâtie : ses
/// bâtisseurs, essayés ailleurs (`constructions.rs`), n'y changent rien.
fn batie(a: &mut App, id: &str, x: f64, y: f64) {
    let c = a.world().resource::<Catalogue>();
    let genre = c.id_construction(id).unwrap();
    let t = c.construction(genre).unwrap();
    let remise = Construction::nouvelle(1000, (genre, t), (depuis_absolue(x, y), 0, 0), true);
    a.world_mut().spawn(remise);
}

/// Tabliers (BD TOPO) des ponts touchés de la vue, que le client dessine tombés.
fn tabliers(a: &App) -> Vec<u64> {
    let v = &a.world().resource::<VueCoupures>().0;
    v.values().flat_map(|(_, t)| t.ponts.iter().flat_map(|p| p.tabliers.clone())).collect()
}

/// Cratères et ponts touchés de la vue des coupures, toutes tiles confondues.
fn vue(a: &App) -> (Vec<bool>, Vec<u8>) {
    let v = a.world().resource::<VueCoupures>().0.clone();
    let crateres = v.values().flat_map(|(_, t)| t.crateres.iter().map(|c| c.coupe)).collect();
    let ponts = v.values().flat_map(|(_, t)| t.ponts.iter().map(|p| p.etat)).collect();
    (crateres, ponts)
}

fn constructions(a: &mut App) -> usize {
    a.world_mut().query::<&Construction>().iter(a.world()).count()
}

/// Un comblement bâti sur le cratère le comble, disparaît, et la route se rouvre aux roues à
/// la bascule suivante ; la vue des coupures suit.
#[test]
fn un_comblement_bati_rouvre_la_route() {
    let mut a = monde_losange(1);
    let camion = classe(&base(), "camion");
    tirer(&mut a, "aasm-hammer", 500.0, 150.0, 2);
    app::avancer_de(&mut a, 3 + DELAI + PERIODE_VUE);
    assert_eq!(noeuds(&a, camion), [0, 3, 2]);
    assert_eq!(vue(&a), (vec![true], vec![]), "un cratère, qui coupe la route");
    batie(&mut a, "comblement", 502.0, 151.0);
    app::avancer_de(&mut a, 2);
    assert!(a.world().resource::<Crateres>().is_empty(), "comblé");
    assert_eq!(constructions(&mut a), 0, "le comblement a disparu");
    app::avancer_de(&mut a, DELAI + PERIODE_VUE);
    assert_eq!(noeuds(&a, camion), [0, 1, 2], "la route est rouverte");
    assert!(a.world().resource::<Coupures>().appliquees().is_empty());
    assert_eq!(vue(&a), (vec![], vec![]), "la tile reste dans la vue, vide");
}

/// Une réparation bâtie sur le tablier d'un pont détruit lui rend sa barre de vie : il se
/// rouvre à tous, roues comprises (le cratère de la bombe ne coupe pas le tablier).
#[test]
fn une_reparation_batie_rouvre_le_pont() {
    let mut a = monde_losange(1);
    let classes = ["camion", "char", "pieton"].map(|id| classe(&base(), id));
    tirer(&mut a, "aasm-hammer", 1500.0, 152.0, 1);
    app::avancer_de(&mut a, 3 + DELAI + PERIODE_VUE);
    assert_eq!(noeuds(&a, classes[0]), [0, 3, 2]);
    assert_eq!(vue(&a).1, [PONT_DETRUIT]);
    assert_eq!(tabliers(&a), [77]);
    batie(&mut a, "reparation-pont", 1500.0, 150.0);
    app::avancer_de(&mut a, 2);
    assert!(a.world().resource::<Ponts>().0.is_empty(), "réparé");
    assert!(a.world().resource::<PontsTombes>().0.is_empty(), "ses cases d'eau redeviennent praticables");
    app::avancer_de(&mut a, DELAI + PERIODE_VUE);
    for k in classes {
        assert_eq!(noeuds(&a, k), [0, 1, 2], "{k:?} : par le pont réparé");
    }
    // Le cratère de la bombe reste au sol, sous le tablier, sans rien couper.
    assert_eq!(vue(&a), (vec![false], vec![]));
    assert!(!commun::alertes(&a).contains(&(1, GenreAlerte::PontDetruit)), "réparé, plus d'alerte");
}

/// Pose d'un seul ordre ces remises en état, chacune en (x, y) du losange ; rend les refus.
fn poser(a: &mut App, remises: &[(&str, f64, f64)]) -> Vec<(u16, RefusChantier)> {
    let c = a.world().resource::<Catalogue>();
    let element = |&(id, x, y): &(&str, f64, f64)| {
        let construction = c.id_construction(id).unwrap().0;
        ElementPose { construction, pos: depuis_absolue(x, y), cap: 0, niveau: 0 }
    };
    let elements: Vec<ElementPose> = remises.iter().map(element).collect();
    let zone = beta1_common::protocol::ZonePose::de(&elements).unwrap();
    let consigne = Consigne::Construire { elements, zone, jeton: 4 };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: Vec::new(), consigne });
    app::avancer_de(a, 1);
    let messages = a.world().resource::<bevy::ecs::message::Messages<PoseJugee>>();
    let jugees: Vec<PoseJugee> = messages.get_cursor().read(messages).cloned().collect();
    assert_eq!(jugees.len(), 1);
    jugees[0].refus.clone()
}

/// Une remise en état posée sur rien à remettre en état est refusée (`Rien`) : comblement sans
/// cratère, réparation sur un pont intact.
#[test]
fn une_remise_sur_rien_est_refusee() {
    let mut a = monde_losange(1);
    let refus = poser(&mut a, &[("comblement", 500.0, 150.0), ("reparation-pont", 1500.0, 150.0)]);
    assert_eq!(refus, [(0, RefusChantier::Rien), (1, RefusChantier::Rien)]);
    assert_eq!(constructions(&mut a), 0);
}

/// Une réparation se pose sur le tablier d'un pont détruit, au-dessus de l'eau : au sol, elle n'a
/// besoin de rien dessous.
#[test]
fn une_reparation_se_pose_sur_un_pont_detruit() {
    let mut a = monde_losange(1);
    tirer(&mut a, "aasm-hammer", 1500.0, 152.0, 1);
    app::avancer_de(&mut a, 3);
    let refus = poser(&mut a, &[("reparation-pont", 1500.0, 150.0)]);
    assert!(refus.is_empty(), "{refus:?}");
    assert_eq!(constructions(&mut a), 1);
}

/// Gravats sur la case de (x, y) du losange.
fn gravats(x: f64, y: f64) -> Bloquer {
    let p = depuis_absolue(x, y);
    let obstacle = Obstacle { vue: false, hauteur: 150, cout: 10, allure: 0, porte: false };
    Bloquer { tile: p.tile, cases: vec![case(p.local).unwrap() as u32], par: Fermeture::Gravats(obstacle) }
}

/// Des gravats sur l'axe d'une route la coupent à tous, à pied compris ; à côté, ils laissent
/// passer ; dégagés, elle se rouvre.
#[test]
fn des_gravats_coupent_la_route_a_tous() {
    let mut a = monde_losange(1);
    let classes = ["camion", "char", "pieton"].map(|id| classe(&base(), id));
    // À 6 m de l'axe de la route 0 → 1.
    a.world_mut().write_message(gravats(499.0, 156.0));
    app::avancer_de(&mut a, 3 + DELAI);
    assert!(a.world().resource::<Coupures>().appliquees().is_empty());
    let sur_l_axe = gravats(499.0, 149.7);
    a.world_mut().write_message(sur_l_axe.clone());
    app::avancer_de(&mut a, 3 + DELAI);
    for k in classes {
        assert_eq!(noeuds(&a, k), [0, 3, 2], "{k:?} : la route est ensevelie");
    }
    let Bloquer { tile, cases, .. } = sur_l_axe;
    a.world_mut().write_message(Debloquer { tile, cases, de: Rouverture::Gravats });
    app::avancer_de(&mut a, 3 + DELAI);
    for k in classes {
        assert_eq!(noeuds(&a, k), [0, 1, 2], "{k:?} : la route est dégagée");
    }
}

/// Tombés avant la mise en service du réseau, ils la coupent quand elle vient.
#[test]
fn des_gravats_d_avant_le_reseau_le_coupent_a_sa_mise_en_service() {
    let mut a = monde_avant_service(1);
    a.world_mut().write_message(gravats(499.0, 149.7));
    app::avancer_de(&mut a, EN_SERVICE + 3 + DELAI);
    assert_eq!(noeuds(&a, classe(&base(), "pieton")), [0, 3, 2]);
}

/// Un fossé creusé en travers d'une route la coupe à tous, chenilles comprises ; détruit, elle se rouvre.
/// Un filet, qu'on franchit, la laisse ouverte, et un point de contrôle aussi : c'est une porte.
#[test]
fn une_construction_en_travers_coupe_la_route_a_tous() {
    let mut a = monde_losange(1);
    let classes = ["camion", "char", "pieton"].map(|id| classe(&base(), id));
    batie(&mut a, "filet-de-camouflage", 700.0, 210.0);
    batie(&mut a, "point-de-controle", 500.0, 150.0);
    app::avancer_de(&mut a, 3 + DELAI);
    assert!(a.world().resource::<Coupures>().appliquees().is_empty(), "on passe sous un filet, et par une porte");
    batie(&mut a, "fosse", 300.0, 90.0);
    app::avancer_de(&mut a, 3 + DELAI);
    for k in classes {
        assert_eq!(noeuds(&a, k), [0, 3, 2], "{k:?} : le fossé coupe la route");
    }
    let fosse = a.world().resource::<Catalogue>().id_construction("fosse").unwrap();
    let mut q = a.world_mut().query::<&mut Construction>();
    q.iter_mut(a.world_mut()).filter(|c| c.genre == fosse).for_each(|mut c| c.vie = 0.0);
    app::avancer_de(&mut a, 25 + DELAI);
    assert_eq!(constructions(&mut a), 2, "le filet et la porte");
    for k in classes {
        assert_eq!(noeuds(&a, k), [0, 1, 2], "{k:?} : la route est rouverte");
    }
}

/// Bâti par le scénario avant la mise en service du réseau, un mur la coupe quand elle vient.
#[test]
fn une_construction_d_avant_le_reseau_le_coupe_a_sa_mise_en_service() {
    let mut a = monde_avant_service(1);
    batie(&mut a, "bremer", 500.0, 150.0);
    app::avancer_de(&mut a, EN_SERVICE + 3 + DELAI);
    assert_eq!(noeuds(&a, classe(&base(), "char")), [0, 3, 2]);
}
