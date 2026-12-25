//! Électricité d'une base (G-04, A-11) : dans une région éteinte, un groupe électrogène alimente un point d'eau et un
//! éclairage ; à sec, il le dit et tout s'arrête ; la nuit, un zombie éclairé se fait tirer de loin, et la lumière attire
//! les autres ; déterminisme et reprise.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{C_A_SEC, C_EN_SERVICE, C_INSTALLATION, C_SANS_COURANT, GenreAlerte};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::{Construction, VueConstructions};
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::Depot;
use beta1_server::meteo::Horloge;
use beta1_server::tiles::terrain::case;
use beta1_server::tiles::{Publication, TilesActives};
use beta1_server::unites::{Feu, Unite};
use beta1_server::zombies::{Etat, Zombie, Zombies};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le groupe électrogène, un dépôt de gazole à ses pieds.
const GROUPE: Pos = Pos { tile: T, local: [-200.0, 100.0] };
/// Le point d'eau et l'éclairage, tous deux à portée du groupe ; la rivière de la tile d'essai (y = 0) est trop loin pour
/// la pompe.
const POINT: Pos = Pos { tile: T, local: [-60.0, 120.0] };
const MAT: Pos = Pos { tile: T, local: [-200.0, 200.0] };

/// `x` et `y` d'une position de [`T`], en Lambert-93.
fn xy(p: Pos) -> String {
    format!("zone = \"LAMB93\"\nx = {:.1}\ny = {:.1}\n", 146_500.0 + p.local[0], 6_837_500.0 + p.local[1])
}

/// La base : ses trois installations, ce gazole près du groupe, cette eau non potable près du point d'eau, et le reste.
fn base(gazole: f32, eau: f32, reste: &str) -> Catalogue {
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
"#,
    );
    s += reste;
    for (p, r, q) in [(GROUPE.offset([0.0, 10.0]), "gazole-routier", gazole), (POINT, "eau-non-potable", eau)] {
        if q > 0.0 {
            s += &format!("[[scenario.depots]]\n{}rayon = 30.0\nstocks = {{ \"{r}\" = {q:.2} }}\n", xy(p));
        }
    }
    for (p, genre) in [(GROUPE, "groupe-electrogene"), (POINT, "point-traitement-eau"), (MAT, "eclairage-perimetre")] {
        s += &format!("[[scenario.constructions]]\n{}type = \"{genre}\"\n", xy(p));
    }
    commun::avec_scenario("essai-soutien", &s)
}

/// Le monde d'essai, sans carte des communes : aucune région ne donne de courant. `fleuve` : large de cent mètres, il
/// passe à 60 m du point d'eau.
fn monde(catalogue: Catalogue, fleuve: bool) -> Monde {
    let dossier = commun::dossier();
    let tile = |t| if fleuve { commun::tile_fleuve(t, 50) } else { commun::tile_essai(t) };
    commun::publication_de(&dossier, &[&[T]], tile);
    let p = Publication::ouvrir(&dossier, 4).unwrap();
    Monde::new(catalogue, Some(Arc::new(p)), "officiel").unwrap()
}

/// Le monde d'essai, sa tile gardée active.
fn partie(catalogue: Catalogue, fleuve: bool, threads: usize) -> App {
    let mut a = app::app(monde(catalogue, fleuve), threads, false);
    commun::maintenir(&mut a, vec![T]);
    a
}

/// Ce que les clients voient de cette installation.
fn service(a: &App, nom: &str) -> u8 {
    let genre = a.world().resource::<Catalogue>().id_construction(nom).unwrap();
    let vue = a.world().resource::<VueConstructions>().0.clone();
    let c = vue.values().flat_map(|(_, t)| t.liste.iter().copied()).find(|c| c.genre == genre.0);
    c.expect("une installation").drapeaux & C_INSTALLATION
}

