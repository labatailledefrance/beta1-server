//! Véhicules terrestres : déploiement espacé, embarquement, trajet, débarquement,
//! consommation, arrêt à sec, plein au dépôt, déterminisme.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::catalogue::IMMOBILISE;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, MeteoLocale};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::determinisme::StateHash;
use beta1_server::unites::{ABord, Mobile, Ordre, OrdreJoueur, Unite};
use beta1_server::vehicules::{Avaries, Carburant, Passagers};

/// Tile des groupes et sa voisine à l'est (tiles d'essai : bâti pour i < 100,
/// rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Numéros : les huit fantassins, puis le VBCI et le Griffon.
const VBCI: u32 = 8;
const GRIFFON: u32 = 9;

/// Mod `base` et un mod d'essai : un groupe de combat en (-100, 100) de `T`, un
/// VBCI et un Griffon en (0, 100), dépôt de F-34 en (190, 100), hors de leur portée ; sans zombie.
fn catalogue() -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-route/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-route/mod.toml"),
        "id = \"essai-route\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.join("essai-route/scenarios/officiel.toml"),
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur", "fusilier", "fusilier", "fusilier", "mitrailleur"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
membres = ["vbci", "griffon-vtt"]
[[scenario.depots]]
zone = "LAMB93"
x = 146690.0
y = 6837600.0
rayon = 80.0
stocks = { "f-34" = 1000.0 }
"#,
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-route".to_owned()]).unwrap()
}

fn monde(threads: usize) -> App {
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = Monde::new(catalogue(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn vehicule(a: &mut App, numero: u32) -> (Mobile, Carburant, Passagers, Ordre) {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Carburant, &Passagers, &Ordre)>();
    q.iter(a.world())
        .find(|(u, ..)| u.numero == numero)
        .map(|(_, m, c, p, o)| (*m, *c, p.clone(), *o))
        .expect("véhicule")
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Avance jusqu'à ce que `f` soit vrai, `max` ticks au plus ; rend le nombre de ticks.
fn jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) -> u64 {
    for k in 0..max {
        if f(a) {
            return k;
        }
        app::avancer_de(a, 1);
    }
    panic!("condition jamais remplie en {max} ticks");
}

fn a_bord(a: &mut App) -> Vec<(u32, u32)> {
    let mut v: Vec<_> =
        a.world_mut().query::<(&Unite, &ABord)>().iter(a.world()).map(|(u, b)| (u.numero, b.vehicule)).collect();
    v.sort_unstable();
    v
}

#[test]
fn deployes_espaces_pleins_et_vides() {
    let mut a = monde(2);
    let (vbci, c, p, o) = vehicule(&mut a, VBCI);
    let (griffon, ..) = vehicule(&mut a, GRIFFON);
    assert_eq!(c, Carburant::plein(500.0));
    assert!(p.liste.is_empty() && !p.debarquer);
    assert_eq!(o, Ordre::Tenir);
    assert!(vbci.pos.distance(griffon.pos) >= 12.0, "écart {}", vbci.pos.distance(griffon.pos));
    assert!(vbci.pos.distance(Pos { tile: T, local: [0.0, 100.0] }) < 30.0);
}

#[test]
fn embarquer_rouler_debarquer() {
    let mut a = monde(2);
    // Le groupe de combat monte dans le VBCI (neuf places).
    ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: VBCI });
    jusqu_a(&mut a, 2000, |a| a_bord(a).len() == 8);
    assert!(a_bord(&mut a).iter().all(|&(_, v)| v == VBCI));
    let (_, plein, p, _) = vehicule(&mut a, VBCI);
    assert_eq!(p.liste.len(), 8);
    // Le Griffon n'embarque pas dans le VBCI : un véhicule n'est pas un passager.
    ordonner(&mut a, vec![GRIFFON], Consigne::Embarquer { vehicule: VBCI });
    // Le VBCI va à 300 m à l'est, avec ses passagers.
    let but = Pos { tile: T, local: [300.0, 100.0] };
    ordonner(&mut a, vec![VBCI], Consigne::Rejoindre { but });
    let ticks = jusqu_a(&mut a, 4000, |a| vehicule(a, VBCI).0.pos.distance(but) < 1.0);
    let (m, c, _, _) = vehicule(&mut a, VBCI);
    assert!(c.litres < plein.litres, "le VBCI a consommé");
    // 300 m hors route à 40 km/h, moins d'une minute ; à pied, plus de trois.
    assert!(ticks < 20 * 60, "{ticks} ticks");
    assert_eq!(a_bord(&mut a).len(), 8);
    // Arrêté, il débarque son groupe sur son flanc.
    app::avancer_de(&mut a, 40);
    ordonner(&mut a, vec![VBCI], Consigne::Debarquer);
    app::avancer_de(&mut a, 2);
    assert!(a_bord(&mut a).is_empty());
    let pieds: Vec<Pos> = a
        .world_mut()
        .query::<(&Unite, &Mobile)>()
        .iter(a.world())
        .filter(|(u, _)| u.numero < 8)
        .map(|(_, x)| x.pos)
        .collect();
    assert_eq!(pieds.len(), 8);
    assert!(pieds.iter().all(|p| p.distance(m.pos) < 25.0));
    assert_eq!(vehicule(&mut a, GRIFFON).3, Ordre::Tenir, "le Griffon n'a pas bougé");
}

