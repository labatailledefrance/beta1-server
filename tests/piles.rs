//! Piles des optiques de nuit (A-11, D-05) : elles s'usent la nuit, pas à l'arrière ; sans elles, un fusilier ne tire
//! plus de loin ; à l'arrêt près d'un groupe électrogène, il les recharge ; à moitié vides, il les change au dépôt ;
//! déterminisme et reprise. Celles d'un télépilote font voler ses drones, de jour comme de nuit.

mod commun;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::GenreAlerte;
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::Depot;
use beta1_server::meteo::Horloge;
use beta1_server::sante::Sante;
use beta1_server::tiles::TilesActives;
use beta1_server::tiles::terrain::case;
use beta1_server::unites::Feu;
use beta1_server::zombies::{Zombie, Zombies};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Cinq fusiliers.
const GROUPE: Pos = Pos { tile: T, local: [-100.0, 100.0] };

/// `x` et `y` d'une position de [`T`], en Lambert-93.
fn xy(p: Pos) -> String {
    format!("zone = \"LAMB93\"\nx = {:.1}\ny = {:.1}\n", 146_500.0 + p.local[0], 6_837_500.0 + p.local[1])
}

/// Un dépôt près des fusiliers, qui ne garde que cette ressource.
fn depot(ressource: &str, quantite: f32) -> String {
    let ou = xy(GROUPE.offset([0.0, 10.0]));
    format!("[[scenario.depots]]\n{ou}rayon = 30.0\nstocks = {{ \"{ressource}\" = {quantite:.2} }}\n")
}

/// Un groupe électrogène près d'eux.
fn electrogene() -> String {
    format!("[[scenario.constructions]]\n{}type = \"groupe-electrogene\"\n", xy(GROUPE.offset([0.0, 20.0])))
}

/// Les fusiliers, et le reste.
fn catalogue(reste: &str) -> Catalogue {
    catalogue_de(&["fusilier"; 5], reste)
}

/// Ceux-ci, et le reste.
fn catalogue_de(membres: &[&str], reste: &str) -> Catalogue {
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
"#,
    );
    s += &format!("[[scenario.groupes]]\n{}membres = {:?}\n", xy(GROUPE), membres);
    s += reste;
    commun::avec_scenario("essai-piles", &s)
}

