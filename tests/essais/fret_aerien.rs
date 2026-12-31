//! Fret aérien (D-03) : un A400M, posé sur son emplacement près d'un dépôt, charge des
//! rations, vole jusqu'à une autre piste, s'y pose, roule à un emplacement libre et décharge
//! là : un dépôt au sol y naît. Passagers et fret : l'ordre `Charger` vaut pour un avion de
//! transport comme pour un camion.

use bevy::prelude::*;

use crate::commun;
use beta1_common::catalogue::IdRessource;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Destination, Largage, PhaseVol};
use beta1_server::aeronefs::avion::Avion;
use beta1_server::aeronefs::{Aeronef, MissionFret, OrdreVol, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::logistique::{Cargaison, Depot};
use beta1_server::unites::OrdreJoueur;

/// Deux pistes en dur d'est en ouest, à 4 km l'une de l'autre, assez longues pour l'A400M.
const T1: TileId = TileId { ix: 146, iy: 6837 };
const T2: TileId = TileId { ix: 150, iy: 6837 };
/// Piste de 940 m sur 30 m, à 60 m au nord du centre de la tile.
const PISTE: ([f32; 2], [f32; 2]) = ([-470.0, 60.0], [470.0, 60.0]);

fn tiles() -> Vec<TileId> {
    (145..=151).flat_map(|ix| (6836..=6838).map(move |iy| TileId { ix, iy })).collect()
}

/// Mod `base` et un mod d'essai : un emplacement gros porteur au nord de chaque piste, un
/// dépôt de rations à côté de celui de la première, un A400M posé dessus.
fn catalogue() -> Catalogue {
    let emplacement = |x: f64| {
        format!(
            "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837640.0\ntype = \"emplacement-avion-gros-porteur\"\ncap = 180.0\n"
        )
    };
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [145, 151], y = [6836, 6838] }]

[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837650.0
rayon = 80.0
stocks = { "rations-de-combat" = 500.0, "cartouche-5-56x45" = 5000.0, "f-34" = 100000.0 }
"#,
    );
    s += &emplacement(146_500.0);
    s += &emplacement(150_500.0);
    s += "[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837642.0\ntype = \"a400m\"\n";
    commun::avec_scenario("essai-fret", &s)
}

fn monde() -> App {
    let d = commun::dossier();
    let toutes = tiles();
    commun::publication_de(&d, &[&toutes], |t| {
        if t == T1 || t == T2 { commun::tile_pistes(t, &[PISTE]) } else { commun::tile_essai(t) }
    });
    let p = std::sync::Arc::new(beta1_server::tiles::Publication::ouvrir(&d, 4).unwrap());
    let m = Monde::new(catalogue(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    a
}

fn ressource(a: &App, id: &str) -> IdRessource {
    a.world().resource::<Catalogue>().id_ressource(id).unwrap()
}

/// L'A400M : numéro, vol, état d'avion, ordre, mission, cargaison.
fn a400m(a: &mut App) -> (u32, Vol, Avion, OrdreVol, MissionFret, Cargaison) {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Avion, &OrdreVol, &MissionFret, &Cargaison)>();
    let (x, v, av, o, m, c) = q.single(a.world()).unwrap();
    (x.numero, *v, *av, *o, *m, c.clone())
}

/// Dépôts : (numéro, position, stock de `r`, au sol).
fn depots(a: &mut App, r: IdRessource) -> Vec<(u32, Pos, f32, bool)> {
    let mut q = a.world_mut().query::<&Depot>();
    let mut v: Vec<_> = q.iter(a.world()).map(|d| (d.numero, d.pos, d.quantite(r), d.sol)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) -> u64 {
    for k in 0..max {
        if f(a) {
            return k;
        }
        app::avancer_de(a, 1);
    }
    panic!("condition jamais remplie en {max} ticks");
}

#[test]
fn charge_au_depot_vole_et_decharge_a_l_autre_piste() {
    let mut a = monde();
    let rations = ressource(&a, "rations-de-combat");
    let (n, v, av, ..) = a400m(&mut a);
    assert_eq!(v.phase, PhaseVol::Pose);
    assert!(av.emplacement.is_some(), "posé sur l'emplacement gros porteur");
    let depot = depots(&mut a, rations)[0].0;
    let arrivee = Pos { tile: T2, local: [0.0, 140.0] };
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::Charger {
            depot,
            ressource: rations.0,
            quantite: 200.0,
            vers: Destination::Point(arrivee),
            navette: false,
        },
    });
    // Déjà au dépôt : il charge sans décoller.
    jusqu_a(&mut a, 2000, |a| a400m(a).5.quantite(rations) >= 199.95);
    assert_eq!(a400m(&mut a).1.phase, PhaseVol::Pose);
    let reste = depots(&mut a, rations)[0].2;
    assert!((reste - 300.0).abs() < 0.05, "200 rations prises au dépôt : il en reste {reste}");
    // Il part, se pose sur l'autre piste, roule à l'emplacement libre et décharge.
    jusqu_a(&mut a, 200, |a| a400m(a).1.phase != PhaseVol::Pose);
    jusqu_a(&mut a, 60_000, |a| a400m(a).4.0.is_none());
    let (_, v, av, o, _, c) = a400m(&mut a);
    assert_eq!((v.phase, o), (PhaseVol::Pose, OrdreVol::Tenir));
    assert!(v.pos.tile == T2 && av.emplacement.is_some(), "garé à la deuxième base");
    assert!(c.quantite(rations) <= 0.05, "soute vide");
    app::avancer_de(&mut a, 2);
    let sol: Vec<_> = depots(&mut a, rations).into_iter().filter(|d| d.3).collect();
    assert_eq!(sol.len(), 1, "un dépôt au sol à l'arrivée");
    assert!((sol[0].2 - 200.0).abs() < 0.05 && sol[0].1.distance(v.pos) < 1.0, "{sol:?}");
}

