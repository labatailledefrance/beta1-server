//! Véhicules terrestres : déploiement espacé, embarquement, trajet, débarquement,
//! consommation, arrêt à sec, plein au dépôt, marche motorisée (D-01), déterminisme.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::catalogue::IMMOBILISE;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, MeteoLocale, Parcours};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::{Cible, OrdreRecu};
use beta1_server::sauvegarde::reprise::Reprise;
use beta1_server::tiles::Publication;
use beta1_server::unites::{ABord, Mobile, Ordre, OrdreJoueur, Unite};
use beta1_server::vehicules::{Avaries, Carburant, Passagers};

/// Tile des groupes et sa voisine à l'est (tiles d'essai : bâti pour i < 100,
/// rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Numéros : les huit fantassins, puis le VBCI et le Griffon.
const VBCI: u32 = 8;
const GRIFFON: u32 = 9;

/// Un seul groupe : le sien, avec son Griffon.
const MOTORISE: &str = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur", "fusilier", "fusilier", "fusilier", "mitrailleur", "griffon-vtt"]
"#;
/// Numéro de ce Griffon.
const LE_SIEN: u32 = 8;

/// Mod `base` et un mod d'essai : un groupe de combat en (-100, 100) de `T`, un
/// VBCI et un Griffon en (0, 100), dépôt de F-34 en (190, 100), hors de leur portée ; sans zombie.
fn catalogue() -> Catalogue {
    commun::avec_scenario(
        "essai-route",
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
}

fn monde(threads: usize) -> App {
    let mut a = monde_de(&commun::ouvrir(&[&[T, EST]]), threads, None);
    app::avancer_de(&mut a, 40);
    a
}

/// Ce monde sur `p`, neuf ou repris, avant son premier tick.
fn monde_de(p: &Arc<Publication>, threads: usize, reprise: Option<Arc<Reprise>>) -> App {
    let mut m = Monde::new(catalogue(), Some(p.clone()), "officiel").unwrap();
    m.reprise = reprise;
    app::app(m, threads, false)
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
#[track_caller]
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
    let mut a = monde(1);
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
    let mut a = monde(1);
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
    let mut a = monde(1);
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
    let mut a = monde(1);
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
        let mut a = monde(1);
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
        commun::hacher_a_chaque_tick(&mut a);
        ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: VBCI });
        ordonner(&mut a, vec![GRIFFON], Consigne::Rejoindre { but: Pos { tile: T, local: [300.0, 100.0] } });
        app::avancer_de(&mut a, 600);
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(4));
}

/// Dans les flammes, un véhicule est immobilisé, puis détruit : ses passagers descendent (A-06).
#[test]
fn les_flammes_detruisent_un_vehicule() {
    let mut a = monde(1);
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

/// Les deux tiles, celle de l'est toute en terre nue : le bâti d'une tile d'essai en barrerait l'entrée.
fn plaine_a_l_est() -> Arc<Publication> {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T, EST]], |t| {
        if t == EST { commun::tile_lisiere(t, 0, 0) } else { commun::tile_essai(t) }
    });
    Arc::new(Publication::ouvrir(&d, 4).unwrap())
}

/// Le monde de ces essais, où l'on peut aller loin.
fn monde_ouvert(threads: usize) -> App {
    let mut a = monde_de(&plaine_a_l_est(), threads, None);
    app::avancer_de(&mut a, 40);
    a
}

/// Un point de la tile voisine, à plus d'un kilomètre du groupe et du VBCI.
fn au_loin(x: f32) -> Pos {
    Pos { tile: EST, local: [x, 100.0] }
}

/// Le groupe et le VBCI, le Griffon restant sur place.
fn tous() -> Vec<u32> {
    (0..=VBCI).collect()
}

/// Où sont les huit fantassins qui sont au sol.
fn pietons(a: &mut App) -> Vec<Pos> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).filter(|(u, _)| u.numero < 8).map(|(_, m)| m.pos).collect()
}