#[test]
fn un_passager_debarque_seul_a_l_arret() {
    let mut a = monde(2);
    ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: VBCI });
    jusqu_a(&mut a, 2000, |a| a_bord(a).len() == 8);
    // En marche : le passager attend l'arrêt pour descendre.
    let but = Pos { tile: T, local: [300.0, 100.0] };
    ordonner(&mut a, vec![VBCI], Consigne::Rejoindre { but });
    app::avancer_de(&mut a, 40);
    ordonner(&mut a, vec![3], Consigne::Debarquer);
    app::avancer_de(&mut a, 2);
    assert_eq!(a_bord(&mut a).len(), 8, "en marche, personne ne descend");
    assert_eq!(vehicule(&mut a, VBCI).2.sortants, vec![3]);
    // Arrivé, à l'arrêt : lui seul descend, à son flanc ; le véhicule garde son ordre.
    jusqu_a(&mut a, 4000, |a| a_bord(a).len() == 7);
    let (m, _, p, _) = vehicule(&mut a, VBCI);
    assert!(m.pos.distance(but) < 5.0, "descendu à l'arrivée");
    assert!(!p.liste.contains(&3) && p.sortants.is_empty() && !p.debarquer);
    let pieton =
        a.world_mut().query::<(&Unite, &Mobile)>().iter(a.world()).find(|(u, _)| u.numero == 3).map(|(_, x)| x.pos);
    assert!(pieton.is_some_and(|x| x.distance(m.pos) < 25.0), "{pieton:?}");
    // Un ordre à un passager qui n'est à bord de rien ne change rien.
    ordonner(&mut a, vec![3], Consigne::Debarquer);
    app::avancer_de(&mut a, 2);
    assert_eq!(a_bord(&mut a).len(), 7);
}

#[test]
fn a_sec_il_s_arrete_puis_fait_le_plein_au_depot() {
    let mut a = monde(2);
    // Réservoir presque vide : il s'arrête en route.
    let mut q = a.world_mut().query::<(&Unite, &mut Carburant)>();
    for (u, mut c) in q.iter_mut(a.world_mut()) {
        if u.numero == GRIFFON {
            c.litres = 0.1;
        }
    }
    let depart = vehicule(&mut a, GRIFFON).0.pos;
    let but = Pos { tile: T, local: [420.0, 100.0] };
    ordonner(&mut a, vec![GRIFFON], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 2000, |a| vehicule(a, GRIFFON).1.litres == 0.0);
    app::avancer_de(&mut a, 100);
    let (m, ..) = vehicule(&mut a, GRIFFON);
    // 0,1 L à 50 L/100 km : 200 m, puis il s'arrête en route.
    let roule = m.pos.distance(depart);
    assert!((150.0..230.0).contains(&roule), "{roule} m");
    assert!(m.pos.distance(but) > 150.0, "arrêté en route");
    // À l'arrêt, dans le rayon du dépôt : il fait le plein complet avant de repartir.
    jusqu_a(&mut a, 2000, |a| vehicule(a, GRIFFON).1.litres > 0.0);
    let (m, c, ..) = vehicule(&mut a, GRIFFON);
    assert!(c.au_plein);
    jusqu_a(&mut a, 20 * 400, |a| !vehicule(a, GRIFFON).1.au_plein);
    let (m2, c2, ..) = vehicule(&mut a, GRIFFON);
    assert_eq!(c2.litres, 400.0);
    assert!(m2.pos.distance(m.pos) < 1.0, "immobile pendant le plein");
    jusqu_a(&mut a, 4000, |a| vehicule(a, GRIFFON).0.pos.distance(but) < 1.0);
}

