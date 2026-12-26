//! Électricité et eau potable (G-04) : une centrale redémarre avec sa garnison et son carburant, puis alimente
//! sa région pour toujours ; ailleurs, un lieu tenu vit sur ses groupes ; l'eau suit ; déterminisme et reprise.

mod commun;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;

use beta1_common::communes::{Centrale, Commune, Communes, Usine};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{EN_MARCHE, GenreAlerte};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::energie::Courant;
use beta1_server::lieux::Lieux;
use beta1_server::logistique::Depot;
use beta1_server::meteo::Horloge;
use beta1_server::sante::Blesse;
use beta1_server::tiles::Donnees;
use beta1_server::unites::{Mobile, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le barrage et l'usine d'eau, chacun hors de l'emprise de l'autre.
const BARRAGE: Pos = Pos { tile: T, local: [-300.0, 0.0] };
const USINE: Pos = Pos { tile: T, local: [300.0, 0.0] };
/// La commune de la région, et une autre sans centrale ni usine, comme outre-mer.
const REGION: u32 = 29_155;
const OUTRE_MER: u32 = 97_411;

/// Un barrage qui redémarre en une minute avec 12 L, une usine qui en brûle 10 par minute.
const OBJETS: [(&str, &str); 2] = [
    (
        "lieux/barrage.toml",
        r#"[lieu]
categorie = "barrages"
rayon = 80.0
garnison = 10
[lieu.redemarrage]
ressource = "gazole-routier"
quantite = 12.0
duree = 1.0
"#,
    ),
    (
        "lieux/usine-eau.toml",
        r#"[lieu]
categorie = "eau"
rayon = 80.0
garnison = 10
[lieu.groupes]
ressource = "gazole-routier"
par_heure = 600.0
"#,
    ),
];

/// Dix sapeurs et ce gazole au barrage, autant à l'usine ; sans dépôt là où il n'y a rien.
fn catalogue(au_barrage: f32, a_l_usine: f32) -> Catalogue {
    let site = |p: Pos, gazole: f32| {
        let (x, y) = (146_500.0 + p.local[0], 6_837_500.0 + p.local[1]);
        let mut s = format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nmembres = {:?}\n",
            vec!["sapeur"; 10]
        );
        if gazole > 0.0 {
            s += &format!(
                "[[scenario.depots]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nrayon = 30.0\nstocks = {{ \"gazole-routier\" = {gazole:.1} }}\n"
            );
        }
        s
    };
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
{}{}"#,
        site(BARRAGE, au_barrage),
        site(USINE, a_l_usine)
    );
    commun::avec_objets("essai-energie", &scenario, &OBJETS)
}

fn monde(au_barrage: f32, a_l_usine: f32, threads: usize) -> App {
    monde_voisin(480.0, (au_barrage, a_l_usine), threads)
}

/// Le même, la mairie sans centrale à `y` m au nord de l'autre.
fn monde_voisin(y: f32, (au_barrage, a_l_usine): (f32, f32), threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T]]);
    commun::ecrire_les_lieux(
        &publication.racine,
        &[("barrages", "Barrage d'essai", BARRAGE), ("eau", "Usine d'essai", USINE)],
    );
    let commune = |code: u32, y: f32, region: Option<u32>| Commune {
        code,
        nom: format!("Commune {code}"),
        mairie: Some(Pos { tile: T, local: [400.0, y] }),
        centrale: region,
        usine: region,
        voisines: Vec::new(),
    };
    let communes = Communes::new(
        vec![Centrale { categorie: commun::indice("barrages"), pos: BARRAGE, nom: "Barrage d'essai".into() }],
        vec![Usine { pos: USINE, nom: "Usine d'essai".into() }],
        vec![commune(REGION, 0.0, Some(0)), commune(OUTRE_MER, y, None)],
    );
    commun::ecrire_communes(&publication.racine, &communes.unwrap());
    let m = Monde::new(catalogue(au_barrage, a_l_usine), Some(publication), "officiel").unwrap();
    app::app(m, threads, false)
}

/// Où en est la centrale ; l'usine est-elle en service, l'eau arrive-t-elle dans chaque commune.
fn etat(a: &mut App) -> (u8, bool, [bool; 2]) {
    let (usine, _) = a.world().resource::<Lieux>().de("eau").next().unwrap();
    let lire = move |c: Courant| (c.vue().0[0], c.en_service(usine), [c.eau(REGION), c.eau(OUTRE_MER)]);
    a.world_mut().run_system_once(lire).unwrap()
}

/// Gazole de tous les dépôts.
fn gazole(a: &mut App) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource("gazole-routier").unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).map(|d| d.quantite(r)).sum()
}