/// Envoyés loin ensemble, les hommes montent dans le véhicule, qui les attend ; à l'arrivée, ils descendent et prennent
/// leur place (D-01).
#[test]
fn la_troupe_monte_dans_son_vehicule() {
    let mut a = monde_ouvert(1);
    let depart = vehicule(&mut a, VBCI).0.pos;
    let but = au_loin(200.0);
    ordonner(&mut a, tous(), Consigne::Rejoindre { but });
    jusqu_a(&mut a, secondes(120), |a| a_bord(a).len() == 8);
    assert!(a_bord(&mut a).iter().all(|&(_, v)| v == VBCI), "le Griffon, qui ne va nulle part, n'en prend aucun");
    let attendu = vehicule(&mut a, VBCI).0.pos.distance(depart);
    assert!(attendu < 40.0, "parti de {attendu} m sans eux");
    // Il roule, et n'en laisse aucun en route.
    jusqu_a(&mut a, secondes(300), |a| {
        let loin = vehicule(a, VBCI).0.pos.distance(but) > 500.0;
        assert!(!loin || a_bord(a).len() == 8);
        a_bord(a).is_empty()
    });
    assert!(vehicule(&mut a, VBCI).0.pos.distance(but) < 60.0, "descendus à l'arrivée");
    app::avancer_de(&mut a, secondes(60));
    assert!(a_bord(&mut a).is_empty());
    let places = pietons(&mut a);
    assert!(places.len() == 8 && places.iter().all(|p| p.distance(but) < 60.0), "{places:?}");
}

/// À quelques centaines de mètres aussi, on y va en véhicule (D-01).
#[test]
fn a_trois_cents_metres_on_monte() {
    let mut a = monde(1);
    let but = Pos { tile: T, local: [300.0, 100.0] };
    ordonner(&mut a, tous(), Consigne::Rejoindre { but });
    jusqu_a(&mut a, secondes(150), |a| a_bord(a).len() == 8);
    jusqu_a(&mut a, secondes(150), |a| a_bord(a).is_empty());
    assert!(vehicule(&mut a, VBCI).0.pos.distance(but) < 60.0, "descendus à l'arrivée");
    app::avancer_de(&mut a, secondes(60));
    let places = pietons(&mut a);
    assert!(places.len() == 8 && places.iter().all(|p| p.distance(but) < 60.0), "{places:?}");
}

/// L'ordre donné aux hommes seuls : leur véhicule, resté plus loin, vient les prendre, et les mène à leur but (D-01).
#[test]
fn leur_vehicule_vient_les_chercher() {
    let p = plaine_a_l_est();
    let mut m = Monde::new(commun::avec_scenario("essai-motorise", MOTORISE), Some(p), "officiel").unwrap();
    m.reprise = None;
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    let loin = Pos { tile: T, local: [350.0, 100.0] };
    ordonner(&mut a, vec![LE_SIEN], Consigne::Rejoindre { but: loin });
    jusqu_a(&mut a, secondes(180), |a| vehicule(a, LE_SIEN).0.pos.distance(loin) < 5.0);
    app::avancer_de(&mut a, secondes(5));
    assert!(a_bord(&mut a).is_empty(), "parti seul");
    let depart = pietons(&mut a);
    let but = au_loin(200.0);
    ordonner(&mut a, (0..LE_SIEN).collect(), Consigne::Rejoindre { but });
    jusqu_a(&mut a, secondes(240), |a| a_bord(a).len() == 8);
    let prise = vehicule(&mut a, LE_SIEN).0.pos;
    assert!(depart.iter().any(|x| x.distance(prise) < 60.0), "il est venu à eux : {prise:?}");
    jusqu_a(&mut a, secondes(300), |a| a_bord(a).is_empty());
    assert!(vehicule(&mut a, LE_SIEN).0.pos.distance(but) < 60.0, "descendus à l'arrivée");
    app::avancer_de(&mut a, secondes(60));
    let places = pietons(&mut a);
    assert!(places.len() == 8 && places.iter().all(|p| p.distance(but) < 60.0), "{places:?}");

    // Il part avec eux ; repris sans eux, il les dépose là où il va, et ils y restent.
    let retour = Pos { tile: T, local: [350.0, 100.0] };
    ordonner(&mut a, (0..=LE_SIEN).collect(), Consigne::Rejoindre { but: au_loin(-450.0) });
    jusqu_a(&mut a, secondes(150), |a| a_bord(a).len() == 8);
    ordonner(&mut a, vec![LE_SIEN], Consigne::Rejoindre { but: retour });
    jusqu_a(&mut a, secondes(300), |a| a_bord(a).is_empty());
    app::avancer_de(&mut a, secondes(40));
    let places = pietons(&mut a);
    assert!(a_bord(&mut a).is_empty() && places.iter().all(|p| p.distance(retour) < 60.0), "{places:?}");
}