/// Sous une forte pluie, les roues s'enlisent hors route ; à pied, on marche du même pas (A-11).
#[test]
fn la_pluie_ralentit_les_roues_hors_route() {
    // Vitesses les plus hautes du VBCI et du fusilier 1, sur 100 m hors route.
    let vitesses = |m: MeteoLocale| {
        let mut a = monde(2);
        commun::meteo(&mut a, m);
        for (n, local) in [(VBCI, [100.0, 100.0]), (1, [-50.0, 60.0])] {
            ordonner(&mut a, vec![n], Consigne::Rejoindre { but: Pos { tile: T, local } });
        }
        let mut max = [0.0f32; 2];
        for _ in 0..120 {
            app::avancer_de(&mut a, 1);
            for (u, m) in a.world_mut().query::<(&Unite, &Mobile)>().iter(a.world()) {
                let v = m.vitesse[0].hypot(m.vitesse[1]);
                match u.numero {
                    VBCI => max[0] = max[0].max(v),
                    1 => max[1] = max[1].max(v),
                    _ => {}
                }
            }
        }
        max
    };
    let (sec, averse) = (vitesses(MeteoLocale::CALME), vitesses(MeteoLocale { pluie: 80, ..MeteoLocale::CALME }));
    let c = commun::base();
    let vbci = c.unites().iter().find(|u| u.id == "vbci").unwrap();
    let part = c.itineraire(vbci.itineraire).unwrap().pluie;
    assert!(part < 1.0 && sec[0] > 5.0 && sec[1] > 1.0, "{sec:?}");
    assert!((averse[0] / sec[0] - part).abs() < 0.02, "{sec:?} {averse:?}");
    assert!((averse[1] - sec[1]).abs() < 1e-3, "{sec:?} {averse:?}");
}

#[test]
fn meme_hash_quel_que_soit_le_nombre_de_threads() {
    let hash = |threads| {
        let mut a = monde(threads);
        ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: VBCI });
        ordonner(&mut a, vec![GRIFFON], Consigne::Rejoindre { but: Pos { tile: T, local: [300.0, 100.0] } });
        app::avancer_de(&mut a, 600);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(4));
}

/// Dans les flammes, un véhicule est immobilisé, puis détruit : ses passagers descendent (A-06).
#[test]
fn les_flammes_detruisent_un_vehicule() {
    let mut a = monde(2);
    ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: VBCI });
    jusqu_a(&mut a, 2000, |a| a_bord(a).len() == 8);
    // Où qu'il aille, elles le suivent.
    let brule = |a: &mut App, max: u64, perte: u8| {
        jusqu_a(a, max, |a| {
            let pos = vehicule(a, VBCI).0.pos;
            commun::flamme(a, pos);
            a.world().resource::<Avaries>().perte(VBCI) >= perte
        })
    };
    let ticks = brule(&mut a, 20 * 240, IMMOBILISE);
    assert!(ticks > 20 * 120, "{ticks} ticks");
    assert_eq!(a_bord(&mut a).len(), 8);
    brule(&mut a, 20 * 240, u8::MAX);
    jusqu_a(&mut a, 200, |a| a_bord(a).is_empty());
}
