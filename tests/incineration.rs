//! Incinération (A-16) : une équipe sanitaire affectée à un incinérateur y porte seule les
//! corps, le plus proche d'abord, et il les brûle avec son bois ; avec un camion affecté,
//! elle le charge et il les ramène ; même hash à 1 et 4 threads.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::constructions::Construction;
use beta1_server::corps::{Corps, Tombe};
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::{Cargaison, Depot, Incineres};
use beta1_server::sauvegarde::{decoder, encoder, entete_du_monde, photographier};
use beta1_server::tiles::Donnees;
use beta1_server::unites::{Ordre, OrdreJoueur, Unite};

/// Tile du monde d'essai (tiles d'essai : bâti pour i < 100, rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Numéros des unités (à partir de 1) : quatre équipiers sanitaires, puis un GBC 180.
const EQUIPE: [u32; 4] = [1, 2, 3, 4];
const CAMION: u32 = 5;

/// Mod `base` et un mod d'essai : une équipe sanitaire en (-100, 100) de `T`, un GBC 180 à
/// côté, un incinérateur bâti en (-130, 160) ; sans zombie. Ramassage d'un corps par seconde
/// et incinérateur d'un corps par seconde, pour que l'essai soit court.
fn catalogue() -> Catalogue {
    let d = commun::dossier();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base");
    std::os::unix::fs::symlink(&base, d.join("base")).unwrap();
    for x in ["scenarios", "sante", "constructions"] {
        std::fs::create_dir_all(d.join("essai-incineration").join(x)).unwrap();
    }
    std::fs::write(
        d.join("essai-incineration/mod.toml"),
        "id = \"essai-incineration\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let sante = std::fs::read_to_string(base.join("sante/sante.toml"))
        .unwrap()
        .replace("debit_decontamination = 2.0", "debit_decontamination = 60.0");
    std::fs::write(d.join("essai-incineration/sante/sante.toml"), sante).unwrap();
    let four = std::fs::read_to_string(base.join("constructions/incinerateur.toml"))
        .unwrap()
        .replace("debit = 60.0", "debit = 3600.0");
    std::fs::write(d.join("essai-incineration/constructions/incinerateur.toml"), four).unwrap();
    std::fs::write(
        d.join("essai-incineration/scenarios/officiel.toml"),
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["equipier-sanitaire", "equipier-sanitaire", "equipier-sanitaire", "equipier-sanitaire"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146430.0
y = 6837580.0
membres = ["gbc-180"]
[[scenario.constructions]]
type = "incinerateur"
zone = "LAMB93"
x = 146370.0
y = 6837660.0
"#,
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-incineration".to_owned()]).unwrap()
}

fn monde(threads: usize) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let m = Monde::new(catalogue(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Numéro de l'incinérateur.
fn site(a: &mut App) -> u32 {
    let mut q = a.world_mut().query::<&Construction>();
    q.iter(a.world()).map(|c| c.numero).next().unwrap()
}

/// Dépôt de l'incinérateur, ouvert une fois bâti.
fn four(a: &mut App) -> Option<Depot> {
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).find(|d| d.four.is_some()).cloned()
}

/// Pose `q` de la ressource `id` au dépôt de l'incinérateur.
fn approvisionner(a: &mut App, id: &str, q: f32) {
    let r = a.world().resource::<Catalogue>().id_ressource(id).unwrap();
    let mut req = a.world_mut().query::<&mut Depot>();
    let mut d = req.iter_mut(a.world_mut()).find(|d| d.four.is_some()).unwrap();
    match d.stocks.iter_mut().find(|x| x.0 == r) {
        Some(x) => x.1 += q,
        None => {
            d.stocks.push((r, q));
            d.stocks.sort_by_key(|x| x.0);
        }
    }
}

fn ordre(a: &mut App, numero: u32) -> Ordre {
    let mut q = a.world_mut().query::<(&Unite, &Ordre)>();
    *q.iter(a.world()).find(|(u, _)| u.numero == numero).unwrap().1
}

fn corps_a_bord(a: &mut App) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource("corps").unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Cargaison)>();
    q.iter(a.world()).find(|(u, _)| u.numero == CAMION).map_or(0.0, |(_, c)| c.quantite(r))
}

/// Pose des corps : (position locale dans `T`, nombre).
fn tomber(a: &mut App, liste: &[([f32; 2], u16)]) {
    for &(local, nombre) in liste {
        a.world_mut().write_message(Tombe { pos: Pos { tile: T, local }, nombre });
    }
    app::avancer_de(a, 1);
}

#[test]
fn l_equipe_porte_les_corps_et_l_incinerateur_les_brule() {
    let mut a = monde(2);
    let site = site(&mut a);
    assert!(four(&mut a).is_some(), "bâti au départ : son dépôt est ouvert");
    approvisionner(&mut a, "bois", 1000.0);
    tomber(&mut a, &[([-110.0, 210.0], 3), ([-60.0, 140.0], 2), ([150.0, 300.0], 1)]);
    assert_eq!(a.world().resource::<Corps>().total(), 6);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: EQUIPE.to_vec(),
        consigne: Consigne::Incinerer { site },
    });
    app::avancer_de(&mut a, 20 * 60 * 12);
    // Même celui à 310 m : la portée de base couvre une commune.
    assert_eq!(a.world().resource::<Corps>().total(), 0, "tous ramassés");
    assert_eq!(a.world().resource::<Incineres>().0, 6, "tous brûlés");
    let bois = a.world().resource::<Catalogue>().id_ressource("bois").unwrap();
    assert_eq!(four(&mut a).unwrap().quantite(bois), 1000.0 - 6.0 * 20.0, "20 kg de bois par corps");
    assert!(matches!(ordre(&mut a, 1), Ordre::Incinerer { site: s, .. } if s == site), "l'affectation reste");
}