/// Le monde d'essai, sans carte des communes : aucune région ne donne de courant.
fn monde(reste: &str) -> Monde {
    Monde::new(catalogue(reste), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap()
}

/// La nuit sans lune, deux secondes après le départ, les fusiliers ont ces piles.
fn nuit(reste: &str, piles: f32, threads: usize) -> App {
    let mut a = app::app(monde(reste), threads, false);
    // Vers la nouvelle lune de juin 2026, à minuit.
    a.world_mut().resource_mut::<Horloge>().depart -= (6 * 24 + 12) * 3_600_000;
    app::avancer_de(&mut a, secondes(2));
    let mut q = a.world_mut().query::<&mut Sante>();
    q.iter_mut(a.world_mut()).for_each(|mut s| s.provisions.piles = piles);
    a
}

/// Un zombie qui erre, dos tourné, à cette distance des fusiliers.
fn poser_zombie(a: &mut App, distance: f32) {
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    let p = GROUPE.offset([distance, 0.0]);
    z.occupation[case(p.local).unwrap()] += 1;
    z.liste.push(Zombie::new(1, genre, p.local, 0.0));
}

/// Piles de chacun, la plus vide d'abord.
fn piles(a: &mut App) -> Vec<f32> {
    let mut v: Vec<f32> = a.world_mut().query::<&Sante>().iter(a.world()).map(|s| s.provisions.piles).collect();
    v.sort_by(f32::total_cmp);
    assert_eq!(v.len(), 5);
    v
}

/// Ce qu'il y a de cette ressource dans tous les dépôts.
fn stock(a: &mut App, nom: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(nom).unwrap();
    a.world_mut().query::<&Depot>().iter(a.world()).map(|d| d.quantite(r)).sum()
}

#[test]
fn elles_s_usent_la_nuit_face_aux_zombies() {
    // Personne en vue : ils se reposent, l'optique éteinte.
    let mut a = nuit("", 1.0, 2);
    app::avancer_de(&mut a, secondes(20));
    assert_eq!(piles(&mut a), [1.0; 5]);
    // Un zombie dans la tile, loin : ils veillent.
    poser_zombie(&mut a, 400.0);
    app::avancer_de(&mut a, secondes(20));
    let usees = piles(&mut a);
    assert!(usees.iter().all(|p| (0.99..1.0).contains(p)), "{usees:?}");
    // Le jour, plus d'usure.
    a.world_mut().resource_mut::<Horloge>().depart += 12 * 3_600_000;
    app::avancer_de(&mut a, secondes(2));
    let jour = piles(&mut a);
    app::avancer_de(&mut a, secondes(10));
    assert_eq!(piles(&mut a), jour);
}

#[test]
fn sans_piles_on_ne_tire_plus_de_loin() {
    for (charge, tire) in [(1.0, true), (0.0, false)] {
        let mut a = nuit("", charge, 2);
        poser_zombie(&mut a, 70.0);
        app::avancer_de(&mut a, secondes(10));
        let coups: u64 = a.world_mut().query::<&Feu>().iter(a.world()).map(Feu::total).sum();
        assert_eq!(coups > 0, tire, "piles {charge} : {coups} coups");
    }
}

#[test]
fn un_groupe_electrogene_les_recharge() {
    let reste = |gazole| format!("{}{}", depot("gazole-routier", gazole), electrogene());
    let mut a = nuit(&reste(50.0), 0.8, 2);
    app::avancer_de(&mut a, secondes(60));
    let rechargees = piles(&mut a);
    assert!(rechargees[0] > 0.802, "{rechargees:?}");
    // Pleines, il s'arrête.
    a.world_mut().query::<&mut Sante>().iter_mut(a.world_mut()).for_each(|mut s| s.provisions.piles = 1.0);
    app::avancer_de(&mut a, secondes(30));
    let gazole = stock(&mut a, "gazole-routier");
    app::avancer_de(&mut a, secondes(30));
    assert_eq!(stock(&mut a, "gazole-routier"), gazole);
    // À sec, il ne recharge rien, et on le sait.
    let mut a = nuit(&reste(0.01), 0.8, 2);
    app::avancer_de(&mut a, secondes(60));
    assert!(piles(&mut a)[4] < 0.802);
    assert!(commun::alertes(&a).iter().any(|x| x.1 == GenreAlerte::GroupeASec));
}

#[test]
fn a_moitie_vides_ils_les_changent_au_depot() {
    for (charge, reste) in [(0.6, 10.0), (0.4, 7.0)] {
        let mut a = nuit(&depot("batteries-et-piles", 10.0), charge, 2);
        app::avancer_de(&mut a, secondes(15));
        let stock = stock(&mut a, "batteries-et-piles");
        assert!((stock - reste).abs() < 1e-3, "piles {charge} : {stock} au dépôt");
        assert!(charge > 0.5 || piles(&mut a)[0] > 0.999);
    }
}

#[test]
fn les_drones_d_un_telepilote_volent_sur_ses_piles() {
    // La troisième tile vers l'est, hors de vue d'un soldat, à portée des drones.
    let loin = TileId { ix: T.ix + 2, ..T };
    let tiles: Vec<TileId> = (0..4).map(|k| TileId { ix: T.ix + k, ..T }).collect();
    let m = Monde::new(catalogue_de(&["telepilote"], ""), Some(commun::ouvrir(&[&tiles])), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::avancer_de(&mut a, secondes(20));
    let active = |a: &App| a.world().resource::<TilesActives>().0.contains_key(&loin);
    let restent = |a: &mut App| a.world_mut().query::<&Sante>().single(a.world()).unwrap().provisions.piles;
    let r = a.world().resource::<Catalogue>().sante().unwrap().piles_drone_par_heure;
    // De jour, sans rien en vue : ils volent quand même, et s'usent.
    assert!(active(&a));
    let avant = restent(&mut a);
    app::avancer_de(&mut a, secondes(60));
    let usure = avant - restent(&mut a);
    assert!((usure - r / 60.0).abs() < 0.1 * r / 60.0, "{usure} en une minute");
    // À plat, ils restent au sol : la tile s'endort.
    a.world_mut().query::<&mut Sante>().iter_mut(a.world_mut()).for_each(|mut s| s.provisions.piles = 0.0);
    app::avancer_de(&mut a, secondes(65));
    assert!(!active(&a) && restent(&mut a) == 0.0);
}

/// Même hash à 1 et 8 threads ; repris pendant la recharge, le monde continue à l'identique.
#[test]
fn meme_hash_et_reprise() {
    let reste = depot("gazole-routier", 50.0) + &electrogene();
    let partie = |threads| {
        let mut a = nuit(&reste, 0.7, threads);
        poser_zombie(&mut a, 400.0);
        app::avancer_de(&mut a, secondes(33) + 7);
        a
    };
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let (a, mut b) = (partie(1), partie(8));
    assert_eq!(hash(&a), hash(&b));
    let mut m = monde(&reste);
    m.reprise = Some(commun::instantane(&mut b));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *b.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut b, &mut c, secondes(25));
}