/// Charger à bord, sans destination : il ne décolle pas, garde tout, et largue ensuite quand on le lui dit.
#[test]
fn charge_et_garde_tout_a_bord() {
    let mut a = monde();
    let rations = ressource(&a, "rations-de-combat");
    let (n, depart, ..) = a400m(&mut a);
    let depot = depots(&mut a, rations)[0].0;
    let vers = Destination::ABord;
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::Charger { depot, ressource: rations.0, quantite: 200.0, vers, navette: false },
    });
    app::avancer_de(&mut a, 5);
    jusqu_a(&mut a, 2000, |a| a400m(a).4.0.is_none());
    app::avancer_de(&mut a, 200);
    let (_, v, _, o, _, c) = a400m(&mut a);
    assert_eq!((v.phase, o), (PhaseVol::Pose, OrdreVol::Tenir));
    assert!(v.pos.distance(depart.pos) < 1.0, "il n'a pas bougé");
    assert!((c.quantite(rations) - 200.0).abs() < 0.05, "tout est à bord");
    assert!(depots(&mut a, rations).iter().all(|d| !d.3), "rien au sol");
}

/// Décharger est un ordre à part : il pose là où on le lui dit tout ce qu'il a, une ressource après l'autre.
#[test]
fn decharge_tout_ce_qu_il_a_sur_ordre() {
    let mut a = monde();
    let (rations, cartouches) = (ressource(&a, "rations-de-combat"), ressource(&a, "cartouche-5-56x45"));
    let (n, depart, ..) = a400m(&mut a);
    let depot = depots(&mut a, rations)[0].0;
    let ordonner = |a: &mut App, consigne| {
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
        app::avancer_de(a, 5);
    };
    // Vide, il n'a rien à décharger.
    let arrivee = Pos { tile: T2, local: [0.0, 140.0] };
    ordonner(&mut a, Consigne::Decharger { vers: Destination::Point(arrivee) });
    assert_eq!((a400m(&mut a).3, a400m(&mut a).4.0), (OrdreVol::Tenir, None));
    for (r, quantite) in [(rations, 200.0), (cartouches, 1000.0)] {
        ordonner(
            &mut a,
            Consigne::Charger { depot, ressource: r.0, quantite, vers: Destination::ABord, navette: false },
        );
        jusqu_a(&mut a, 4000, |a| a400m(a).4.0.is_none());
        assert!((a400m(&mut a).5.quantite(r) - quantite).abs() < 0.5, "chargé, à bord");
    }
    assert!(a400m(&mut a).1.pos.distance(depart.pos) < 1.0, "charger ne le fait pas partir");
    ordonner(&mut a, Consigne::Decharger { vers: Destination::Point(arrivee) });
    jusqu_a(&mut a, 60_000, |a| a400m(a).4.0.is_none());
    let (_, v, _, o, _, c) = a400m(&mut a);
    assert_eq!((v.pos.tile, v.phase, o), (T2, PhaseVol::Pose, OrdreVol::Tenir));
    assert!(c.tout().iter().all(|x| x.1 <= 0.05), "soute vide : {:?}", c.tout());
    app::avancer_de(&mut a, 2);
    for (r, quantite) in [(rations, 200.0), (cartouches, 1000.0)] {
        let sol: Vec<_> = depots(&mut a, r).into_iter().filter(|d| d.3 && d.2 > 0.0).collect();
        assert!(sol.len() == 1 && (sol[0].2 - quantite).abs() < 0.5, "{sol:?}");
    }
}

