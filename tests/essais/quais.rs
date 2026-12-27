//! Quais (A-18, D-03) : dans un port tenu, des unités montent à bord d'un navire, véhicules compris avec ceux qu'ils
//! portent, dans la limite de ses places et au débit du port, et en descendent ; en outre-mer, les blessés de guerre
//! sont rapatriés ; un hôpital de bord opère ; un navire trop profond attend la marée, un navire avarié s'y répare ;
//! déterminisme et reprise.

use std::sync::Arc;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;

use crate::commun;
use beta1_common::catalogue::{IMMOBILISE, TypeNavire};
use beta1_common::geo::{Pos, TileId};
use beta1_common::nucleaire::PSI;
use beta1_common::protocol::{Consigne, GenreAction, GenreAlerte};
use beta1_server::actions::ActionsEnCours;
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::colonisation::ColonsABord;
use beta1_server::corps::Corps;
use beta1_server::explosions::Tir;
use beta1_server::logistique::Depot;
use beta1_server::meteo::Horloge;
use beta1_server::navigation::escales::Escales;
use beta1_server::navires::avaries::Coque;
use beta1_server::navires::{Nage, Navire, OrdreNavire};
use beta1_server::quais::Quais;
use beta1_server::sante::{Blesse, Blessure, Sante};
use beta1_server::tiles::{Donnees, Publication};
use beta1_server::unites::{ABord, Mobile, Mordue, OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le port, sur la côte de la tile d'essai ; un ferry est mouillé au large, à un kilomètre et demi.
const PORT: Pos = Pos { tile: T, local: [0.0, -450.0] };

/// Une unité par seconde ; le même port, avec sa garnison ou comme en outre-mer ; un troisième, aux quais courts et peu
/// profonds.
const PORTS: [(&str, &str); 3] = [
    (
        "lieux/port.toml",
        "[lieu]\ncategorie = \"ports\"\nrayon = 400.0\ngarnison = 10\n\
         [lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 60.0\n",
    ),
    (
        "lieux/port-d-importation.toml",
        "[lieu]\ncategorie = \"ports\"\nnoms = [\"port libre\"]\nrayon = 400.0\ngarnison = 1\n\
         [lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 60.0\n",
    ),
    (
        "lieux/grand-port.toml",
        "[lieu]\ncategorie = \"ports\"\nnoms = [\"port à marée\"]\nrayon = 400.0\ngarnison = 1\n\
         [lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 60.0\n\
         [lieu.escale.quais]\nlongueur = 120.0\ntirant_eau = 4.0\nchalands = 0.5\n",
    ),
];
/// Cinq places à pied, une de véhicule, un lit.
const FERRY: &str = "[navire]\nvitesse = 40.0\nvirage = 5.0\ntirant_eau = 6.0\nlongueur = 100.0\nlargeur = 20.0\n\
                     portee_bruit = 0.0\npassagers = 5\nvehicules = 1\nlits = 1\n\
                     [navire.coque]\nseuils = [10.0, 30.0]\n\
                     [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";

/// Un ferry devant le port, et ces groupes : (est, nord, membres, à bord ou non), à partir du port.
fn catalogue(groupes: &[(f64, f64, &[&str], bool)]) -> Catalogue {
    catalogue_avec(groupes, "")
}

/// Le même, avec `suite` à la fin du scénario.
fn catalogue_avec(groupes: &[(f64, f64, &[&str], bool)], suite: &str) -> Catalogue {
    let groupes: String = groupes
        .iter()
        .map(|(x, y, membres, a_bord)| {
            let (x, y) = (146_500.0 + x, 6_837_050.0 + y);
            let suite = if *a_bord { "a_bord = \"ferry\"\n" } else { "" };
            format!("[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nmembres = {membres:?}\n{suite}")
        })
        .collect();
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6835500.0
type = "essai-quais-ferry"
nom = "ferry"
{groupes}{suite}"#
    );
    let mut objets = PORTS.to_vec();
    objets.extend([
        ("navires/essai-quais-ferry.toml", FERRY),
        ("locales/fr/ferry.ftl", "navire-essai-quais-ferry = Ferry\n"),
    ]);
    commun::avec_objets("essai-quais", &scenario, &objets)
}

/// Le monde, avec ce port, jusqu'à ce que le ferry y ait son quai.
fn monde(port: &str, catalogue: Catalogue, threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T]]);
    commun::ecrire_lieux(&publication.racine, "ports", &[(port, PORT)]);
    let m = Monde::new(catalogue, Some(publication), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    commun::sans_garnison(&mut a, "port-d-importation");
    app::avancer_de(&mut a, secondes(5));
    a
}

