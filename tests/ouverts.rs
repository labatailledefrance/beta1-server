//! Véhicules ouverts et tir des passagers (SYSTEMES.md) : à l'arrêt, un zombie au contact mord les passagers, qui
//! descendent, puis l'équipage, qui se change ; il faut alors un passager pour conduire. En roulant, ou dans un véhicule
//! fermé, personne n'est mordu. Un véhicule ouvert trop menacé se replie (D-02). Des passagers tirent sans descendre. Un
//! véhicule prend son carburant de secours là où le sien manque.

mod commun;

use commun::sans_zombies;

use std::collections::BTreeSet;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::Depot;
use beta1_server::tiles::Publication;
use beta1_server::unites::{ABord, EquipagesMordus, Feu, Mobile, Mordue, OrdreJoueur, SansConducteur, Unite};
use beta1_server::vehicules::{Carburant, a_l_arret};
use beta1_server::zombies::chasse::Abattus;
use beta1_server::zombies::{Etat, Zombies};

/// Tile du groupe et sa voisine à l'est.
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Numéros : les quatre fusiliers (0 à 3), puis les véhicules.
const VPS: u32 = 4;
const VT4: u32 = 5;
const BERLINE: u32 = 6;
const GRIFFON: u32 = 7;

/// Quatre fusiliers à l'ouest de quatre véhicules, sans zombie ; `suite` : la fin du scénario (TOML).
fn catalogue(suite: &str) -> Catalogue {
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }}]
[[scenario.groupes]]
zone = "LAMB93"
x = 146440.0
y = 6837600.0
membres = ["fusilier", "fusilier", "fusilier", "fusilier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
membres = ["vps", "vt4", "berline", "griffon-vtt"]
{suite}"#
    );
    commun::avec_scenario("essai-ouverts", &scenario)
}

fn monde(p: &Arc<Publication>, suite: &str, threads: usize) -> App {
    let mut a = app::app(Monde::new(catalogue(suite), Some(p.clone()), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Tous à bord : les fusiliers 0 et 1 du véhicule `premier`, les deux autres du Griffon.
fn embarques(premier: u32, threads: usize) -> App {
    let mut a = monde(&commun::ouvrir(&[&[T, EST]]), "", threads);
    ordonner(&mut a, &[0, 1], Consigne::Embarquer { vehicule: premier });
    ordonner(&mut a, &[2, 3], Consigne::Embarquer { vehicule: GRIFFON });
    jusqu_a(&mut a, 2000, "tous à bord", |a| a_bord(a).len() == 4);
    a
}

fn ordonner(a: &mut App, unites: &[u32], consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: unites.to_vec(), consigne });
}

/// Avance jusqu'à ce que `f` soit vrai, `max` ticks au plus.
fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais, en {max} ticks");
}

/// Unités à bord, et leur véhicule.
fn a_bord(a: &mut App) -> BTreeSet<(u32, u32)> {
    a.world_mut().query::<(&Unite, &ABord)>().iter(a.world()).map(|(u, b)| (u.numero, b.vehicule)).collect()
}

fn mordues(a: &mut App) -> BTreeSet<u32> {
    a.world_mut().query_filtered::<&Unite, With<Mordue>>().iter(a.world()).map(|u| u.numero).collect()
}

fn mobile(a: &mut App, numero: u32) -> Mobile {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).find(|(u, _)| u.numero == numero).map(|(_, m)| *m).expect("unité au sol")
}

fn litres(a: &mut App, vehicule: u32) -> f32 {
    let mut q = a.world_mut().query::<(&Unite, &Carburant)>();
    q.iter(a.world()).find(|(u, _)| u.numero == vehicule).expect("véhicule").1.litres
}

/// Retire leurs armes aux unités que `f` désigne.
fn desarmer(a: &mut App, f: impl Fn(u32) -> bool) {
    let mut q = a.world_mut().query_filtered::<(Entity, &Unite), With<Feu>>();
    let e: Vec<Entity> = q.iter(a.world()).filter(|(_, u)| f(u.numero)).map(|(e, _)| e).collect();
    for x in e {
        a.world_mut().entity_mut(x).remove::<Feu>();
    }
}

