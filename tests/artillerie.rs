//! Tir indirect (mission de feu, D-02) et largage de fret en plateformes (D-05).
//!
//! Un CAESAR en batterie tire ses coups dans le disque désigné : munitions décomptées,
//! obus en vol jusqu'à un impact fixé au départ du coup, le même d'une partie à l'autre ;
//! une mission hors de sa portée est ignorée. Ses obus éclairants s'ouvrent au-dessus du point visé, éclairent en
//! descendant et n'explosent pas (A-11). Une plateforme larguée descend sous voile et
//! devient, sur la terre, un dépôt au sol et une construction ; hors des tiles, elle est
//! perdue ; vidée, le dépôt disparaît, la plateforme reste.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte, Obus};
use beta1_server::alertes::Alertes;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::constructions::Construction;
use beta1_server::determinisme::StateHash;
use beta1_server::frappes::{Bilan, BombesEnVol};
use beta1_server::largages::{PlateformeLarguee, PlateformesEnVol};
use beta1_server::logistique::Depot;
use beta1_server::lumieres::Lumieres;
use beta1_server::unites::{Feu, Mobile, Ordre, OrdreJoueur, Unite};

/// Tile de la batterie et sa voisine au nord (tiles d'essai : bâti pour i < 100,
/// rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
const NORD: TileId = TileId { ix: 146, iy: 6838 };

/// Mod `base` et un mod d'essai : une pièce `piece` seule, sans zombie.
fn catalogue(piece: &str) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-artillerie/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-artillerie/mod.toml"),
        "id = \"essai-artillerie\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.join("essai-artillerie/scenarios/officiel.toml"),
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6838] }]

[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
rayon_degage = 0.0
membres = ["PIECE"]
"#
        .replace("PIECE", piece),
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-artillerie".to_owned()]).unwrap()
}

fn monde() -> App {
    monde_de("caesar")
}

fn monde_de(piece: &str) -> App {
    let p = commun::ouvrir(&[&[T, NORD]]);
    let m = Monde::new(catalogue(piece), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Le CAESAR : numéro, position, ordre, état du tir.
fn caesar(a: &mut App) -> (u32, Pos, Ordre, Feu) {
    piece(a, "caesar")
}

/// La pièce de ce type : numéro, position, ordre, état du tir.
fn piece(a: &mut App, genre: &str) -> (u32, Pos, Ordre, Feu) {
    let g = commun::base().id_unite(genre).unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre, &Feu)>();
    q.iter(a.world()).find(|(u, ..)| u.genre == g).map(|(u, m, o, f)| (u.numero, m.pos, *o, f.clone())).unwrap()
}

/// Mission de feu de 3 coups sur un disque de 200 m à `distance` m à l'est ; rend les
/// points d'impact, dans l'ordre des coups, et l'état du tir à la fin.
fn mission(distance: f32) -> (Vec<Pos>, Feu, Pos) {
    let mut a = monde();
    let (n, p, ..) = caesar(&mut a);
    let centre = p.offset([distance, 0.0]);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::MissionDeFeu { centre, rayon: 200, coups: 3, obus: Obus::Explosif },
    });
    let mut impacts: Vec<(u32, Pos)> = Vec::new();
    let mut attaquee = false;
    // Mise en batterie (60 s), trois coups à 10 s, vol de 15 s : moins de 2 400 ticks.
    for _ in 0..2400 {
        app::avancer_de(&mut a, 1);
        for b in &a.world().resource::<BombesEnVol>().0 {
            if !impacts.iter().any(|(k, _)| *k == b.numero) {
                impacts.push((b.numero, b.pos));
            }
        }
        attaquee |= a.world().resource::<Alertes>().liste.iter().any(|x| x.genre == GenreAlerte::Attaquee);
    }
    // Tirer de loin n'est pas être attaqué : pas d'alerte « unité attaquée ».
    assert!(!attaquee, "alerte « unité attaquée » pendant la mission de feu");
    let (_, _, o, f) = caesar(&mut a);
    assert_eq!(o, Ordre::Tenir, "la mission faite, il tient");
    assert_eq!(a.world().resource::<Bilan>().explosions, 3, "trois impacts");
    impacts.sort_unstable_by_key(|x| x.0);
    (impacts.into_iter().map(|x| x.1).collect(), f, centre)
}