/// Un garde du lieu en `p` est blessé : la garnison n'y suffit plus.
fn degarnir(a: &mut App, p: Pos) {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    let pres = q.iter(a.world()).filter(|(_, m)| m.pos.distance(p) < 80.0).map(|(u, _)| u.numero);
    let unite = pres.min().unwrap();
    a.world_mut().write_message(Blesse { unite, grave: true });
}

fn genres(a: &App) -> Vec<GenreAlerte> {
    commun::alertes(a).into_iter().map(|x| x.1).collect()
}

/// Une minute et douze litres : la région s'allume, l'usine donne l'eau, et la centrale marche sans personne.
#[test]
fn une_centrale_redemarree_alimente_sa_region_pour_toujours() {
    let mut a = monde(20.0, 0.0, 2);
    app::avancer_de(&mut a, secondes(35));
    let (etape, usine, eau) = etat(&mut a);
    assert!((1..EN_MARCHE).contains(&etape), "en cours : {etape}");
    assert_eq!((usine, eau), (false, [false, true]), "l'usine n'a pas de groupes ; outre-mer, l'eau d'office");
    assert!(genres(&a).contains(&GenreAlerte::LieuSansCourant));
    app::avancer_de(&mut a, secondes(45));
    assert_eq!(etat(&mut a), (EN_MARCHE, true, [true, true]));
    let g = genres(&a);
    assert!(g.contains(&GenreAlerte::CentraleEnMarche) && !g.contains(&GenreAlerte::LieuSansCourant), "{g:?}");
    assert!((gazole(&mut a) - 8.0).abs() < 0.1, "{} L", gazole(&mut a));
    degarnir(&mut a, BARRAGE);
    app::avancer_de(&mut a, secondes(30));
    assert_eq!(etat(&mut a), (EN_MARCHE, true, [true, true]));
    // L'usine, elle, a besoin des siens.
    degarnir(&mut a, USINE);
    app::avancer_de(&mut a, secondes(3));
    assert_eq!(etat(&mut a), (EN_MARCHE, false, [false, true]));
}

/// Sans garnison ou sans carburant, elle attend, sans rien perdre de ce qui est fait.
#[test]
fn un_redemarrage_attend_sans_rien_perdre() {
    let mut a = monde(6.0, 0.0, 1);
    app::avancer_de(&mut a, secondes(80));
    let moitie = etat(&mut a).0;
    assert!((120..=130).contains(&moitie), "la moitié du carburant, la moitié du chemin : {moitie}");
    let r = a.world().resource::<Catalogue>().id_ressource("gazole-routier").unwrap();
    a.world_mut().spawn(Depot::fixe(9_000, BARRAGE, 30.0, vec![(r, 6.1)]));
    app::avancer_de(&mut a, secondes(10));
    degarnir(&mut a, BARRAGE);
    app::avancer_de(&mut a, secondes(3));
    let laissee = etat(&mut a).0;
    assert!((moitie + 1..EN_MARCHE).contains(&laissee), "elle a repris : {laissee}");
    app::avancer_de(&mut a, secondes(60));
    assert_eq!(etat(&mut a).0, laissee, "sans garnison");
}

/// Dans une région éteinte, l'usine tenue donne l'eau tant que ses groupes ont du gazole.
#[test]
fn les_groupes_tournent_jusqu_a_la_derniere_goutte() {
    let mut a = monde(0.0, 15.0, 2);
    app::avancer_de(&mut a, secondes(25));
    assert_eq!(etat(&mut a), (0, true, [true, true]));
    assert!(!genres(&a).contains(&GenreAlerte::LieuSansCourant));
    app::avancer_de(&mut a, secondes(90));
    assert_eq!(gazole(&mut a), 0.0);
    assert_eq!(etat(&mut a), (0, false, [false, true]));
    assert!(genres(&a).contains(&GenreAlerte::LieuSansCourant));
}

/// Un lieu à cheval sur deux communes est à toutes les deux : il lui suffit que l'une ait du courant.
#[test]
fn un_lieu_a_cheval_a_le_courant_de_chacune() {
    let mut a = monde_voisin(100.0, (0.0, 0.0), 1);
    app::avancer_de(&mut a, secondes(25));
    assert_eq!(etat(&mut a), (0, true, [true, true]), "le courant de la commune sans centrale");
    assert!(!genres(&a).contains(&GenreAlerte::LieuSansCourant));
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris pendant un redémarrage.
#[test]
fn meme_hash_et_reprise() {
    let vivre = |threads| {
        let mut a = monde(20.0, 15.0, threads);
        app::avancer_de(&mut a, secondes(35));
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let mut m = Monde::new(catalogue(20.0, 15.0), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(60));
    app::avancer_de(&mut b, secondes(60));
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    let attendu = (EN_MARCHE, true, [true, true]);
    assert_eq!((etat(&mut a), etat(&mut c)), (attendu, attendu));
}
