//! Avions (bases aériennes, B-07) : posés sur leurs emplacements au départ, scénario refusé
//! sans emplacement libre (ou à son gabarit), roulage au sol et décollage, une piste à la fois, partagée entre celui qui
//! descend et celui qui a le temps de partir, atterrissage
//! sur une autre piste puis roulage jusqu'à un emplacement libre, ordre refusé sans
//! emplacement libre et sans réveiller les tiles du but, piste bloquée et son alerte, piste raccourcie ou coupée par des
//! cratères (B-05), chantier d'emplacement sans piste ou sur une piste, zone de poser d'un hélicoptère, reconnaissance d'un drone MALE, points de passage, épave,
//! déterminisme.

use bevy::prelude::*;

use crate::commun;
use crate::commun::joueur::en_ligne;
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::{Piste, Rang, RefPiste};
use beta1_common::protocol::{
    ClientMessage, Consigne, Forme, GenreAlerte, Parcours, Patrouille, PhaseVol, RefusVol, ServerMessage,
};
use beta1_server::aeronefs::avion::Avion;
use beta1_server::aeronefs::epaves::Epaves;
use beta1_server::aeronefs::{Aeronef, BruitRotor, Cellule, OrdreVol, Reservoir, Vol};
use beta1_server::alertes::Alertes;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::Construction;
use beta1_server::explosions::{Cratere, Crateres};
use beta1_server::tiles::{TerrainsLus, TilesActives};
use beta1_server::unites::OrdreJoueur;

/// Deux pistes en dur d'est en ouest, à 4 km l'une de l'autre : P1 dans T1, P2 dans T2.
const T1: TileId = TileId { ix: 146, iy: 6837 };
const T2: TileId = TileId { ix: 150, iy: 6837 };
const P1: RefPiste = RefPiste { tile: T1, rang: Rang::Dur(0) };
const P2: RefPiste = RefPiste { tile: T2, rang: Rang::Dur(0) };
/// Piste de 760 m sur 30 m, à 60 m au nord du centre de la tile (le bâti des tiles d'essai
/// est à l'ouest, la rivière au centre, la mer au sud).
const PISTE: ([f32; 2], [f32; 2]) = ([-280.0, 60.0], [480.0, 60.0]);

/// Tiles des deux bases, et les huit autour de chacune.
fn tiles() -> Vec<TileId> {
    (145..=151).flat_map(|ix| (6836..=6838).map(move |iy| TileId { ix, iy })).collect()
}

/// Mod `base` et un mod d'essai : un emplacement à 50 m au nord de chaque piste (et un
/// deuxième à P1, à côté), sans zombie, et `avions` Rafale posés au départ près de P1.
fn catalogue(avions: usize) -> Catalogue {
    catalogue_de(&vec!["rafale-c"; avions])
}

/// Comme [`catalogue`], avec ces types d'avions posés au départ près de P1.
fn catalogue_de(avions: &[&str]) -> Catalogue {
    catalogue_avec(avions, "")
}

/// Le même, `plus` ajouté au scénario.
fn catalogue_avec(avions: &[&str], plus: &str) -> Catalogue {
    let emplacement = |x: f64, y: f64| {
        format!(
            "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\ntype = \"emplacement-avion\"\ncap = 180.0\n"
        )
    };
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [145, 151], y = [6836, 6838] }]
"#,
    );
    s += &emplacement(146_500.0, 6_837_610.0);
    s += &emplacement(146_530.0, 6_837_610.0);
    s += &emplacement(150_500.0, 6_837_610.0);
    for (k, genre) in avions.iter().enumerate() {
        s += &format!(
            "[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = {:.1}\ny = 6837612.0\ntype = \"{genre}\"\n",
            146_500.0 + 30.0 * k as f64
        );
    }
    s += plus;
    commun::avec_scenario("essai-avions", &s)
}

fn app_de(avions: usize, threads: usize) -> App {
    app_du_catalogue(catalogue(avions), threads)
}

fn app_du_catalogue(c: Catalogue, threads: usize) -> App {
    app_des_lieux(c, threads, &[])
}

/// Le même, ces bases aériennes parmi les lieux de la publication.
fn app_des_lieux(c: Catalogue, threads: usize, bases: &[(&str, Pos)]) -> App {
    app::app(monde_des_lieux(c, bases), threads, false)
}

fn monde_des_lieux(c: Catalogue, bases: &[(&str, Pos)]) -> Monde {
    let d = commun::dossier();
    let toutes = tiles();
    commun::publication_de(&d, &[&toutes], |t| {
        if t == T1 || t == T2 { commun::tile_pistes(t, &[PISTE]) } else { commun::tile_essai(t) }
    });
    commun::ecrire_lieux(&d, "aerien", bases);
    let p = std::sync::Arc::new(beta1_server::tiles::Publication::ouvrir(&d, 4).unwrap());
    Monde::new(c, Some(p), "officiel").unwrap()
}

fn monde(threads: usize) -> App {
    let mut a = app_de(2, threads);
    app::avancer_de(&mut a, 40);
    a
}