#[test]
fn sans_bois_les_corps_attendent() {
    let mut a = monde(2);
    let site = site(&mut a);
    tomber(&mut a, &[([-110.0, 200.0], 2)]);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: EQUIPE.to_vec(),
        consigne: Consigne::Incinerer { site },
    });
    app::avancer_de(&mut a, 20 * 60 * 3);
    let corps = a.world().resource::<Catalogue>().id_ressource("corps").unwrap();
    assert_eq!(a.world().resource::<Corps>().total(), 0);
    assert_eq!(four(&mut a).unwrap().quantite(corps), 2.0, "au dépôt de l'incinérateur, pas brûlés");
    assert_eq!(a.world().resource::<Incineres>().0, 0);
    approvisionner(&mut a, "bois", 100.0);
    app::avancer_de(&mut a, 20 * 5);
    assert_eq!(a.world().resource::<Incineres>().0, 2);
}

#[test]
fn le_camion_ramene_les_corps() {
    let mut a = monde(2);
    let site = site(&mut a);
    approvisionner(&mut a, "bois", 1000.0);
    // Un charnier à 250 m de l'incinérateur.
    tomber(&mut a, &[([-130.0, 410.0], 8), ([-120.0, 400.0], 4)]);
    let mut unites = EQUIPE.to_vec();
    unites.push(CAMION);
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne: Consigne::Incinerer { site } });
    let mut charge = 0.0f32;
    for _ in 0..(20 * 60 * 12 / 20) {
        app::avancer_de(&mut a, 20);
        charge = charge.max(corps_a_bord(&mut a));
        if a.world().resource::<Incineres>().0 == 12 {
            break;
        }
    }
    assert!(charge >= 2.0, "le camion a été chargé ({charge} corps au plus)");
    assert_eq!(a.world().resource::<Corps>().total(), 0);
    assert_eq!(a.world().resource::<Incineres>().0, 12, "tous brûlés");
}

/// Tile `T` partagée entre deux communes (x < 0 : Crozon, x ≥ 0 : Roscanvel) : un second
/// incinérateur est refusé dans une commune qui en a un, et l'équipe ne cherche que dans la
/// sienne.
#[test]
fn un_incinerateur_par_commune_et_ses_seuls_corps() {
    const CROZON: u32 = 29_042;
    const ROSCANVEL: u32 = 29_238;
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_communes(t, CROZON, ROSCANVEL));
    let p = std::sync::Arc::new(beta1_server::tiles::Publication::ouvrir(&d, 4).unwrap());
    let m = Monde::new(catalogue(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::avancer_de(&mut a, 40);
    let site = site(&mut a);
    let mut q = a.world_mut().query::<&Construction>();
    assert_eq!(q.iter(a.world()).map(|c| c.commune).collect::<Vec<_>>(), [Some(CROZON)]);
    let genre = a.world().resource::<Catalogue>().constructions().iter().position(|t| t.id == "incinerateur").unwrap();
    let poser = |a: &mut App, x: f32| {
        let pos = Pos { tile: T, local: [x, 300.0] };
        a.world_mut().write_message(OrdreJoueur {
            origine: 0,
            unites: vec![],
            consigne: Consigne::Construire {
                elements: vec![beta1_common::protocol::ElementPose {
                    construction: genre as u16,
                    pos,
                    cap: 0,
                    niveau: 0,
                }],
                jeton: 0,
            },
        });
        app::avancer_de(a, 2);
    };
    poser(&mut a, -200.0);
    poser(&mut a, 200.0);
    let mut q = a.world_mut().query::<&Construction>();
    let mut communes: Vec<_> = q.iter(a.world()).map(|c| c.commune).collect();
    communes.sort_unstable();
    assert_eq!(communes, [Some(CROZON), Some(ROSCANVEL)], "le second à Crozon refusé, celui de Roscanvel posé");
    // L'équipe de l'incinérateur de Crozon laisse les corps de Roscanvel.
    approvisionner(&mut a, "bois", 1000.0);
    tomber(&mut a, &[([-100.0, 220.0], 2), ([60.0, 180.0], 3)]);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: EQUIPE.to_vec(),
        consigne: Consigne::Incinerer { site },
    });
    app::avancer_de(&mut a, 20 * 60 * 5);
    assert_eq!(a.world().resource::<Incineres>().0, 2);
    assert_eq!(a.world().resource::<Corps>().total(), 3, "ceux de Roscanvel restent");
}

#[test]
fn meme_hash_a_1_et_4_threads() {
    let hash = |threads| {
        let mut a = monde(threads);
        let site = site(&mut a);
        approvisionner(&mut a, "bois", 1000.0);
        tomber(&mut a, &[([-130.0, 400.0], 6), ([-60.0, 140.0], 2)]);
        let mut unites = EQUIPE.to_vec();
        unites.push(CAMION);
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne: Consigne::Incinerer { site } });
        app::avancer_de(&mut a, 20 * 60 * 2);
        // L'instantané garde les ordres, le four et le compteur : relu, il est le même.
        let etat = photographier(a.world_mut()).unwrap();
        let entete = entete_du_monde(a.world().resource::<Catalogue>(), a.world().resource::<Donnees>());
        assert_eq!(decoder(&encoder(&entete, &etat)).unwrap().1, etat);
        assert!(etat.depots.iter().any(|d| d.four.is_some()));
        (a.world().resource::<StateHash>().0, a.world().resource::<Incineres>().0)
    };
    assert_eq!(hash(1), hash(4));
}