/// Ce qu'il y a de cette ressource dans tous les dépôts.
fn stock(a: &mut App, nom: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(nom).unwrap();
    a.world_mut().query::<&Depot>().iter(a.world()).map(|d| d.quantite(r)).sum()
}

fn poser_zombie(a: &mut App, id: u32, p: Pos, cap: f32) {
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    z.occupation[case(p.local).unwrap()] += 1;
    z.liste.push(Zombie::new(id, genre, p.local, cap));
}

/// Avance jusqu'à la dixième seconde `k`, et assez pour que les clients l'aient vue.
fn periodes(a: &mut App, k: u64) {
    let t = a.world().resource::<app::Tick>().0;
    app::avancer_de(a, secondes(10 * k) + secondes(1) - t);
}

#[test]
fn un_groupe_alimente_un_point_d_eau_loin_de_toute_riviere() {
    let mut a = partie(base(50.0, 12.0, ""), false, 2);
    // Le jour, l'éclairage a du courant et rien à faire.
    periodes(&mut a, 3);
    assert_eq!(service(&a, "point-traitement-eau"), C_EN_SERVICE);
    assert_eq!(service(&a, "groupe-electrogene"), C_EN_SERVICE);
    assert_eq!(service(&a, "eclairage-perimetre"), 0);
    let gazole = stock(&mut a, "gazole-routier");
    assert!(gazole < 50.0);
    // Il a tout traité, litre pour litre ; il attend la suite, et le groupe ne brûle plus rien.
    periodes(&mut a, 8);
    assert!(stock(&mut a, "eau-non-potable") < 0.01);
    assert!((stock(&mut a, "eau-potable") - 12.0).abs() < 0.01);
    assert_eq!(service(&a, "point-traitement-eau"), C_A_SEC);
    assert_eq!(service(&a, "groupe-electrogene"), 0);
    let apres = stock(&mut a, "gazole-routier");
    periodes(&mut a, 11);
    assert_eq!(stock(&mut a, "gazole-routier"), apres);
}

#[test]
fn au_bord_d_un_fleuve_il_pompe() {
    let mut a = partie(base(50.0, 0.0, ""), true, 2);
    periodes(&mut a, 6);
    assert_eq!(service(&a, "point-traitement-eau"), C_EN_SERVICE);
    // 2 000 L/h : un peu plus de cinq litres et demi toutes les dix secondes.
    let eau = stock(&mut a, "eau-potable");
    assert!((20.0..40.0).contains(&eau), "{eau}");
}

#[test]
fn a_sec_le_groupe_le_dit_et_tout_s_arrete() {
    // De quoi tourner une vingtaine de secondes.
    let mut a = partie(base(0.12, 0.0, ""), true, 2);
    periodes(&mut a, 2);
    assert_eq!(service(&a, "point-traitement-eau"), C_EN_SERVICE);
    periodes(&mut a, 6);
    assert_eq!(service(&a, "groupe-electrogene"), C_A_SEC);
    assert_eq!(service(&a, "point-traitement-eau"), C_SANS_COURANT);
    assert_eq!(service(&a, "eclairage-perimetre"), C_SANS_COURANT);
    let a_sec = |a: &App| commun::alertes(a).iter().any(|x| x.1 == GenreAlerte::GroupeASec);
    assert!(a_sec(&a));
    // On lui rapporte du gazole : il repart.
    let r = a.world().resource::<Catalogue>().id_ressource("gazole-routier").unwrap();
    let depot = Depot::fixe(9_000, GROUPE, 30.0, vec![(r, 40.0)]);
    a.world_mut().spawn(depot);
    periodes(&mut a, 9);
    assert_eq!(service(&a, "point-traitement-eau"), C_EN_SERVICE);
    assert!(!a_sec(&a));
}

/// Cinq chefs de groupe à 10 m du mât : armés, sans optique de nuit.
fn tireurs() -> String {
    let membres = vec!["chef-de-groupe"; 5];
    format!("[[scenario.groupes]]\n{}membres = {membres:?}\n", xy(MAT.offset([-10.0, 0.0])))
}