/// Avions, par numéro.
fn avions(a: &mut App) -> Vec<(u32, Vol, Avion, OrdreVol)> {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Avion, &OrdreVol)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(x, v, av, o)| (x.numero, *v, *av, *o)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Emplacements bâtis, par numéro : (numéro, centre, piste).
fn emplacements(a: &mut App) -> Vec<(u32, Pos, Option<RefPiste>)> {
    let mut q = a.world_mut().query::<&Construction>();
    let mut v: Vec<_> = q.iter(a.world()).map(|c| (c.numero, c.pos, c.piste)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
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

/// Un avion, par numéro.
fn avion(a: &mut App, n: u32) -> (Vol, Avion, OrdreVol) {
    avions(a).into_iter().find(|x| x.0 == n).map(|x| (x.1, x.2, x.3)).unwrap()
}

/// Circuit de patrouille loin au nord.
fn circuit() -> Consigne {
    Consigne::Patrouiller(Patrouille {
        centre: Pos { tile: TileId { ix: 148, iy: 6860 }, local: [0.0, 0.0] },
        rayon: 3000,
        axe: 0,
        forme: Forme::Cercle,
    })
}

/// Point de P2, où l'on envoie se poser.
fn vers_p2() -> Consigne {
    Consigne::Rejoindre { but: Pos { tile: T2, local: [100.0, 60.0] } }
}

#[test]
fn poses_sur_leurs_emplacements_rattaches_a_leur_piste() {
    let mut a = monde(1);
    let e = emplacements(&mut a);
    assert_eq!(e.iter().map(|x| x.2).collect::<Vec<_>>(), [Some(P1), Some(P1), Some(P2)]);
    let v = avions(&mut a);
    assert_eq!(v.len(), 2);
    for (k, (_, vol, av, _)) in v.iter().enumerate() {
        assert_eq!(vol.phase, PhaseVol::Pose);
        assert_eq!(av.emplacement, Some(e[k].0), "chaque avion sur l'emplacement le plus proche");
        assert!(vol.pos.distance(e[k].1) < 0.01);
        assert_eq!((av.piste, av.base_piste), (None, Some(P1)));
    }
}

#[test]
fn sans_emplacement_libre_le_scenario_est_refuse() {
    // Trois avions pour deux emplacements à P1 (celui de P2 est trop loin).
    let mut a = app_de(3, 1);
    let arrete = (0..40).any(|_| {
        app::avancer_de(&mut a, 1);
        a.should_exit().is_some_and(|e| e.is_error())
    });
    assert!(arrete);
}

#[test]
fn un_gros_porteur_ne_prend_pas_un_emplacement_de_chasseur() {
    // Les emplacements de l'essai sont de gabarit chasseur : l'A400M n'en a aucun.
    let mut a = app_du_catalogue(catalogue_de(&["a400m"]), 1);
    let arrete = (0..40).any(|_| {
        app::avancer_de(&mut a, 1);
        a.should_exit().is_some_and(|e| e.is_error())
    });
    assert!(arrete);
}

#[test]
fn decollent_l_un_apres_l_autre_depuis_leurs_emplacements() {
    let mut a = monde(1);
    let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
    ordonner(&mut a, n.clone(), circuit());
    // Le premier (plus petit numéro) a la piste ; il quitte son emplacement et roule.
    jusqu_a(&mut a, 40, |a| avion(a, n[0]).0.phase == PhaseVol::Taxi);
    let (_, premier, _) = avion(&mut a, n[0]);
    assert_eq!((premier.piste, premier.emplacement), (Some(P1), None));
    let (v2, second, _) = avion(&mut a, n[1]);
    assert_eq!(v2.phase, PhaseVol::Pose, "le second attend à son emplacement");
    assert_eq!(second.demande.map(|d| (d.piste, d.atterrissage)), Some((P1, false)));
    // Roulage au sol, roulage sur la piste, rotation : la piste est rendue.
    jusqu_a(&mut a, 6000, |a| avion(a, n[0]).0.phase == PhaseVol::Roulage);
    jusqu_a(&mut a, 6000, |a| avion(a, n[0]).0.phase == PhaseVol::Montee);
    assert_eq!(avion(&mut a, n[0]).1.piste, None);
    // Le second part à son tour.
    jusqu_a(&mut a, 40, |a| avion(a, n[1]).1.piste == Some(P1));
    jusqu_a(&mut a, 6000, |a| avion(a, n[1]).0.phase == PhaseVol::Montee);
}

/// Le premier avion revient se poser sur P1 ; en finale, il la partage avec le second, qui en part (B-07). Leurs numéros.
fn l_un_arrive_l_autre_part(a: &mut App) -> [u32; 2] {
    let n: Vec<u32> = avions(a).iter().map(|x| x.0).collect();
    ordonner(a, vec![n[0]], circuit());
    jusqu_a(a, 6000, |a| avion(a, n[0]).0.phase == PhaseVol::Montee);
    app::avancer_de(a, 20 * 60);
    ordonner(a, vec![n[0]], Consigne::Rejoindre { but: Pos { tile: T1, local: [100.0, 60.0] } });
    jusqu_a(a, 20 * 600, |a| avion(a, n[0]).1.approche.is_some_and(|x| x.finale));
    ordonner(a, vec![n[1]], circuit());
    jusqu_a(a, 40, |a| avion(a, n[1]).0.phase == PhaseVol::Taxi);
    assert_eq!([n[0], n[1]].map(|n| avion(a, n).1.piste), [Some(P1); 2], "ils la tiennent tous les deux");
    [n[0], n[1]]
}

#[test]
fn un_avion_part_pendant_qu_un_autre_descend() {
    let mut a = monde(1);
    let [arrive, part] = l_un_arrive_l_autre_part(&mut a);
    jusqu_a(&mut a, 20 * 120, |a| avion(a, part).0.phase == PhaseVol::Montee);
    let (v, av, _) = avion(&mut a, arrive);
    assert!(v.en_l_air() && av.approche.is_some_and(|x| x.finale), "il arrive encore");
    // La piste libérée à temps, il se pose sans remettre les gaz.
    jusqu_a(&mut a, 20 * 200, |a| {
        let (v, av, _) = avion(a, arrive);
        assert!(!v.en_l_air() || av.approche.is_some_and(|x| x.finale));
        v.phase == PhaseVol::Pose && av.emplacement.is_some()
    });
}

/// Celui qui part s'arrête sur la piste, à sec : celui qui arrive remet les gaz, et se pose une fois la piste libre.
#[test]
fn la_piste_encore_occupee_il_remet_les_gaz() {
    let mut a = monde(1);
    let [arrive, part] = l_un_arrive_l_autre_part(&mut a);
    app::avancer_de(&mut a, 20 * 20);
    let plein = regler_le_plein(&mut a, part, 0.0);
    jusqu_a(&mut a, 20 * 200, |a| {
        let (v, av, _) = avion(a, arrive);
        assert!(v.en_l_air(), "il ne se pose pas sur l'autre");
        av.approche.is_some_and(|x| !x.finale)
    });
    let (_, av, _) = avion(&mut a, arrive);
    assert_eq!((av.piste, av.demande.map(|d| (d.piste, d.atterrissage))), (None, Some((P1, true))));
    regler_le_plein(&mut a, part, plein);
    ordonner(&mut a, vec![part], circuit());
    jusqu_a(&mut a, 20 * 400, |a| avion(a, part).0.phase == PhaseVol::Montee);
    jusqu_a(&mut a, 20 * 900, |a| avion(a, arrive).0.phase == PhaseVol::Pose);
}

/// Un joueur voit les pistes en service, où qu'il regarde, et apprend pourquoi son avion ne part pas.
#[test]
fn un_joueur_connait_les_pistes_et_les_refus() {
    let monde = monde_des_lieux(catalogue(2), &[]);
    let (mut a, mut j) = en_ligne(monde, Pos { tile: T1, local: [0.0; 2] });
    let n = avions(&mut a)[0].0;
    regler_le_plein(&mut a, n, 0.0);
    j.envoyer(&ClientMessage::Ordre { unites: vec![n], consigne: circuit() });
    let mut attendus = (None, None);
    for _ in 0..100 {
        j.etat(&mut a);
        for m in j.recus.drain(..) {
            match m {
                ServerMessage::Pistes { pistes } => attendus.0 = Some(pistes),
                ServerMessage::VolRefuse { aeronef, refus } => attendus.1 = Some((aeronef, refus)),
                _ => {}
            }
        }
        if attendus.0.is_some() && attendus.1.is_some() {
            break;
        }
    }
    assert_eq!(attendus.1, Some((n, RefusVol::Carburant)));
    let vues: Vec<_> = attendus.0.iter().flatten().map(|p| (p.reference, p.utile.round(), p.libres, p.tenue)).collect();
    assert_eq!(vues, [(P1, 760.0, [0, 0], true), (P2, 760.0, [1, 0], true)]);
}

#[test]
fn emplacement_detruit_sous_lui_l_avion_part_quand_meme() {
    let mut a = monde(1);
    let n = avions(&mut a)[0].0;
    let e = emplacements(&mut a)[0].0;
    let mut q = a.world_mut().query::<&mut Construction>();
    q.iter_mut(a.world_mut()).filter(|c| c.numero == e).for_each(|mut c| c.vie = 0.0);
    app::avancer_de(&mut a, 2);
    assert!(emplacements(&mut a).iter().all(|x| x.0 != e));
    assert_eq!(avion(&mut a, n).0.phase, PhaseVol::Pose, "il reste où il est");
    ordonner(&mut a, vec![n], circuit());
    jusqu_a(&mut a, 40, |a| avion(a, n).0.phase == PhaseVol::Taxi);
    jusqu_a(&mut a, 12_000, |a| avion(a, n).0.phase == PhaseVol::Montee);
}

#[test]
fn se_pose_sur_l_autre_piste_et_roule_a_l_emplacement_libre() {
    let mut a = monde(1);
    let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
    let e = emplacements(&mut a);
    ordonner(&mut a, vec![n[0]], vers_p2());
    jusqu_a(&mut a, 40, |a| avion(a, n[0]).1.destination.is_some_and(|(_, r)| r == P2));
    let mut portees = Vec::new();
    jusqu_a(&mut a, 30_000, |a| {
        let bruits = a.world().resource::<bevy::ecs::message::Messages<BruitRotor>>();
        portees.extend(bruits.iter_current_update_messages().map(|b| b.portee));
        portees.dedup();
        let (v, av, _) = avion(a, n[0]);
        v.phase == PhaseVol::Pose && av.emplacement == Some(e[2].0)
    });
    let (v, av, o) = avion(&mut a, n[0]);
    assert!(v.pos.distance(e[2].1) < 0.01, "sur l'emplacement de P2");
    assert_eq!((av.piste, o), (None, OrdreVol::Tenir));
    // Il s'entend de plus loin au décollage et à l'atterrissage qu'au roulage au sol et en vol.
    let c = a.world().resource::<Catalogue>();
    let t = c.aeronef(c.id_aeronef("rafale-c").unwrap()).unwrap();
    let (vol, piste) = (t.portee_bruit, t.voilure_fixe.as_ref().unwrap().portee_bruit);
    assert!(piste > vol && portees.len() >= 5, "{portees:?}");
    assert_eq!((&portees[..2], &portees[portees.len() - 2..]), (&[vol, piste][..], &[piste, vol][..]));
    assert!(portees[2..portees.len() - 2].contains(&vol), "{portees:?}");
    // L'emplacement de P2 est pris : l'ordre d'y aller est refusé au second.
    ordonner(&mut a, vec![n[1]], vers_p2());
    app::avancer_de(&mut a, 40);
    let (v, av, o) = avion(&mut a, n[1]);
    assert_eq!((v.phase, o, av.emplacement), (PhaseVol::Pose, OrdreVol::Tenir, Some(e[1].0)));
}

#[test]
fn sans_emplacement_libre_a_l_arrivee_il_bloque_la_piste() {
    let mut a = monde(1);
    let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
    let e = emplacements(&mut a);
    // Les deux acceptés en même temps : rien n'est réservé.
    ordonner(&mut a, n.clone(), vers_p2());
    jusqu_a(&mut a, 40, |a| avions(a).iter().all(|x| x.2.destination.is_some()));
    // Le premier posé prend l'emplacement ; le second s'arrête sur la piste et la tient.
    jusqu_a(&mut a, 40_000, |a| {
        let v = avions(a);
        v.iter().all(|x| x.1.phase == PhaseVol::Pose && x.2.taxi.is_none())
            && v.iter().filter(|x| x.2.emplacement == Some(e[2].0)).count() == 1
            && v.iter().any(|x| x.2.emplacement.is_none())
    });
    let v = avions(&mut a);
    let gare = v.iter().find(|x| x.2.emplacement.is_some()).unwrap().0;
    let bloqueur = v.iter().find(|x| x.2.emplacement.is_none()).unwrap().0;
    assert_eq!(avion(&mut a, bloqueur).1.piste, Some(P2));
    // L'avion garé veut partir : il attend la piste bloquée, avec une alerte.
    ordonner(&mut a, vec![gare], circuit());
    jusqu_a(&mut a, 60, |a| avion(a, gare).1.bloque);
    jusqu_a(&mut a, 40, |a| {
        a.world().resource::<Alertes>().liste.iter().any(|x| x.unite == gare && x.genre == GenreAlerte::PisteBloquee)
    });
    assert_eq!(avion(&mut a, gare).0.phase, PhaseVol::Pose);
    // Le bloqueur repart : la piste se libère, l'autre décolle à son tour.
    ordonner(&mut a, vec![bloqueur], circuit());
    jusqu_a(&mut a, 6000, |a| avion(a, bloqueur).0.phase == PhaseVol::Montee);
    jusqu_a(&mut a, 6000, |a| avion(a, gare).0.phase == PhaseVol::Montee);
    jusqu_a(&mut a, 40, |a| a.world().resource::<Alertes>().liste.is_empty());
}

/// Le carburant de l'avion `n`, remplacé par `litres` ; rend ce qu'il avait.
fn regler_le_plein(a: &mut App, n: u32, litres: f32) -> f32 {
    let mut q = a.world_mut().query::<(&Aeronef, &mut Reservoir)>();
    let mut r = q.iter_mut(a.world_mut()).find(|x| x.0.numero == n).map(|x| x.1).unwrap();
    std::mem::replace(&mut r.0, litres)
}

/// À sec, `n` s'est arrêté sur P1 : il la tient, sans emplacement ni ordre, et `autre`, qui veut partir, attend avec une
/// alerte (D-04).
fn bloque_p1(a: &mut App, n: u32, autre: u32) {
    app::avancer_de(a, 4);
    let (v, av, o) = avion(a, n);
    assert_eq!((v.phase, av.vitesse, o), (PhaseVol::Pose, 0.0, OrdreVol::Tenir));
    assert_eq!((av.piste, av.emplacement, av.taxi), (Some(P1), None, None), "il tient la piste");
    jusqu_a(a, 60, |a| avion(a, autre).1.bloque);
    app::avancer_de(a, 200);
    assert_eq!(avion(a, n).0.pos, v.pos, "il ne bouge plus");
    assert_eq!(avion(a, autre).0.phase, PhaseVol::Pose);
    let alertes = &a.world().resource::<Alertes>().liste;
    assert!(alertes.iter().any(|x| x.unite == autre && x.genre == GenreAlerte::PisteBloquee));
}

/// En panne sèche sur la piste, qu'il aille au seuil, qu'il en revienne ou qu'il s'élance, un avion la bloque ; son plein
/// refait, il rejoint un emplacement libre et la rend.
#[test]
fn a_sec_sur_la_piste_il_la_bloque_jusqu_au_plein() {
    let mut a = monde(1);
    let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
    let e = emplacements(&mut a);
    ordonner(&mut a, n.clone(), circuit());
    // En route vers le seuil, à plus de 60 m de l'endroit où il est entré sur la piste.
    let sur_la_piste = |v: &Vol| (v.pos.local[1] - PISTE.0[1]).abs() < 1.0 && v.pos.local[0].abs() > 60.0;
    jusqu_a(&mut a, 2000, |a| {
        let v = avion(a, n[0]).0;
        v.phase == PhaseVol::Taxi && sur_la_piste(&v)
    });
    let plein = regler_le_plein(&mut a, n[0], 0.0);
    bloque_p1(&mut a, n[0], n[1]);
    // Le plein refait, il revient vers son emplacement ; à sec avant d'avoir quitté la piste, il la bloque encore.
    regler_le_plein(&mut a, n[0], plein);
    jusqu_a(&mut a, 40, |a| avion(a, n[0]).1.emplacement == Some(e[0].0));
    app::avancer_de(&mut a, 10);
    assert_eq!(avion(&mut a, n[0]).0.phase, PhaseVol::Taxi);
    regler_le_plein(&mut a, n[0], 0.0);
    bloque_p1(&mut a, n[0], n[1]);
    // De nouveau plein, il se gare et rend la piste à l'autre, qui tombe à sec en s'élançant.
    regler_le_plein(&mut a, n[0], plein);
    jusqu_a(&mut a, 4000, |a| avion(a, n[0]).0.pos.distance(e[0].1) < 0.01);
    assert_eq!(avion(&mut a, n[0]).1.piste, None);
    jusqu_a(&mut a, 6000, |a| avion(a, n[1]).0.phase == PhaseVol::Roulage && avion(a, n[1]).1.vitesse > 30.0);
    ordonner(&mut a, vec![n[0]], circuit());
    regler_le_plein(&mut a, n[1], 0.0);
    bloque_p1(&mut a, n[1], n[0]);
    regler_le_plein(&mut a, n[1], plein);
    jusqu_a(&mut a, 6000, |a| avion(a, n[0]).0.phase == PhaseVol::Montee);
    assert_eq!(avion(&mut a, n[1]).1.emplacement, Some(e[1].0));
}

/// Creuse un cratère d'AASM sur l'axe de la piste de `tile`, en `x` (coordonnée locale).
fn creuser(a: &mut App, tile: TileId, x: f32) -> Pos {
    let pos = Pos { tile, local: [x, PISTE.0[1]] };
    a.world_mut().resource_mut::<Crateres>().creuser(Cratere { pos, rayon: 3.7, tick: 1, id: 1 });
    pos
}

/// Pose en `pos` un comblement déjà bâti.
fn combler(a: &mut App, pos: Pos) {
    let c = a.world().resource::<Catalogue>();
    let genre = c.id_construction("comblement").unwrap();
    let remise = Construction::nouvelle(1000, (genre, c.construction(genre).unwrap()), (pos, 0, 0), true);
    a.world_mut().spawn(remise);
}

/// Un cratère au bout de la piste la raccourcit : un chasseur en part encore, sans rouler dessus.
#[test]
fn un_cratere_au_bout_raccourcit_la_piste() {
    let mut a = monde(1);
    let n = avions(&mut a)[0].0;
    let cratere = creuser(&mut a, T1, -150.0);
    ordonner(&mut a, vec![n], circuit());
    let mut au_plus_pres = f32::MAX;
    jusqu_a(&mut a, 12_000, |a| {
        let (v, ..) = avion(a, n);
        au_plus_pres = au_plus_pres.min(v.pos.distance(cratere));
        v.phase == PhaseVol::Roulage
    });
    let base = avion(&mut a, n).1.base;
    assert!(base.local[0] > 130.0, "le milieu de ce qu'il en reste : {base:?}");
    jusqu_a(&mut a, 6000, |a| {
        let (v, ..) = avion(a, n);
        au_plus_pres = au_plus_pres.min(v.pos.distance(cratere));
        v.phase == PhaseVol::Montee
    });
    assert!(au_plus_pres > 3.5, "à {au_plus_pres} m du cratère");
}

/// Un cratère au milieu la coupe : l'avion attend sur son emplacement, avec une alerte, et l'ordre de
/// s'y poser est refusé ; le cratère comblé, il part.
#[test]
fn piste_coupee_il_attend_le_comblement() {
    let mut a = monde(1);
    let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
    let cratere = creuser(&mut a, T1, 100.0);
    creuser(&mut a, T2, 100.0);
    ordonner(&mut a, vec![n[0]], circuit());
    ordonner(&mut a, vec![n[1]], vers_p2());
    jusqu_a(&mut a, 60, |a| {
        a.world().resource::<Alertes>().liste.iter().any(|x| x.unite == n[0] && x.genre == GenreAlerte::PisteBloquee)
    });
    app::avancer_de(&mut a, 200);
    let (v, av, _) = avion(&mut a, n[0]);
    assert_eq!((v.phase, av.piste, av.bloque), (PhaseVol::Pose, None, true));
    assert!(av.emplacement.is_some());
    let (v, av, o) = avion(&mut a, n[1]);
    assert_eq!((v.phase, o, av.destination), (PhaseVol::Pose, OrdreVol::Tenir, None), "aucune piste assez longue");
    combler(&mut a, cratere);
    jusqu_a(&mut a, 40, |a| avion(a, n[0]).0.phase == PhaseVol::Taxi);
    assert!(!avion(&mut a, n[0]).1.bloque);
}

/// Coupée sous un avion en finale : il remet les gaz, tourne en l'attendant, et s'y pose comblée.
#[test]
fn piste_coupee_en_finale_il_remet_les_gaz() {
    let mut a = monde(1);
    let n = avions(&mut a)[0].0;
    let e = emplacements(&mut a)[2].0;
    ordonner(&mut a, vec![n], vers_p2());
    jusqu_a(&mut a, 30_000, |a| avion(a, n).1.approche.is_some_and(|x| x.finale));
    let cratere = creuser(&mut a, T2, 100.0);
    app::avancer_de(&mut a, 2);
    let (_, av, o) = avion(&mut a, n);
    assert_eq!((av.piste, av.bloque), (None, true));
    assert_eq!(av.demande.map(|d| (d.piste, d.atterrissage)), Some((P2, true)));
    assert!(matches!(o, OrdreVol::Poser { .. }), "il garde son ordre");
    app::avancer_de(&mut a, 2400);
    let (v, av, _) = avion(&mut a, n);
    assert!(v.hauteur > 100.0 && av.approche.is_some_and(|x| !x.finale), "deux minutes après, il tourne");
    combler(&mut a, cratere);
    jusqu_a(&mut a, 30_000, |a| {
        let (v, av, _) = avion(a, n);
        v.phase == PhaseVol::Pose && av.emplacement == Some(e)
    });
}

/// Loin de tout, sans piste : l'ordre est refusé sur le terrain lu, aucune tile n'est activée.
#[test]
fn un_ordre_refuse_ne_reveille_pas_les_tiles_du_but() {
    const LOIN: TileId = TileId { ix: 170, iy: 6837 };
    let mut a = monde(1);
    let n = avions(&mut a)[0].0;
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: Pos { tile: LOIN, local: [0.0; 2] } });
    app::avancer_de(&mut a, 2);
    assert!(matches!(avion(&mut a, n).2, OrdreVol::Poser { .. }), "l'ordre attend la lecture");
    let (mut lu, mut active) = (false, false);
    let ticks = jusqu_a(&mut a, 60, |a| {
        lu |= a.world().resource::<TerrainsLus>().connu(LOIN);
        active |= a.world().resource::<TilesActives>().0.contains_key(&LOIN);
        avion(a, n).2 == OrdreVol::Tenir
    });
    // Une demande par seconde, si l'ordre en faisait une, serait en service à la suivante.
    app::avancer_de(&mut a, 40);
    active |= a.world().resource::<TilesActives>().0.contains_key(&LOIN);
    assert_eq!((lu, active), (true, false), "refusé en {ticks} ticks");
}