fn zombies(a: &mut App) -> usize {
    a.world_mut().query::<&Zombies>().iter(a.world()).map(|z| z.liste.len()).sum()
}

/// Pose un zombie à `p`.
fn poser_zombie(a: &mut App, p: Pos) {
    commun::poser_zombie(a, p, 0.0);
}

/// Un zombie, et un seul, reste contre le véhicule `contre` jusqu'à ce que `f` soit vrai, `max` ticks au plus ; rend si
/// elle l'a été.
fn assaut(a: &mut App, contre: u32, max: u64, mut f: impl FnMut(&mut App) -> bool) -> bool {
    for _ in 0..max {
        if f(a) {
            return true;
        }
        sans_zombies(a);
        let p = mobile(a, contre).pos;
        poser_zombie(a, p);
        app::avancer_de(a, 1);
    }
    f(a)
}

fn equipage_mordu(a: &App, vehicule: u32) -> Option<u64> {
    a.world().resource::<EquipagesMordus>().0.get(&vehicule).map(|x| x.au)
}

/// À l'arrêt : un passager par seconde, puis l'équipage ; tous se changent, et le VPS attend qu'on le conduise.
#[test]
fn a_l_arret_les_passagers_puis_l_equipage() {
    let mut a = embarques(VPS, 2);
    desarmer(&mut a, |_| true);
    assert!(assaut(&mut a, VPS, 25, |a| mordues(a) == [0].into()), "le premier passager est mordu");
    assert!(assaut(&mut a, VPS, 10, |a| !a_bord(a).contains(&(0, VPS))), "mordu, il descend");
    assert!(a_bord(&mut a).contains(&(1, VPS)), "l'autre reste à bord");
    assert_eq!(equipage_mordu(&a, VPS), None, "l'équipage, après les passagers");
    assert!(assaut(&mut a, VPS, 60, |a| equipage_mordu(a, VPS).is_some()), "l'équipage est mordu");
    assert_eq!(mordues(&mut a), [0, 1].into());
    // Dix secondes plus tard : les deux passagers et l'équipage de trois sont des zombies.
    sans_zombies(&mut a);
    let au = equipage_mordu(&a, VPS).unwrap();
    assert!(!a.world().resource::<SansConducteur>().0.contains(&VPS), "il conduit encore");
    jusqu_a(&mut a, 220, "l'équipage se change", |a| a.world().resource::<Tick>().0 > au + 1);
    assert_eq!(zombies(&mut a), 2 + 3);
    let vivants: BTreeSet<u32> = a.world_mut().query::<&Unite>().iter(a.world()).map(|u| u.numero).collect();
    assert_eq!(vivants, [2, 3, VPS, VT4, BERLINE, GRIFFON].into());
    // Personne pour le conduire : il ne part pas, jusqu'à ce que le fusilier 2 y monte.
    sans_zombies(&mut a);
    let depart = mobile(&mut a, VPS).pos;
    let but = Pos { tile: T, local: [150.0, 100.0] };
    ordonner(&mut a, &[VPS], Consigne::Rejoindre { but });
    app::avancer_de(&mut a, 100);
    assert!(a.world().resource::<SansConducteur>().0.contains(&VPS));
    assert!(mobile(&mut a, VPS).pos.distance(depart) < 0.5, "parti sans conducteur");
    ordonner(&mut a, &[2], Consigne::Debarquer);
    jusqu_a(&mut a, 100, "à terre", |a| a_bord(a).len() == 1);
    ordonner(&mut a, &[2], Consigne::Embarquer { vehicule: VPS });
    jusqu_a(&mut a, 2000, "à bord du VPS", |a| a_bord(a).contains(&(2, VPS)));
    ordonner(&mut a, &[VPS], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 4000, "conduit", |a| mobile(a, VPS).pos.distance(but) < 2.0);
}