/// Garnison du port ; six fusiliers plus loin dans les terres ; un VBCI et deux fusiliers à côté.
const GROUPES: [(f64, f64, &[&str], bool); 4] = [
    (0.0, 100.0, &["sapeur"; 10], false),
    (0.0, 430.0, &["fusilier"; 6], false),
    (100.0, 200.0, &["vbci"], false),
    (100.0, 190.0, &["fusilier"; 2], false),
];

/// Numéro du ferry, et l'ordre qu'il suit.
fn ferry(a: &mut App) -> (u32, OrdreNavire) {
    let mut q = a.world_mut().query::<(&Navire, &OrdreNavire)>();
    let (n, o) = q.single(a.world()).unwrap();
    (n.numero, *o)
}

/// Numéros des unités de ce type, croissants.
fn du_type(a: &mut App, id: &str) -> Vec<u32> {
    let genre = a.world().resource::<Catalogue>().id_unite(id).unwrap();
    let mut q = a.world_mut().query::<&Unite>();
    let mut v: Vec<u32> = q.iter(a.world()).filter(|u| u.genre == genre).map(|u| u.numero).collect();
    v.sort_unstable();
    v
}

/// Ce qui est à bord de `porteur`, par numéro.
fn a_bord(a: &mut App, porteur: u32) -> Vec<u32> {
    let mut q = a.world_mut().query::<(&Unite, &ABord)>();
    let mut v: Vec<u32> = q.iter(a.world()).filter(|(_, b)| b.vehicule == porteur).map(|(u, _)| u.numero).collect();
    v.sort_unstable();
    v
}

/// Où sont ces unités, au sol.
fn au_sol(a: &mut App, unites: &[u32]) -> Vec<Pos> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).filter(|(u, _)| unites.contains(&u.numero)).map(|(_, m)| m.pos).collect()
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Avance de seconde en seconde jusqu'à `f`, dix minutes au plus.
fn jusqu_a(a: &mut App, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..600 {
        if f(a) {
            return;
        }
        app::avancer_de(a, secondes(1));
    }
    let n = ferry(a).0;
    panic!("{quoi} : jamais ; à bord : {:?}, {:?}", a_bord(a, n), a.world().resource::<Quais>());
}

/// Les fusiliers marchent jusqu'au port et montent un à un, jusqu'aux cinq places du bord ; le VBCI monte avec ses
/// deux passagers, qui y mangent ; puis tous descendent dans le port.
#[test]
fn monter_a_bord_puis_descendre() {
    let mut a = monde("Port d'essai", catalogue(&GROUPES), 1);
    let (n, _) = ferry(&mut a);
    let quai = *a.world().resource::<Quais>().a_quai.get(&n).expect("le ferry a son quai");
    assert!(quai.centre.distance(PORT) < 1.0 && quai.terre.is_some() && !quai.outre_mer, "{quai:?}");
    let (fusiliers, vbci) = (du_type(&mut a, "fusilier"), du_type(&mut a, "vbci"));
    let (marcheurs, equipage) = fusiliers.split_at(6);
    ordonner(&mut a, equipage.to_vec(), Consigne::Embarquer { vehicule: vbci[0] });
    jusqu_a(&mut a, "dans le VBCI", |a| a_bord(a, vbci[0]).len() == 2);
    ordonner(&mut a, vbci.clone(), Consigne::Embarquer { vehicule: n });
    jusqu_a(&mut a, "le VBCI à bord", |a| a_bord(a, n) == vbci);
    ordonner(&mut a, marcheurs.to_vec(), Consigne::Embarquer { vehicule: n });
    let mut avant = 1;
    jusqu_a(&mut a, "plein", |a| {
        let bord = a_bord(a, n).len();
        assert!(bord <= avant + 1, "un par seconde : {avant} puis {bord}");
        avant = bord;
        // Trois places à pied : les deux passagers du VBCI ont les deux autres.
        bord == 4
    });
    let mut q = a.world_mut().query::<(&Unite, &mut Sante)>();
    for (_, mut s) in q.iter_mut(a.world_mut()).filter(|(u, _)| equipage.contains(&u.numero)) {
        s.faim = 0.4;
    }
    app::avancer_de(&mut a, secondes(30));
    assert_eq!(a_bord(&mut a, n).len(), 4, "les autres attendent à terre");
    assert_eq!(au_sol(&mut a, marcheurs).len(), 3);
    let mut q = a.world_mut().query::<(&Unite, &Sante)>();
    assert!(q.iter(a.world()).filter(|(u, _)| equipage.contains(&u.numero)).all(|(_, s)| s.faim == 0.0));

    // Un autre ordre à ceux qui attendent, puis tous à terre.
    ordonner(&mut a, marcheurs.to_vec(), Consigne::Tenir);
    ordonner(&mut a, vec![n], Consigne::Debarquer);
    app::avancer_de(&mut a, 2);
    assert!(matches!(ferry(&mut a).1, OrdreNavire::MettreATerre { .. }), "{:?}", ferry(&mut a));
    let mut vue = false;
    jusqu_a(&mut a, "tous à terre", |a| {
        let actions = a.world().resource::<ActionsEnCours>().0.clone();
        vue |= actions.unites.iter().any(|(_, x)| x.numero == n && x.genre == GenreAction::Dechargement);
        a_bord(a, n).is_empty() && ferry(a).1 == OrdreNavire::Tenir
    });
    assert!(vue, "son avancement se voit");
    let places = au_sol(&mut a, &[marcheurs, &vbci].concat());
    assert_eq!(places.len(), 7);
    assert!(au_sol(&mut a, &vbci)[0].distance(PORT) < 150.0);
    assert_eq!(a_bord(&mut a, vbci[0]), equipage, "descendus avec lui");
}

