//! Entretien des aéronefs (LOCATIONS, bases aériennes) : le potentiel baisse en vol ; à bout, un aéronef posé ne rejoint
//! plus qu'une base ou un pont, où il se refait avec les pièces du dépôt ; avarié par une explosion ou par le feu, de même
//! (G-05) ; déterminisme et reprise.

mod commun;

use bevy::prelude::*;

use beta1_common::catalogue::Entretien;
use beta1_common::geo::{Pos, TileId};
use beta1_common::nucleaire::PSI;
use beta1_common::protocol::{Consigne, GenreAction, GenreAlerte, PhaseVol};
use beta1_server::actions::ActionsEnCours;
use beta1_server::aeronefs::entretien::Potentiel;
use beta1_server::aeronefs::epaves::Epaves;
use beta1_server::aeronefs::{Aeronef, Cellule, OrdreVol, Vol};
use beta1_server::alertes::Alertes;
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::explosions::Tir;
use beta1_server::logistique::Depot;
use beta1_server::meteo::Horloge;
use beta1_server::tiles::Donnees;
use beta1_server::unites::OrdreJoueur;

/// Tile d'essai, et sa voisine à l'est.
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Où est l'hélicoptère, dans son dépôt ; où il va.
const DEPART: Pos = Pos { tile: T, local: [0.0, 50.0] };
const BUT: Pos = Pos { tile: EST, local: [0.0, 200.0] };

/// Un Caracal dans un dépôt de carburant et de pièces.
fn a_terre() -> Catalogue {
    commun::avec_scenario(
        "essai-entretien",
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }]
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
type = "caracal"
[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
rayon = 100.0
stocks = { "f-34" = 5000.0, "pieces-detachees" = 500.0, "lubrifiants-et-liquides-techniques" = 100.0 }
"#,
    )
}

/// Un Caracal sur le pont d'un PHA, dont la soute d'aviation a de quoi l'entretenir.
fn en_mer() -> Catalogue {
    commun::avec_scenario(
        "essai-entretien-pont",
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6836, 6837] }]
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "pha-mistral"
nom = "pha"
aviation = { "f-34" = 5000.0, "pieces-detachees" = 500.0, "lubrifiants-et-liquides-techniques" = 100.0 }
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "caracal"
pont = "pha"
"#,
    )
}

/// `base` : l'hélicoptère est sur un aérodrome tenu ; sinon, dans un champ.
fn monde(base: bool, threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T, EST]]);
    if base {
        commun::ecrire_lieux(&publication.racine, "aerien", &[("Lieu d'essai", DEPART)]);
    }
    let mut a = app::app(Monde::new(a_terre(), Some(publication), "officiel").unwrap(), threads, false);
    if base {
        commun::sans_garnison(&mut a, "aerodrome");
    }
    app::avancer_de(&mut a, 40);
    a
}

fn helico(a: &mut App) -> (u32, Vol, OrdreVol, Potentiel) {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &OrdreVol, &Potentiel)>();
    let (x, v, o, p) = q.single(a.world()).unwrap();
    (x.numero, *v, *o, p.clone())
}

fn entretien(a: &App) -> Entretien {
    let c = a.world().resource::<Catalogue>();
    c.aeronef(c.id_aeronef("caracal").unwrap()).unwrap().entretien.clone().unwrap()
}

/// L'hélicoptère a volé `vole` secondes.
fn user(a: &mut App, vole: f32) {
    let mut q = a.world_mut().query::<&mut Potentiel>();
    q.single_mut(a.world_mut()).unwrap().vole = vole;
}

fn ordonner(a: &mut App, consigne: Consigne) {
    let numero = helico(a).0;
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![numero], consigne });
    app::avancer_de(a, 2);
}

fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais en {max} ticks ; {:?}", helico(a));
}

fn alerte(a: &App, genre: GenreAlerte) -> bool {
    a.world().resource::<Alertes>().liste.iter().any(|x| x.genre == genre)
}

fn du(a: &App) -> bool {
    alerte(a, GenreAlerte::EntretienDu)
}