/// On n'envoie pas un avion se poser sur une base qui n'a pas sa garnison (LOCATIONS) ; un aéroport en
/// demande dix fois plus qu'un aérodrome.
#[test]
fn se_poser_demande_une_base_tenue() {
    let accepte = |base: &str, sapeurs: usize| {
        let membres = vec!["sapeur"; sapeurs];
        let groupe =
            format!("[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 150700.0\ny = 6837700.0\nmembres = {membres:?}\n");
        let c = catalogue_avec(&["rafale-c"], &groupe);
        let mut a = app_des_lieux(c, 1, &[(base, Pos { tile: T2, local: [100.0, 0.0] })]);
        app::avancer_de(&mut a, 40);
        let n = avions(&mut a)[0].0;
        ordonner(&mut a, vec![n], vers_p2());
        app::avancer_de(&mut a, 60);
        avion(&mut a, n).1.destination.is_some()
    };
    assert!(accepte("Aérodrome d'essai", 10));
    assert!(!accepte("Aérodrome d'essai", 9));
    assert!(!accepte("Aéroport d'essai", 10));
}

#[test]
fn chantier_d_emplacement_refuse_sans_piste_a_portee() {
    let mut a = monde(1);
    let genre = a.world().resource::<Catalogue>().id_construction("emplacement-avion").unwrap().0;
    let avant = emplacements(&mut a).len();
    let construire = |x: f32, y: f32| {
        let pos = Pos { tile: T1, local: [x, y] };
        let elements = vec![beta1_common::protocol::ElementPose { construction: genre, pos, cap: 0, niveau: 0 }];
        let zone = beta1_common::protocol::ZonePose::de(&elements).unwrap();
        Consigne::Construire { elements, zone, jeton: 0 }
    };
    // À 340 m de l'axe : au-delà de la portée.
    ordonner(&mut a, vec![], construire(200.0, 400.0));
    app::avancer_de(&mut a, 2);
    assert_eq!(emplacements(&mut a).len(), avant);
    // À 18 m de l'axe d'une piste de 30 m de large : il déborde dessus.
    ordonner(&mut a, vec![], construire(200.0, 78.0));
    app::avancer_de(&mut a, 2);
    assert_eq!(emplacements(&mut a).len(), avant);
    // À 90 m : rattaché à P1.
    ordonner(&mut a, vec![], construire(200.0, 150.0));
    app::avancer_de(&mut a, 2);
    let e = emplacements(&mut a);
    assert_eq!(e.len(), avant + 1);
    assert_eq!(e.last().unwrap().2, Some(P1));
}