/// Les colons à bord ont leur place : trois sur cinq, il en reste deux pour les soldats.
#[test]
fn les_colons_a_bord_prennent_des_places() {
    let mut a = monde("Port d'essai", catalogue(&GROUPES), 1);
    let (n, _) = ferry(&mut a);
    let mut q = a.world_mut().query_filtered::<Entity, With<Navire>>();
    let e = q.single(a.world()).unwrap();
    a.world_mut().entity_mut(e).insert(ColonsABord { nombre: 3, convoi: None });
    let marcheurs = du_type(&mut a, "fusilier")[..4].to_vec();
    ordonner(&mut a, marcheurs.clone(), Consigne::Embarquer { vehicule: n });
    jusqu_a(&mut a, "les deux places prises", |a| a_bord(a, n).len() == 2);
    app::avancer_de(&mut a, secondes(30));
    assert_eq!((a_bord(&mut a, n).len(), au_sol(&mut a, &marcheurs).len()), (2, 2), "les autres attendent à terre");
}

/// Un port sans garnison n'a pas de quai : l'ordre d'y embarquer ne fait rien.
#[test]
fn sans_garnison_personne_n_embarque() {
    let mut a = monde("Port d'essai", catalogue(&GROUPES[1..]), 1);
    let (n, _) = ferry(&mut a);
    assert!(a.world().resource::<Quais>().a_quai.is_empty());
    let vbci = du_type(&mut a, "vbci");
    ordonner(&mut a, vbci.clone(), Consigne::Embarquer { vehicule: n });
    app::avancer_de(&mut a, secondes(20));
    assert!(a_bord(&mut a, n).is_empty() && au_sol(&mut a, &vbci).len() == 1);
}

/// À quai, un navire n'est pas un refuge (G-02) : au pied de sa passerelle, un zombie mord un passager par seconde, qui
/// descend se changer à terre. Au mouillage, trop profond pour les quais, personne ne l'atteint.
#[test]
fn a_quai_ses_passagers_sont_mordus() {
    for (port, genre, accoste) in [("Port libre", "port-d-importation", true), ("Port à marée", "grand-port", false)]
    {
        let mut a = monde(port, catalogue(&[(0.0, 0.0, &["fusilier"; 4], true)]), 1);
        commun::sans_garnison(&mut a, genre);
        app::avancer_de(&mut a, secondes(2));
        let (n, _) = ferry(&mut a);
        let quai = a.world().resource::<Quais>().a_quai[&n];
        assert_eq!(quai.accoste, accoste, "{port} : {quai:?}");
        let (terre, passagers) = (quai.terre.unwrap(), a_bord(&mut a, n));
        let mordus = |a: &mut App| {
            let mut q = a.world_mut().query_filtered::<&Unite, With<Mordue>>();
            q.iter(a.world()).map(|u| u.numero).collect::<Vec<u32>>()
        };
        for _ in 0..secondes(2) {
            if !mordus(&mut a).is_empty() {
                break;
            }
            commun::sans_zombies(&mut a);
            commun::poser_zombie(&mut a, terre, 0.0);
            app::avancer_de(&mut a, 1);
        }
        commun::sans_zombies(&mut a);
        let voulus: &[u32] = if accoste { &passagers[..1] } else { &[] };
        assert_eq!(mordus(&mut a), voulus, "{port}");
        app::avancer_de(&mut a, secondes(2));
        assert_eq!(a_bord(&mut a, n), passagers[voulus.len()..], "{port} : les autres restent à bord");
        assert!(au_sol(&mut a, voulus).iter().all(|p| p.distance(terre) <= 80.0), "{port}");
        assert_eq!(au_sol(&mut a, voulus).len(), voulus.len(), "{port}");
    }
}

