//! Explosions (G-05, B-02) : une bombe, un obus ou une arme nucléaire est une même explosion, aux
//! mêmes lois, décrite par sa charge. Le souffle tue les zombies près de l'impact d'une bombe, pas
//! sous une explosion nucléaire aérienne, et les éclats en touchent à la tête dans leur rayon ; il
//! tue ou blesse les fantassins selon la surpression, et les éclats les blessent ; il immobilise
//! puis détruit les véhicules selon leur blindage ; les bâtiments perdent une part de leur barre
//! de vie, et ces pertes se cumulent (vraies tiles de Brest, quand elles sont là).

use bevy::prelude::*;

use crate::commun;
use beta1_common::batiment::etat;
use beta1_common::catalogue::IMMOBILISE;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte};
use beta1_server::app::{self, Monde, Tick};
use beta1_server::batiments::Degats;
use beta1_server::catalogue::Catalogue;
use beta1_server::explosions::{AVenir, Souffles, Tir};
use beta1_server::tiles::TilesActives;
use beta1_server::unites::{ABord, Mobile, OrdreJoueur, Unite};
use beta1_server::vehicules::Avaries;
use beta1_server::zombies::feu::Pertes;
use beta1_server::zombies::{Zombie, Zombies};

/// Tile d'essai et sa voisine au nord (tiles d'essai : bâti pour i < 100, rivière en j = 250, mer
/// en j = 0) ; sur les vraies tiles, au cœur de Brest.
const T: TileId = TileId { ix: 146, iy: 6837 };
const NORD: TileId = TileId { ix: 146, iy: 6838 };

/// Mod `base` et un mod d'essai : les groupes donnés (x, y en Lambert-93, membres), sans zombie.
fn catalogue(groupes: &[(f64, f64, &[&str])]) -> Catalogue {
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6838] }]
"#,
    );
    s.push_str(&commun::groupes(groupes));
    commun::avec_scenario("essai-explosions", &s)
}

fn monde(groupes: &[(f64, f64, &[&str])]) -> App {
    let p = commun::ouvrir(&[&[T, NORD]]);
    let m = Monde::new(catalogue(groupes), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Le véhicule de ce type, et où il est.
fn vehicule(a: &mut App, genre: &str) -> (u32, Pos) {
    let g = commun::base().id_unite(genre).unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).find(|(u, _)| u.genre == g).map(|(u, m)| (u.numero, m.pos)).unwrap()
}

/// Tire l'arme `bombe` sur `pos`, qui y explose dans `dans` ticks.
fn tirer(a: &mut App, bombe: &str, pos: Pos, dans: u64, id: u64) {
    let b = a.world().resource::<Catalogue>().id_bombe(bombe).unwrap();
    let tick = a.world().resource::<Tick>().0 + dans;
    a.world_mut().write_message(Tir { pos, bombe: b, tick, id });
}

/// Pose un zombie à `p` (tile active).
fn poser_zombie(a: &mut App, id: u32, p: Pos) {
    let Pos { tile, local } = p.normalized();
    let e = a.world().resource::<TilesActives>().0[&tile];
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    let k = beta1_server::tiles::terrain::case(local).unwrap();
    z.occupation[k] += 1;
    z.liste.push(Zombie::new(id, genre, local, 0.0));
}

/// Les zombies `ids` encore debout, et ceux qui brûlent.
fn zombies(a: &mut App, ids: std::ops::Range<u32>) -> (usize, usize) {
    let mut q = a.world_mut().query::<&Zombies>();
    let l: Vec<Zombie> =
        q.iter(a.world()).flat_map(|z| z.liste.iter()).filter(|z| ids.contains(&z.id)).cloned().collect();
    (l.len(), l.iter().filter(|z| z.brule > 0).count())
}

/// Les fusiliers vivants et leurs positions.
fn fusiliers(a: &mut App) -> Vec<Pos> {
    let g = commun::base().id_unite("fusilier").unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).filter(|(u, _)| u.genre == g).map(|(_, m)| m.pos).collect()
}

#[test]
fn une_bombe_tue_les_zombies_pres_de_l_impact_seulement() {
    let mut a = monde(&[]);
    let p = Pos { tile: T, local: [200.0, 100.0] };
    poser_zombie(&mut a, 1000, p.offset([3.0, 0.0]));
    poser_zombie(&mut a, 1001, p.offset([120.0, 0.0]));
    tirer(&mut a, "aasm-hammer", p, 20, 1);
    app::avancer_de(&mut a, 19);
    assert_eq!(zombies(&mut a, 1000..1002).0, 2, "rien avant l'explosion");
    app::avancer_de(&mut a, 2);
    assert_eq!(zombies(&mut a, 1000..1001).0, 0, "à 3 m, au-delà de son seuil létal");
    assert_eq!(zombies(&mut a, 1001..1002).0, 1, "à 120 m, hors du souffle et des éclats : debout");
    assert!(a.world().resource::<Pertes>().souffle >= 1);
}