fn cellule(a: &mut App) -> Cellule {
    a.world_mut().query::<&Cellule>().single(a.world()).unwrap().clone()
}

/// Une bombe au nord de l'hélicoptère, là où elle lui fait subir `psi`.
fn souffler(a: &mut App, psi: f32) {
    let (tick, c) = (a.world().resource::<Tick>().0, a.world().resource::<Catalogue>());
    let bombe = c.id_bombe("aasm-hammer").unwrap();
    let ecart = c.bombe(bombe).unwrap().charge.loi().portee_surpression(psi * PSI);
    let pos = helico(a).1.pos.offset([0.0, ecart]);
    a.world_mut().write_message(Tir { pos, bombe, tick: tick + 2, id: tick });
    app::avancer_de(a, secondes(2));
}

/// Ce que fait l'unité `numero`.
fn action_de(a: &App, numero: u32) -> Option<GenreAction> {
    let actions = &a.world().resource::<ActionsEnCours>().0.unites;
    actions.iter().find(|(_, x)| x.numero == numero).map(|(_, x)| x.genre)
}

fn stock(a: &mut App, id: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(id).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).map(|d| d.quantite(r)).sum()
}

#[test]
fn le_potentiel_baisse_en_vol_seulement() {
    let mut a = monde(false, 2);
    app::avancer_de(&mut a, secondes(5));
    assert_eq!(helico(&mut a).3.vole, 0.0);
    ordonner(&mut a, Consigne::Rejoindre { but: BUT });
    jusqu_a(&mut a, 600, "décollé", |a| helico(a).1.phase == PhaseVol::Montee);
    let debut = helico(&mut a).3.vole;
    app::avancer_de(&mut a, secondes(10));
    let vole = helico(&mut a).3.vole - debut;
    assert!((9.0..=11.0).contains(&vole), "{vole} s");
    jusqu_a(&mut a, 3000, "posé", |a| helico(a).1.phase == PhaseVol::Pose);
    app::avancer_de(&mut a, secondes(1));
    let vole = helico(&mut a).3.vole;
    app::avancer_de(&mut a, secondes(10));
    assert_eq!(helico(&mut a).3.vole, vole, "hors d'une base, rien ne se refait");
}

#[test]
fn a_bout_il_reste_au_sol_hors_d_une_base() {
    let mut a = monde(false, 2);
    let e = entretien(&a);
    // Presque à bout, il vole encore, et finit son vol une fois à bout.
    user(&mut a, e.intervalle - 5.0);
    ordonner(&mut a, Consigne::Rejoindre { but: BUT });
    jusqu_a(&mut a, 600, "à bout en vol", |a| helico(a).3.a_bout(&e));
    assert!(helico(&mut a).1.phase != PhaseVol::Pose);
    jusqu_a(&mut a, 3000, "posé", |a| helico(a).1.phase == PhaseVol::Pose);
    assert!(helico(&mut a).1.pos.distance(BUT) < 60.0);
    app::avancer_de(&mut a, secondes(2));
    assert!(du(&a));
    // Posé dans un champ, un autre champ ne lui est plus permis.
    let pos = helico(&mut a).1.pos;
    ordonner(&mut a, Consigne::Rejoindre { but: DEPART });
    assert_eq!(helico(&mut a).2, OrdreVol::Tenir);
    app::avancer_de(&mut a, secondes(20));
    let (_, v, _, p) = helico(&mut a);
    assert_eq!((v.phase, p.vole), (PhaseVol::Pose, e.intervalle));
    assert!(v.pos.distance(pos) < 1e-3);
}

