//! Chaîne 1 (logistique, D-03, D-05) : un groupe à court de munitions lève l'alerte, un
//! camion charge au dépôt, le rejoint et le ravitaille en dépôt mobile ; déchargement au
//! sol (dépôt au sol), dans un dépôt et dans un dépôt bâti ; réapprovisionnement au dépôt ;
//! emballage sur palettes et en conteneurs, déballage et transvasement ; qui attend un ordre, et quels flux tournent ;
//! déterminisme.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::catalogue::{Colis, Extinction, IMMOBILISE, IdRessource};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    Bout, Consigne, Destination, FluxVu, Garde, GenreAction, GenreAlerte, Libre, Moyen, Porte, TransportsVus,
};
use beta1_server::actions::{ActionsEnCours, PERIODE};
use beta1_server::alertes::Alertes;
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::determinisme::StateHash;
use beta1_server::incendies::eau::Arrosage;
use beta1_server::logistique::{Cargaison, Depot, Parts, fret};
use beta1_server::transports::{self, Transports};
use beta1_server::unites::{Etape, EtapeTravail, Feu, Mobile, Ordre, OrdreJoueur, Unite};
use beta1_server::vehicules::Avaries;
use commun::alertes;

/// Tile des groupes et sa voisine à l'est (tiles d'essai : bâti pour i < 100,
/// rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Numéros : les huit fantassins, puis le GBC 180.
const GBC: u32 = 8;

/// Mod `base` et un mod d'essai : un groupe de combat en (-100, 100) de `T`, un GBC 180 en
/// (0, 100), un dépôt de F-34 et de cartouches en (190, 100), hors de leur portée ; sans zombie.
fn catalogue() -> Catalogue {
    catalogue_avec("")
}

/// Le même, avec `suite` à la fin du scénario.
fn catalogue_avec(suite: &str) -> Catalogue {
    catalogue_de(&format!("{SCENARIO}{suite}"))
}

/// Mod `base` et un mod d'essai de ce scénario.
fn catalogue_de(scenario: &str) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-logistique/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-logistique/mod.toml"),
        "id = \"essai-logistique\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    std::fs::write(d.join("essai-logistique/scenarios/officiel.toml"), scenario).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-logistique".to_owned()]).unwrap()
}

/// Scénario de l'essai.
const SCENARIO: &str = r#"[scenario]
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
membres = ["gbc-180"]
[[scenario.depots]]
zone = "LAMB93"
x = 146690.0
y = 6837600.0
rayon = 40.0
stocks = { "f-34" = 1000.0, "cartouche-5-56x45" = 10000.0, "palettes" = 5.0 }
"#;

fn monde(threads: usize) -> App {
    monde_de(catalogue(), threads)
}