#[test]
fn les_eclats_d_un_obus_touchent_des_zombies_a_la_tete() {
    let mut a = monde(&[]);
    let p = Pos { tile: T, local: [200.0, 100.0] };
    // Quarante zombies en cercle à 15 m : hors du souffle mortel de l'obus (4 m), dans ses éclats.
    for k in 0..40u32 {
        let angle = k as f32 * std::f32::consts::TAU / 40.0;
        poser_zombie(&mut a, 2000 + k, p.offset([15.0 * angle.cos(), 15.0 * angle.sin()]));
    }
    tirer(&mut a, "obus-155-explosif", p, 20, 3);
    app::avancer_de(&mut a, 21);
    let debout = zombies(&mut a, 2000..2040).0;
    // Chance d'une sur deux au point d'impact, (1 − 15/50) à 15 m : environ un tiers tombent.
    assert!((15..=35).contains(&debout), "{debout} debout sur 40");
}

/// Les domaines écartent d'une distance ce qu'aucune explosion n'atteint : jamais ce qui en recevrait quelque chose.
#[test]
fn rien_de_ce_qu_un_souffle_atteint_n_est_ecarte() {
    let mut a = monde(&[]);
    let p = Pos { tile: T, local: [200.0, 100.0] };
    // Une salve de deux obus, et deux autres armes, en ligne : on s'en éloigne tout droit.
    let armes = [("obus-155-explosif", 0.0), ("obus-155-explosif", 30.0), ("aasm-hammer", 60.0), ("roquette-68", 90.0)];
    for (k, (arme, y)) in armes.into_iter().enumerate() {
        tirer(&mut a, arme, p.offset([0.0, -y]), 40, k as u64);
    }
    app::avancer_de(&mut a, 2);
    let explosions = a.world().resource::<AVenir>().0.clone();
    assert_eq!(explosions.len(), armes.len());
    for psi in [0.5, 2.5, 15.0] {
        let s = Souffles::new(explosions.clone(), psi);
        let (mut touches, mut ecartes) = (0, 0);
        for m in 0..4000 {
            let q = p.offset([0.0, 0.25 * m as f32]);
            let recue = explosions.iter().map(|x| x.effets_en(q).1).fold(0.0, f32::max);
            touches += usize::from(recue >= psi);
            ecartes += usize::from(!s.atteignent(q, 0.0));
            assert!(recue < psi || s.atteignent(q, 0.0), "à {} m, {recue} psi, au-dessus de {psi}", 0.25 * m as f32);
        }
        assert!(touches > 0 && ecartes > 0, "{psi} psi : {touches} touchés, {ecartes} écartés");
        // Ni trop large : au plus deux mètres de plus que ce qui est touché.
        assert!(4000 - ecartes <= touches + 8, "{psi} psi : {touches} touchés, {ecartes} écartés");
    }
}

#[test]
fn le_souffle_immobilise_puis_detruit_un_vehicule_selon_son_blindage() {
    let mut a = monde(&[(146_700.0, 6_837_600.0, &["gbc-180"]), (146_700.0, 6_837_640.0, &["leclerc"])]);
    let (camion, pos_camion) = vehicule(&mut a, "gbc-180");
    let (char, _) = vehicule(&mut a, "leclerc");
    // Une bombe de 250 kg à 5 m du camion, à une quarantaine de mètres du char.
    tirer(&mut a, "aasm-hammer", pos_camion.offset([5.0, 0.0]), 20, 9);
    app::avancer_de(&mut a, 21);
    let avaries = a.world().resource::<Avaries>().clone();
    assert!(avaries.detruit(camion), "camion à 5 m : détruit ({})", avaries.perte(camion));
    assert!(!avaries.immobilise(char), "char à 40 m : en état ({})", avaries.perte(char));
    // Même ordre aux deux : le char roule, l'épave ne bouge plus.
    let (avant, avant_char) = (vehicule(&mut a, "gbc-180").1, vehicule(&mut a, "leclerc").1);
    for u in [camion, char] {
        let consigne = Consigne::Rejoindre { but: avant.offset([200.0, 20.0]) };
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![u], consigne });
    }
    app::avancer_de(&mut a, 400);
    assert!(vehicule(&mut a, "gbc-180").1.distance(avant) < 0.5, "l'épave est restée sur place");
    assert!(vehicule(&mut a, "leclerc").1.distance(avant_char) > 10.0, "le char a roulé");
    // Immobilisé, il lève une alerte (D-04) ; l'épave, non : on n'y peut plus rien.
    assert!(!commun::alertes(&a).iter().any(|x| x.1 == GenreAlerte::VehiculeImmobilise));
    a.world_mut().resource_mut::<Avaries>().0.insert(char, IMMOBILISE);
    app::avancer_de(&mut a, 20);
    let immobilises: Vec<_> =
        commun::alertes(&a).into_iter().filter(|x| x.1 == GenreAlerte::VehiculeImmobilise).collect();
    assert_eq!(immobilises, [(char, GenreAlerte::VehiculeImmobilise)]);
}

