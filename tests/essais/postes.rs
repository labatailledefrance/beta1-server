//! Tour de guet (CONSTRUCTIONS.md) : des unités à pied y montent jusqu'à ses places, les autres attendent au pied ; elles
//! tirent par-dessus un mur qui arrête la vue au sol ; les zombies les voient et frappent la tour sans pouvoir les mordre,
//! jusqu'à ce qu'elle tombe ; un autre ordre que tenir les en fait descendre.

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::Construction;
use beta1_server::tiles::TilesActives;
use beta1_server::tiles::terrain::case;
use beta1_server::unites::{Feu, Mobile, Mordue, Ordre, OrdreJoueur, Postee, Unite};
use beta1_server::zombies::{Etat, Zombie, Zombies};

/// Tile de l'essai.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Centre de la tour.
const TOUR: Pos = Pos { tile: T, local: [0.0, 100.0] };
/// Fusiliers du groupe : un de plus que la tour n'a de places.
const FUSILIERS: usize = 5;

/// Cinq fusiliers à 20 m à l'ouest d'une tour de guet ; à 12 m à l'est, un mur de béton de 30 m du sud au nord, plus haut
/// que l'œil et que la plateforme ; aucun zombie.
fn catalogue() -> Catalogue {
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146480.0
y = 6837600.0
membres = ["fusilier", "fusilier", "fusilier", "fusilier", "fusilier"]
[[scenario.constructions]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
type = "tour-de-guet"
"#,
    );
    for k in 0..16 {
        let y = 6_837_585.0 + 1.9 * f64::from(k);
        s.push_str(&format!(
            "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146512.0\ny = {y:.1}\ntype = \"bremer\"\ncap = 0.0\n"
        ));
    }
    commun::avec_scenario("essai-postes", &s)
}

fn monde(threads: usize) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let mut a = app::app(Monde::new(catalogue(), Some(p), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Le même, les fusiliers envoyés à la tour : quatre y sont, le dernier attend.
fn postes(threads: usize) -> App {
    let mut a = monde(threads);
    let (tour, tous) = (tour(&mut a).numero, fusiliers(&mut a));
    ordonner(&mut a, &tous, Consigne::Poster { construction: tour });
    jusqu_a(&mut a, 1200, "quatre là-haut", |a| en_haut(a).len() == 4);
    app::avancer_de(&mut a, 200);
    a
}

fn ordonner(a: &mut App, unites: &[u32], consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: unites.to_vec(), consigne });
}

/// Avance jusqu'à ce que `f` soit vrai, `max` ticks au plus.
fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais, en {max} ticks");
}

/// La tour de guet.
fn tour(a: &mut App) -> Construction {
    let genre = a.world().resource::<Catalogue>().id_construction("tour-de-guet").unwrap();
    let mut q = a.world_mut().query::<&Construction>();
    q.iter(a.world()).find(|c| c.genre == genre).cloned().expect("une tour")
}

/// Numéros des fusiliers, croissants.
fn fusiliers(a: &mut App) -> Vec<u32> {
    let mut v: Vec<u32> = a.world_mut().query::<&Unite>().iter(a.world()).map(|u| u.numero).collect();
    v.sort_unstable();
    assert_eq!(v.len(), FUSILIERS);
    v
}

/// Celles qui sont là-haut, par numéro : où elles sont, et leur place.
fn en_haut(a: &mut App) -> Vec<(u32, Pos, u16)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Postee)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, m, p)| (u.numero, m.pos, p.place)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn mobile(a: &mut App, numero: u32) -> Mobile {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).find(|(u, _)| u.numero == numero).map(|(_, m)| *m).expect("une unité au sol")
}

fn ordre(a: &mut App, numero: u32) -> Ordre {
    let mut q = a.world_mut().query::<(&Unite, &Ordre)>();
    q.iter(a.world()).find(|(u, _)| u.numero == numero).map(|(_, o)| *o).expect("une unité")
}

/// Coups tirés, par numéro croissant.
fn coups(a: &mut App) -> Vec<u64> {
    let mut v: Vec<(u32, u64)> =
        a.world_mut().query::<(&Unite, &Feu)>().iter(a.world()).map(|(u, f)| (u.numero, f.total())).collect();
    v.sort_unstable();
    v.into_iter().map(|x| x.1).collect()
}

fn mordues(a: &mut App) -> usize {
    a.world_mut().query_filtered::<&Unite, With<Mordue>>().iter(a.world()).count()
}

fn desarmer(a: &mut App) {
    let e: Vec<Entity> = a.world_mut().query_filtered::<Entity, With<Feu>>().iter(a.world()).collect();
    for x in e {
        a.world_mut().entity_mut(x).remove::<Feu>();
    }
}

/// Pose un zombie à `p`, tourné vers `cap`.
fn poser_zombie(a: &mut App, id: u32, p: Pos, cap: f32) {
    let Pos { tile, local } = p.normalized();
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&tile];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    z.occupation[case(local).unwrap()] += 1;
    z.liste.push(Zombie::new(id, genre, local, cap));
}

fn zombies(a: &mut App) -> Vec<Zombie> {
    a.world_mut().query::<&Zombies>().iter(a.world()).flat_map(|z| z.liste.clone()).collect()
}

