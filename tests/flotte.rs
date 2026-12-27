//! La flotte (G-01, D-02) : un navire à sec s'arrête et garde son ordre, un ravitailleur le dépanne à la mer ; un
//! engin de débarquement fait son plein bord à bord ; une frégate tire une mission de feu, et refait ses obus ;
//! déterminisme et reprise.

mod commun;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte, Obus};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::frappes::Bilan;
use beta1_server::meteo::Horloge;
use beta1_server::navires::soutes::Soutes;
use beta1_server::navires::{Cale, Nage, Navire, OrdreNavire};
use beta1_server::tiles::Donnees;
use beta1_server::unites::OrdreJoueur;

const T: TileId = TileId { ix: 146, iy: 6837 };

/// Deux kilomètres d'autonomie.
const CARGO: &str = "[navire]\nvitesse = 100.0\nvirage = 20.0\ntirant_eau = 6.0\nlongueur = 100.0\nlargeur = 20.0\n\
                     portee_bruit = 0.0\n[navire.propulsion]\ncarburant = \"f-76\"\nreservoir = 1000.0\n\
                     consommation = 500.0\n\
                     [navire.coque]\nseuils = [10.0, 30.0]\n\
                     [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";
/// Une tonne toutes les dix secondes, à 500 m.
const RAVITAILLEUR: &str = "[navire]\nvitesse = 100.0\nvirage = 20.0\ntirant_eau = 6.0\nlongueur = 100.0\n\
                            largeur = 20.0\nportee_bruit = 0.0\ncharge = 10000.0\n[navire.ravitailleur]\n\
                            portee = 500.0\ndebit = 360.0\n\
                            [navire.coque]\nseuils = [10.0, 30.0]\n\
                            [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";
const CHALAND: &str = "[navire]\nvitesse = 20.0\nvirage = 20.0\ntirant_eau = 1.0\nlongueur = 20.0\nlargeur = 6.0\n\
                       portee_bruit = 0.0\nembarcation = true\nchargement = 60.0\n[navire.propulsion]\n\
                       carburant = \"f-76\"\nreservoir = 100.0\nconsommation = 1.0\n\
                       [navire.coque]\nseuils = [10.0, 30.0]\n\
                       [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";
const FREGATE: &str = "[navire]\nvitesse = 100.0\nvirage = 20.0\ntirant_eau = 6.0\nlongueur = 100.0\nlargeur = 20.0\n\
                       portee_bruit = 0.0\n[navire.canon]\narme = \"canon-76\"\ndotation = 20\n\
                       [navire.coque]\nseuils = [10.0, 30.0]\n\
                       [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";

/// Où chacun commence, par type.
const NAVIRES: [(&str, [f64; 2], &str); 4] = [
    ("cargo", [143500.0, 6835500.0], ""),
    ("chaland", [143500.0, 6835650.0], ""),
    ("fregate", [143500.0, 6837500.0], ""),
    ("ravitailleur", [141500.0, 6839900.0], "stocks = { \"f-76\" = 5000.0, \"obus-76\" = 8.0 }\n"),
];

fn catalogue() -> Catalogue {
    let mut scenario = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
"#,
    );
    for (nom, [x, y], suite) in NAVIRES {
        scenario += &format!(
            "[[scenario.navires]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\ntype = \"essai-flotte-{nom}\"\n{suite}"
        );
    }
    let objets = [
        ("navires/essai-flotte-cargo.toml", CARGO),
        ("navires/essai-flotte-chaland.toml", CHALAND),
        ("navires/essai-flotte-fregate.toml", FREGATE),
        ("navires/essai-flotte-ravitailleur.toml", RAVITAILLEUR),
        (
            "locales/fr/flotte.ftl",
            "navire-essai-flotte-cargo = Cargo\nnavire-essai-flotte-chaland = Chaland\n\
             navire-essai-flotte-fregate = Frégate\nnavire-essai-flotte-ravitailleur = Ravitailleur\n",
        ),
    ];
    commun::avec_objets("essai-flotte", &scenario, &objets)
}