#[test]
fn un_emplacement_du_scenario_sur_la_piste_est_refuse() {
    let sur_la_piste = |y: f64| {
        format!(
            "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146700.0\ny = {y:.1}\ntype = \"emplacement-avion\"\n"
        )
    };
    let arrete = |y: f64| {
        let mut a = app_du_catalogue(catalogue_avec(&[], &sur_la_piste(y)), 1);
        (0..40).any(|_| {
            app::avancer_de(&mut a, 1);
            a.should_exit().is_some_and(|e| e.is_error())
        })
    };
    assert_eq!([arrete(6_837_560.0), arrete(6_837_610.0)], [true, false]);
}

#[test]
fn un_helicoptere_laisse_la_piste_et_les_emplacements_aux_avions() {
    let gazelle = "[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146700.0\ny = 6837750.0\ntype = \"gazelle-hot\"\n";
    let mut a = app_du_catalogue(catalogue_avec(&[], gazelle), 1);
    app::avancer_de(&mut a, 40);
    let vol = |a: &mut App| {
        let mut q = a.world_mut().query_filtered::<(&Aeronef, &Vol), Without<Avion>>();
        q.iter(a.world()).map(|(x, v)| (x.numero, *v)).next().unwrap()
    };
    let n = vol(&mut a).0;
    let piste = Piste { centre: [100.0, 60.0], axe: [1.0, 0.0], longueur: 760.0, largeur: 30.0 }.emprise(T1);
    let emplacement = Emprise::new(Pos { tile: T1, local: [0.0, 110.0] }, 64, 17.0, 11.0);
    // Au milieu de la piste, puis sur un emplacement libre : il se pose à côté, 9 m de dégagement compris.
    for (but, reservee) in [([200.0, 60.0], piste), ([0.0, 110.0], emplacement)] {
        let but = Pos { tile: T1, local: but };
        ordonner(&mut a, vec![n], Consigne::Rejoindre { but });
        jusqu_a(&mut a, 40, |a| vol(a).1.phase != PhaseVol::Pose);
        jusqu_a(&mut a, 6_000, |a| vol(a).1.phase == PhaseVol::Pose);
        let p = vol(&mut a).1.pos;
        assert!(p.distance(but) < 60.0, "posé à {} m du but", p.distance(but));
        assert!(!reservee.contient(p, 8.9) && !piste.contient(p, 8.9), "{:?}", p.local);
    }
}