#[test]
fn mission_de_feu_dans_le_disque_et_munitions_decomptees() {
    let (impacts, f, centre) = mission(6000.0);
    assert_eq!(impacts.len(), 3);
    // Dans le disque, à la dispersion de l'obus près (150 m).
    for p in &impacts {
        assert!(p.distance(centre) <= 200.0 + 150.0 + 0.1, "{}", p.distance(centre));
    }
    // Le canon de 155 (première arme) : 18 obus, 3 tirés.
    assert_eq!(f.armes[0].total, 3);
    assert_eq!(f.armes[0].restant(), 15);
    // La mitrailleuse n'a pas tiré.
    assert_eq!(f.armes[1].total, 0);
    // Même partie, mêmes impacts.
    let (encore, ..) = mission(6000.0);
    assert_eq!(impacts, encore);
}

/// Le mortier du Griffon MEPAC tire où le CAESAR ne peut pas, trop près pour lui ; mais bien moins loin.
#[test]
fn le_mortier_tire_a_deux_kilometres_mais_pas_a_neuf() {
    let mut a = monde_de("griffon-mepac");
    let (n, p, ..) = piece(&mut a, "griffon-mepac");
    let ordonner = |a: &mut App, distance: f32, coups: u16, obus: Obus| {
        let consigne = Consigne::MissionDeFeu { centre: p.offset([distance, 0.0]), rayon: 100, coups, obus };
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
        app::avancer_de(a, 2);
        piece(a, "griffon-mepac").2
    };
    assert_eq!(ordonner(&mut a, 9000.0, 2, Obus::Explosif), Ordre::Tenir, "au-delà de sa portée");
    assert_eq!(ordonner(&mut a, 500.0, 2, Obus::Explosif), Ordre::Tenir, "en deçà");
    assert!(matches!(ordonner(&mut a, 2000.0, 2, Obus::Explosif), Ordre::MissionDeFeu { .. }));
    // Mise en batterie (40 s), deux coups à 6 s, 13 s de vol : moins de 90 s.
    app::avancer_de(&mut a, 1800);
    let (_, _, ordre, feu) = piece(&mut a, "griffon-mepac");
    assert_eq!((ordre, feu.armes[0].total, feu.armes[0].munitions[0]), (Ordre::Tenir, 2, 42));
    assert_eq!(a.world().resource::<Bilan>().explosions, 2);
    // De nuit, un obus éclairant.
    assert!(matches!(ordonner(&mut a, 2000.0, 1, Obus::Eclairant), Ordre::MissionDeFeu { .. }));
    app::avancer_de(&mut a, 1200);
    let feu = piece(&mut a, "griffon-mepac").3;
    assert_eq!((feu.armes[0].total, feu.armes[0].munitions[1]), (3, 5));
    assert_eq!(a.world().resource::<Bilan>().explosions, 2, "il n'explose pas");
}

#[test]
fn mission_hors_de_portee_ignoree() {
    let mut a = monde();
    let (n, p, ..) = caesar(&mut a);
    // Trop près (portée minimale 4,5 km), trop loin (40 km).
    for d in [2000.0, 45_000.0] {
        a.world_mut().write_message(OrdreJoueur {
            origine: 0,
            unites: vec![n],
            consigne: Consigne::MissionDeFeu { centre: p.offset([d, 0.0]), rayon: 100, coups: 2, obus: Obus::Explosif },
        });
        app::avancer_de(&mut a, 5);
        assert_eq!(caesar(&mut a).2, Ordre::Tenir, "à {d} m");
    }
    app::avancer_de(&mut a, 2000);
    assert_eq!(caesar(&mut a).3.armes[0].total, 0);
}

/// Une mission éclairante de `coups` obus à 6 km, dans un monde neuf avancé de `ticks` ; et son centre.
fn eclairer(coups: u16, ticks: u64) -> (App, Pos) {
    let mut a = monde();
    let (n, p, ..) = caesar(&mut a);
    let centre = p.offset([6000.0, 0.0]);
    let consigne = Consigne::MissionDeFeu { centre, rayon: 100, coups, obus: Obus::Eclairant };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
    app::avancer_de(&mut a, ticks);
    (a, centre)
}

/// Tick où les deux premières fusées brûlent : mise en batterie (60 s), deux coups à 10 s, vol de 15 s.
const DEUX_FUSEES: u64 = app::secondes(100);