#[test]
fn a_bout_il_rejoint_une_base_et_s_y_refait() {
    let mut a = monde(true, 2);
    let e = entretien(&a);
    let (pieces, liquides) = (stock(&mut a, "pieces-detachees"), stock(&mut a, "lubrifiants-et-liquides-techniques"));
    user(&mut a, e.intervalle);
    app::avancer_de(&mut a, secondes(60));
    // Une minute de travail sur les cent cinquante de l'entretien entier, et ses pièces.
    let part = 60.0 / e.travail.duree;
    let refait = 1.0 - helico(&mut a).3.vole / e.intervalle;
    assert!((refait - part).abs() < part / 20.0, "{refait} au lieu de {part}");
    let monte = pieces - stock(&mut a, "pieces-detachees");
    assert!((monte - 120.0 * part).abs() < 0.1, "{monte} kg");
    let verse = liquides - stock(&mut a, "lubrifiants-et-liquides-techniques");
    assert!((verse - 30.0 * part).abs() < 0.05, "{verse} L");
    assert!(!du(&a));
    let numero = helico(&mut a).0;
    let action = |a: &App| action_de(a, numero);
    assert_eq!(action(&a), Some(GenreAction::Reparation));
    // Reparti avec ce qui est refait, puis à bout au loin : la base lui reste permise.
    ordonner(&mut a, Consigne::Rejoindre { but: BUT });
    jusqu_a(&mut a, 600, "décollé", |a| helico(a).1.phase == PhaseVol::Montee);
    app::avancer_de(&mut a, secondes(2));
    assert!(helico(&mut a).3.pieces.0.is_empty() && action(&a).is_none());
    user(&mut a, e.intervalle);
    jusqu_a(&mut a, 3000, "posé", |a| helico(a).1.phase == PhaseVol::Pose);
    ordonner(&mut a, Consigne::Rejoindre { but: DEPART });
    assert_eq!(helico(&mut a).2, OrdreVol::Poser { but: DEPART });
    // À une seconde de la fin, l'entretien se termine.
    jusqu_a(&mut a, 3000, "revenu", |a| {
        let v = helico(a).1;
        v.phase == PhaseVol::Pose && v.pos.distance(DEPART) < 60.0
    });
    user(&mut a, 2.0);
    app::avancer_de(&mut a, secondes(4));
    assert_eq!(helico(&mut a).3, Potentiel::default());
}