fn monde(threads: usize) -> App {
    let m = Monde::new(catalogue(), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Un navire, par son type : son numéro, où il est et sa vitesse, son ordre, ses soutes, ses cales.
fn navire(a: &mut App, nom: &str) -> (u32, Nage, OrdreNavire, Soutes, Cale) {
    let g = a.world().resource::<Catalogue>().id_navire(&format!("essai-flotte-{nom}")).unwrap();
    let mut q = a.world_mut().query::<(&Navire, &Nage, &OrdreNavire, &Soutes, &Cale)>();
    let (n, x, o, s, c) = q.iter(a.world()).find(|x| x.0.genre == g).unwrap();
    (n.numero, *x, *o, *s, c.clone())
}

fn ordre(a: &mut App, nom: &str, consigne: Consigne) {
    let n = navire(a, nom).0;
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
}

/// Ce que le ravitailleur a encore de cette ressource.
fn reste(a: &mut App, ressource: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(ressource).unwrap();
    navire(a, "ravitailleur").4.stock.lots.iter().find(|x| x.0 == r).map_or(0.0, |x| x.1)
}

/// Avance de dix secondes en dix secondes jusqu'à `f`, vingt minutes au plus.
fn jusqu_a(a: &mut App, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..120 {
        if f(a) {
            return;
        }
        app::avancer_de(a, secondes(10));
    }
    panic!("{quoi} : jamais, {:?}", navire(a, "cargo"));
}

/// Le point que ce cargo ne peut pas atteindre sans un plein : à 3 km à l'ouest.
const LOIN: Pos = Pos { tile: TileId { ix: 140, iy: 6835 }, local: [0.0, 0.0] };

#[test]
fn a_sec_un_ravitailleur_le_depanne() {
    let mut a = monde(2);
    assert_eq!(navire(&mut a, "cargo").3, Soutes { carburant: 1000.0, obus: 0, attend: false });
    ordre(&mut a, "cargo", Consigne::Rejoindre { but: LOIN });
    jusqu_a(&mut a, "à sec", |a| navire(a, "cargo").3.carburant == 0.0);
    app::avancer_de(&mut a, secondes(30));
    let (n, nage, o, ..) = navire(&mut a, "cargo");
    assert!(nage.vitesse == 0.0 && matches!(o, OrdreNavire::Rejoindre { .. }), "{nage:?} {o:?}");
    assert!((nage.pos.distance(LOIN) - 1000.0).abs() < 100.0, "deux kilomètres faits, {}", nage.pos.distance(LOIN));
    assert!(commun::alertes(&a).contains(&(n, GenreAlerte::CarburantBas)));
    // Le ravitailleur vient à 300 m : le plein se fait, et le cargo repart sans autre ordre.
    ordre(&mut a, "ravitailleur", Consigne::Rejoindre { but: nage.pos.offset([0.0, 300.0]) });
    jusqu_a(&mut a, "arrivé", |a| navire(a, "cargo").2 == OrdreNavire::Tenir);
    let (_, nage, _, soutes, _) = navire(&mut a, "cargo");
    assert!(nage.pos.distance(LOIN) < 150.0, "{}", nage.pos.distance(LOIN));
    // Ce qui manque au total a été brûlé : trois kilomètres.
    let total = soutes.carburant + f64::from(reste(&mut a, "f-76"));
    assert!((4350.0..=4650.0).contains(&total), "{total}");
    assert!(!commun::alertes(&a).contains(&(n, GenreAlerte::CarburantBas)));
}

/// Un engin de débarquement prend son carburant au navire à côté duquel il est.
#[test]
fn bord_a_bord() {
    let mut a = monde(2);
    let g = a.world().resource::<Catalogue>().id_navire("essai-flotte-chaland").unwrap();
    let mut q = a.world_mut().query::<(&Navire, &mut Soutes)>();
    q.iter_mut(a.world_mut()).find(|x| x.0.genre == g).unwrap().1.carburant = 10.0;
    app::avancer_de(&mut a, secondes(10));
    assert_eq!((navire(&mut a, "chaland").3.carburant, navire(&mut a, "cargo").3.carburant), (100.0, 910.0));
}

/// Une mission de feu à terre, hors de portée puis à portée ; le ravitailleur refait ensuite la dotation.
#[test]
fn appui_feu_naval() {
    let mut a = monde(2);
    let feu = |d: f32| {
        let centre = Pos { tile: T, local: [d, 0.0] };
        Consigne::MissionDeFeu { centre: centre.normalized(), rayon: 100, coups: 5, obus: Obus::Explosif }
    };
    ordre(&mut a, "fregate", feu(20_000.0));
    app::avancer_de(&mut a, secondes(60));
    assert_eq!((navire(&mut a, "fregate").2, navire(&mut a, "fregate").3.obus), (OrdreNavire::Tenir, 20));
    ordre(&mut a, "fregate", feu(0.0));
    app::avancer_de(&mut a, secondes(10));
    assert!(matches!(navire(&mut a, "fregate").2, OrdreNavire::Feu(_)));
    assert_eq!(navire(&mut a, "fregate").3.obus, 20, "pas encore en batterie");
    jusqu_a(&mut a, "mission finie", |a| navire(a, "fregate").2 == OrdreNavire::Tenir);
    app::avancer_de(&mut a, secondes(30));
    assert_eq!(navire(&mut a, "fregate").3.obus, 15);
    assert_eq!(a.world().resource::<Bilan>().explosions, 5);
    // Un cargo n'a pas de canon : l'ordre ne lui fait rien.
    ordre(&mut a, "cargo", feu(0.0));
    app::avancer_de(&mut a, 2);
    assert_eq!(navire(&mut a, "cargo").2, OrdreNavire::Tenir);
    let ici = navire(&mut a, "fregate").1.pos;
    ordre(&mut a, "ravitailleur", Consigne::Rejoindre { but: ici.offset([-300.0, 0.0]) });
    jusqu_a(&mut a, "dotation refaite", |a| navire(a, "fregate").3.obus == 20);
    assert_eq!(reste(&mut a, "obus-76"), 3.0);
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris pendant la mission.
#[test]
fn meme_hash_et_reprise() {
    let vivre = |threads| {
        let mut a = monde(threads);
        ordre(&mut a, "cargo", Consigne::Rejoindre { but: LOIN });
        let centre = Pos { tile: T, local: [0.0; 2] };
        ordre(&mut a, "fregate", Consigne::MissionDeFeu { centre, rayon: 100, coups: 15, obus: Obus::Explosif });
        ordre(&mut a, "ravitailleur", Consigne::Rejoindre { but: LOIN });
        app::avancer_de(&mut a, secondes(25));
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let mut m = Monde::new(catalogue(), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(120));
    app::avancer_de(&mut b, secondes(120));
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    assert_eq!(navire(&mut a, "cargo").3, navire(&mut c, "cargo").3);
}