#[test]
fn un_autre_ordre_arrete_la_mission() {
    let mut a = monde();
    let rations = ressource(&a, "rations-de-combat");
    let (n, ..) = a400m(&mut a);
    let depot = depots(&mut a, rations)[0].0;
    let vers = Destination::Point(Pos { tile: T2, local: [0.0, 140.0] });
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::Charger { depot, ressource: rations.0, quantite: 0.0, vers, navette: false },
    });
    app::avancer_de(&mut a, 5);
    assert!(a400m(&mut a).4.0.is_some());
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne: Consigne::Tenir });
    app::avancer_de(&mut a, 2);
    let (_, _, _, o, m, _) = a400m(&mut a);
    assert_eq!((o, m.0), (OrdreVol::Tenir, None));
}

#[test]
fn largage_a_contre_sens_sur_l_axe() {
    use beta1_server::largages::PlateformesEnVol;
    let mut a = monde();
    let rations = ressource(&a, "rations-de-combat");
    let (n, ..) = a400m(&mut a);
    // Trois plateformes de rations (24 t).
    {
        let mut q = a.world_mut().query::<(&Aeronef, &mut Cargaison)>();
        let (_, mut c) = q.single_mut(a.world_mut()).unwrap();
        c.stock.lots = vec![(rations, 15_000.0)];
    }
    // Axe d'est en ouest, à l'est de la piste : il décolle vers l'est et doit le prendre à rebours.
    let de = Pos::new(150, 6837, 300.0, 200.0);
    let fin = Pos::new(148, 6837, 300.0, 200.0);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::Larguer { de, a: fin, quoi: Largage::Fret },
    });
    let mut larguees: Vec<(u32, Pos)> = Vec::new();
    jusqu_a(&mut a, 30_000, |a| {
        for p in &a.world().resource::<PlateformesEnVol>().0 {
            if !larguees.iter().any(|(k, _)| *k == p.numero) {
                larguees.push((p.numero, p.de));
            }
        }
        larguees.len() == 3
    });
    let axe = de.vector_to(fin);
    let longueur = axe[0].hypot(axe[1]);
    let axe = [axe[0] / longueur, axe[1] / longueur];
    for (k, (_, p)) in larguees.iter().enumerate() {
        let rel = de.vector_to(*p);
        let ecart = (rel[0] * axe[1] - rel[1] * axe[0]).abs();
        let le_long = rel[0] * axe[0] + rel[1] * axe[1];
        assert!(ecart <= 150.0, "plateforme {k} larguée à {ecart:.0} m de l'axe");
        // À l'aplomb de son point (tous les 60 m), à un intervalle près.
        assert!((le_long - 60.0 * k as f32).abs() <= 60.0, "plateforme {k} à {le_long:.0} m sur l'axe");
    }
}

/// Navette de largage : le plein en cinq minutes au dépôt, largué en plateformes sur l'axe, puis
/// il rentre et recommence, jusqu'à épuisement de ce qu'on lui a demandé.
#[test]
fn navette_de_largage_jusqu_a_epuisement() {
    use beta1_server::aeronefs::navette::{EtapeRotation, NavetteLargage};
    let mut a = monde();
    let rations = ressource(&a, "rations-de-combat");
    let (n, ..) = a400m(&mut a);
    // 30 000 rations à livrer : 48 t, un plein (37 t) et un reste.
    let depot = {
        let mut q = a.world_mut().query::<&mut Depot>();
        let mut d = q.single_mut(a.world_mut()).unwrap();
        d.stock.lots.iter_mut().find(|x| x.0 == rations).unwrap().1 = 30_000.0;
        d.numero
    };
    let masse = a.world().resource::<Catalogue>().ressource(rations).unwrap().masse;
    let (de, fin) = (Pos::new(148, 6837, 0.0, 200.0), Pos::new(149, 6837, 0.0, 200.0));
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::NavetteLargage { depot, ressources: vec![rations.0], de, a: fin },
    });
    app::avancer_de(&mut a, 3);
    let etape = |a: &mut App| {
        let mut q = a.world_mut().query::<&NavetteLargage>();
        q.single(a.world()).unwrap().0.as_ref().map(|r| r.etape)
    };
    assert_eq!(etape(&mut a), Some(EtapeRotation::Chargement), "déjà au dépôt, il charge");
    let duree = jusqu_a(&mut a, 8000, |a| etape(a) == Some(EtapeRotation::Largage));
    let charge = a400m(&mut a).5.quantite(rations) * masse;
    assert!((charge - 37_000.0).abs() < 10.0, "le plein : {charge} kg");
    assert!((5000..6600).contains(&duree), "en cinq minutes environ : {duree} ticks");
    // Rentré, il roule vers son emplacement : le même ordre redonné ne le fait pas redécoller.
    jusqu_a(&mut a, 60_000, |a| a400m(a).5.quantite(rations) <= 0.05 && a400m(a).1.phase == PhaseVol::Taxi);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::NavetteLargage { depot, ressources: vec![rations.0], de, a: fin },
    });
    jusqu_a(&mut a, 4000, |a| {
        let phase = a400m(a).1.phase;
        assert!(matches!(phase, PhaseVol::Taxi | PhaseVol::Pose), "{phase:?}");
        etape(a) == Some(EtapeRotation::Chargement)
    });
    // Deux rotations, puis plus rien : il s'arrête, vide, garé, sans que personne n'y touche.
    let mut rotations = 1;
    let mut avant = etape(&mut a);
    jusqu_a(&mut a, 120_000, |a| {
        let e = etape(a);
        rotations += u32::from(e == Some(EtapeRotation::Largage) && avant != e);
        avant = e;
        e.is_none()
    });
    assert_eq!(rotations, 2);
    let (_, v, av, o, _, c) = a400m(&mut a);
    assert_eq!((v.phase, o), (PhaseVol::Pose, OrdreVol::Tenir));
    assert!(av.emplacement.is_some() && c.quantite(rations) <= 0.05);
    let sol: Vec<_> = depots(&mut a, rations).into_iter().filter(|d| d.3).collect();
    let livre: f32 = sol.iter().map(|d| d.2).sum();
    assert!((livre - 30_000.0).abs() < 2.0, "tout est au sol : {livre} en {} dépôts", sol.len());
    // Cinq plateformes pleines ou presque, puis deux : au plus un dépôt chacune.
    assert!((2..=7).contains(&sol.len()), "{sol:?}");
}