/// En outre-mer, les blessés de guerre à bord quittent la partie, sans corps, et l'alerte le dit ; un blessé grave
/// est opéré dans l'hôpital de bord, et y reste ; l'autre descend.
#[test]
fn rapatrier_et_operer_a_bord() {
    let mut a = monde("Port libre", catalogue(&[(0.0, 0.0, &["fusilier"; 4], true)]), 1);
    let (n, _) = ferry(&mut a);
    assert!(a.world().resource::<Quais>().a_quai[&n].outre_mer);
    let tous = a_bord(&mut a, n);
    assert_eq!(tous.len(), 4);
    let corps = a.world().resource::<Corps>().total();
    let mut q = a.world_mut().query::<(&Unite, &mut Sante)>();
    for (_, mut s) in q.iter_mut(a.world_mut()).filter(|(u, _)| tous[..2].contains(&u.numero)) {
        s.blesse_guerre = true;
    }
    a.world_mut().write_message(Blesse { unite: tous[2], grave: true });
    app::avancer_de(&mut a, secondes(5));
    assert_eq!(a_bord(&mut a, n), tous[2..]);
    assert_eq!(a.world().resource::<Corps>().total(), corps);
    assert!(commun::alertes(&a).contains(&(n, GenreAlerte::Rapatriement)));
    let mut q = a.world_mut().query::<(&Unite, &Sante)>();
    let blessure = q.iter(a.world()).find(|(u, _)| u.numero == tous[2]).unwrap().1.blessure;
    assert!(matches!(blessure, Blessure::Operee { hopital, .. } if hopital == n), "{blessure:?}");
    ordonner(&mut a, vec![n], Consigne::Debarquer);
    jusqu_a(&mut a, "à terre", |a| ferry(a).1 == OrdreNavire::Tenir && au_sol(a, &tous).len() == 1);
    assert_eq!(a_bord(&mut a, n), [tous[2]], "l'opéré garde son lit");
}

/// Fait exploser une bombe par le travers du ferry, où il reçoit `psi` : `None`, contre sa coque.
fn souffler(a: &mut App, psi: Option<f32>) {
    let (tick, c) = (a.world().resource::<Tick>().0, a.world().resource::<Catalogue>());
    let bombe = c.id_bombe("aasm-hammer").unwrap();
    let loi = c.bombe(bombe).unwrap().charge.loi();
    let ecart = psi.map_or(1.0, |x| loi.portee_surpression(x * PSI));
    let nage = *a.world_mut().query::<&Nage>().single(a.world()).unwrap();
    let pos = nage.pos.offset([-nage.cap.sin() * ecart, nage.cap.cos() * ecart]);
    a.world_mut().write_message(Tir { pos, bombe, tick: tick + 2, id: tick });
    app::avancer_de(a, secondes(1));
}