#[test]
fn un_drone_male_en_vol_reconnait_les_tiles_autour_de_lui() {
    use beta1_server::tiles::ActiverTile;
    // Un emplacement de gros porteur au bout est de P1, et le drone dessus.
    let plus = "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146700.0\ny = 6837615.0\n\
        type = \"emplacement-avion-gros-porteur\"\ncap = 180.0\n\
        [[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146700.0\ny = 6837615.0\ntype = \"drone-patroller\"\n";
    let mut a = app_du_catalogue(catalogue_avec(&[], plus), 1);
    app::avancer_de(&mut a, 40);
    let numero = avions(&mut a)[0].0;
    // Demandée par personne d'autre : à 4 km au nord de la piste.
    let loin = TileId { ix: 146, iy: 6841 };
    let demandee = |a: &App| {
        let messages = a.world().resource::<bevy::ecs::message::Messages<ActiverTile>>();
        messages.get_cursor().read(messages).any(|m| m.0 == loin)
    };
    app::avancer_de(&mut a, 40);
    assert!(!demandee(&a), "demandée avant le vol");
    ordonner(&mut a, vec![numero], circuit());
    let mut vue = false;
    jusqu_a(&mut a, 4000, |a| {
        vue |= demandee(a);
        vue
    });
    assert!(avion(&mut a, numero).0.en_l_air());
}

