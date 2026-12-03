//! Armes de bord : tourelle qui se pointe avant de tirer, obus explosifs qui tuent
//! dans leur rayon, sécurité de tir près des fantassins amis.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::tiles::TilesActives;
use beta1_server::unites::{Feu, Mobile, Unite};
use beta1_server::zombies::{Zombie, Zombies};

/// Tile des véhicules et sa voisine au nord (tiles d'essai : bâti pour i < 100,
/// rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
const NORD: TileId = TileId { ix: 146, iy: 6838 };

/// Mod `base` et un mod d'essai : les groupes donnés (x, y en Lambert-93, membres), sans zombie.
fn catalogue(groupes: &[(f64, f64, &[&str])]) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-armes/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-armes/mod.toml"),
        "id = \"essai-armes\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6838] }]
"#,
    );
    for (x, y, membres) in groupes {
        let m: Vec<String> = membres.iter().map(|m| format!("\"{m}\"")).collect();
        s.push_str(&format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nrayon_degage = 0.0\nmembres = [{}]\n",
            m.join(", ")
        ));
    }
    std::fs::write(d.join("essai-armes/scenarios/officiel.toml"), s).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-armes".to_owned()]).unwrap()
}

fn monde(groupes: &[(f64, f64, &[&str])]) -> App {
    let p = commun::ouvrir(&[&[T, NORD]]);
    let m = Monde::new(catalogue(groupes), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Pose un zombie à `p` (tile active), tourné vers `cap`.
fn poser_zombie(a: &mut App, id: u32, p: Pos, cap: f32) {
    let Pos { tile, local } = p.normalized();
    let e = a.world().resource::<TilesActives>().0[&tile];
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    let k = beta1_server::tiles::terrain::case(local).unwrap();
    z.occupation[k] += 1;
    z.liste.push(Zombie::new(id, genre, local, cap));
}

fn vivants(a: &mut App, ids: std::ops::Range<u32>) -> usize {
    let mut q = a.world_mut().query::<&Zombies>();
    q.iter(a.world()).flat_map(|z| z.liste.iter()).filter(|z| ids.contains(&z.id)).count()
}

/// Unité d'un type : position et état du tir.
fn unite(a: &mut App, genre: &str) -> (Pos, Feu) {
    let g = commun::base().id_unite(genre).unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Feu)>();
    q.iter(a.world()).find(|(u, ..)| u.genre == g).map(|(_, m, f)| (m.pos, f.clone())).expect("unité")
}

/// Retire les armes des fantassins (ils ne tirent pas à la place du véhicule).
fn desarmer_fantassins(a: &mut App) {
    let c = commun::base();
    let mut q = a.world_mut().query::<(Entity, &Unite)>();
    let e: Vec<Entity> = q
        .iter(a.world())
        .filter(|(_, u)| c.unite(u.genre).is_some_and(|t| t.vehicule.is_none()))
        .map(|x| x.0)
        .collect();
    for x in e {
        a.world_mut().entity_mut(x).remove::<Feu>();
    }
}

#[test]
fn le_vbci_pointe_sa_tourelle_puis_abat_au_canon() {
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["vbci"])]);
    let (p, f0) = unite(&mut a, "vbci");
    assert_eq!(f0.armes.len(), 2, "canon de 25 et coaxiale");
    // À 200 m au nord, il erre : seul le canon (300 m sur les errants) le prend, pas la
    // coaxiale (150 m). La tourelle, dans l'axe de la caisse (est), doit tourner de 90°.
    poser_zombie(&mut a, 1000, p.offset([0.0, 200.0]), 0.0);
    app::avancer_de(&mut a, 20);
    let (_, f) = unite(&mut a, "vbci");
    assert_eq!(f.armes[0].total, 0, "pas de coup avant d'être pointé");
    app::avancer_de(&mut a, 300);
    let (_, f) = unite(&mut a, "vbci");
    let nord = std::f32::consts::FRAC_PI_2;
    assert!((f.tourelle - nord).abs() < 0.06, "tourelle au nord : {}", f.tourelle);
    assert_eq!(vivants(&mut a, 1000..1001), 0, "toujours debout");
    assert!(f.armes[0].total > 0 && f.armes[1].total == 0, "{:?}", f.armes);
    assert_eq!(f.armes[0].restant() + f.armes[0].total as u32, 400);
    // Les obus explosifs d'abord : pas un perforant tiré.
    assert_eq!(f.armes[0].munitions[1], 240);
}

#[test]
fn un_obus_de_120_tue_dans_son_rayon() {
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["leclerc"])]);
    let (p, _) = unite(&mut a, "leclerc");
    // Mitrailleuses vides : seul le canon tire (un zombie qui erre se retourne, voit le
    // char et le charge ; elles le prendraient alors).
    let mut q = a.world_mut().query::<&mut Feu>();
    for mut f in q.iter_mut(a.world_mut()) {
        f.armes[1].munitions = [0; 4];
        f.armes[2].munitions = [0; 4];
    }
    // Dix zombies serrés à 400 m au nord, dos au char.
    for k in 0..10u32 {
        let (x, y) = ((k % 4) as f32 * 1.5 - 2.0, (k / 4) as f32 * 1.5);
        poser_zombie(&mut a, 2000 + k, p.offset([x, 400.0 + y]), std::f32::consts::FRAC_PI_2);
    }
    // Jusqu'au premier obus (réaction et rotation de la tourelle), puis le tick qui retire les morts.
    let mut ticks = 0;
    while unite(&mut a, "leclerc").1.armes[0].total == 0 {
        app::avancer_de(&mut a, 1);
        ticks += 1;
        assert!(ticks < 400, "pas d'obus en 20 s");
    }
    app::avancer_de(&mut a, 1);
    let morts = 10 - vivants(&mut a, 2000..2010);
    eprintln!("Leclerc : premier obus après {:.1} s, {morts} zombies sur 10", ticks as f32 / 20.0);
    assert!(morts >= 5, "{morts} morts");
}

#[test]
fn pas_d_obus_pres_des_fantassins_amis() {
    // Un VBCI ; un fusilier désarmé à 3 m du zombie (moins de deux rayons d'effet, 6 m).
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["vbci"]), (146_500.0, 6_837_803.0, &["fusilier"])]);
    desarmer_fantassins(&mut a);
    let (p, _) = unite(&mut a, "vbci");
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    let fusilier = q.iter(a.world()).find(|(u, _)| u.numero == 1).map(|(_, m)| m.pos).unwrap();
    // Le zombie tourne le dos au fusilier : il ne le voit pas, et reste près de lui.
    let z = fusilier.offset([0.0, -3.0]);
    assert!(p.distance(z) < 300.0);
    poser_zombie(&mut a, 1000, z, -std::f32::consts::FRAC_PI_2);
    let explosifs = unite(&mut a, "vbci").1.armes[0].munitions[0];
    app::avancer_de(&mut a, 60);
    // Le canon peut tirer un obus perforant (sans rayon d'effet), jamais un explosif.
    let (_, f) = unite(&mut a, "vbci");
    assert_eq!(f.armes[0].munitions[0], explosifs, "obus explosif tiré près d'un ami");
}