/// Avarié par le souffle, un navire va à demi-allure, une alerte le dit, et le port tenu où il s'arrête le répare de ses
/// pièces ; hors de combat, il ne fait plus route, mais ceux qu'il porte sont saufs, et descendent (G-05).
#[test]
fn un_navire_avarie_se_repare_au_port() {
    let depot = "[[scenario.depots]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837150.0\nrayon = 30.0\n\
                 stocks = { \"pieces-detachees\" = 100.0 }\n";
    let groupes: [(f64, f64, &[&str], bool); 2] = [GROUPES[0], (0.0, 0.0, &["fusilier"; 2], true)];
    let mut a = monde("Port d'essai", catalogue_avec(&groupes, depot), 1);
    let (n, _) = ferry(&mut a);
    let coque = |a: &mut App| a.world_mut().query::<&Coque>().single(a.world()).unwrap().clone();
    let avarie = |a: &App| commun::alertes(a).contains(&(n, GenreAlerte::NavireAvarie));
    souffler(&mut a, Some(15.0));
    let perte = coque(&mut a).0.perte();
    assert!((IMMOBILISE..u8::MAX).contains(&perte), "{perte}");
    // À plus de la moitié de sa barre perdue, il marche deux fois moins vite, sans réparer en route.
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: Pos::new(145, 6835, -500.0, 0.0) });
    app::avancer_de(&mut a, secondes(60));
    let vitesse = a.world_mut().query::<&Nage>().single(a.world()).unwrap().vitesse;
    assert!((5.0..5.6).contains(&vitesse), "20 km/h : {vitesse} m/s");
    assert!(avarie(&a) && coque(&mut a).0.perte().abs_diff(perte) <= 12, "{:?}", coque(&mut a));
    jusqu_a(&mut a, "au mouillage", |a| ferry(a).1 == OrdreNavire::Tenir);
    // Une pièce sur cent par centième de sa barre, prises au dépôt du port.
    jusqu_a(&mut a, "réparé", |a| coque(a) == Coque::default());
    app::avancer_de(&mut a, secondes(2));
    assert!(!avarie(&a));
    let mut q = a.world_mut().query::<&Depot>();
    let reste: f32 = q.iter(a.world()).flat_map(|d| &d.stock.lots).map(|x| x.1).sum();
    let attendu = 100.0 * (1.0 - f32::from(perte) / 255.0);
    assert!((reste - attendu).abs() < 3.0, "{reste} kg, {attendu} attendus");

    // Contre sa coque : il ne va plus nulle part, et se vide.
    souffler(&mut a, None);
    assert!(coque(&mut a).hors_de_combat() && avarie(&a), "{:?}", coque(&mut a));
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: Pos::new(146, 6835, 0.0, 0.0) });
    app::avancer_de(&mut a, secondes(5));
    assert_eq!(ferry(&mut a).1, OrdreNavire::Tenir);
    let passagers = a_bord(&mut a, n);
    assert_eq!(passagers.len(), 2, "à l'abri dans la coque");
    ordonner(&mut a, vec![n], Consigne::Debarquer);
    jusqu_a(&mut a, "à terre", |a| au_sol(a, &passagers).len() == 2);
}

/// Un navire trop profond pour un port n'y a que les chalands à basse mer, et tout le port quand la marée est montée ;
/// trop long, il n'est jamais à quai.
#[test]
fn a_quai_quand_la_maree_est_montee() {
    let d = commun::ouvrir(&[&[T]]).racine.clone();
    commun::ecrire_lieux(&d, "ports", &[("Port à marée", PORT)]);
    commun::marees_cote(&d, &[(T, 3000)]);
    let publication = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let depart = Horloge::default().depart;
    let extremes = publication.marees.as_ref().unwrap().extremes(T, depart, depart + 13 * 3_600_000);
    let basse_mer = extremes.into_iter().find(|e| !e.2).unwrap().0;
    let mut a = app::app(Monde::new(catalogue(&[]), Some(publication), "officiel").unwrap(), 1, false);
    commun::sans_garnison(&mut a, "grand-port");
    app::avancer_de(&mut a, secondes(5));
    let (n, _) = ferry(&mut a);
    // Passages par minute, puis débits (kg/s) pour lui et pour un navire plus long que les quais.
    let mut a_l_heure = |heure: i64| {
        a.world_mut().resource_mut::<Horloge>().depart = heure;
        app::avancer_de(&mut a, secondes(2));
        let debits = |e: Escales, c: Res<Catalogue>| {
            let port = e.ports().next().unwrap().0;
            let t = c.navires().iter().find(|t| t.id == "essai-quais-ferry").unwrap();
            [e.debit(port, t), e.debit(port, &TypeNavire { longueur: 130.0, ..t.clone() })]
        };
        let debits = a.world_mut().run_system_once(debits).unwrap();
        (a.world().resource::<Quais>().a_quai[&n].passages, debits)
    };
    assert_eq!(a_l_heure(basse_mer), (30.0, [50.0, 50.0]));
    assert_eq!(a_l_heure(basse_mer + 3 * 3_600_000), (60.0, [100.0, 50.0]));
    assert_eq!(a_l_heure(basse_mer + 12 * 3_600_000), (30.0, [50.0, 50.0]), "la mer est redescendue");
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris pendant l'embarquement.
#[test]
fn meme_hash_et_reprise() {
    let vivre = |threads| {
        let mut a = monde("Port d'essai", catalogue(&GROUPES), threads);
        commun::hacher_a_chaque_tick(&mut a);
        let (n, _) = ferry(&mut a);
        let unites = du_type(&mut a, "fusilier");
        ordonner(&mut a, unites, Consigne::Embarquer { vehicule: n });
        jusqu_a(&mut a, "le premier à bord", |a| !a_bord(a, n).is_empty());
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let donnees = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(catalogue(&GROUPES), donnees, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    commun::sans_garnison(&mut c, "port-d-importation");
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(60));
    app::avancer_de(&mut b, secondes(60));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let n = ferry(&mut a).0;
    assert_eq!(a_bord(&mut a, n), a_bord(&mut c, n));
}
