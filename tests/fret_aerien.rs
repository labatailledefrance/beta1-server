//! Fret aérien (D-03) : un A400M, posé sur son emplacement près d'un dépôt, charge des
//! rations, vole jusqu'à une autre piste, s'y pose, roule à un emplacement libre et décharge
//! là : un dépôt au sol y naît. Passagers et fret : l'ordre `Charger` vaut pour un avion de
//! transport comme pour un camion.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Destination, PhaseVol};
use beta1_server::aeronefs::avion::Avion;
use beta1_server::aeronefs::{Aeronef, MissionFret, OrdreVol, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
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
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-fret/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-fret/mod.toml"),
        "id = \"essai-fret\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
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
stocks = { "rations-de-combat" = 500.0, "f-34" = 100000.0 }
"#,
    );
    s += &emplacement(146_500.0);
    s += &emplacement(150_500.0);
    s += "[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837642.0\ntype = \"a400m\"\n";
    std::fs::write(d.join("essai-fret/scenarios/officiel.toml"), s).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-fret".to_owned()]).unwrap()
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
        c.lots = vec![(rations, 15_000.0)];
    }
    // Axe d'est en ouest, à l'est de la piste : il décolle vers l'est et doit le prendre à rebours.
    let de = Pos::new(150, 6837, 300.0, 200.0);
    let fin = Pos::new(148, 6837, 300.0, 200.0);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::Larguer { de, a: fin },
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
