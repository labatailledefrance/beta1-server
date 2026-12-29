//! Armes de bord : tourelle qui se pointe avant de tirer, obus explosifs qui tuent
//! dans leur rayon, sécurité de tir près des fantassins amis.

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, ConsigneTir, ModeTir, PhaseVol};
use beta1_server::aeronefs::inertie::Elan;
use beta1_server::aeronefs::{Aeronef, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::{Cible, OrdreRecu};
use beta1_server::tiles::TilesActives;
use beta1_server::unites::{Feu, Mobile, OrdreJoueur, TirEffectue, Unite};
use beta1_server::zombies::{Zombie, Zombies};

/// Tile des véhicules et sa voisine au nord (tiles d'essai : bâti pour i < 100,
/// rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
const NORD: TileId = TileId { ix: 146, iy: 6838 };

/// Mod `base` et un mod d'essai : les groupes donnés (x, y en Lambert-93, membres) et d'autres
/// objets du scénario, sans zombie.
fn catalogue(groupes: &[(f64, f64, &[&str])], objets: &str) -> Catalogue {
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
    s.push_str(objets);
    commun::avec_scenario("essai-armes", &s)
}

fn monde(groupes: &[(f64, f64, &[&str])]) -> App {
    monde_avec(groupes, "")
}

fn monde_avec(groupes: &[(f64, f64, &[&str])], objets: &str) -> App {
    let p = commun::ouvrir(&[&[T, NORD]]);
    let m = Monde::new(catalogue(groupes, objets), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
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

/// Personne ne tire à travers une colline, ni ne voit au travers.
#[test]
fn une_crete_arrete_les_tirs() {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T, NORD]], commun::tile_crete);
    let p = std::sync::Arc::new(beta1_server::tiles::Publication::ouvrir(&d, 4).unwrap());
    let groupes: [(f64, f64, &[&str]); 1] = [(146_500.0, 6_837_600.0, &["vbci"])];
    let mut a = app::app(Monde::new(catalogue(&groupes, ""), Some(p), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 40);
    let (p, f) = unite(&mut a, "vbci");
    let coups = |f: &Feu| f.armes.iter().map(|x| x.total).sum::<u64>();
    // Dix zombies derrière la crête, à 200 m, tournés vers le char : à portée, mais cachés, comme lui l'est pour eux.
    for k in 0..10u32 {
        poser_zombie(&mut a, 1000 + k, p.offset([k as f32 * 3.0, 200.0]), -std::f32::consts::FRAC_PI_2);
    }
    app::avancer_de(&mut a, 200);
    assert_eq!(coups(&unite(&mut a, "vbci").1), coups(&f), "tir à travers la crête");
    assert_eq!(vivants(&mut a, 1000..1010), 10);
    // Un autre devant elle : celui-là, il le voit.
    poser_zombie(&mut a, 2000, p.offset([0.0, 60.0]), 0.0);
    app::avancer_de(&mut a, 300);
    assert_eq!(vivants(&mut a, 2000..2001), 0, "toujours debout");
}

/// Cessez-le-feu, puis une portée trop courte, puis feu libre : le même zombie, au même endroit.
#[test]
fn la_consigne_de_tir_retient_le_feu() {
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["vbci"])]);
    let genre = commun::base().id_unite("vbci").unwrap();
    let mut q = a.world_mut().query::<&Unite>();
    let (numero, formation) =
        q.iter(a.world()).find(|u| u.genre == genre).map(|u| (u.numero, u.formation)).expect("vbci");
    let regler = |a: &mut App, cible, mode, portee| {
        let consigne = Consigne::Tirer(ConsigneTir { mode, portee });
        a.world_mut().write_message(OrdreRecu { origine: 1, cible, consigne });
    };
    let (p, _) = unite(&mut a, "vbci");
    // À 200 m, dos au char : le canon le prendrait.
    regler(&mut a, Cible::Formation(formation), ModeTir::CessezLeFeu, None);
    app::avancer_de(&mut a, 2);
    poser_zombie(&mut a, 1000, p.offset([0.0, 200.0]), std::f32::consts::FRAC_PI_2);
    let coups = |a: &mut App| unite(a, "vbci").1.armes.iter().map(|x| x.total).sum::<u64>();
    app::avancer_de(&mut a, 200);
    assert_eq!(coups(&mut a), 0, "cessez-le-feu");
    regler(&mut a, Cible::Unites(vec![numero]), ModeTir::Libre, Some(100));
    app::avancer_de(&mut a, 200);
    assert_eq!(coups(&mut a), 0, "plus loin que la portée permise");
    // Au contact, il se défend, même sous cessez-le-feu.
    regler(&mut a, Cible::Unites(vec![numero]), ModeTir::CessezLeFeu, None);
    poser_zombie(&mut a, 2000, p.offset([10.0, 0.0]), 0.0);
    app::avancer_de(&mut a, 200);
    assert_eq!((vivants(&mut a, 2000..2001), vivants(&mut a, 1000..1001)), (0, 1), "au contact seulement");
    regler(&mut a, Cible::Unites(vec![numero]), ModeTir::Libre, None);
    app::avancer_de(&mut a, 300);
    assert_eq!(vivants(&mut a, 1000..1001), 0, "feu libre");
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
    // L'obus vole 400 m à la vitesse de sa munition : personne ne tombe avant son arrivée.
    let vitesse = {
        let c = a.world().resource::<Catalogue>();
        c.armes().iter().find(|x| x.id == "canon-120").map(|x| x.munitions[0].vitesse).unwrap()
    };
    let vol = beta1_server::unites::combat::ticks_de_vol(400.0, vitesse);
    assert!(vol >= 4, "{vol} ticks de vol à {vitesse} m/s");
    app::avancer_de(&mut a, vol - 1);
    assert_eq!(vivants(&mut a, 2000..2010), 10, "l'obus est encore en vol");
    // Il arrive, puis le tick qui retire les morts.
    app::avancer_de(&mut a, 2);
    let morts = 10 - vivants(&mut a, 2000..2010);
    eprintln!("Leclerc : premier obus après {:.1} s, {vol} ticks de vol, {morts} zombies sur 10", ticks as f32 / 20.0);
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