#[test]
fn sans_pieces_il_attend_et_sur_un_pont_la_soute_sert() {
    let mut a = monde(true, 1);
    let e = entretien(&a);
    let mut q = a.world_mut().query::<&mut Depot>();
    q.iter_mut(a.world_mut()).for_each(|mut d| d.stock.lots.clear());
    user(&mut a, e.intervalle);
    app::avancer_de(&mut a, secondes(10));
    assert_eq!(helico(&mut a).3.vole, e.intervalle);
    assert!(du(&a));

    let mut a = app::app(Monde::new(en_mer(), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 40);
    user(&mut a, e.intervalle);
    app::avancer_de(&mut a, secondes(60));
    let refait = 1.0 - helico(&mut a).3.vole / e.intervalle;
    assert!((refait * e.travail.duree - 60.0).abs() < 3.0, "{refait}");
    assert!(!du(&a));
}

#[test]
fn meme_hash_et_reprise() {
    let scene = |threads| {
        let mut a = monde(true, threads);
        let e = entretien(&a);
        user(&mut a, e.intervalle / 2.0);
        app::avancer_de(&mut a, secondes(10));
        a
    };
    let (mut a, mut b) = (scene(1), scene(8));
    commun::avancer_ensemble(&mut a, &mut b, secondes(5));
    let mut c = repris(&mut a);
    let avant = helico(&mut a).3.vole;
    commun::avancer_ensemble(&mut a, &mut c, secondes(10));
    assert!(helico(&mut c).3.vole < avant);
    assert_ne!(a.world().resource::<StateHash>().0, 0);
}

/// Un monde qui reprend là où en est `a`, sur sa base.
fn repris(a: &mut App) -> App {
    let mut m = Monde::new(a_terre(), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(a));
    let mut c = app::app(m, 4, false);
    commun::sans_garnison(&mut c, "aerodrome");
    app::verifier(&mut c).unwrap();
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    c
}

/// Avarié dans un champ, il reste au sol : ni un autre champ, ni réparation (G-05).
#[test]
fn avarie_il_reste_au_sol_hors_d_une_base() {
    let mut a = monde(false, 2);
    // Trop loin pour le marquer.
    souffler(&mut a, 0.5);
    assert_eq!(cellule(&mut a), Cellule::default());
    souffler(&mut a, 2.0);
    let touche = cellule(&mut a);
    assert!(touche.0.avarie() && !touche.0.perdu(), "{touche:?}");
    assert!(alerte(&a, GenreAlerte::AeronefAvarie));
    ordonner(&mut a, Consigne::Rejoindre { but: BUT });
    app::avancer_de(&mut a, secondes(20));
    assert_eq!((helico(&mut a).1.phase, helico(&mut a).2), (PhaseVol::Pose, OrdreVol::Tenir));
    assert_eq!(cellule(&mut a), touche);
}

/// Dans une base tenue, on le répare sans ordre, des pièces du dépôt, puis on l'entretient ; même hash et reprise.
#[test]
fn avarie_il_se_repare_dans_une_base_avant_son_entretien() {
    let scene = |threads| {
        let mut a = monde(true, threads);
        let e = entretien(&a);
        user(&mut a, e.intervalle / 2.0);
        souffler(&mut a, 2.0);
        a
    };
    let (mut a, mut b) = (scene(1), scene(8));
    let (pieces, vole) = (stock(&mut a, "pieces-detachees"), helico(&mut a).3.vole);
    commun::avancer_ensemble(&mut a, &mut b, secondes(10));
    let mut c = repris(&mut a);
    commun::avancer_ensemble(&mut a, &mut c, secondes(10));
    let touche = cellule(&mut c);
    assert!(touche.0.avarie() && touche.0.en_reparation(), "{touche:?}");
    let numero = helico(&mut a).0;
    assert_eq!(action_de(&a, numero), Some(GenreAction::Reparation));
    // Ses pièces au prorata de la durée ; l'entretien attend.
    let c = a.world().resource::<Catalogue>();
    let attendu = 960.0 * 20.0 / c.aeronef(c.id_aeronef("caracal").unwrap()).unwrap().reparation.duree;
    let monte = pieces - stock(&mut a, "pieces-detachees");
    assert!((monte - attendu).abs() < attendu / 5.0, "{monte} kg au lieu de {attendu}");
    assert_eq!(helico(&mut a).3.vole, vole);
    // Il ne reste presque rien à faire : réparé, on l'entretient.
    let mut q = a.world_mut().query::<&mut Cellule>();
    q.single_mut(a.world_mut()).unwrap().0.entamer(1);
    jusqu_a(&mut a, secondes(180), "réparé", |a| cellule(a) == Cellule::default());
    app::avancer_de(&mut a, secondes(5));
    assert!(helico(&mut a).3.vole < vole && !alerte(&a, GenreAlerte::AeronefAvarie));
}

/// Dans les flammes, il perd sa barre de vie comme un véhicule (A-06) ; détruit, il n'en reste qu'une épave.
#[test]
fn les_flammes_le_detruisent() {
    let mut a = monde(false, 2);
    let brule = |a: &mut App, s: u64| {
        for _ in 0..secondes(s) {
            commun::flamme(a, DEPART);
            app::avancer_de(a, 1);
        }
    };
    brule(&mut a, 30);
    // Six minutes pour toute la barre.
    let perte = cellule(&mut a).0.perte();
    assert!((14..=28).contains(&perte), "{perte}");
    let mut q = a.world_mut().query::<&mut Cellule>();
    q.single_mut(a.world_mut()).unwrap().0.entamer(254);
    let (numero, vol, ..) = helico(&mut a);
    brule(&mut a, 5);
    assert!(a.world_mut().query::<&Aeronef>().single(a.world()).is_err());
    let epaves = &a.world().resource::<Epaves>().0;
    assert_eq!(epaves.iter().map(|e| (e.numero, e.pos)).collect::<Vec<_>>(), [(numero, vol.pos)]);
    assert!(alerte(&a, GenreAlerte::AeronefAvarie));
}