/// Tout près, on y va à pied.
#[test]
fn pres_on_marche() {
    let mut a = monde(1);
    ordonner(&mut a, tous(), Consigne::Rejoindre { but: Pos { tile: T, local: [-30.0, 100.0] } });
    for _ in 0..20 {
        app::avancer_de(&mut a, secondes(1));
        assert!(a_bord(&mut a).is_empty());
    }
    assert!(pietons(&mut a).iter().any(|p| p.local[0] > -90.0), "en marche");
}

/// Un autre ordre donné à ceux qui sont à bord les fait descendre, sans leur véhicule ; `Debarquer`, donné au véhicule,
/// les fait descendre pour de bon.
#[test]
fn les_ordres_donnes_en_chemin() {
    for (a_qui, consigne) in [((0..8).collect(), Consigne::Tenir), (vec![VBCI], Consigne::Debarquer)] {
        let mut a = monde_ouvert(1);
        ordonner(&mut a, tous(), Consigne::Rejoindre { but: au_loin(200.0) });
        jusqu_a(&mut a, secondes(120), |a| a_bord(a).len() == 8);
        app::avancer_de(&mut a, secondes(5));
        ordonner(&mut a, a_qui, consigne.clone());
        // Le véhicule s'arrête pour les premiers ; à son ordre à lui, il finit d'abord sa route.
        jusqu_a(&mut a, secondes(300), |a| a_bord(a).is_empty());
        for _ in 0..20 {
            app::avancer_de(&mut a, secondes(1));
            assert!(a_bord(&mut a).is_empty(), "{consigne:?} : ils ne remontent pas");
        }
        assert_eq!(pietons(&mut a).len(), 8);
    }
}

/// Aux étapes d'un parcours, on reste à bord ; on descend à la dernière.
#[test]
fn un_parcours_ne_fait_descendre_qu_au_bout() {
    let mut a = monde_ouvert(1);
    let points = vec![au_loin(-300.0), au_loin(250.0)];
    let recu = OrdreRecu {
        origine: 0,
        cible: Cible::Unites(tous()),
        consigne: Consigne::Parcourir(Parcours { points: points.clone(), boucle: false }),
    };
    a.world_mut().write_message(recu);
    jusqu_a(&mut a, secondes(180), |a| a_bord(a).len() == 8);
    jusqu_a(&mut a, secondes(300), |a| {
        let loin = vehicule(a, VBCI).0.pos.distance(points[1]) > 300.0;
        assert!(!loin || a_bord(a).len() == 8, "descendus à l'étape");
        a_bord(a).is_empty()
    });
}

/// Une marche motorisée survit à une reprise, à chacune de ses étapes, quel que soit le nombre de threads.
#[test]
fn une_marche_motorisee_reprend() {
    let p = plaine_a_l_est();
    let en_marche = |threads, a_bord_au_moins: usize| {
        let mut a = monde_de(&p, threads, None);
        commun::hacher_a_chaque_tick(&mut a);
        app::avancer_de(&mut a, 40);
        ordonner(&mut a, tous(), Consigne::Rejoindre { but: au_loin(200.0) });
        jusqu_a(&mut a, secondes(120), |a| a_bord(a).len() >= a_bord_au_moins);
        a
    };
    for a_bord_au_moins in [1, 8] {
        let (a, mut b) = (en_marche(1, a_bord_au_moins), en_marche(8, a_bord_au_moins));
        assert_eq!(commun::hash(&a), commun::hash(&b));
        let reprise = commun::instantane(&mut b);
        let mut c = monde_de(&p, 4, Some(reprise));
        app::verifier(&mut c).unwrap();
        commun::avancer_ensemble(&mut b, &mut c, 400);
    }
}