/// Ce qu'une navette charge : des plateformes pleines, une ressource chacune, à tour de rôle,
/// sans corps ni plus de plateformes qu'il n'en lève.
#[test]
fn plateformes_a_tour_de_role() {
    use beta1_server::logistique::plateformes::a_charger;
    let c = commun::base();
    let id = |x: &str| c.id_ressource(x).unwrap();
    let t = c.aeronef(c.id_aeronef("a400m").unwrap()).unwrap().clone();
    let (f, charge) = (t.fret.unwrap(), t.largage.unwrap().charge);
    let masse = |r: IdRessource| c.ressource(r).unwrap().masse;
    let mut ressources =
        ["rations-de-combat", "f-34", "cartouche-5-56x45", "cartouche-7-62x51", "cartouche-12-7x99", "eau-potable"]
            .map(id)
            .to_vec();
    ressources.sort_unstable();
    let corps = c.sante().unwrap().corps;
    let mut stocks: Vec<_> = ressources.iter().map(|&r| (r, 100_000.0 / masse(r))).chain([(corps, 50.0)]).collect();
    stocks.sort_unstable_by_key(|x| x.0);
    let depot = Depot::fixe(1, Pos { tile: T1, local: [0.0; 2] }, 100.0, stocks);
    let charger = |suivante: u16| {
        let mut x = Cargaison::default();
        let mut ordre: Vec<IdRessource> = Vec::new();
        while let Some((r, q)) = a_charger(&c, &f, &x, &depot, &[], suivante, charge) {
            // Au débit : une plateforme se remplit en plusieurs fois.
            x.ajouter(&c, &f, r, q.min(1000.0 / masse(r)));
            if ordre.last() != Some(&r) {
                ordre.push(r);
            }
            assert!(ordre.len() < 20);
        }
        (ordre, x)
    };
    let (ordre, x) = charger(0);
    assert_eq!(ordre, ressources[..5], "cinq plateformes, une ressource chacune");
    assert!((x.masse(&c) - 37_000.0).abs() < 1.0);
    assert!(x.stock.lots.iter().take(4).all(|&(r, q)| (q * masse(r) - 8000.0).abs() < 8.0), "{:?}", x.stock);
    // Le voyage suivant commence par la sixième.
    let (ordre, _) = charger(5);
    assert_eq!(ordre[0], ressources[5]);
    assert_eq!(ordre[1..], ressources[..4]);
    // Deux avions envoyés ensemble : le second commence là où finit le premier.
    assert_eq!(beta1_server::logistique::plateformes::places(&f, charge), 5);
    // Une seule ressource : des plateformes pleines d'elle.
    let seule = [id("f-34")];
    let mut x = Cargaison::default();
    while let Some((r, q)) = a_charger(&c, &f, &x, &depot, &seule, 0, charge) {
        assert_eq!(r, seule[0]);
        x.ajouter(&c, &f, r, q);
    }
    assert!((x.masse(&c) - 37_000.0).abs() < 1.0);
}