/// Coups tirés à ce tick, relevés par un système d'essai.
#[derive(Resource, Default)]
struct Coups(Vec<TirEffectue>);

/// Un NH90 en vol stationnaire au milieu d'une horde : ses deux mitrailleuses de sabord tirent
/// sans ordre, chacune de son bord, d'en haut ; rien devant ni derrière lui.
#[test]
fn les_mitrailleuses_du_nh90_tirent_chacune_de_son_bord() {
    let mut a = monde_avec(
        &[],
        "[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837550.0\ntype = \"nh90-caiman-tth\"\n",
    );
    a.init_resource::<Coups>();
    a.add_systems(FixedLast, |mut lus: MessageReader<TirEffectue>, mut c: ResMut<Coups>| c.0.extend(lus.read()));
    let helico = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Feu)>();
        q.iter(a.world()).next().map(|(x, v, f)| (x.numero, *v, f.clone())).unwrap()
    };
    let (n, depart, f) = helico(&mut a);
    assert_eq!(f.munitions(), 2400, "deux mitrailleuses, 1 200 coups chacune");
    // Il part vers le nord, puis tient en l'air.
    let ordre = |a: &mut App, consigne| {
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
    };
    ordre(&mut a, Consigne::Rejoindre { but: depart.pos.offset([0.0, 600.0]) });
    while helico(&mut a).1.phase != PhaseVol::Croisiere {
        app::avancer_de(&mut a, 1);
    }
    app::avancer_de(&mut a, 60);
    ordre(&mut a, Consigne::Tenir);
    app::avancer_de(&mut a, 800);
    let (_, v, _) = helico(&mut a);
    assert_eq!((v.phase, v.elan), (PhaseVol::Croisiere, Elan::default()), "arrêté en l'air");
    assert!(v.hauteur > 60.0, "à {} m", v.hauteur);
    // Des zombies tout autour de lui, à 120 m, dont aucun n'est « chassé » : ils errent.
    for k in 0..36u32 {
        let x = (k as f32 * 10.0).to_radians();
        poser_zombie(&mut a, 3000 + k, v.pos.offset([120.0 * x.cos(), 120.0 * x.sin()]), x);
    }
    a.world_mut().resource_mut::<Coups>().0.clear();
    app::avancer_de(&mut a, 600);
    let (_, w, f) = helico(&mut a);
    assert_eq!((w.pos, w.hauteur, w.cap), (v.pos, v.hauteur, v.cap), "il n'a pas bougé");
    let coups = std::mem::take(&mut a.world_mut().resource_mut::<Coups>().0);
    assert!(f.armes.iter().all(|x| x.total > 20), "les deux bords tirent : {:?}", f.armes);
    for t in &coups {
        assert_eq!(t.hauteur, v.hauteur);
        let d = v.pos.vector_to(t.vers);
        let angle = (d[1].atan2(d[0]) - v.cap).sin().asin().to_degrees();
        assert!(angle.abs() >= 24.9, "tir à {angle:.0}° de l'axe, hors des deux secteurs");
    }
    let morts = 36 - vivants(&mut a, 3000..3036);
    eprintln!("NH90 à {} m : {} coups, {morts} zombies sur 36 en 30 s", v.hauteur, coups.len());
    assert!(morts >= 5, "{morts} morts");
}