fn monde_de(c: Catalogue, threads: usize) -> App {
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = Monde::new(c, Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn ressource(a: &App, id: &str) -> IdRessource {
    a.world().resource::<Catalogue>().id_ressource(id).unwrap()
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

fn ordre(a: &mut App, numero: u32) -> Ordre {
    let mut q = a.world_mut().query::<(&Unite, &Ordre)>();
    q.iter(a.world()).find(|(u, _)| u.numero == numero).map(|(_, o)| *o).expect("unité")
}

fn cargaison_de(a: &mut App, numero: u32) -> Cargaison {
    let mut q = a.world_mut().query::<(&Unite, &Cargaison)>();
    q.iter(a.world()).find(|(u, _)| u.numero == numero).map(|(_, c)| c.clone()).expect("cargaison")
}

fn cargaison(a: &mut App) -> Cargaison {
    cargaison_de(a, GBC)
}

fn depots(a: &mut App) -> Vec<Depot> {
    let mut v: Vec<Depot> = a.world_mut().query::<&Depot>().iter(a.world()).cloned().collect();
    v.sort_unstable_by_key(|d| d.numero);
    v
}

/// Munitions du groupe de combat (numéros 0 à 7), arme par arme.
fn munitions(a: &mut App) -> Vec<u32> {
    let mut q = a.world_mut().query::<(&Unite, &Feu)>();
    let mut v: Vec<_> = q
        .iter(a.world())
        .filter(|(u, _)| u.numero < GBC)
        .map(|(u, f)| (u.numero, f.armes.iter().map(|e| e.restant()).collect::<Vec<_>>()))
        .collect();
    v.sort_unstable();
    v.into_iter().flat_map(|(_, m)| m).collect()
}

/// Le groupe a presque tout tiré : 10 coups par arme.
fn vider(a: &mut App) {
    let mut q = a.world_mut().query::<(&Unite, &mut Feu)>();
    for (u, mut f) in q.iter_mut(a.world_mut()) {
        if u.numero < GBC {
            for e in &mut f.armes {
                e.munitions = [10, 0, 0, 0];
            }
        }
    }
}

#[test]
fn le_camion_ravitaille_le_groupe() {
    let mut a = monde(2);
    let cartouches = ressource(&a, "cartouche-5-56x45");
    let dotations = munitions(&mut a);
    assert!(dotations.iter().all(|&m| m >= 300), "{dotations:?}");
    assert!(cargaison(&mut a).lots.is_empty());
    assert!(alertes(&a).is_empty());
    // Munitions basses : l'alerte commune se lève, une par unité.
    vider(&mut a);
    app::avancer_de(&mut a, 20);
    let attendu: Vec<_> = (0..GBC).map(|n| (n, GenreAlerte::MunitionsBasses)).collect();
    assert_eq!(alertes(&a), attendu);
    // Hors de portée du dépôt (300 m), le groupe ne se ravitaille pas seul.
    app::avancer_de(&mut a, 40);
    assert!(munitions(&mut a).iter().all(|&m| m == 10));
    // Le camion charge le plein de cartouches au dépôt et rejoint le chef de groupe.
    ordonner(
        &mut a,
        vec![GBC],
        Consigne::Charger {
            depot: 0,
            ressource: cartouches.0,
            quantite: 0.0,
            vers: Destination::Unite(0),
            navette: false,
        },
    );
    jusqu_a(&mut a, 2000, |a| matches!(ordre(a, GBC), Ordre::Charger { etape: Etape::Chargement, .. }));
    let charge = jusqu_a(&mut a, 2000, |a| matches!(ordre(a, GBC), Ordre::Charger { etape: Etape::VersB, .. }));
    // 10 000 cartouches (160 kg) à 0,5 t/min : une vingtaine de secondes.
    assert!((300..600).contains(&charge), "{charge} ticks");
    assert_eq!(cargaison(&mut a).quantite(cartouches), 10000.0);
    assert_eq!(depots(&mut a)[0].quantite(cartouches), 0.0);
    // Arrivé, il s'arrête près du groupe et le ravitaille : dotations refaites.
    jusqu_a(&mut a, 3000, |a| ordre(a, GBC) == Ordre::Tenir);
    jusqu_a(&mut a, 1000, |a| munitions(a) == dotations);
    let donne: u32 = dotations.iter().map(|d| d - 10).sum();
    assert_eq!(cargaison(&mut a).quantite(cartouches), 10000.0 - donne as f32);
    app::avancer_de(&mut a, 20);
    assert!(alertes(&a).is_empty());
}

/// Ceux du groupe de combat qui sont au dépôt, ou en chemin pour s'y refaire.
fn au_depot(a: &mut App) -> Vec<u32> {
    (0..GBC).filter(|&n| matches!(ordre(a, n), Ordre::SeRavitailler { .. })).collect()
}

/// Où sont ceux du groupe de combat, par numéro.
fn places(a: &mut App) -> Vec<Pos> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    let mut v: Vec<(u32, Pos)> = q.iter(a.world()).map(|(u, m)| (u.numero, m.pos)).filter(|x| x.0 < GBC).collect();
    v.sort_unstable_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

/// Réflexe de ravitaillement (D-02) : au calme et à court, le groupe va de lui-même au dépôt voisin ; la moitié reste
/// toujours en place, le chef part le dernier, et chacun revient d'où il est parti.
#[test]
fn a_court_et_au_calme_le_groupe_va_se_refaire() {
    let mut a = monde(2);
    let (dotations, depart) = (munitions(&mut a), places(&mut a));
    vider(&mut a);
    jusqu_a(&mut a, secondes(61), |a| !au_depot(a).is_empty());
    let premiers = au_depot(&mut a);
    assert!(premiers.len() == 4 && !premiers.contains(&0), "{premiers:?}");
    let absents = |a: &mut App| places(a).iter().zip(&depart).filter(|(p, q)| p.distance(**q) > 3.0).count();
    let mut plus = 0;
    jusqu_a(&mut a, secondes(1800), |a| {
        plus = plus.max(absents(a));
        munitions(a) == dotations && au_depot(a).is_empty() && absents(a) == 0
    });
    assert_eq!(plus, 4, "la moitié reste en place");
    let cartouches = ressource(&a, "cartouche-5-56x45");
    let donne: u32 = dotations.iter().map(|d| d - 10).sum();
    assert_eq!(depots(&mut a)[0].quantite(cartouches), 10000.0 - donne as f32);
}

/// Le dépôt se vide avant qu'ils arrivent : ils reviennent, et n'y retournent pas de sitôt, même regarni.
#[test]
fn partis_pour_rien_ils_reviennent() {
    let mut a = monde(2);
    let depart = places(&mut a);
    vider(&mut a);
    jusqu_a(&mut a, secondes(61), |a| !au_depot(a).is_empty());
    let regarnir = |a: &mut App, stocks: Vec<(IdRessource, f32)>| -> Vec<(IdRessource, f32)> {
        let mut q = a.world_mut().query::<&mut Depot>();
        std::mem::replace(&mut q.single_mut(a.world_mut()).unwrap().stock.lots, stocks)
    };
    let stocks = regarnir(&mut a, Vec::new());
    app::avancer_de(&mut a, secondes(2));
    assert!(au_depot(&mut a).is_empty(), "ils font demi-tour");
    let premiers: Vec<u32> = (0..GBC).filter(|&n| ordre(&mut a, n) != Ordre::Tenir).collect();
    regarnir(&mut a, stocks);
    // Les autres y vont à leur tour, une fois les premiers revenus ; eux attendent dix minutes.
    let mut seconds = Vec::new();
    for _ in 0..180 {
        app::avancer_de(&mut a, secondes(1));
        seconds.extend(au_depot(&mut a));
    }
    assert!(!seconds.is_empty() && seconds.iter().all(|n| !premiers.contains(n)), "{premiers:?} puis {seconds:?}");
    let p = places(&mut a);
    assert!(premiers.iter().all(|&n| p[n as usize].distance(depart[n as usize]) < 3.0));
}

/// Avancements vus pendant un ordre, par genre d'action, pour l'unité `numero`.
fn barres(a: &mut App, numero: u32, max: u64, fini: impl Fn(&mut App) -> bool) -> Vec<(GenreAction, Vec<u8>)> {
    let mut vues: Vec<(GenreAction, Vec<u8>)> = Vec::new();
    for _ in 0..max / PERIODE {
        app::avancer_de(a, PERIODE);
        let actions = a.world().resource::<ActionsEnCours>().0.clone();
        if let Some((_, x)) = actions.unites.iter().find(|(_, x)| x.numero == numero) {
            match vues.last_mut().filter(|v| v.0 == x.genre) {
                Some(v) => v.1.push(x.part),
                None => vues.push((x.genre, vec![x.part])),
            }
        }
        if fini(a) {
            return vues;
        }
    }
    panic!("jamais fini : {vues:?}");
}

#[test]
fn les_barres_vont_de_zero_a_cent() {
    let mut a = monde(2);
    let f34 = ressource(&a, "f-34");
    let point = Pos { tile: T, local: [0.0, 200.0] };
    ordonner(
        &mut a,
        vec![GBC],
        Consigne::Charger {
            depot: 0,
            ressource: f34.0,
            quantite: 900.0,
            vers: Destination::Point(point),
            navette: false,
        },
    );
    let vues = barres(&mut a, GBC, 6000, |a| ordre(a, GBC) == Ordre::Tenir);
    // Le camion fait aussi son plein au dépôt : seules les deux manutentions comptent ici.
    for genre in [GenreAction::Chargement, GenreAction::Dechargement] {
        let v: Vec<u8> = vues.iter().filter(|x| x.0 == genre).flat_map(|x| x.1.clone()).collect();
        assert!(v.len() > 10, "{genre:?} : {vues:?}");
        assert!(v.is_sorted(), "{genre:?} avance : {v:?}");
        assert!(v[0] <= 5 && v[v.len() - 1] >= 95, "{genre:?} : {v:?}");
    }
}

/// Le relevé des transports, à jour.
fn transports(a: &mut App) -> TransportsVus {
    app::avancer_de(a, transports::PERIODE);
    a.world().resource::<Transports>().0.1.clone()
}

/// L'affichage Logistique dit quels transports attendent un ordre, et ce que portent les autres (D-03).
#[test]
fn qui_attend_un_ordre_et_quels_flux_tournent() {
    let mut a = monde(2);
    let vus = transports(&mut a);
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    let (genre, pos) = q.iter(a.world()).find(|(u, _)| u.numero == GBC).map(|(u, m)| (u.genre.0, m.pos)).unwrap();
    // Ni les soldats, ni leurs armes : le camion seul.
    assert_eq!(vus.parcs.len(), 1, "{vus:?}");
    let parc = &vus.parcs[0];
    assert_eq!((parc.moyen, parc.genre, parc.total, parc.attente), (Moyen::Vehicule, genre, 1, 1));
    assert_eq!(parc.libres, [Libre { numero: GBC, pos }]);
    assert!(vus.flux.is_empty());
    // En navette, il est un flux, et n'attend rien.
    let f34 = ressource(&a, "f-34");
    let point = Pos { tile: T, local: [0.0, 200.0] };
    let vers = Destination::Point(point);
    ordonner(&mut a, vec![GBC], Consigne::Charger { depot: 0, ressource: f34.0, quantite: 200.0, vers, navette: true });
    let vus = transports(&mut a);
    assert_eq!((vus.parcs[0].total, vus.parcs[0].attente), (1, 0));
    let depot = depots(&mut a)[0].pos;
    let flux = FluxVu {
        moyen: Moyen::Vehicule,
        porte: Porte::Ressources(vec![f34.0]),
        de: Some(Bout::Stocks { garde: Garde::Depot(0), pos: Some(depot) }),
        vers: Some(Bout::Point(point)),
        permanent: true,
        transports: 1,
    };
    assert_eq!(vus.flux, [flux]);
    // Le même relevé tant que rien ne change.
    let version = |a: &App| a.world().resource::<Transports>().0.0;
    let avant = version(&a);
    transports(&mut a);
    assert_eq!(version(&a), avant);
    // Arrêté, il attend de nouveau ; immobilisé, on ne peut plus rien lui demander.
    ordonner(&mut a, vec![GBC], Consigne::Tenir);
    let vus = transports(&mut a);
    assert!(vus.parcs[0].attente == 1 && vus.flux.is_empty(), "{vus:?}");
    a.world_mut().resource_mut::<Avaries>().0.insert(GBC, IMMOBILISE);
    assert_eq!(transports(&mut a), TransportsVus::default());
}

#[test]
fn decharger_au_sol_puis_au_depot() {
    let mut a = monde(2);
    let f34 = ressource(&a, "f-34");
    // 200 L de F-34 en jerricans (pas de citerne) posés au sol, au nord.
    let point = Pos { tile: T, local: [0.0, 200.0] };
    ordonner(
        &mut a,
        vec![GBC],
        Consigne::Charger {
            depot: 0,
            ressource: f34.0,
            quantite: 200.0,
            vers: Destination::Point(point),
            navette: false,
        },
    );
    jusqu_a(&mut a, 4000, |a| depots(a).len() == 2 && ordre(a, GBC) == Ordre::Tenir);
    let d = depots(&mut a);
    assert!(d[1].sol && d[1].pos.distance(point) < 10.0, "{:?}", d[1]);
    // Arrêté dessus, le camion y a peut-être refait son plein : quelques décilitres.
    assert!((195.0..=200.0).contains(&d[1].quantite(f34)), "{:?}", d[1]);
    assert!(cargaison(&mut a).quantite(f34) < 1e-3);
    let avant = d[0].quantite(f34);
    // Puis le rapporter au dépôt 0 : le dépôt au sol vidé disparaît.
    ordonner(
        &mut a,
        vec![GBC],
        Consigne::Charger { depot: 1, ressource: f34.0, quantite: 0.0, vers: Destination::Depot(0), navette: false },
    );
    jusqu_a(&mut a, 4000, |a| depots(a).len() == 1 && ordre(a, GBC) == Ordre::Tenir);
    let apres = depots(&mut a)[0].quantite(f34);
    // Le camion a peut-être refait son plein au dépôt : au moins 150 L rendus.
    assert!(apres > avant + 150.0, "{avant} → {apres}");
}

/// Dépôt de carburant et dépôt de munitions bâtis au départ, à 150 m au nord et à l'est de celui
/// du scénario.
const DEPOTS_BATIS: &str = r#"
[[scenario.constructions]]
type = "depot-carburant"
zone = "LAMB93"
x = 146690.0
y = 6837750.0
[[scenario.constructions]]
type = "depot-munitions"
zone = "LAMB93"
x = 146840.0
y = 6837600.0
"#;

#[test]
fn un_depot_bati_s_ouvre_vide_et_se_remplit() {
    let c = catalogue_avec(DEPOTS_BATIS);
    let rayon = |id: &str| c.construction(c.id_construction(id).unwrap()).unwrap().depot;
    assert_eq!(rayon("tente"), None);
    let rayons = [rayon("depot-carburant").unwrap(), rayon("depot-munitions").unwrap()];
    let mut a = monde_de(c, 2);
    app::avancer_de(&mut a, 60);
    // Un dépôt chacun, au rayon du catalogue, qui reste ouvert vide.
    let ouverts: Vec<Depot> = depots(&mut a).into_iter().filter(|d| d.construction.is_some()).collect();
    assert_eq!(ouverts.iter().map(|d| d.rayon).collect::<Vec<_>>(), rayons);
    assert!(ouverts.iter().all(|d| d.stock.lots.is_empty() && !d.sol && d.traites.is_none()), "{ouverts:?}");
    // Le camion (numéroté après les deux constructions) y porte des cartouches : leur emprise
    // ferme le passage, il s'arrête à portée.
    let (cartouches, vers) = (ressource(&a, "cartouche-5-56x45"), ouverts[1].numero);
    let camion = GBC + 2;
    ordonner(
        &mut a,
        vec![camion],
        Consigne::Charger {
            depot: 0,
            ressource: cartouches.0,
            quantite: 1000.0,
            vers: Destination::Depot(vers),
            navette: false,
        },
    );
    jusqu_a(&mut a, 6000, |a| matches!(ordre(a, camion), Ordre::Charger { etape: Etape::Dechargement, .. }));
    jusqu_a(&mut a, 2000, |a| ordre(a, camion) == Ordre::Tenir);
    let munitions = depots(&mut a).into_iter().find(|d| d.numero == vers).unwrap();
    assert!((munitions.quantite(cartouches) - 1000.0).abs() < 0.1, "{munitions:?}");
    assert_eq!(depots(&mut a).len(), 3, "ni dépôt au sol, ni second dépôt pour la même construction");
    // Les deux constructions détruites : les munitions restent au sol, le dépôt vide disparaît.
    let mut q = a.world_mut().query::<&mut beta1_server::constructions::Construction>();
    q.iter_mut(a.world_mut()).for_each(|mut c| c.vie = 0.0);
    app::avancer_de(&mut a, 25);
    let restants = depots(&mut a);
    assert_eq!(restants.len(), 2, "{restants:?}");
    assert_eq!(restants[1].numero, vers);
    assert!(restants[1].sol && restants[1].construction.is_none(), "{:?}", restants[1]);
    assert!((restants[1].quantite(cartouches) - 1000.0).abs() < 0.1);
}

#[test]
fn reapprovisionnement_au_depot() {
    let mut a = monde(2);
    let dotations = munitions(&mut a);
    vider(&mut a);
    // Le groupe rejoint le dépôt : à l'arrêt à portée, il refait ses dotations seul.
    let but = Pos { tile: T, local: [190.0, 100.0] };
    ordonner(&mut a, (0..GBC).collect(), Consigne::Rejoindre { but });
    jusqu_a(&mut a, 6000, |a| munitions(a) == dotations);
}

#[test]
fn meme_hash_a_1_et_4_threads() {
    let hash = |threads| {
        let mut a = monde(threads);
        let cartouches = ressource(&a, "cartouche-5-56x45");
        vider(&mut a);
        ordonner(
            &mut a,
            vec![GBC],
            Consigne::Charger {
                depot: 0,
                ressource: cartouches.0,
                quantite: 3000.0,
                vers: Destination::Unite(3),
                navette: false,
            },
        );
        app::avancer_de(&mut a, 1200);
        let m = munitions(&mut a);
        (a.world().resource::<StateHash>().0, m, cargaison(&mut a).quantite(cartouches))
    };
    let un = hash(1);
    assert_eq!(un, hash(4));
}

/// Sans destination, le camion charge, garde tout à bord et tient au dépôt.
#[test]
fn charger_et_garder_a_bord() {
    let mut a = monde(2);
    let cartouches = ressource(&a, "cartouche-5-56x45");
    let vers = Destination::ABord;
    let consigne = Consigne::Charger { depot: 0, ressource: cartouches.0, quantite: 1000.0, vers, navette: false };
    ordonner(&mut a, vec![GBC], consigne);
    jusqu_a(&mut a, 6000, |a| matches!(ordre(a, GBC), Ordre::Charger { etape: Etape::Chargement, .. }));
    jusqu_a(&mut a, 2000, |a| ordre(a, GBC) == Ordre::Tenir);
    app::avancer_de(&mut a, 40);
    assert!((cargaison(&mut a).quantite(cartouches) - 1000.0).abs() < 0.1, "tout est à bord");
    assert!(depots(&mut a).iter().all(|d| !d.sol), "rien au sol");
}

/// Navette (ordre permanent) : le camion enchaîne les tours du dépôt au point de déchargement.
#[test]
fn navette_vers_un_point() {
    let mut a = monde(2);
    let f34 = ressource(&a, "f-34");
    let point = Pos { tile: T, local: [0.0, 200.0] };
    ordonner(
        &mut a,
        vec![GBC],
        Consigne::Charger {
            depot: 0,
            ressource: f34.0,
            quantite: 100.0,
            vers: Destination::Point(point),
            navette: true,
        },
    );
    // Trois tours au moins : plus de 250 L au dépôt au sol, l'ordre toujours en cours.
    jusqu_a(&mut a, 20_000, |a| depots(a).get(1).is_some_and(|d| d.quantite(f34) > 250.0));
    assert!(matches!(ordre(&mut a, GBC), Ordre::Charger { navette: true, .. }));
}

/// Tenir ravitaillé : le camion charge la dotation du groupe, le suit, le ravitaille quand il
/// en a besoin, retourne au dépôt quand il n'a plus de quoi, et recommence.
#[test]
fn tenir_le_groupe_ravitaille() {
    let mut a = monde(2);
    let cartouches = ressource(&a, "cartouche-5-56x45");
    let dotations = munitions(&mut a);
    vider(&mut a);
    ordonner(&mut a, vec![GBC], Consigne::Ravitailler { unite: 3, depot: 0 });
    // Vide au départ : il va charger la dotation complète du groupe (3 000 cartouches), revient
    // et refait les dotations.
    jusqu_a(&mut a, 6000, |a| munitions(a) == dotations);
    let reste = cargaison(&mut a).quantite(cartouches);
    assert!((0.0..=100.0).contains(&reste), "{reste}");
    assert!(matches!(ordre(&mut a, GBC), Ordre::Ravitailler { .. }));
    // Le groupe se déplace de 300 m au sud : le camion le suit, à distance.
    let but = Pos { tile: T, local: [-100.0, -200.0] };
    ordonner(&mut a, (0..GBC).collect(), Consigne::Rejoindre { but });
    let position = |a: &mut App, n: u32| {
        let mut q = a.world_mut().query::<(&Unite, &beta1_server::unites::Mobile)>();
        q.iter(a.world()).find(|(u, _)| u.numero == n).map(|(_, m)| m.pos).unwrap()
    };
    // Le chef va à sa place dans la formation : le but de son ordre.
    jusqu_a(&mut a, 8000, |a| ordre(a, 0).but().is_some_and(|b| position(a, 0).distance(b) < 1.0));
    app::avancer_de(&mut a, 1200);
    let d = position(&mut a, GBC).distance(position(&mut a, 0));
    assert!(d < 90.0, "camion à {d:.0} m du chef");
    // Le groupe tire encore tout : le camion n'a plus de quoi, il retourne au dépôt et revient.
    vider(&mut a);
    jusqu_a(&mut a, 12_000, |a| munitions(a) == dotations);
    // Deux chargements au dépôt : plus de 3 000 cartouches prises sur 10 000.
    assert!(depots(&mut a)[0].quantite(cartouches) < 7000.0, "{:?}", depots(&mut a)[0]);
}

/// Un instantané pris en plein chargement, puis en route vers le groupe, se reprend à l'identique.
#[test]
fn reprise_exacte_en_pleine_manutention() {
    let mut a = monde(2);
    let cartouches = ressource(&a, "cartouche-5-56x45");
    vider(&mut a);
    ordonner(
        &mut a,
        vec![GBC],
        Consigne::Charger {
            depot: 0,
            ressource: cartouches.0,
            quantite: 0.0,
            vers: Destination::Unite(0),
            navette: false,
        },
    );
    for etape in [Etape::Chargement, Etape::VersB] {
        jusqu_a(&mut a, 3000, |a| matches!(ordre(a, GBC), Ordre::Charger { etape: e, .. } if e == etape));
        app::avancer_de(&mut a, 30);
        let p = commun::ouvrir(&[&[T, EST]]);
        let mut m = Monde::new(catalogue(), Some(p), "officiel").unwrap();
        m.reprise = Some(commun::instantane(&mut a));
        let mut b = app::app(m, 2, false);
        app::verifier(&mut b).unwrap();
        commun::avancer_ensemble(&mut a, &mut b, 300);
    }
}

/// Donne l'ordre au camion, et attend qu'il soit terminé.
fn accomplir(a: &mut App, consigne: Consigne) {
    ordonner(a, vec![GBC], consigne);
    app::avancer_de(a, 2);
    assert_ne!(ordre(a, GBC), Ordre::Tenir, "ordre refusé");
    jusqu_a(a, 12_000, |a| ordre(a, GBC) == Ordre::Tenir);
}

/// Emballer (D-05) : les cartouches d'un dépôt mises sur palettes ne se distribuent plus,
/// voyagent et se déchargent sur leurs palettes ; déballées, elles rendent leurs contenants.
#[test]
fn palettes_du_depot_au_point_de_dechargement() {
    let mut a = monde(2);
    let (cartouches, palettes) = (ressource(&a, "cartouche-5-56x45"), ressource(&a, "palettes"));
    let c = a.world().resource::<Catalogue>().clone();
    let colis = c.emballages().unwrap().palette.colis(c.ressource(cartouches).unwrap(), 10_000.0) as f32;
    assert!((1.0..=5.0).contains(&colis), "{colis}");
    let presque = |q: f32, attendu: f32| (q - attendu).abs() < 1.0;
    accomplir(&mut a, Consigne::Emballer { depot: 0, ressource: cartouches.0, quantite: 0.0, colis: Colis::Palette });
    let d = depots(&mut a).remove(0);
    assert!(presque(d.quantite(cartouches), 10_000.0) && d.disponible(cartouches) < 1.0, "{d:?}");
    assert_eq!(d.quantite(palettes), 5.0 - colis);

    let point = Pos { tile: T, local: [0.0, 200.0] };
    let vers = Destination::Point(point);
    accomplir(&mut a, Consigne::Charger { depot: 0, ressource: cartouches.0, quantite: 0.0, vers, navette: false });
    let d = depots(&mut a).remove(1);
    assert!(d.sol && presque(d.parts(cartouches).palettes, 10_000.0), "{d:?}");
    assert!(cargaison(&mut a).quantite(cartouches) < 1.0);

    accomplir(&mut a, Consigne::Deballer { depot: d.numero, ressource: cartouches.0, quantite: 0.0 });
    let d = depots(&mut a).remove(1);
    assert!(presque(d.disponible(cartouches), 10_000.0) && d.parts(cartouches).palettes < 1.0, "{d:?}");
    assert_eq!(d.quantite(palettes), colis);
}

/// Transvaser (D-05) : le camion rejoint l'autre et lui passe sa cargaison, colis compris.
#[test]
fn transvaser_vers_un_autre_camion() {
    let autre = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146570.0\ny = 6837600.0\nmembres = [\"gbc-180\"]\n";
    // Numéroté après le premier : 9.
    let mut a = monde_de(catalogue_avec(autre), 2);
    let cartouches = ressource(&a, "cartouche-5-56x45");
    let c = a.world().resource::<Catalogue>().clone();
    let porte = Parts { vrac: 500.0, caisses: 300.0, palettes: 2000.0 };
    let mut q = a.world_mut().query::<(&Unite, &mut Cargaison)>();
    for (u, mut x) in q.iter_mut(a.world_mut()) {
        if u.numero == GBC {
            x.ajouter_parts(&c, &fret(&c, u).unwrap(), cartouches, porte);
        }
    }
    accomplir(&mut a, Consigne::Transvaser { vers: GBC + 1 });
    assert!(cargaison(&mut a).quantite(cartouches) < 0.1);
    let recu = cargaison_de(&mut a, GBC + 1).parts(cartouches);
    for (x, y) in [(recu.vrac, porte.vrac), (recu.caisses, porte.caisses), (recu.palettes, porte.palettes)] {
        assert!((x - y).abs() < 0.5, "{recu:?}");
    }
}

/// Conteneurs (D-05) : des palettes de deux ressources dans un même conteneur, que le PPLOG prend
/// au dépôt et pose entier ; ouvert, il rend ses palettes et le conteneur vide.
#[test]
fn conteneur_du_depot_au_point_de_dechargement() {
    let pplog = SCENARIO.replace("gbc-180", "pplog").replace(
        "\"palettes\" = 5.0",
        "\"palettes\" = 5.0, \"rations-de-combat\" = 200.0, \"conteneurs-maritimes-20-pieds\" = 2.0",
    );
    let mut a = monde_de(catalogue_de(&pplog), 2);
    let [cartouches, rations, vides] =
        ["cartouche-5-56x45", "rations-de-combat", "conteneurs-maritimes-20-pieds"].map(|id| ressource(&a, id));
    let presque = |q: f32, attendu: f32| (q - attendu).abs() < 1.0;
    let emballer = |r: IdRessource, colis| Consigne::Emballer { depot: 0, ressource: r.0, quantite: 0.0, colis };
    for r in [cartouches, rations] {
        accomplir(&mut a, emballer(r, Colis::Palette));
        accomplir(&mut a, emballer(r, Colis::Conteneur));
    }
    let d = depots(&mut a).remove(0);
    assert_eq!((d.stock.conteneurs.len(), d.quantite(vides)), (1, 1.0), "un seul conteneur, mélangé : {d:?}");
    assert!(presque(d.stock.conteneurs[0].quantite(cartouches), 10_000.0) && d.quantite(cartouches) < 1.0, "{d:?}");
    assert!(presque(d.stock.conteneurs[0].quantite(rations), 200.0) && d.quantite(rations) < 1.0, "{d:?}");

    let vers = Destination::Point(Pos { tile: T, local: [0.0, 200.0] });
    let consigne = Consigne::Charger { depot: 0, ressource: rations.0, quantite: 0.0, vers, navette: false };
    ordonner(&mut a, vec![GBC], consigne);
    jusqu_a(&mut a, 12_000, |a| cargaison(a).geste > 0.0);
    reprise_exacte(&mut a, catalogue_de(&pplog));
    assert!(a.world().resource::<ActionsEnCours>().0.unites.iter().any(|(_, x)| x.genre == GenreAction::Chargement));
    jusqu_a(&mut a, 12_000, |a| !cargaison(a).conteneurs.is_empty());
    assert!(depots(&mut a)[0].stock.conteneurs.is_empty());
    let c = a.world().resource::<Catalogue>().clone();
    assert!(cargaison(&mut a).masse(&c) > 2300.0, "la tare et le contenu");
    jusqu_a(&mut a, 12_000, |a| ordre(a, GBC) == Ordre::Tenir);
    let d = depots(&mut a).remove(1);
    assert!(d.sol && d.stock.conteneurs.len() == 1 && d.stock.lots.is_empty(), "posé entier : {d:?}");
    assert!(cargaison(&mut a).conteneurs.is_empty());

    accomplir(&mut a, Consigne::Deballer { depot: d.numero, ressource: vides.0, quantite: 0.0 });
    let d = depots(&mut a).remove(1);
    assert_eq!((d.stock.conteneurs.len(), d.quantite(vides)), (0, 1.0));
    assert!(presque(d.parts(cartouches).palettes, 10_000.0) && presque(d.parts(rations).palettes, 200.0), "{d:?}");
}

/// Un camion sans bras ne prend pas un conteneur : il repart avec ce qui est hors de lui.
#[test]
fn un_gbc_ne_prend_pas_de_conteneur() {
    let avec = SCENARIO.replace("\"palettes\" = 5.0", "\"palettes\" = 5.0, \"conteneurs-maritimes-20-pieds\" = 1.0");
    let mut a = monde_de(catalogue_de(&avec), 2);
    let cartouches = ressource(&a, "cartouche-5-56x45");
    let emballer = |quantite, colis| Consigne::Emballer { depot: 0, ressource: cartouches.0, quantite, colis };
    accomplir(&mut a, emballer(5000.0, Colis::Palette));
    accomplir(&mut a, emballer(0.0, Colis::Conteneur));
    let vers = Destination::Point(Pos { tile: T, local: [0.0, 200.0] });
    accomplir(&mut a, Consigne::Charger { depot: 0, ressource: cartouches.0, quantite: 0.0, vers, navette: false });
    let v = depots(&mut a);
    assert!((v[0].stock.conteneurs[0].quantite(cartouches) - 5000.0).abs() < 1.0, "{:?}", v[0]);
    assert!((v[1].quantite(cartouches) - 5000.0).abs() < 1.0 && v[1].stock.conteneurs.is_empty(), "{:?}", v[1]);
}

/// Un instantané pris en plein emballage se reprend à l'identique ; en plein levage d'un
/// conteneur aussi ([`conteneur_du_depot_au_point_de_dechargement`]).
#[test]
fn reprise_exacte_en_plein_emballage() {
    let mut a = monde(2);
    let cartouches = ressource(&a, "cartouche-5-56x45");
    let consigne = Consigne::Emballer { depot: 0, ressource: cartouches.0, quantite: 0.0, colis: Colis::Caisse };
    ordonner(&mut a, vec![GBC], consigne);
    jusqu_a(&mut a, 3000, |a| matches!(ordre(a, GBC), Ordre::Emballer { etape: EtapeTravail::Travail, .. }));
    app::avancer_de(&mut a, 10);
    assert!(depots(&mut a)[0].parts(cartouches).caisses > 0.0);
    reprise_exacte(&mut a, catalogue());
}

/// L'instantané de `a`, repris avec le catalogue `c`, avance comme lui.
fn reprise_exacte(a: &mut App, c: Catalogue) {
    let p = commun::ouvrir(&[&[T, EST]]);
    let mut m = Monde::new(c, Some(p), "officiel").unwrap();
    m.reprise = Some(commun::instantane(a));
    let mut b = app::app(m, 2, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(a, &mut b, 300);
}

/// Sonde sur les vraies tiles d'Ouessant (publication locale, sautée sans elle ; lancée à la
/// main : `cargo test --profile rapide --test logistique -- --ignored --nocapture`). Le groupe
/// de combat du parc de véhicules de la FOB s'éloigne de son dépôt, a presque tout tiré ; le
/// GBC 180 charge des cartouches au dépôt et le ravitaille.
#[test]
#[ignore]
fn sonde_parc_ouessant() {
    use std::time::Instant;

    let racine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../data/generated/beta1-local-tiles/0de50050");
    if !racine.join("COMPLET").is_file() {
        eprintln!("pas de publication locale : sonde sautée");
        return;
    }
    let p = std::sync::Arc::new(beta1_server::tiles::Publication::ouvrir(&racine, 8).unwrap());
    let m = Monde::new(commun::base(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 8, false);
    app::verifier(&mut a).unwrap();
    let debut = Instant::now();
    let c = a.world().resource::<Catalogue>().clone();
    let gbc = c.id_unite("gbc-180").unwrap();
    let mitrailleur = c.id_unite("mitrailleur").unwrap();
    let cartouches = c.id_ressource("cartouche-5-56x45").unwrap();
    // Unités déployées : le GBC et le groupe de combat (celui qui a des mitrailleurs).
    let (camion, groupe, pos) = loop {
        app::avancer_de(&mut a, 20);
        let mut q = a.world_mut().query::<(&Unite, &beta1_server::unites::Mobile)>();
        let v: Vec<_> = q.iter(a.world()).map(|(u, m)| (*u, m.pos)).collect();
        let camion = v.iter().find(|(u, _)| u.genre == gbc).copied();
        // Le groupe à mitrailleurs le plus proche du camion (celui du parc de véhicules).
        let g = camion.and_then(|(_, pc)| {
            v.iter()
                .filter(|(u, _)| u.genre == mitrailleur)
                .min_by(|x, y| x.1.distance(pc).total_cmp(&y.1.distance(pc)))
                .map(|(u, _)| u.formation)
        });
        if let (Some((camion, _)), Some(g)) = (camion.map(|(u, p)| (u.numero, p)), g) {
            let mut membres: Vec<_> = v.iter().filter(|(u, _)| u.formation == g).map(|(u, m)| (u.numero, *m)).collect();
            membres.sort_unstable_by_key(|x| x.0);
            break (camion, membres.iter().map(|x| x.0).collect::<Vec<_>>(), membres[0].1);
        }
    };
    // Stocks partiels des lieux (G-06) : des dépôts en plus de ceux du scénario.
    let tous = depots(&mut a);
    eprintln!("{} dépôts, dont {} hors du scénario", tous.len(), tous.iter().filter(|d| d.numero >= 2).count());
    assert!(tous.len() > 2, "pas de dépôt sur les lieux");
    let depot = depots(&mut a).into_iter().find(|d| d.quantite(cartouches) > 0.0).unwrap();
    eprintln!("GBC {camion}, groupe {groupe:?}, dépôt {} à {:.0} m", depot.numero, depot.pos.distance(pos));
    // Le groupe part à 700 m au nord-ouest, hors de portée du dépôt (450 m).
    let but = pos.offset([-500.0, 500.0]);
    ordonner(&mut a, groupe.clone(), Consigne::Rejoindre { but });
    let t0 = a.world().resource::<app::Tick>().0;
    let chef = groupe[0];
    let position = |a: &mut App, n: u32| {
        let mut q = a.world_mut().query::<(&Unite, &beta1_server::unites::Mobile)>();
        q.iter(a.world()).find(|(u, _)| u.numero == n).map(|(_, m)| m.pos).unwrap()
    };
    for k in 0.. {
        let (o, t) = {
            let mut q = a.world_mut().query::<(&Unite, &Ordre, &beta1_server::unites::Trajet)>();
            q.iter(a.world()).find(|(u, ..)| u.numero == chef).map(|(_, o, t)| (*o, t.clone())).unwrap()
        };
        let d = o.but().map(|b| position(&mut a, chef).distance(b));
        if d.is_some_and(|d| d < 2.0) {
            break;
        }
        assert!(k < 20 * 60 * 15, "chef à {d:?} m de son but, échec {}, {} pas", t.echec, t.pas.len());
        if k % (20 * 60) == 0 {
            eprintln!("{} min : chef à {d:?} m de son but, {} pas", k / 1200, t.pas.len());
        }
        app::avancer_de(&mut a, 1);
    }
    eprintln!("groupe en place en {:.0} s de jeu", (a.world().resource::<app::Tick>().0 - t0) as f32 / 20.0);
    let munitions_de = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Unite, &Feu)>();
        q.iter(a.world())
            .filter(|(u, _)| groupe.contains(&u.numero))
            .map(|(_, f)| f.armes.iter().map(|e| e.restant()).sum::<u32>())
            .sum::<u32>()
    };
    let plein = munitions_de(&mut a);
    {
        let mut q = a.world_mut().query::<(&Unite, &mut Feu)>();
        for (u, mut f) in q.iter_mut(a.world_mut()) {
            if groupe.contains(&u.numero) {
                for e in &mut f.armes {
                    e.munitions = e.munitions.map(|n| n.min(20));
                }
            }
        }
    }
    app::avancer_de(&mut a, 20);
    let n = a.world().resource::<Alertes>().liste.iter().filter(|x| groupe.contains(&x.unite)).count();
    eprintln!("munitions du groupe : {} sur {plein} ; {n} alertes « munitions basses »", munitions_de(&mut a));
    let t1 = a.world().resource::<app::Tick>().0;
    ordonner(
        &mut a,
        vec![camion],
        Consigne::Charger {
            depot: depot.numero,
            ressource: cartouches.0,
            quantite: 4000.0,
            vers: Destination::Unite(chef),
            navette: false,
        },
    );
    let mut etape = None;
    jusqu_a(&mut a, 20 * 60 * 20, |a| {
        let o = ordre(a, camion);
        let e = match o {
            Ordre::Charger { etape, .. } => Some(etape),
            _ => None,
        };
        if e != etape {
            let t = (a.world().resource::<app::Tick>().0 - t1) as f32 / 20.0;
            eprintln!("{t:>6.0} s : {e:?}, cargaison {:?}", cargaison_de(a, camion).tout());
            etape = e;
        }
        etape.is_none() && munitions_de(a) == plein
    });
    let t = (a.world().resource::<app::Tick>().0 - t1) as f32 / 20.0;
    app::avancer_de(&mut a, 20);
    let n = a.world().resource::<Alertes>().liste.iter().filter(|x| groupe.contains(&x.unite)).count();
    eprintln!(
        "groupe ravitaillé en {t:.0} s de jeu ({:.0} s réelles) ; reste {:?} ; {n} alertes",
        debut.elapsed().as_secs_f32(),
        cargaison_de(&mut a, camion).tout()
    );
}

/// Un dépôt que des flammes touchent perd ce qui brûle, pas ses munitions ; l'eau l'éteint (A-06).
#[test]
fn un_depot_en_feu_perd_son_carburant_jusqu_a_ce_qu_on_l_eteigne() {
    let mut a = monde(2);
    let (f34, cartouches) = (ressource(&a, "f-34"), ressource(&a, "cartouche-5-56x45"));
    let pos = depots(&mut a)[0].pos;
    let en_feu = |a: &App| alertes(a).contains(&(0, GenreAlerte::DepotEnFeu));
    jusqu_a(&mut a, 20 * 120, |a| {
        commun::flamme(a, pos);
        en_feu(a)
    });
    app::avancer_de(&mut a, 20 * 60);
    let d = &depots(&mut a)[0];
    assert!((800.0..950.0).contains(&d.quantite(f34)), "{} L", d.quantite(f34));
    assert_eq!(d.quantite(cartouches), 10_000.0);
    reprise_exacte(&mut a, catalogue());
    let extinction = Extinction { rayon: 5.0, duree: 600.0, retardant: false };
    a.world_mut().write_message(Arrosage { pos, litres: 600.0, extinction });
    app::avancer_de(&mut a, 40);
    let reste = depots(&mut a)[0].quantite(f34);
    app::avancer_de(&mut a, 20 * 60);
    assert!(!en_feu(&a));
    assert_eq!(depots(&mut a)[0].quantite(f34), reste);
}
