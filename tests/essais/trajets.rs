//! Un trajet et les coupures du réseau (B-05) : coupé pendant son calcul, il est refait avant de servir ; coupé en route,
//! l'unité prend le détour ; coupé pour d'autres seulement, il ne change pas.

use std::sync::Arc;

use bevy::prelude::*;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::graph::{RoadAttr, RoadGraph};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::routes::EN_SERVICE;
use beta1_server::routes::coupures::{Cause, Coupures, DELAI};
use beta1_server::routes::grille::absolue;
use beta1_server::tiles::{DELAI_ACTIVATION, Publication};
use beta1_server::unites::trajet::{DELAI_CHEMIN, Planifications, Trajet};
use beta1_server::unites::{Mobile, OrdreJoueur, Unite};

/// Tile de départ ; la route file vers l'est, à travers les trois suivantes.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le Griffon, seule unité du monde.
const GRIFFON: u32 = 0;
/// L'arête coupée.
const COUPEE: u32 = 1;

/// À `x` m à l'est et `y` m au nord du centre de [`T`].
fn au(x: f32, y: f32) -> Pos {
    Pos { tile: T, local: [0.0; 2] }.offset([x, y])
}

/// Là où il va, à 3,5 km.
fn but() -> Pos {
    au(3250.0, 5.0)
}

/// Une route droite en trois arêtes, et un détour par le nord de celle du milieu :
///
/// ```text
///                  4
///               3 ╱ ╲ 4
///      0 ─────── 1 ── 2 ─────── 3
///           0       1      2
/// ```
fn graphe() -> RoadGraph {
    let noeuds = [au(-300.0, 0.0), au(1000.0, 0.0), au(2000.0, 0.0), au(3300.0, 0.0), au(1500.0, 400.0)];
    let aretes = [(0, 1), (1, 2), (2, 3), (1, 4), (4, 2)];
    let pt = |n: u32| absolue(noeuds[n as usize]).map(|v| (v * 16.0) as i64);
    let longueur = |&(a, b): &(u32, u32)| (noeuds[a as usize].distance(noeuds[b as usize]) * 1000.0) as u32;
    let m = aretes.len();
    RoadGraph {
        nodes: (0..5).map(pt).collect(),
        u: aretes.iter().map(|a| a.0).collect(),
        v: aretes.iter().map(|a| a.1).collect(),
        length_mm: aretes.iter().map(longueur).collect(),
        ids: (1..=m as u64).collect(),
        first_rank: vec![0; m],
        attrs: vec![RoadAttr { nature: 2, importance: 3, width_dm: 60, ..Default::default() }; m],
        structure_of: vec![None; m],
        structures: vec![],
        geometry_start: (0..=m as u32).map(|e| 2 * e).collect(),
        points: aretes.iter().flat_map(|a| [pt(a.0), pt(a.1)]).map(|p| p.map(|v| v as i32)).collect(),
        order: vec![1, 3, 4, 2, 0],
    }
}

/// Une plaine de quatre tiles sans zombie, sa route en service, et un Griffon à son bout ouest.
fn monde() -> App {
    let d = commun::dossier();
    let tiles: Vec<TileId> = (0..4).map(|k| TileId { ix: T.ix + k, iy: T.iy }).collect();
    commun::publication_de(&d, &[&tiles], |t| commun::tile_foret(t, 0));
    let compresser = |b: &[u8]| compress_to_vec(b, CompressionLevel::Fastest);
    std::fs::write(d.join("graphe.bin"), graphe().encode(compresser).unwrap()).unwrap();
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let c = commun::avec_scenario(
        "essai-trajets",
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 149], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146250.0
y = 6837505.0
membres = ["griffon-vtt"]
"#,
    );
    let mut a = app::app(Monde::new(c, Some(p), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, EN_SERVICE + 1);
    a
}

/// Le bit de la classe d'itinéraire `id`.
fn classe(a: &App, id: &str) -> u64 {
    1 << a.world().resource::<Catalogue>().id_itineraire(id).unwrap().0
}

/// Coupe l'arête du milieu à ces classes ; le réseau bascule [`DELAI`] après.
fn couper(a: &mut App, cause: u64, classes: u64) {
    a.world_mut().resource_mut::<Coupures>().poser(Cause::Cratere(cause), vec![(COUPEE, classes)]);
}

fn partir(a: &mut App) {
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![GRIFFON],
        consigne: Consigne::Rejoindre { but: but() },
    });
}