#[test]
fn quatre_y_montent_le_dernier_attend_sa_place() {
    let mut a = postes(1);
    let (tour, tous) = (tour(&mut a).numero, fusiliers(&mut a));
    let haut = en_haut(&mut a);
    let mut places: Vec<u16> = haut.iter().map(|x| x.2).collect();
    places.sort_unstable();
    assert_eq!(places, [0, 1, 2, 3]);
    for (k, x) in haut.iter().enumerate() {
        assert!(x.1.distance(TOUR) < 1.0, "sur la plateforme : {x:?}");
        assert!(haut[..k].iter().all(|y| x.1.distance(y.1) > 1.0), "l'un sur l'autre : {haut:?}");
    }
    let dernier = *tous.iter().find(|n| !haut.iter().any(|x| x.0 == **n)).unwrap();
    assert!((2.0..8.0).contains(&mobile(&mut a, dernier).pos.distance(TOUR)), "au pied");
    // Tenir, c'est y rester.
    let (premier, deuxieme) = (haut[0].0, haut[1].0);
    ordonner(&mut a, &[premier], Consigne::Tenir);
    app::avancer_de(&mut a, 100);
    assert_eq!(en_haut(&mut a), haut);
    // Un autre ordre l'en fait descendre, et le dernier prend sa place.
    let but = Pos { tile: T, local: [-40.0, 60.0] };
    ordonner(&mut a, &[deuxieme], Consigne::Rejoindre { but });
    app::avancer_de(&mut a, 5);
    let apres: Vec<u32> = en_haut(&mut a).iter().map(|x| x.0).collect();
    assert!(!apres.contains(&deuxieme) && apres.contains(&dernier), "{apres:?}");
    jusqu_a(&mut a, 1200, "parti", |a| mobile(a, deuxieme).pos.distance(but) < 3.0);
    assert!(matches!(ordre(&mut a, dernier), Ordre::Poster { construction, .. } if construction == tour));
}

#[test]
fn on_tire_par_dessus_le_mur() {
    let mut a = postes(1);
    let haut: Vec<u32> = en_haut(&mut a).iter().map(|x| x.0).collect();
    assert!(coups(&mut a).iter().all(|n| *n == 0));
    // À 70 m, derrière le mur, dos tourné.
    poser_zombie(&mut a, 1000, TOUR.offset([70.0, 0.0]), 0.0);
    jusqu_a(&mut a, 1200, "abattu", |a| zombies(a).is_empty());
    let coups = coups(&mut a);
    for (n, c) in fusiliers(&mut a).into_iter().zip(&coups) {
        assert!(haut.contains(&n) || *c == 0, "du sol, à travers le mur : {coups:?}");
    }
    assert!(coups.iter().sum::<u64>() > 0);
}

#[test]
fn les_zombies_s_en_prennent_a_la_tour() {
    let mut a = postes(1);
    desarmer(&mut a);
    // Celui d'en bas s'en va, hors de vue derrière la tour et loin.
    let tous = fusiliers(&mut a);
    let haut = en_haut(&mut a);
    let dernier = *tous.iter().find(|n| !haut.iter().any(|x| x.0 == **n)).unwrap();
    let mut q = a.world_mut().query::<(Entity, &Unite)>();
    let e = q.iter(a.world()).find(|(_, u)| u.numero == dernier).unwrap().0;
    a.world_mut().entity_mut(e).despawn();
    // Au nord, face à la tour : il voit ceux qui y sont, et la charge.
    poser_zombie(&mut a, 1000, TOUR.offset([0.0, 60.0]), -std::f32::consts::FRAC_PI_2);
    jusqu_a(&mut a, 100, "vus", |a| zombies(a)[0].etat == Etat::Chasse);
    assert!(zombies(&mut a)[0].but.distance(TOUR) < 0.1, "il vise la tour");
    for k in 0..8 {
        poser_zombie(&mut a, 1001 + k, TOUR.offset([k as f32 - 4.0, 4.0]), -std::f32::consts::FRAC_PI_2);
    }
    jusqu_a(&mut a, 1200, "la tour entamée", |a| tour(a).vie < 0.99);
    // Même au contact, personne n'est mordu là-haut.
    poser_zombie(&mut a, 2000, haut[0].1, 0.0);
    app::avancer_de(&mut a, 60);
    assert_eq!((mordues(&mut a), en_haut(&mut a).len()), (0, 4));
    // Elle tombe : ils sont au sol, sans ordre, et à portée.
    a.world_mut().query::<&mut Construction>().iter_mut(a.world_mut()).for_each(|mut c| {
        if c.pos.distance(TOUR) < 0.5 {
            c.vie = 0.0;
        }
    });
    app::avancer_de(&mut a, 2);
    assert!(en_haut(&mut a).is_empty());
    assert_eq!(ordre(&mut a, haut[0].0), Ordre::Tenir);
    jusqu_a(&mut a, 600, "mordus", |a| mordues(a) > 0);
}

/// Même hash à 1 et 8 threads ; repris là-haut, le monde continue à l'identique.
#[test]
fn reprise_en_haut_de_la_tour() {
    let scene = |threads: usize| {
        let mut a = postes(threads);
        commun::hacher_a_chaque_tick(&mut a);
        app::avancer_de(&mut a, 40);
        a
    };
    let (a, mut b) = (scene(1), scene(8));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let mut m = Monde::new(catalogue(), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut b));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    let haut = en_haut(&mut c);
    assert_eq!(haut.len(), 4);
    let but = Pos { tile: T, local: [-40.0, 60.0] };
    for x in [&mut b, &mut c] {
        ordonner(x, &[haut[0].0], Consigne::Rejoindre { but });
    }
    commun::avancer_ensemble(&mut b, &mut c, 200);
    assert_eq!(en_haut(&mut c).len(), 4, "le dernier a pris la place");
}
