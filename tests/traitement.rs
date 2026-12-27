//! Traitement des corps (A-16) : une équipe sanitaire affectée à un incinérateur y porte seule les
//! corps, le plus proche d'abord, et il les brûle avec son bois ; avec un camion affecté,
//! elle le charge et il les ramène. Une fosse commune se remplit et l'annonce, ne se démonte pas et
//! pèse moins sur le moral ; la fumée de l'incinérateur attire les zombies, selon le vent. Même hash
//! à 1 et 4 threads.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte, MeteoLocale};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::constructions::Construction;
use beta1_server::corps::{Corps, Tombe};
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::{Cargaison, Depot, Incineres};
use beta1_server::sante::Sante;
use beta1_server::tiles::TilesActives;
use beta1_server::unites::{Ordre, OrdreJoueur, Unite};
use beta1_server::zombies::{Etat, Zombie, Zombies};

/// Tile du monde d'essai (tiles d'essai : bâti pour i < 100, rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Numéros des unités (à partir de 1) : quatre équipiers sanitaires, puis un GBC 180.
const EQUIPE: [u32; 4] = [1, 2, 3, 4];
const CAMION: u32 = 5;

/// Mod `base` et un mod d'essai : une équipe sanitaire en (-100, 100) de `T`, un GBC 180 à
/// côté, un site de traitement bâti en (-130, 160), `incinerateur` ou `fosse-commune` ; sans zombie.
/// Ramassage et traitement d'un corps par seconde, fosse de trois places, pour que l'essai soit court.
fn catalogue(site: &str) -> Catalogue {
    let d = commun::dossier();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base");
    std::os::unix::fs::symlink(&base, d.join("base")).unwrap();
    for x in ["scenarios", "sante", "constructions"] {
        std::fs::create_dir_all(d.join("essai-traitement").join(x)).unwrap();
    }
    std::fs::write(
        d.join("essai-traitement/mod.toml"),
        "id = \"essai-traitement\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let sante = std::fs::read_to_string(base.join("sante/sante.toml"))
        .unwrap()
        .replace("debit_decontamination = 2.0", "debit_decontamination = 60.0");
    std::fs::write(d.join("essai-traitement/sante/sante.toml"), sante).unwrap();
    for (fichier, remplacements) in [
        ("incinerateur.toml", [("debit = 60.0", "debit = 3600.0")].as_slice()),
        ("fosse-commune.toml", &[("debit = 240.0", "debit = 3600.0"), ("capacite = 500", "capacite = 3")]),
    ] {
        let mut texte = std::fs::read_to_string(base.join("constructions").join(fichier)).unwrap();
        for (avant, apres) in remplacements {
            assert!(texte.contains(avant), "{fichier} : {avant}");
            texte = texte.replace(avant, apres);
        }
        std::fs::write(d.join("essai-traitement/constructions").join(fichier), texte).unwrap();
    }
    std::fs::write(
        d.join("essai-traitement/scenarios/officiel.toml"),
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
type = "SITE"
zone = "LAMB93"
x = 146370.0
y = 6837660.0
"#
        .replace("SITE", site),
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-traitement".to_owned()]).unwrap()
}

fn monde(threads: usize) -> App {
    monde_de(threads, "incinerateur")
}

/// Le monde d'essai, avec ce site de traitement.
fn monde_de(threads: usize, site: &str) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let m = Monde::new(catalogue(site), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Numéro du site de traitement.
fn site(a: &mut App) -> u32 {
    let mut q = a.world_mut().query::<&Construction>();
    q.iter(a.world()).map(|c| c.numero).next().unwrap()
}

/// Dépôt du site, ouvert une fois bâti.
fn depot(a: &mut App) -> Option<Depot> {
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).find(|d| d.traites.is_some()).cloned()
}

/// Pose `q` de la ressource `id` au dépôt du site.
fn approvisionner(a: &mut App, id: &str, q: f32) {
    let r = a.world().resource::<Catalogue>().id_ressource(id).unwrap();
    let mut req = a.world_mut().query::<&mut Depot>();
    let mut d = req.iter_mut(a.world_mut()).find(|d| d.traites.is_some()).unwrap();
    match d.stock.lots.iter_mut().find(|x| x.0 == r) {
        Some(x) => x.1 += q,
        None => {
            d.stock.lots.push((r, q));
            d.stock.lots.sort_by_key(|x| x.0);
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

/// Affecte des unités au site.
fn affecter(a: &mut App, unites: &[u32], site: u32) {
    let consigne = Consigne::TraiterCorps { site };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: unites.to_vec(), consigne });
}

/// Corps au sol.
fn au_sol(a: &App) -> u64 {
    a.world().resource::<Corps>().total()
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
    assert!(depot(&mut a).is_some(), "bâti au départ : son dépôt est ouvert");
    approvisionner(&mut a, "bois", 1000.0);
    tomber(&mut a, &[([-110.0, 210.0], 3), ([-60.0, 140.0], 2), ([150.0, 300.0], 1)]);
    assert_eq!(a.world().resource::<Corps>().total(), 6);
    affecter(&mut a, &EQUIPE, site);
    app::avancer_de(&mut a, 20 * 60 * 12);
    // Même celui à 310 m : la portée de base couvre une commune.
    assert_eq!(a.world().resource::<Corps>().total(), 0, "tous ramassés");
    assert_eq!(a.world().resource::<Incineres>().0, 6, "tous brûlés");
    let bois = a.world().resource::<Catalogue>().id_ressource("bois").unwrap();
    assert_eq!(depot(&mut a).unwrap().quantite(bois), 1000.0 - 6.0 * 20.0, "20 kg de bois par corps");
    assert!(matches!(ordre(&mut a, 1), Ordre::TraiterCorps { site: s, .. } if s == site), "l'affectation reste");
}

#[test]
fn sans_bois_les_corps_attendent() {
    let mut a = monde(2);
    let site = site(&mut a);
    tomber(&mut a, &[([-110.0, 200.0], 2)]);
    affecter(&mut a, &EQUIPE, site);
    app::avancer_de(&mut a, 20 * 60 * 3);
    let corps = a.world().resource::<Catalogue>().id_ressource("corps").unwrap();
    assert_eq!(a.world().resource::<Corps>().total(), 0);
    assert_eq!(depot(&mut a).unwrap().quantite(corps), 2.0, "au dépôt de l'incinérateur, pas brûlés");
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
    affecter(&mut a, &unites, site);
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
    let m = Monde::new(catalogue("incinerateur"), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::avancer_de(&mut a, 40);
    let site = site(&mut a);
    let mut q = a.world_mut().query::<&Construction>();
    assert_eq!(q.iter(a.world()).map(|c| c.commune).collect::<Vec<_>>(), [Some(CROZON)]);
    let poser = |a: &mut App, id: &str, x: f32| {
        let genre = a.world().resource::<Catalogue>().constructions().iter().position(|t| t.id == id).unwrap();
        let pos = Pos { tile: T, local: [x, 300.0] };
        let construction = genre as u16;
        let elements = vec![beta1_common::protocol::ElementPose { construction, pos, cap: 0, niveau: 0 }];
        let zone = beta1_common::protocol::ZonePose::de(&elements).unwrap();
        let consigne = Consigne::Construire { elements, zone, jeton: 0 };
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![], consigne });
        app::avancer_de(a, 2);
    };
    poser(&mut a, "incinerateur", -200.0);
    poser(&mut a, "incinerateur", 200.0);
    let mut q = a.world_mut().query::<&Construction>();
    let mut communes: Vec<_> = q.iter(a.world()).map(|c| c.commune).collect();
    communes.sort_unstable();
    assert_eq!(communes, [Some(CROZON), Some(ROSCANVEL)], "le second à Crozon refusé, celui de Roscanvel posé");
    // Des fosses communes, autant qu'on veut, même à côté d'un incinérateur.
    poser(&mut a, "fosse-commune", -200.0);
    poser(&mut a, "fosse-commune", -240.0);
    let mut q = a.world_mut().query::<&Construction>();
    assert_eq!(q.iter(a.world()).filter(|c| c.commune == Some(CROZON)).count(), 3);
    // L'équipe de l'incinérateur de Crozon laisse les corps de Roscanvel.
    approvisionner(&mut a, "bois", 1000.0);
    tomber(&mut a, &[([-100.0, 220.0], 2), ([60.0, 180.0], 3)]);
    affecter(&mut a, &EQUIPE, site);
    app::avancer_de(&mut a, 20 * 60 * 5);
    assert_eq!(a.world().resource::<Incineres>().0, 2);
    assert_eq!(a.world().resource::<Corps>().total(), 3, "ceux de Roscanvel restent");
}

#[test]
fn une_fosse_pleine_previent_et_ne_se_demonte_pas() {
    let mut a = monde_de(2, "fosse-commune");
    let site = site(&mut a);
    tomber(&mut a, &[([-110.0, 210.0], 3), ([-60.0, 140.0], 2)]);
    affecter(&mut a, &EQUIPE, site);
    app::avancer_de(&mut a, 20 * 60 * 8);
    // Trois places : les autres corps restent où ils sont, pas à son dépôt.
    let corps = a.world().resource::<Catalogue>().id_ressource("corps").unwrap();
    let d = depot(&mut a).unwrap();
    assert!(d.traites.is_some_and(|x| x.corps == 3 && x.plein()), "{:?}", d.traites);
    assert_eq!((au_sol(&a), d.quantite(corps)), (2, 0.0));
    assert_eq!(a.world().resource::<Incineres>().0, 0, "mis en terre, pas brûlés");
    assert_eq!(commun::alertes(&a), [(site, GenreAlerte::FossePleine)]);
    // On ne la rouvre pas ; libérées, ses équipes n'attendent plus rien d'elle.
    for (unites, consigne) in
        [(vec![], Consigne::Demonter { constructions: vec![site], annuler: false }), (EQUIPE.to_vec(), Consigne::Tenir)]
    {
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
    }
    app::avancer_de(&mut a, 40);
    let mut q = a.world_mut().query::<&Construction>();
    assert!(q.iter(a.world()).any(|c| c.numero == site && c.batie() && !c.demontage));
    assert_eq!(commun::alertes(&a), []);
}

#[test]
fn bruler_les_corps_pese_plus_que_les_enterrer() {
    let moral = |genre| {
        let mut a = monde_de(2, genre);
        let site = site(&mut a);
        approvisionner(&mut a, "bois", 1000.0);
        let mut q = a.world_mut().query::<&mut Sante>();
        q.iter_mut(a.world_mut()).for_each(|mut s| s.moral = 0.5);
        tomber(&mut a, &[([-60.0, 140.0], 3)]);
        affecter(&mut a, &EQUIPE[..1], site);
        app::avancer_de(&mut a, 20 * 60 * 3);
        let mut q = a.world_mut().query::<(&Unite, &Sante)>();
        let de = |n| q.iter(a.world()).find(|(u, _)| u.numero == n).unwrap().1.moral;
        [EQUIPE[0], EQUIPE[1]].map(de)
    };
    let (four, fosse) = (moral("incinerateur"), moral("fosse-commune"));
    // À peu près : l'autre perd son chef de vue le temps de ces allers et retours.
    assert!((four[1] - fosse[1]).abs() < 5e-4, "qui n'y travaille pas n'en sait rien : {four:?} {fosse:?}");
    assert!(four[0] < fosse[0] && fosse[0] < fosse[1], "{four:?} {fosse:?}");
}

/// La fumée d'un incinérateur en marche attire un zombie à 700 m, qui ne voit personne ; pas s'il
/// n'a rien à brûler, ni si le vent la pousse de l'autre côté.
#[test]
fn la_fumee_attire_les_zombies_selon_le_vent() {
    let attire = |corps: f32, vent: [i8; 2]| {
        let mut a = monde(2);
        commun::meteo(&mut a, MeteoLocale { vent, ..MeteoLocale::CALME });
        approvisionner(&mut a, "bois", 1000.0);
        approvisionner(&mut a, "corps", corps);
        let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
        let (local, e) = ([400.0, -300.0], a.world().resource::<TilesActives>().0[&T]);
        let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
        z.occupation[beta1_server::tiles::terrain::case(local).unwrap()] += 1;
        z.liste.push(Zombie::new(1000, genre, local, 0.0));
        app::avancer_de(&mut a, 60);
        let z = &a.world().get::<Zombies>(e).unwrap().liste[0];
        z.etat == Etat::Attire
    };
    assert!(attire(40.0, [0, 0]));
    assert!(!attire(0.0, [0, 0]), "éteint");
    assert!(!attire(40.0, [-40, 0]), "un vent d'est de 20 m/s");
}

#[test]
fn meme_hash_a_1_et_4_threads() {
    for genre in ["incinerateur", "fosse-commune"] {
        meme_hash(genre);
    }
}

/// Même hash à 1 et 4 threads, avec ce site.
fn meme_hash(genre: &str) {
    let hash = |threads| {
        let mut a = monde_de(threads, genre);
        let site = site(&mut a);
        approvisionner(&mut a, "bois", 1000.0);
        tomber(&mut a, &[([-130.0, 400.0], 6), ([-60.0, 140.0], 2)]);
        let mut unites = EQUIPE.to_vec();
        unites.push(CAMION);
        affecter(&mut a, &unites, site);
        app::avancer_de(&mut a, 20 * 60 * 2);
        // L'instantané garde les ordres, le site et le compteur : relu, il est le même.
        let depots: Vec<Depot> = commun::instantane(&mut a).etat.valeur("logistique.depots").unwrap();
        assert!(depots.iter().any(|d| d.traites.is_some()));
        (a.world().resource::<StateHash>().0, a.world().resource::<Incineres>().0)
    };
    assert_eq!(hash(1), hash(4));
}