/// Personne n'est mordu dans un véhicule fermé, ni dans un véhicule ouvert qui roule ; une voiture trouvée n'a pas
/// d'équipage à mordre.
#[test]
fn ferme_ou_en_roulant_personne_n_est_mordu() {
    let mut a = embarques(VPS, 2);
    desarmer(&mut a, |_| true);
    assert!(!assaut(&mut a, GRIFFON, 60, |a| !mordues(a).is_empty()), "le Griffon est fermé");
    sans_zombies(&mut a);
    // Vers le nord, où rien ne l'arrête.
    ordonner(&mut a, &[VPS], Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, 450.0] } });
    jusqu_a(&mut a, 400, "le VPS roule", |a| !a_l_arret(&mobile(a, VPS)));
    for _ in 0..100 {
        assert!(!assaut(&mut a, VPS, 1, |a| !mordues(a).is_empty() || equipage_mordu(a, VPS).is_some()));
        assert!(!a_l_arret(&mobile(&mut a, VPS)), "il roule toujours");
    }
    // La berline, avec un seul occupant.
    sans_zombies(&mut a);
    ordonner(&mut a, &[3], Consigne::Debarquer);
    jusqu_a(&mut a, 100, "à terre", |a| a_bord(a).len() == 3);
    ordonner(&mut a, &[3], Consigne::Embarquer { vehicule: BERLINE });
    jusqu_a(&mut a, 2000, "au volant", |a| a_bord(a).contains(&(3, BERLINE)));
    assert!(assaut(&mut a, BERLINE, 25, |a| mordues(a) == [3].into()), "le conducteur est mordu");
    assert!(!assaut(&mut a, BERLINE, 60, |a| equipage_mordu(a, BERLINE).is_some()));
}

/// Des zombies courent sur le véhicule `contre`, de l'est, à 40 m : `n` d'entre eux.
fn charge(a: &mut App, contre: u32, n: usize) {
    let p = mobile(a, contre).pos;
    for k in 0..n {
        poser_zombie(a, p.offset([40.0, 2.0 * k as f32]));
    }
    let au = a.world().resource::<Tick>().0 + 100_000;
    let mut q = a.world_mut().query::<&mut Zombies>();
    for z in q.iter_mut(a.world_mut()).flat_map(|z| z.into_inner().liste.iter_mut()) {
        (z.etat, z.but, z.alerte, z.fin) = (Etat::Chasse, p, au, au);
    }
}

/// Réflexe de repli : chargé par un zombie, le VT4 désarmé s'en va avant d'être mordu, loin de lui ; le Griffon, fermé,
/// ne bouge pas ; un camarade à pied retient le VT4 ; le VPS et ses mitrailleuses font face à un seul zombie, pas à vingt.
#[test]
fn charge_un_vehicule_ouvert_se_replie() {
    let mut a = embarques(VT4, 2);
    desarmer(&mut a, |_| true);
    let [vt4, griffon] = [VT4, GRIFFON].map(|n| mobile(&mut a, n).pos);
    charge(&mut a, VT4, 1);
    jusqu_a(&mut a, secondes(3), "le VT4 part", |a| !a_l_arret(&mobile(a, VT4)));
    jusqu_a(&mut a, secondes(120), "il s'arrête plus loin", |a| {
        let m = mobile(a, VT4);
        a_l_arret(&m) && m.pos.distance(vt4) > 60.0
    });
    assert!(mordues(&mut a).is_empty() && equipage_mordu(&a, VT4).is_none());
    assert_eq!(a_bord(&mut a).len(), 4, "personne n'est resté derrière");
    assert_eq!(mobile(&mut a, GRIFFON).pos, griffon, "le Griffon est fermé");

    let immobile = |a: &mut App, numero, n| {
        let p = mobile(a, numero).pos;
        charge(a, numero, n);
        app::avancer_de(a, secondes(3));
        mobile(a, numero).pos.distance(p) < 0.5
    };
    // Les quatre fusiliers sont à pied, à côté.
    let mut a = monde(&commun::ouvrir(&[&[T, EST]]), "", 2);
    desarmer(&mut a, |_| true);
    assert!(immobile(&mut a, VT4, 1), "il attend ses camarades à pied");
    let mut a = embarques(GRIFFON, 2);
    assert!(immobile(&mut a, VPS, 1), "il a de quoi se défendre");
    let mut a = embarques(GRIFFON, 2);
    assert!(!immobile(&mut a, VPS, 20), "trop nombreux");
}