/// Coups tirés en dix secondes, la nuit sans lune, sur un zombie qui erre à 70 m, dos tourné, à la portée du mât.
fn coups(gazole: f32) -> u64 {
    let mut a = partie(base(gazole, 0.0, &tireurs()), false, 2);
    // Vers la nouvelle lune de juin 2026, à minuit : rien n'éclaire que le mât.
    a.world_mut().resource_mut::<Horloge>().depart -= (6 * 24 + 12) * 3_600_000;
    periodes(&mut a, 2);
    assert_eq!(service(&a, "eclairage-perimetre"), if gazole > 0.0 { C_EN_SERVICE } else { C_SANS_COURANT });
    poser_zombie(&mut a, 1, MAT.offset([60.0, 0.0]), 0.0);
    app::avancer_de(&mut a, secondes(10));
    a.world_mut().query::<(&Unite, &Feu)>().iter(a.world()).map(|(_, f)| f.total()).sum()
}

#[test]
fn la_nuit_on_tire_sur_ce_qui_est_eclaire() {
    assert_eq!(coups(0.0), 0, "dans le noir : trop loin pour le voir");
    assert!(coups(50.0) > 0);
}

#[test]
fn la_lumiere_attire_les_zombies() {
    for gazole in [0.0, 50.0] {
        let mut a = partie(base(gazole, 0.0, ""), false, 2);
        commun::minuit(&mut a);
        periodes(&mut a, 2);
        // À 250 m du mât : loin de voir quoi que ce soit.
        poser_zombie(&mut a, 1, MAT.offset([250.0, 0.0]), 0.0);
        app::avancer_de(&mut a, secondes(5));
        let z = a.world_mut().query::<&Zombies>().iter(a.world()).flat_map(|z| z.liste.clone()).next().unwrap();
        let attire = z.etat == Etat::Attire && z.but.distance(MAT) < 1.0;
        assert_eq!(attire, gazole > 0.0, "gazole {gazole} : {z:?}");
    }
}

#[test]
fn detruite_elle_n_eclaire_plus() {
    let mut a = partie(base(50.0, 0.0, ""), false, 2);
    commun::minuit(&mut a);
    periodes(&mut a, 2);
    let eclaire = |a: &App| a.world().resource::<beta1_server::lumieres::Lumieres>().eclaire(MAT.offset([20.0, 0.0]));
    assert!(eclaire(&a));
    a.world_mut().query::<&mut Construction>().iter_mut(a.world_mut()).for_each(|mut c| {
        if c.pos.distance(MAT) < 1.0 {
            c.vie = 0.0;
        }
    });
    periodes(&mut a, 4);
    assert!(!eclaire(&a));
    // Plus personne n'a besoin du groupe.
    assert_eq!(service(&a, "groupe-electrogene"), 0);
}

/// Même hash à 1 et 8 threads ; repris entre deux périodes, réservoir entamé et eau à moitié traitée, le monde continue à
/// l'identique.
#[test]
fn meme_hash_et_reprise() {
    let catalogue = || base(3.0, 40.0, &tireurs());
    let nuit = |threads| {
        let mut a = partie(catalogue(), false, threads);
        commun::minuit(&mut a);
        periodes(&mut a, 3);
        poser_zombie(&mut a, 1, MAT.offset([75.0, 0.0]), 0.0);
        app::avancer_de(&mut a, secondes(4));
        a
    };
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let (a, mut b) = (nuit(1), nuit(8));
    assert_eq!(hash(&a), hash(&b));
    let mut m = monde(catalogue(), false);
    m.reprise = Some(commun::instantane(&mut b));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    commun::maintenir(&mut c, vec![T]);
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *b.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut b, &mut c, secondes(25));
    assert_eq!(service(&c, "point-traitement-eau"), C_EN_SERVICE);
}