/// Deux avions du même ordre se rejoignent en l'air, tiennent leur distance en virage, puis se posent chacun à son tour.
#[test]
fn volent_en_formation() {
    let mut a = monde(1);
    let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
    let au_nord = |ix: i32, iy: i32| Pos { tile: TileId { ix, iy }, local: [0.0; 2] };
    let points = [(148, 6890), (180, 6890), (180, 6940), (148, 6940), (148, 6900)].map(|(ix, iy)| au_nord(ix, iy));
    ordonner(&mut a, n.clone(), Consigne::Parcourir(Parcours { points: points.to_vec(), boucle: false }));
    let ecart = |a: &mut App| avion(a, n[0]).0.pos.distance(avion(a, n[1]).0.pos);
    jusqu_a(&mut a, 14_000, |a| avions(a).iter().all(|x| x.1.en_l_air()) && ecart(a) < 100.0);
    // Le même point à passer, quel que soit celui des deux qui en est le plus près, et jamais l'un sur l'autre.
    for _ in 0..200 {
        app::avancer_de(&mut a, 20);
        let v = avions(&mut a);
        assert_eq!(v[0].3, v[1].3);
        let d = ecart(&mut a);
        assert!((20.0..150.0).contains(&d), "à {d} m l'un de l'autre");
        assert!((v[0].1.cap - v[1].1.cap).cos() > 0.9, "du même côté");
    }
}