/// Par les trappes du Griffon, deux passagers tirent sur le zombie qui charge ; les autres, non.
#[test]
fn des_passagers_tirent_sans_descendre() {
    let mut a = embarques(GRIFFON, 2);
    desarmer(&mut a, |n| n >= VPS);
    let p = mobile(&mut a, GRIFFON).pos;
    poser_zombie(&mut a, p.offset([40.0, 0.0]));
    jusqu_a(&mut a, 600, "le zombie abattu", |a| a.world().resource::<Abattus>().0 > 0);
    let tireurs: BTreeSet<u32> = a
        .world_mut()
        .query::<(&Unite, &Feu)>()
        .iter(a.world())
        .filter(|(_, f)| f.total() > 0)
        .map(|(u, _)| u.numero)
        .collect();
    assert!(!tireurs.is_empty() && tireurs.is_subset(&[0, 1].into()), "{tireurs:?}");
    assert_eq!(a_bord(&mut a).len(), 4, "personne n'est descendu");
}

/// Là où le F-34 manque, le VT4 fait son plein de gazole routier ; là où il y en a, non.
#[test]
fn un_carburant_de_secours() {
    let p = commun::ouvrir(&[&[T, EST]]);
    let apres_le_plein = |stocks: &str| {
        let depot = format!(
            "[[scenario.depots]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837560.0\nrayon = 100.0\nstocks = {{ {stocks} }}\n"
        );
        let mut a = monde(&p, &depot, 2);
        let mut q = a.world_mut().query::<(&Unite, &mut Carburant)>();
        let vides = q.iter_mut(a.world_mut()).filter(|(u, _)| [VT4, GRIFFON].contains(&u.numero));
        vides.for_each(|(_, mut c)| c.litres = 10.0);
        jusqu_a(&mut a, 2000, "le plein du VT4", |a| litres(a, VT4) == 80.0);
        let gazole = a.world().resource::<Catalogue>().id_ressource("gazole-routier").unwrap();
        let mut depots = a.world_mut().query::<&Depot>();
        let reste: f32 = depots.iter(a.world()).map(|d| d.quantite(gazole)).sum();
        (litres(&mut a, GRIFFON), reste)
    };
    let (griffon, gazole) = apres_le_plein("\"gazole-routier\" = 1000.0");
    assert_eq!(griffon, 10.0, "le Griffon n'en prend pas");
    assert!(gazole < 935.0, "{gazole} L");
    let (griffon, gazole) = apres_le_plein("\"f-34\" = 1000.0, \"gazole-routier\" = 1000.0");
    assert!(griffon > 10.0);
    assert_eq!(gazole, 1000.0, "le sien d'abord");
}

/// Même hash à 1 et 8 threads ; repris juste après une morsure, le monde continue à l'identique : le passager mordu
/// descend, l'équipage mordu se change.
#[test]
fn reprise_apres_une_morsure() {
    let p = commun::ouvrir(&[&[T, EST]]);
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let jusqu_ici = |threads: usize| {
        let mut a = embarques(VPS, threads);
        desarmer(&mut a, |_| true);
        assert!(assaut(&mut a, VPS, 25, |a| !mordues(a).is_empty()));
        a
    };
    let suivre = |b: &mut App, ticks: u64| {
        let mut m = Monde::new(catalogue(""), Some(p.clone()), "officiel").unwrap();
        m.reprise = Some(commun::instantane(b));
        let mut c = app::app(m, 4, false);
        app::verifier(&mut c).unwrap();
        commun::avancer_ensemble(b, &mut c, ticks);
        c
    };
    let (a, mut b) = (jusqu_ici(1), jusqu_ici(8));
    assert_eq!(hash(&a), hash(&b));
    let mut c = suivre(&mut b, 5);
    assert!(!a_bord(&mut c).contains(&(0, VPS)), "le mordu est descendu");
    assert!(assaut(&mut b, VPS, 60, |a| equipage_mordu(a, VPS).is_some()));
    let c = suivre(&mut b, 300);
    assert!(c.world().resource::<SansConducteur>().0.contains(&VPS));
}