/// Un véhicule fermé ne protège pas : ceux qu'il porte meurent du souffle, là où il est.
#[test]
fn les_passagers_d_un_vehicule_sont_touches_avec_lui() {
    let mut a = monde(&[(146_700.0, 6_837_600.0, &["vbci"]), (146_700.0, 6_837_620.0, &["fusilier"; 3])]);
    let (vbci, pos) = vehicule(&mut a, "vbci");
    let g = commun::base().id_unite("fusilier").unwrap();
    let mut q = a.world_mut().query::<&Unite>();
    let unites = q.iter(a.world()).filter(|u| u.genre == g).map(|u| u.numero).collect();
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne: Consigne::Embarquer { vehicule: vbci } });
    let mut dedans = a.world_mut().query::<&ABord>();
    for _ in 0..60 {
        if dedans.iter(a.world()).count() < 3 {
            app::avancer_de(&mut a, 20);
        }
    }
    assert_eq!(dedans.iter(a.world()).count(), 3);
    tirer(&mut a, "aasm-hammer", pos.offset([5.0, 0.0]), 20, 9);
    app::avancer_de(&mut a, 22);
    assert_eq!((dedans.iter(a.world()).count(), fusiliers(&mut a).len()), (0, 0));
}

#[test]
fn une_explosion_nucleaire_aerienne_enflamme_les_zombies_sans_les_souffler() {
    let mut a = monde(&[]);
    let p = Pos { tile: T, local: [200.0, 100.0] };
    poser_zombie(&mut a, 1000, p);
    tirer(&mut a, "asmp-a", p, 40, 1);
    app::avancer_de(&mut a, 45);
    // Au point zéro, sous 34 psi : debout, mais en feu.
    assert_eq!(zombies(&mut a, 1000..1001), (1, 1));
    assert_eq!(a.world().resource::<Pertes>().souffle, 0);
}

#[test]
fn souffle_et_eclats_sur_les_fantassins() {
    // Deux groupes de fusiliers : l'un sur l'impact, l'autre à 1 km.
    let pres: &[&str] = &["fusilier"; 4];
    let mut a = monde(&[(146_700.0, 6_837_600.0, pres), (146_700.0, 6_838_600.0, pres)]);
    let avant = fusiliers(&mut a);
    assert_eq!(avant.len(), 8);
    let centre = avant.iter().copied().min_by(|p, q| {
        let v = |x: &Pos| x.distance(Pos { tile: T, local: [200.0, 100.0] });
        v(p).total_cmp(&v(q))
    });
    let impact = centre.unwrap();
    tirer(&mut a, "aasm-hammer", impact, 20, 7);
    // Les morts sont retirés au nettoyage du tick.
    app::avancer_de(&mut a, 22);
    let apres = fusiliers(&mut a);
    let loin = apres.iter().filter(|p| p.distance(impact) > 500.0).count();
    assert_eq!(loin, 4, "le groupe à 1 km n'a rien");
    assert!(apres.len() < 8, "le fusilier sur l'impact est tué");
}

#[test]
fn les_pertes_des_batiments_se_cumulent_a_brest() {
    let Some(p) = commun::publication_de_brest() else { return };
    let m = Monde::new(catalogue(&[]), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    let impact = Pos { tile: T, local: [200.0, 300.0] };
    let somme = |a: &App| -> (u64, usize) {
        let d = a.world().resource::<Degats>();
        let pertes = d.tiles.values().flat_map(|e| &e.pertes).map(|&p| u64::from(p)).sum();
        (pertes, d.tiles.values().flat_map(|e| &e.pertes).filter(|&&p| p > 0).count())
    };
    tirer(&mut a, "aasm-hammer", impact, 40, 1);
    app::avancer_de(&mut a, 42);
    let (une, touches) = somme(&a);
    assert!(touches > 0, "des bâtiments autour de l'impact");
    tirer(&mut a, "aasm-hammer", impact, 40, 2);
    app::avancer_de(&mut a, 42);
    let (deux, touches2) = somme(&a);
    assert!(deux > une && touches2 >= touches, "{une} puis {deux}");
    // L'état visible suit la barre de vie (le feu peut l'avoir aggravé).
    for e in a.world().resource::<Degats>().tiles.values() {
        for (&p, &s) in e.pertes.iter().zip(&e.etats) {
            assert!(s >= etat(p), "perte {p}, état {s}");
        }
    }
}