/// Le Griffon : où il est, et son trajet.
fn griffon(a: &mut App) -> (Pos, Trajet) {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Trajet)>();
    q.iter(a.world()).find(|x| x.0.numero == GRIFFON).map(|(_, m, t)| (m.pos, t.clone())).unwrap()
}

/// Arêtes qu'il emprunte, dans l'ordre.
fn aretes(t: &Trajet) -> Vec<u32> {
    t.arcs.iter().map(|a| a / 2).collect()
}

/// Tick où le calcul en cours rend son résultat.
fn pret_au(a: &App) -> Option<u64> {
    a.world().resource::<Planifications>().en_cours().first().map(|x| x.2)
}

/// Son prochain trajet, après celui de cette `version`, attendu `delai` ticks de plus qu'un calcul : celui-ci relit d'abord
/// le terrain du but, dont la tile s'est endormie faute d'unité.
fn prochain(a: &mut App, version: u32, delai: u64) -> Trajet {
    for _ in 0..delai + DELAI_ACTIVATION + DELAI_CHEMIN + 5 {
        app::avancer_de(a, 1);
        let (_, t) = griffon(a);
        if t.version != version {
            return t;
        }
    }
    panic!("toujours le trajet {version}");
}

#[test]
fn coupe_pendant_son_calcul_un_trajet_est_refait() {
    let mut a = monde();
    let bascule = |a: &App| a.world().resource::<Coupures>().appliquees().contains_key(&COUPEE);
    // L'ordre part assez tard pour que la bascule tombe pendant le calcul, plus court qu'elle : il relit d'abord le terrain
    // du but, dont la tile s'est endormie faute d'unité.
    couper(&mut a, 1, u64::MAX);
    app::avancer_de(&mut a, DELAI - DELAI_ACTIVATION - DELAI_CHEMIN / 2);
    partir(&mut a);
    for _ in 0..DELAI_ACTIVATION + 5 {
        if pret_au(&a).is_none() {
            app::avancer_de(&mut a, 1);
        }
    }
    let premier = pret_au(&a).expect("un calcul en cours");
    assert!(!bascule(&a), "le calcul part sur le réseau d'avant");
    while !bascule(&a) && a.world().resource::<Tick>().0 + 1 < premier {
        app::avancer_de(&mut a, 1);
    }
    assert!(bascule(&a), "le réseau a basculé");
    assert_eq!(pret_au(&a), Some(premier), "avant la fin du calcul");
    while a.world().resource::<Tick>().0 < premier {
        app::avancer_de(&mut a, 1);
    }
    // Il passait par l'arête coupée : il ne sert pas, un autre est calculé.
    let (_, t) = griffon(&mut a);
    assert!(t.pour.is_none() && t.arcs.is_empty());
    let t = prochain(&mut a, t.version, 0);
    assert!(t.pour.is_some() && !t.echec);
    assert_eq!(aretes(&t), [0, 3, 4, 2], "par le détour");
}

#[test]
fn coupe_en_route_il_prend_le_detour() {
    let mut a = monde();
    partir(&mut a);
    app::avancer_de(&mut a, DELAI_CHEMIN + 3);
    let (depart, t) = griffon(&mut a);
    assert_eq!(aretes(&t), [0, 1, 2], "tout droit");
    app::avancer_de(&mut a, secondes(15));
    assert!(griffon(&mut a).0.distance(depart) > 50.0, "il roule");
    // Coupée aux chars seulement : son trajet n'est pas touché.
    let version = griffon(&mut a).1.version;
    let chars = classe(&a, "char");
    couper(&mut a, 1, chars);
    app::avancer_de(&mut a, DELAI + 5);
    assert!(a.world().resource::<Coupures>().appliquees().contains_key(&COUPEE));
    let (_, t) = griffon(&mut a);
    assert_eq!((t.version, t.pour.is_some(), pret_au(&a)), (version, true, None));
    // Coupée à tous : il refait son trajet, et arrive.
    couper(&mut a, 2, u64::MAX);
    let t = prochain(&mut a, version, DELAI);
    assert_eq!(aretes(&t), [0, 3, 4, 2], "par le détour");
    let mut nord = 0.0f32;
    for _ in 0..600 {
        app::avancer_de(&mut a, 20);
        let (ou, _) = griffon(&mut a);
        nord = nord.max(au(0.0, 0.0).vector_to(ou)[1]);
        if ou.distance(but()) < 5.0 {
            assert!(nord > 350.0, "il est passé à {nord} m au nord");
            return;
        }
    }
    panic!("il n'arrive pas : {:?}", griffon(&mut a).0);
}