/// Il survole ses points, puis se pose sur la piste du dernier ; sans piste au bout, il y tourne, puis rentre à sa réserve.
#[test]
fn passe_par_ses_points_puis_se_pose_ou_rentre() {
    let mut a = monde(1);
    let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
    let e = emplacements(&mut a)[2].0;
    let au_nord = |iy: i32| Pos { tile: TileId { ix: 148, iy }, local: [0.0; 2] };
    let (loin, plus_loin, piste) = (au_nord(6847), au_nord(6857), Pos { tile: T2, local: [100.0, 60.0] });
    let parcourir = |but: Pos| Consigne::Parcourir(Parcours { points: vec![loin, but], boucle: false });
    ordonner(&mut a, vec![n[0]], parcourir(piste));
    ordonner(&mut a, vec![n[1]], parcourir(plus_loin));
    app::avancer_de(&mut a, 2);
    assert!(avions(&mut a).iter().all(|x| x.3 == OrdreVol::Passer { but: loin, boucle: false }));
    jusqu_a(&mut a, 12_000, |a| avion(a, n[0]).2 == OrdreVol::Poser { but: piste });
    // Il passe le point à moins d'un rayon de virage, large : il mène l'autre.
    let d = avion(&mut a, n[0]).0.pos.distance(loin);
    assert!(d < 2_700.0, "{d} m");
    jusqu_a(&mut a, 30_000, |a| avion(a, n[0]).1.emplacement == Some(e));
    // Le second n'a pas de piste au bout : il y va quand même, et y tourne.
    let (v, _, o) = avion(&mut a, n[1]);
    assert_eq!(o, OrdreVol::Passer { but: plus_loin, boucle: false });
    assert!(v.en_l_air() && v.pos.distance(plus_loin) < 6_000.0, "{v:?}");
    let mut q = a.world_mut().query::<(&Aeronef, &mut Reservoir)>();
    let plein = q.iter(a.world()).map(|(_, r)| r.0).fold(0.0, f32::max);
    q.iter_mut(a.world_mut()).filter(|(x, _)| x.numero == n[1]).for_each(|(_, mut r)| r.0 = plein * 0.2);
    app::avancer_de(&mut a, 2);
    let (_, av, o) = avion(&mut a, n[1]);
    assert!(matches!(o, OrdreVol::Poser { .. }) && av.destination.is_some_and(|(_, r)| r == P1), "{o:?}");
}

