//! Navires (UNITS.md, naval), version minimale : mise à l'eau, échouage, débarquement.
//!
//! Un PHA au large, au sud d'une tile d'essai, porte une EDA-R, qui porte un groupe.
//! Débarquer : l'EDA-R est mise à l'eau derrière sa poupe. Envoyée à terre, elle avance
//! jusqu'à la côte et s'y échoue ; Débarquer : le groupe descend sur la terre, devant son
//! étrave. Une embarcation à flot ne débarque rien.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::navires::{Embarquee, Nage, Navire, OrdreNavire};
use beta1_server::unites::{ABord, Mobile, OrdreJoueur, Unite};

/// Tile d'essai (terre, mer sur sa rangée sud) et, au sud, une tile hors des données : la mer.
const T: TileId = TileId { ix: 146, iy: 6837 };

/// Mod `base` et un mod d'essai : un PHA à 700 m au sud de la tile, une EDA-R à son bord,
/// un groupe à bord de l'EDA-R ; sans zombie.
fn catalogue() -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-navires/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-navires/mod.toml"),
        "id = \"essai-navires\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.join("essai-navires/scenarios/officiel.toml"),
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

[[scenario.navires]]
zone = "LAMB93"
x = 0.0
y = 0.0
type = "eda-r"
nom = "eda"
a_bord = "pha"

[[scenario.groupes]]
zone = "LAMB93"
x = 0.0
y = 0.0
rayon_degage = 0.0
membres = ["chef-de-groupe", "fusilier", "fusilier"]
a_bord = "eda"
"#,
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-navires".to_owned()]).unwrap()
}

fn monde() -> App {
    let p = commun::ouvrir(&[&[T]]);
    let m = Monde::new(catalogue(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Navires : (numéro, position s'il est à flot, échoué, à bord de).
fn navires(a: &mut App) -> Vec<(u32, Option<Pos>, bool, Option<u32>)> {
    let mut q = a.world_mut().query::<(&Navire, Option<&Nage>, Option<&Embarquee>)>();
    let mut v: Vec<_> = q
        .iter(a.world())
        .map(|(n, x, e)| (n.numero, x.map(|x| x.pos), x.is_some_and(|x| x.echoue), e.map(|e| e.0)))
        .collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Unités : (numéro, à bord de, position au sol).
fn unites(a: &mut App) -> Vec<(u32, Option<u32>, Option<Pos>)> {
    let mut q = a.world_mut().query::<(&Unite, Option<&ABord>, Option<&Mobile>)>();
    let mut v: Vec<_> =
        q.iter(a.world()).map(|(u, b, m)| (u.numero, b.map(|b| b.vehicule), m.map(|m| m.pos))).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn ordre(a: &mut App, n: u32, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
}

/// Toute l'opération ; rend les positions des unités débarquées.
fn operation() -> Vec<Pos> {
    let mut a = monde();
    let v = navires(&mut a);
    assert_eq!(v.len(), 2, "{v:?}");
    let (pha, eda) = (v[0].0, v[1].0);
    assert_eq!(v[1].3, Some(pha), "l'EDA-R à bord du PHA");
    let u = unites(&mut a);
    assert_eq!(u.len(), 3);
    assert!(u.iter().all(|x| x.1 == Some(eda) && x.2.is_none()), "le groupe à bord de l'EDA-R : {u:?}");

    // Débarquer, à flot : rien ne descend de l'EDA-R, encore à bord.
    ordre(&mut a, eda, Consigne::Debarquer);
    // Débarquer, le PHA : l'EDA-R à l'eau, derrière sa poupe (au sud : il a le cap au nord).
    ordre(&mut a, pha, Consigne::Debarquer);
    app::avancer_de(&mut a, 5);
    let v = navires(&mut a);
    let p = v[1].1.expect("l'EDA-R à flot");
    assert_eq!(v[1].3, None);
    assert!(p.distance(v[0].1.unwrap()) > 100.0, "derrière le PHA : {:?}", p.vector_to(v[0].1.unwrap()));
    assert!(unites(&mut a).iter().all(|x| x.1 == Some(eda)), "l'EDA-R n'était pas échouée");

    // À terre : elle vire, avance jusqu'à la côte (bord sud de la tile) et s'y échoue.
    ordre(&mut a, eda, Consigne::Rejoindre { but: Pos::new(146, 6837, 0.0, 0.0) });
    let mut echouee = false;
    for _ in 0..20 * 400 {
        app::avancer_de(&mut a, 20);
        if navires(&mut a)[1].2 {
            echouee = true;
            break;
        }
    }
    assert!(echouee, "échouée : {:?}", navires(&mut a));
    let n = a
        .world_mut()
        .query::<(&Navire, &Nage, &OrdreNavire)>()
        .iter(a.world())
        .find(|x| x.0.numero == eda)
        .map(|x| (*x.1, *x.2))
        .unwrap();
    assert_eq!(n.1, OrdreNavire::Tenir, "échouée, l'ordre est fait");
    // L'étrave contre la côte, au bord sud de la tile.
    let etrave = n.0.pos.offset([n.0.cap.cos() * 15.0, n.0.cap.sin() * 15.0]);
    assert_eq!(etrave.normalized().tile, T, "{etrave:?}");
    assert!(etrave.normalized().local[1] < -490.0, "{etrave:?}");

    // Débarquer : le groupe descend sur la terre, devant l'étrave.
    ordre(&mut a, eda, Consigne::Debarquer);
    app::avancer_de(&mut a, 5);
    let u = unites(&mut a);
    assert!(u.iter().all(|x| x.1.is_none()), "tous débarqués : {u:?}");
    let places: Vec<Pos> = u.iter().map(|x| x.2.unwrap()).collect();
    for p in &places {
        assert_eq!(p.tile, T, "sur la terre : {p:?}");
        assert!(p.distance(etrave) <= 80.0);
    }
    places
}

#[test]
fn mise_a_l_eau_echouage_et_debarquement() {
    let places = operation();
    // Même partie, mêmes places.
    assert_eq!(places, operation());
}