#[test]
fn les_obus_eclairants_brulent_en_descendant() {
    let (mut a, centre) = eclairer(3, DEUX_FUSEES);
    let fusees = a.world().resource::<Lumieres>().fusees().to_vec();
    assert_eq!(fusees.len(), 2, "{fusees:?}");
    let t = a.world().resource::<app::Tick>().0;
    for f in &fusees {
        assert!(f.eclaire.pos.distance(centre) <= 100.0 + 150.0 + 0.1);
        let h = f.hauteur(t);
        assert!(h > 0.0 && h < f.hauteur, "{h}");
        assert!(a.world().resource::<Lumieres>().eclaire(f.eclaire.pos.offset([f.eclaire.rayon - 1.0, 0.0])));
    }
    // Il n'avait que deux obus éclairants : la mission s'arrête, et ses explosifs restent à bord.
    let (_, _, ordre, feu) = caesar(&mut a);
    assert_eq!(ordre, Ordre::Tenir);
    assert_eq!(feu.armes[0].munitions[..2], [16, 0]);
    app::avancer_de(&mut a, app::secondes(80));
    assert!(a.world().resource::<Lumieres>().est_vide(), "éteintes au sol");
    let bilan = a.world().resource::<Bilan>();
    assert_eq!((bilan.larguees, bilan.explosions), (2, 0));
}

/// Repris pendant que les fusées brûlent, le monde continue à l'identique, et elles s'éteignent.
#[test]
fn fusees_ouvertes_reprises() {
    let (mut a, _) = eclairer(2, DEUX_FUSEES);
    let mut m = Monde::new(catalogue("caesar"), Some(commun::ouvrir(&[&[T, NORD]])), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 4, false);
    app::verifier(&mut b).unwrap();
    assert_eq!(b.world().resource::<Lumieres>().fusees().len(), 2);
    commun::avancer_ensemble(&mut a, &mut b, app::secondes(80));
    assert!(b.world().resource::<Lumieres>().est_vide());
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
}

/// Largue une plateforme de `kg` kg de matériaux depuis `de`, à 300 m.
fn larguer(a: &mut App, de: Pos, kg: f32, rang: u16) {
    let c = a.world().resource::<Catalogue>();
    let ressource = c.id_ressource("materiaux-de-construction").unwrap();
    let plateforme = c.id_construction("plateforme-largage-lourd").unwrap();
    a.world_mut().write_message(PlateformeLarguee {
        aeronef: 99,
        de,
        hauteur: 300.0,
        cap: 0.0,
        ressource,
        quantite: kg,
        plateforme,
        descente: 7.0,
        rang,
    });
}

#[test]
fn plateformes_sous_voile_posees_ou_perdues() {
    let mut a = monde();
    // Sur la terre de la tile de la batterie, et au-dessus d'une tile hors de la publication.
    larguer(&mut a, Pos { tile: T, local: [200.0, 100.0] }, 8000.0, 0);
    larguer(&mut a, Pos { tile: TileId { ix: 150, iy: 6837 }, local: [0.0, 0.0] }, 8000.0, 1);
    app::avancer_de(&mut a, 2);
    let en_vol = a.world().resource::<PlateformesEnVol>().0.clone();
    assert_eq!(en_vol.len(), 2);
    // 300 m à 7 m/s : 43 s environ ; dérivée par le vent (météo calme : 1 m/s vers l'est,
    // 0,5 vers le nord), à l'écart de largage près.
    let vent = beta1_common::protocol::MeteoLocale::CALME.vent_ms();
    for p in &en_vol {
        let duree = 300.0 / 7.0;
        let sans_ecart = p.de.offset([vent[0] * duree, vent[1] * duree]);
        assert!(sans_ecart.distance(p.pos) <= beta1_server::largages::DISPERSION + 0.1, "{p:?}");
        assert!((p.arrivee - p.largage).abs_diff(858) <= 2, "{}", p.arrivee - p.largage);
    }
    app::avancer_de(&mut a, 900);
    assert!(a.world().resource::<PlateformesEnVol>().0.is_empty());
    let mut q = a.world_mut().query::<&Depot>();
    let sol: Vec<Depot> = q.iter(a.world()).filter(|d| d.sol).cloned().collect();
    assert_eq!(sol.len(), 1, "une seule posée, l'autre perdue");
    assert!((sol[0].stock.lots[0].1 - 8000.0).abs() < 0.01);
    let mut q = a.world_mut().query::<&Construction>();
    let plateformes: Vec<Construction> = q.iter(a.world()).cloned().collect();
    assert_eq!(plateformes.len(), 1);
    assert!(plateformes[0].batie() && plateformes[0].pos.distance(sol[0].pos) < 0.01);
    // Vidée, le dépôt disparaît ; la plateforme reste, un décor.
    let mut q = a.world_mut().query::<&mut Depot>();
    for mut d in q.iter_mut(a.world_mut()) {
        if d.sol {
            d.stock.lots[0].1 = 0.0;
        }
    }
    app::avancer_de(&mut a, 2);
    let mut q = a.world_mut().query::<&Depot>();
    assert_eq!(q.iter(a.world()).filter(|d| d.sol).count(), 0);
    let mut q = a.world_mut().query::<&Construction>();
    assert_eq!(q.iter(a.world()).count(), 1);
}