/// L'épave d'un avion ne barre rien : elle reste sur son emplacement tant qu'il ne sert pas, puis cède la place (G-05).
#[test]
fn l_epave_cede_la_place_a_l_avion_qui_stationne() {
    let mut a = monde(1);
    let (n, v) = avions(&mut a).last().map(|x| (x.0, x.1)).unwrap();
    let mut q = a.world_mut().query::<(&Aeronef, &mut Cellule)>();
    q.iter_mut(a.world_mut()).filter(|(x, _)| x.numero == n).for_each(|(_, mut c)| {
        c.0.entamer(u8::MAX);
    });
    app::avancer_de(&mut a, 60);
    assert_eq!(avions(&mut a).len(), 1);
    let epaves =
        |a: &App| -> Vec<(u32, Pos)> { a.world().resource::<Epaves>().0.iter().map(|e| (e.numero, e.pos)).collect() };
    assert_eq!(epaves(&a), [(n, v.pos)]);
    let mut q = a.world_mut().query::<&mut Vol>();
    q.single_mut(a.world_mut()).unwrap().pos = v.pos;
    app::avancer_de(&mut a, 40);
    assert!(epaves(&a).is_empty());
}

#[test]
fn hash_d_etat_independant_des_threads_au_roulage_et_au_decollage() {
    let hash = |threads| {
        let mut a = monde(threads);
        commun::hacher_a_chaque_tick(&mut a);
        let n: Vec<u32> = avions(&mut a).iter().map(|x| x.0).collect();
        ordonner(&mut a, n, circuit());
        app::avancer_de(&mut a, 1500);
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(16));
}
