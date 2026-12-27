//! Colons (A-14, A-15) : des ports d'outre-mer au navire, du navire au logement, la mairie de leur commune, l'incendie, la chute d'une
//! colonie zombie par zombie ; les poches de survivants (A-10) ; déterminisme et reprise.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::catalogue::{Catalogue as Sans, Contenu, TypeLieu};
use beta1_common::geo::{Pos, TileId, ZONE_STRIDE};
use beta1_common::protocol::{Consigne, EtapeConvoi, EtatPoche, GenreAlerte, Hygiene, MeteoLocale};
use beta1_server::app::{self, Monde, ScenarioEnCours, Tick, secondes};
use beta1_server::batiments::{BatimentPerdu, BatimentsTile, FeuxBatiments};
use beta1_server::catalogue::Catalogue;
use beta1_server::colonisation::convois::ColonsABord;
use beta1_server::colons::{Cle, Colonies, Installes, Logement, Mairies, Recensement};
use beta1_server::commandement::Organigramme;
use beta1_server::corps::Corps;
use beta1_server::lieux::Lieux;
use beta1_server::logistique::{Depot, Ferme};
use beta1_server::meteo::Horloge;
use beta1_server::navires::{Navire, OrdreNavire};
use beta1_server::poches::Poches;
use beta1_server::refugies::Partis;
use beta1_server::ressenti::{COUVERTURE, VETEMENTS};
use beta1_server::sante::Sante;
use beta1_server::tiles::terrain::case;
use beta1_server::tiles::{Donnees, Publication, TilesActives};
use beta1_server::unites::{Mobile, OrdreJoueur, Unite};
use beta1_server::zombies::batiments::ZombiesDedans;
use beta1_server::zombies::{Zombie, Zombies};

/// Tile d'essai : un village au-dessus de la grève, la mer au sud.
const T: TileId = TileId { ix: 146, iy: 6837 };
const COMMUNE: u32 = 29_155;
/// Quatre maisons de 100 m² au sol et deux niveaux, à 40 m l'une de l'autre : cinq colons chacune.
const MAISONS: [commun::Maison; 4] = [
    (3, [[0.0, -300.0], [10.0, -290.0]], 60),
    (5, [[40.0, -300.0], [50.0, -290.0]], 60),
    (8, [[80.0, -300.0], [90.0, -290.0]], 60),
    (9, [[120.0, -300.0], [130.0, -290.0]], 60),
];
const PLACES: u32 = 5;
/// Colons du navire.
const A_BORD: u32 = 12;
/// La même côte en Guadeloupe, et ses réfugiés.
const REFUGE: TileId = TileId { ix: ZONE_STRIDE + 657, iy: 1793 };
const REFUGIES: u32 = 30;
/// Un ferry vide, à 1 km au sud de cette côte.
const OUTRE_MER: &str = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = []
[[scenario.refugies]]
zone = "UTM20"
nombre = 30
[[scenario.navires]]
zone = "UTM20"
x = 657500.0
y = 1791800.0
type = "ferry"
"#;

fn en(x: f32, y: f32) -> Pos {
    Pos { tile: T, local: [x, y] }
}

fn cle(maison: usize) -> Cle {
    (T, MAISONS[maison].0)
}

/// Devant la porte d'une maison.
fn porte(maison: usize) -> Pos {
    let (_, [[x, y], _], _) = MAISONS[maison];
    en(x + 5.0, y - 1.0)
}

/// Le mod `base`, et un scénario sans zombie : un ferry et ses colons, à 1 km au sud de la tile, et `plus`.
fn catalogue(plus: &str) -> Catalogue {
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
y = 6835800.0
type = "ferry"
colons = {A_BORD}
{plus}"#
    );
    commun::avec_scenario("essai-colons", &scenario)
}

/// La mairie de la commune : le contour des communes d'une vraie publication la donnerait. Et un port qui
/// s'utilise sans garnison : la sienne tirerait sur les zombies des essais.
fn placer(a: &mut App) {
    let sans_garnison = |t: &TypeLieu| TypeLieu {
        garnison: 0,
        unites: vec![],
        regiments: vec![],
        redemarrage: None,
        groupes: None,
        recettes: vec![],
        emploi: None,
        arrivages: None,
        ..t.clone()
    };
    let lieux = a.world().resource::<Catalogue>().lieux().iter().map(sans_garnison).collect();
    let types = Sans::new(Contenu { lieux, ..default() }).unwrap();
    a.insert_resource(Mairies([(COMMUNE, en(200.0, -300.0))].into()));
    a.insert_resource(Lieux::new(&types, carte(a)));
}

/// Les lieux de la publication.
fn carte(a: &App) -> beta1_common::lieux::Lieux {
    a.world().resource::<Donnees>().0.as_ref().unwrap().tous_les_lieux()
}

fn monde(threads: usize) -> App {
    monde_avec(threads, "")
}

/// Le même, `plus` ajouté au scénario.
fn monde_avec(threads: usize, plus: &str) -> App {
    monde_de(threads, catalogue(plus), &[T])
}

/// Le village, sur chacune de ces tiles, et son port.
fn monde_de(threads: usize, catalogue: Catalogue, tiles: &[TileId]) -> App {
    let d = commun::dossier();
    let paquets: Vec<&[TileId]> = tiles.chunks(1).collect();
    commun::publication_de(&d, &paquets, |t| commun::tile_village(t, &MAISONS, COMMUNE));
    let ports: Vec<_> = tiles.iter().map(|&tile| ("Port", Pos { tile, local: [0.0, -470.0] })).collect();
    commun::ecrire_lieux(&d, "ports", &ports);
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let mut a = app::app(Monde::new(catalogue, Some(p), "officiel").unwrap(), threads, false);
    placer(&mut a);
    app::avancer_de(&mut a, 40);
    a
}

fn tick(a: &App) -> u64 {
    a.world().resource::<Tick>().0
}

/// Colons présents, en route, mordus.
fn effectifs(a: &App) -> [u64; 3] {
    a.world().resource::<Colonies>().effectifs()
}

fn presents(a: &App, maison: usize) -> u32 {
    a.world().resource::<Colonies>().presents(cle(maison))
}

fn navire(a: &mut App) -> (u32, ColonsABord) {
    let mut q = a.world_mut().query::<(&Navire, &ColonsABord)>();
    q.single(a.world()).map(|(n, x)| (n.numero, *x)).unwrap()
}

/// `nombre` colons s'installent tout de suite dans une maison.
fn installer(a: &mut App, maison: usize, nombre: u32) {
    envoyer(a, maison, nombre, 1);
}

/// `nombre` colons partent pour une maison, où ils seront dans `duree` ticks.
fn envoyer(a: &mut App, maison: usize, nombre: u32, duree: u64) {
    let logement = Logement { cle: cle(maison), porte: porte(maison).local, commune: COMMUNE, places: PLACES };
    let depuis = tick(a);
    a.world_mut().write_message(Installes { logement, nombre, depuis, arrivee: depuis + duree });
}

/// `n` zombies devant la porte d'une maison.
fn zombies_devant(a: &mut App, maison: usize, n: u32) {
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for k in 0..n {
        let local = porte(maison).offset([0.1 * k as f32, -0.2]).local;
        z.occupation[case(local).unwrap()] += 1;
        z.liste.push(Zombie::new(90_000 + k, genre, local, 0.0));
    }
}

/// Zombies de la tile, dehors et dans ses bâtiments.
fn zombies(a: &mut App) -> u64 {
    let mut q = a.world_mut().query::<&Zombies>();
    let dehors: u32 = q.iter(a.world()).map(Zombies::total).sum();
    let dedans: usize = a.world().resource::<ZombiesDedans>().0.values().map(Vec::len).sum();
    u64::from(dehors) + dedans as u64
}

/// Le navire reçoit cet ordre.
fn ordonner(a: &mut App, consigne: Consigne) {
    let (n, _) = navire(a);
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
}

/// Réfugiés qui restent en Guadeloupe.
fn refugies(a: &App) -> u32 {
    let w = a.world();
    w.resource::<Partis>().restants(w.resource::<ScenarioEnCours>().0.as_ref())[usize::from(REFUGE.zone())]
}

/// Avance seconde par seconde jusqu'à `f`, `max` secondes au plus.
fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, secondes(1));
    }
    panic!("{quoi} : jamais en {max} s, {:?}, à bord {:?}", effectifs(a), navire(a).1);
}

/// Un seul ordre : le navire rejoint le port, débarque ses colons à son débit, et chacun marche jusqu'à un
/// logement libre, le plus près du point d'abord. Personne ne se perd en route.
#[test]
fn du_navire_au_logement() {
    let mut a = monde(1);
    let (n, x) = navire(&mut a);
    assert_eq!((x.nombre, x.convoi), (A_BORD, None));
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::Installer { zone: porte(1) },
    });
    let total = |a: &mut App| effectifs(a).iter().sum::<u64>() + u64::from(navire(a).1.nombre);
    jusqu_a(&mut a, 600, "débarqués", |a| {
        assert_eq!(total(a), u64::from(A_BORD));
        navire(a).1.nombre == 0
    });
    assert_eq!(navire(&mut a).1.convoi, None, "l'ordre est fini");
    jusqu_a(&mut a, 600, "installés", |a| {
        assert_eq!(total(a), u64::from(A_BORD));
        effectifs(a) == [u64::from(A_BORD), 0, 0]
    });
    // La maison du point, puis ses deux voisines ; la plus loin reste vide.
    assert_eq!(presents(&a, 1), PLACES);
    assert_eq!(presents(&a, 0) + presents(&a, 2), A_BORD - PLACES);
    assert!(presents(&a, 0) <= PLACES && presents(&a, 2) <= PLACES);
    assert_eq!(presents(&a, 3), 0);
}

/// Un ferry vide à qui l'on dit d'installer va d'abord au port d'outre-mer, y embarque des réfugiés jusqu'au dernier,
/// puis part pour la métropole. Personne ne se perd en route.
#[test]
fn un_ferry_vide_va_chercher_ses_colons() {
    let mut a = monde_de(1, commun::avec_scenario("essai-refugies", OUTRE_MER), &[T, REFUGE]);
    assert_eq!((navire(&mut a).1, refugies(&a)), (ColonsABord { nombre: 0, convoi: None }, REFUGIES));
    ordonner(&mut a, Consigne::Installer { zone: porte(1) });
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(navire(&mut a).1.convoi.map(|c| c.etape), Some(EtapeConvoi::VersRefuge));
    jusqu_a(&mut a, 900, "embarqués", |a| {
        let x = navire(a).1;
        assert_eq!(refugies(a) + x.nombre, REFUGIES);
        x.convoi.is_some_and(|c| c.chercher.is_none())
    });
    assert_eq!(navire(&mut a).1.nombre, REFUGIES, "jusqu'au dernier");
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(navire(&mut a).1.convoi.map(|c| c.etape), Some(EtapeConvoi::VersPort));
    let mut q = a.world_mut().query::<&OrdreNavire>();
    let ordre = *q.single(a.world()).unwrap();
    assert!(matches!(ordre, OrdreNavire::Rejoindre { but } if but.tile.zone() == T.zone()), "{ordre:?}");
}

/// Vide, il fait la navette : ses colons installés, il repart en chercher, là où on le lui dit ensuite ; plus un réfugié,
/// il attend.
#[test]
fn un_ferry_vide_fait_la_navette() {
    let scenario = OUTRE_MER.replace("nombre = 30", "nombre = 12");
    let mut a = monde_de(1, commun::avec_scenario("essai-navette", &scenario), &[REFUGE]);
    let ici = |maison: usize| Pos { tile: REFUGE, ..porte(maison) };
    ordonner(&mut a, Consigne::Installer { zone: ici(1) });
    jusqu_a(&mut a, 1800, "installés", |a| effectifs(a) == [12, 0, 0]);
    app::avancer_de(&mut a, secondes(2));
    let en_navette = |a: &mut App, zone: Pos| {
        let ColonsABord { nombre, convoi } = navire(a).1;
        let c = convoi.unwrap();
        assert_eq!((nombre, refugies(a), c.navette, c.etape), (0, 0, true, EtapeConvoi::Attend));
        assert_eq!((c.chercher, c.installer), (Some(ici(1)), Some(zone)));
    };
    en_navette(&mut a, ici(1));
    ordonner(&mut a, Consigne::Installer { zone: ici(3) });
    app::avancer_de(&mut a, secondes(2));
    en_navette(&mut a, ici(3));
    ordonner(&mut a, Consigne::Tenir);
    app::avancer_de(&mut a, secondes(1));
    assert_eq!(navire(&mut a).1.convoi, None);
}

/// Envoyé seulement en chercher, il les garde à bord ; plus un réfugié, il fait avec ceux qu'il a. Même hash à 1 et 16
/// threads, et après la reprise d'un instantané pris pendant l'embarquement.
#[test]
fn l_embarquement_se_reprend() {
    let catalogue = || commun::avec_scenario("essai-refugies", OUTRE_MER);
    let vivre = |threads| {
        let mut a = monde_de(threads, catalogue(), &[T, REFUGE]);
        commun::hacher_a_chaque_tick(&mut a);
        ordonner(&mut a, Consigne::ChercherColons { zone: Pos { tile: REFUGE, local: [0.0; 2] } });
        jusqu_a(&mut a, 600, "à bord", |a| navire(a).1.nombre > 0);
        a
    };
    let (mut a, b) = (vivre(1), vivre(16));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    assert!(refugies(&a) > 0, "il embarque encore");
    let mut m = Monde::new(catalogue(), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    placer(&mut c);
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(20));
    jusqu_a(&mut c, 900, "embarqués", |a| navire(a).1.convoi.is_none());
    assert_eq!((navire(&mut c).1.nombre, refugies(&c)), (REFUGIES, 0));
    ordonner(&mut c, Consigne::ChercherColons { zone: Pos { tile: REFUGE, local: [0.0; 2] } });
    app::avancer_de(&mut c, secondes(2));
    assert_eq!(navire(&mut c).1, ColonsABord { nombre: REFUGIES, convoi: None });
}

/// Un port n'est repris que tenu par la brigade portuaire, que des sapeurs ne remplacent pas.
#[test]
fn le_navire_attend_la_brigade_portuaire() {
    let port = |regiment: &str| {
        let membres = ["sapeur"; 10];
        let groupe = format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837050.0\nmembres = {membres:?}\nregiment = \"{regiment}\"\n"
        );
        let mut a = monde_avec(1, &groupe);
        let lieux = Lieux::new(a.world().resource::<Catalogue>(), carte(&a));
        a.insert_resource(lieux);
        app::avancer_de(&mut a, secondes(1));
        let (n, _) = navire(&mut a);
        let consigne = Consigne::Installer { zone: porte(1) };
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
        app::avancer_de(&mut a, secondes(3));
        navire(&mut a).1.convoi.unwrap().port
    };
    assert_eq!(port("rg-6"), None);
    assert_eq!(port("gtm-519"), Some(0));
}

/// Un port où il y a des zombies n'est pas repris : le navire attend, et part dès qu'ils n'y sont plus.
#[test]
fn le_navire_attend_un_port_repris() {
    let mut a = monde(1);
    zombies_devant(&mut a, 0, 1);
    let (n, _) = navire(&mut a);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::Installer { zone: porte(1) },
    });
    app::avancer_de(&mut a, secondes(10));
    let x = navire(&mut a).1;
    assert!(x.nombre == A_BORD && x.convoi.is_some_and(|c| c.port.is_none()), "{x:?}");
    let attend = (n, GenreAlerte::ColonsEnAttente);
    assert!(commun::alertes(&a).contains(&attend), "le joueur le sait");
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    z.liste.clear();
    z.occupation.fill(0);
    app::avancer_de(&mut a, secondes(3));
    let x = navire(&mut a).1;
    assert!(x.convoi.is_some_and(|c| c.port.is_some()), "{x:?}");
    assert!(!commun::alertes(&a).contains(&attend));
}

/// Trente heures sans rien : la mairie qui a des vivres et de l'eau nourrit les colons de sa commune, et
/// reste reprise sans personne pour la garder ; sans stock, l'alerte est donnée.
#[test]
fn la_mairie_nourrit_sa_commune() {
    for approvisionnee in [true, false] {
        let mut a = monde(1);
        let id = |a: &App, nom: &str| a.world().resource::<Catalogue>().id_ressource(nom).unwrap();
        let vivres = id(&a, "vivres-frais-et-en-vrac");
        let mut stocks = vec![(vivres, 100.0), (id(&a, "eau-potable"), 100.0)];
        stocks.sort_unstable_by_key(|s| s.0);
        if approvisionnee {
            let d = Depot::fixe(1, en(200.0, -300.0), 100.0, stocks);
            a.world_mut().spawn((Depot { mairie: true, ..d }, Ferme));
        }
        installer(&mut a, 0, 4);
        installer(&mut a, 1, 3);
        app::avancer_de(&mut a, secondes(2));
        assert_eq!(effectifs(&a), [7, 0, 0]);
        a.world_mut().resource_mut::<Tick>().0 += secondes(30 * 3600);
        app::avancer_de(&mut a, secondes(12));
        let c = a.world().resource::<Colonies>();
        let pire = c.colons().map(|(_, x)| x.faim.max(x.soif)).fold(0.0, f32::max);
        let affamees: Vec<u32> = c.penuries(tick(&a)).map(|(commune, _)| commune).collect();
        let alerte = commun::alertes(&a).contains(&(COMMUNE, GenreAlerte::ColonieAffamee));
        if approvisionnee {
            assert!(pire < 0.01, "{pire}");
            assert!(affamees.is_empty() && !alerte);
            let mut q = a.world_mut().query_filtered::<&Depot, Without<Ferme>>();
            let d = q.single(a.world()).unwrap();
            // Un repas de 2 kg chacun.
            assert!((d.quantite(vivres) - 86.0).abs() < 0.01, "{}", d.quantite(vivres));
        } else {
            assert!(pire > 0.9, "{pire}");
            assert!(affamees == [COMMUNE] && alerte);
        }
    }
}

/// Sans eau potable à la mairie, qui a grand soif boit l'autre, et la vue contrôle dit pourquoi on tombe malade ; dès
/// qu'il y a de l'eau potable, plus personne ne touche à l'autre.
#[test]
fn faute_d_eau_potable_on_boit_de_l_autre() {
    let mut a = monde(1);
    let id = |a: &App, nom: &str| a.world().resource::<Catalogue>().id_ressource(nom).unwrap();
    let (potable, douteuse) = (id(&a, "eau-potable"), id(&a, "eau-non-potable"));
    let d = Depot::fixe(1, en(200.0, -300.0), 100.0, vec![(douteuse, 100.0)]);
    a.world_mut().spawn((Depot { mairie: true, ..d }, Ferme));
    installer(&mut a, 0, 4);
    installer(&mut a, 1, 3);
    app::avancer_de(&mut a, secondes(2));
    // Trente heures, puis de quoi examiner chacun deux fois, et les recenser.
    let boire = |a: &mut App| {
        a.world_mut().resource_mut::<Tick>().0 += secondes(30 * 3600);
        app::avancer_de(a, secondes(32));
        let soif = a.world().resource::<Colonies>().colons().map(|(_, x)| x.soif).fold(0.0, f32::max);
        assert!(soif < 0.01, "{soif}");
        let r = a.world().resource::<Recensement>().clone();
        assert_eq!(r.eaux_usees[&T].values().sum::<u32>(), r.communes[&COMMUNE].colons, "personne n'a l'eau courante");
        let mut q = a.world_mut().query::<&Depot>();
        (r.communes[&COMMUNE].hygiene, q.single(a.world()).unwrap().quantite(douteuse))
    };
    let (hygiene, reste) = boire(&mut a);
    assert_eq!(hygiene, Hygiene { eaux_usees: true, eau_douteuse: true, entasses: false });
    assert!(reste < 100.0 - 2.0 * 4.0, "deux litres chacun : {reste}");
    let mut q = a.world_mut().query::<&mut Depot>();
    q.single_mut(a.world_mut()).unwrap().ajouter(potable, 100.0);
    assert_eq!(boire(&mut a), (Hygiene { eaux_usees: true, ..Hygiene::default() }, reste));
}

/// Par grand froid, la mairie habille chacun une fois et chauffe les logements ; il manque des vêtements : les premiers
/// servis en ont, les autres se contentent d'une couverture.
#[test]
fn par_grand_froid_la_mairie_habille_et_chauffe() {
    let mut a = monde(1);
    commun::meteo(&mut a, MeteoLocale { temperature: -10, ..MeteoLocale::CALME });
    let ids = ["bois", "couvertures", "vetements-chauds"].map(|nom| {
        let c = a.world().resource::<Catalogue>();
        c.id_ressource(nom).unwrap()
    });
    let mut stocks: Vec<_> = ids.into_iter().zip([100.0, 10.0, 2.0]).collect();
    stocks.sort_unstable_by_key(|s| s.0);
    let d = Depot::fixe(1, en(200.0, -300.0), 100.0, stocks);
    a.world_mut().spawn((Depot { mairie: true, ..d }, Ferme));
    installer(&mut a, 0, 4);
    // De quoi examiner chacun deux fois.
    app::avancer_de(&mut a, secondes(22));
    let equipes = |bit: u8| a.world().resource::<Colonies>().colons().filter(|(_, x)| x.equipement & bit != 0).count();
    assert_eq!((equipes(VETEMENTS), equipes(COUVERTURE)), (2, 4));
    let mut q = a.world_mut().query::<&Depot>();
    let d = q.single(a.world()).unwrap();
    // Une heure de feu pour quatre, un kilo chacun.
    assert_eq!(ids.map(|r| d.quantite(r)), [96.0, 6.0, 0.0]);
}

/// Leur logement s'effondre pendant qu'ils sont en route : ils vont chez les voisins ; sans voisin, ils meurent dehors.
#[test]
fn un_logement_perdu_en_route() {
    for voisins in [2, 0] {
        let mut a = monde(1);
        if voisins > 0 {
            installer(&mut a, 0, voisins);
        }
        envoyer(&mut a, 1, 3, secondes(5));
        app::avancer_de(&mut a, 2);
        assert_eq!(effectifs(&a), [u64::from(voisins), 3, 0]);
        let centre = porte(1).offset([0.0, 6.0]);
        a.world_mut().write_message(BatimentPerdu { tile: T, batiment: cle(1).1, centre, rayon: 7.0, effondre: true });
        app::avancer_de(&mut a, secondes(5) + 2);
        let (loges, morts) = if voisins > 0 { (5, 0) } else { (0, 3) };
        assert_eq!(effectifs(&a), [loges, 0, 0]);
        assert_eq!([0, 1].map(|m| u64::from(presents(&a, m))), [loges, 0]);
        assert_eq!(a.world().resource::<Corps>().alentour(porte(1), 5.0), morts);
    }
}

/// Des colons serrés dans une maison passent dans la voisine dès qu'elle a de la place.
#[test]
fn les_colons_de_trop_se_desserrent() {
    let mut a = monde(1);
    installer(&mut a, 0, PLACES + 2);
    app::avancer_de(&mut a, 2);
    assert_eq!([0, 1].map(|m| presents(&a, m)), [PLACES + 2, 0]);
    assert_eq!(
        a.world().resource::<Colonies>().serres().map(|(cle, f)| (cle, f.surnombre())).last(),
        Some((cle(0), 2))
    );
    jusqu_a(&mut a, 90, "desserrés", |a| presents(a, 0) == PLACES);
    assert_eq!([0, 1, 2, 3].map(|m| presents(&a, m)), [PLACES, 2, 0, 0]);
    assert_eq!(a.world().resource::<Colonies>().serres().count(), 0);
}

/// Un seul zombie entre dans une maison : la colonie tombe maison par maison, sans que personne ne
/// disparaisse ni n'apparaisse.
#[test]
fn une_colonie_tombe_zombie_par_zombie() {
    let mut a = monde(1);
    installer(&mut a, 0, 5);
    installer(&mut a, 1, 4);
    app::avancer_de(&mut a, 2);
    zombies_devant(&mut a, 0, 1);
    let mut menacee = false;
    jusqu_a(&mut a, 900, "tous zombifiés", |a| {
        let [presents, en_route, mordus] = effectifs(a);
        assert_eq!(presents + en_route + mordus + zombies(a), 10);
        menacee |= commun::alertes(a).contains(&(COMMUNE, GenreAlerte::ColonieMenacee));
        presents + mordus == 0
    });
    assert!(menacee, "la commune est signalée");
    assert_eq!(zombies(&mut a), 10);
}

/// Le feu, tel que le connaît le serveur : toutes les maisons, en maçonnerie.
fn connues_du_feu(a: &mut App) {
    let centres = MAISONS.iter().map(|(_, [[x, y], _], _)| [x + 5.0, y + 5.0]).collect();
    let ids = MAISONS.iter().map(|m| m.0).collect();
    let b = BatimentsTile::new(ids, centres, vec![7.0; MAISONS.len()], vec![2; MAISONS.len()]);
    a.world_mut().resource_mut::<FeuxBatiments>().tiles.insert(T, Arc::new(b));
}

/// Une maison qui brûle est évacuée vers les logements libres voisins ; un bâtiment perdu emporte ceux
/// qui y sont.
#[test]
fn incendie_puis_effondrement() {
    let mut a = monde(1);
    installer(&mut a, 0, 5);
    installer(&mut a, 1, 3);
    app::avancer_de(&mut a, secondes(1));
    connues_du_feu(&mut a);
    let t = tick(&a);
    a.world_mut().resource_mut::<FeuxBatiments>().programmer(t + 1, T, 0, false);
    app::avancer_de(&mut a, secondes(5));
    assert_eq!(a.world().resource::<FeuxBatiments>().en_feu, 1);
    // Deux places chez les voisins, le reste dans la maison suivante.
    assert_eq!([0, 1, 2, 3].map(|m| presents(&a, m)), [0, 5, 3, 0]);
    let centre = porte(1).offset([0.0, 6.0]);
    a.world_mut().write_message(BatimentPerdu { tile: T, batiment: cle(1).1, centre, rayon: 7.0, effondre: true });
    app::avancer_de(&mut a, 2);
    assert_eq!([0, 1, 2, 3].map(|m| presents(&a, m)), [0, 0, 3, 0]);
    assert_eq!(a.world().resource::<Corps>().alentour(porte(1), 5.0), 5);
}

/// Tout est plein alentour : ceux d'une maison en feu se serrent chez les voisins.
#[test]
fn un_incendie_entasse_les_voisins() {
    let mut a = monde(1);
    for maison in 0..4 {
        installer(&mut a, maison, PLACES);
    }
    app::avancer_de(&mut a, secondes(1));
    connues_du_feu(&mut a);
    let t = tick(&a);
    a.world_mut().resource_mut::<FeuxBatiments>().programmer(t + 1, T, 0, false);
    app::avancer_de(&mut a, secondes(5));
    // Trois par place au plus : la plus proche les prend tous.
    assert_eq!([0, 1, 2, 3].map(|m| presents(&a, m)), [0, 2 * PLACES, PLACES, PLACES]);
}

/// Une poche de `n` survivants dans la troisième maison, avec 100 L d'eau et `vivres` kg de vivres.
fn poche(n: u32, vivres: f32) -> String {
    let (x, y) = (146_585.0, 6_837_205.0);
    format!(
        "[[scenario.poches]]\nzone = \"LAMB93\"\nx = {x:?}\ny = {y:?}\nnom = \"Le fort\"\nbatiment = {}\n\
         survivants = {n}\nstocks = {{ \"vivres-frais-et-en-vrac\" = {vivres:?}, \"eau-potable\" = 100.0 }}\n",
        MAISONS[2].0
    )
}

fn etat_de_la_poche(a: &App) -> (EtatPoche, u16) {
    let p = &a.world().resource::<Poches>().liste[0];
    (p.etat, p.survivants)
}

/// Des soldats à la porte d'un lieu sans zombie : les survivants deviennent des colons de leur maison, et ce
/// qu'ils n'ont pas mangé est laissé devant.
#[test]
fn une_poche_secourue() {
    let soldats = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146585.0\ny = 6837190.0\nmembres = [\"fusilier\"]\n";
    let mut a = monde_avec(1, &format!("{}{soldats}", poche(4, 50.0)));
    app::avancer_de(&mut a, secondes(3));
    assert_eq!(etat_de_la_poche(&a), (EtatPoche::Secourue, 4));
    assert_eq!(presents(&a, 2), 4);
    let vivres = a.world().resource::<Catalogue>().id_ressource("vivres-frais-et-en-vrac").unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    let d = q.iter(a.world()).find(|d| d.sol).unwrap();
    assert!(d.pos.distance(porte(2)) < 5.0 && (d.quantite(vivres) - 50.0).abs() < 0.1, "{d:?}");
    assert!(!commun::alertes(&a).contains(&(0, GenreAlerte::PocheABout)));
}

/// Personne ne vient : l'alerte est donnée, puis, à bout de stock, ils sortent ; le bâtiment perdu, il n'y a
/// plus de poche.
#[test]
fn une_poche_a_bout_de_stock() {
    // 20 g de vivres à quatre : 214 s à 0,084 kg par heure et par personne.
    let mut a = monde_avec(1, &poche(4, 0.02));
    app::avancer_de(&mut a, secondes(3));
    assert_eq!(etat_de_la_poche(&a), (EtatPoche::Tient, 4));
    assert_eq!(effectifs(&a), [0, 0, 0], "personne n'est simulé tant que la porte est close");
    assert!(commun::alertes(&a).contains(&(0, GenreAlerte::PocheABout)));
    let jusqu_au = a.world().resource::<Poches>().liste[0].jusqu_au;
    assert!((secondes(210)..secondes(220)).contains(&jusqu_au), "{jusqu_au}");
    jusqu_a(&mut a, 220, "sortie", |a| etat_de_la_poche(a).0 == EtatPoche::Sortie);
    assert!(tick(&a) >= jusqu_au);
    app::avancer_de(&mut a, secondes(2));
    assert_eq!((presents(&a, 2), etat_de_la_poche(&a).1), (4, 4));
    assert!(!commun::alertes(&a).contains(&(0, GenreAlerte::PocheABout)));
    let centre = porte(2).offset([0.0, 6.0]);
    a.world_mut().write_message(BatimentPerdu { tile: T, batiment: cle(2).1, centre, rayon: 7.0, effondre: true });
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(etat_de_la_poche(&a), (EtatPoche::Perdue, 0));
}

/// Un ordre : l'équipe `formation` se lève autour de `zone`.
fn mobiliser(a: &mut App, formation: &str, zone: Pos) {
    let modele = a.world().resource::<Catalogue>().id_formation(formation).unwrap().0;
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![],
        consigne: Consigne::Mobiliser { zone, modele },
    });
}

/// Unités au sol : leur place, leur santé, leur formation.
fn levees(a: &mut App) -> Vec<(Pos, Sante, u32)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Sante)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, m, s)| (u.numero, (m.pos, *s, u.formation))).collect();
    v.sort_unstable_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

/// Dix colons sur quatorze deviennent des ouvriers, les plus proches d'abord : chacun sort devant chez lui
/// avec sa faim et sa soif, et l'équipe se rassemble au point.
#[test]
fn des_colons_deviennent_ouvriers() {
    let mut a = monde(1);
    for (maison, n) in [(0, 5), (1, 4), (2, 5)] {
        installer(&mut a, maison, n);
    }
    app::avancer_de(&mut a, 2);
    // Une heure de vie : la faim et la soif se voient.
    a.world_mut().resource_mut::<Tick>().0 += secondes(3600);
    app::avancer_de(&mut a, secondes(12));
    let zone = en(0.0, -340.0);
    let formations = a.world().resource::<Organigramme>().formations.len();
    mobiliser(&mut a, "equipe-genie-civil", zone);
    app::avancer_de(&mut a, 1);
    assert_eq!([0, 1, 2].map(|m| presents(&a, m)), [0, 0, 4], "les plus proches du point");
    // En une heure sans personne, la tile s'est endormie : ils sortent dès qu'elle est en service.
    jusqu_a(&mut a, 3, "personne ne se perd entre le logement et la rue", |a| levees(a).len() == 10);
    let equipe = levees(&mut a);
    assert!(equipe.iter().all(|x| x.2 == equipe[0].2), "une seule formation");
    assert_eq!(a.world().resource::<Organigramme>().formations.len(), formations + 1);
    for (m, n) in [(0, 5), (1, 4), (2, 1)] {
        let sortis = equipe.iter().filter(|x| x.0.distance(porte(m)) < 15.0).count();
        assert_eq!(sortis, n, "devant la maison {m}");
    }
    assert!(equipe.iter().all(|(_, s, _)| s.soif > 0.0 && s.faim > 0.0), "leur vie d'avant");
    app::avancer_de(&mut a, secondes(150));
    let places = levees(&mut a);
    assert!(places.iter().all(|x| x.0.distance(zone) < 30.0), "au point : {places:?}");
}

/// Pas assez de colons, ou une formation de soldats : personne ne sort.
#[test]
fn une_formation_se_leve_entiere_ou_pas_du_tout() {
    let mut a = monde(1);
    installer(&mut a, 0, 5);
    installer(&mut a, 1, 4);
    app::avancer_de(&mut a, 2);
    mobiliser(&mut a, "equipe-genie-civil", porte(0));
    mobiliser(&mut a, "groupe-de-combat", porte(0));
    app::avancer_de(&mut a, 2);
    assert_eq!((effectifs(&a), levees(&mut a).len()), ([9, 0, 0], 0));
}

/// Une colonie vit dans une tile sûre, que personne ne simule (A-14) : la tile se met en service, et les
/// recrues sortent ; d'ici là, elles ne sont plus dans leur logement.
#[test]
fn une_tile_endormie_se_reveille_pour_ses_recrues() {
    let mut a = monde(1);
    installer(&mut a, 0, 5);
    installer(&mut a, 1, 5);
    let active = |a: &App| a.world().resource::<TilesActives>().0.contains_key(&T);
    let endormie = (0..120).any(|_| {
        app::avancer_de(&mut a, secondes(1));
        !active(&a)
    });
    assert!(endormie, "sans personne, la tile s'endort");
    assert_eq!(effectifs(&a), [10, 0, 0]);
    mobiliser(&mut a, "equipe-genie-civil", porte(0));
    app::avancer_de(&mut a, 1);
    assert_eq!((effectifs(&a), levees(&mut a).len(), active(&a)), ([0, 0, 0], 0, false));
    app::avancer_de(&mut a, secondes(2));
    assert_eq!((levees(&mut a).len(), active(&a)), (10, true));
}

/// Un colon mobilisé garde ce qu'il est, même hash à 1 et 16 threads, et après la reprise d'un instantané
/// pris pendant le rassemblement.
#[test]
fn la_mobilisation_se_reprend() {
    let vivre = |threads| {
        let mut a = monde(threads);
        commun::hacher_a_chaque_tick(&mut a);
        for maison in 0..3 {
            installer(&mut a, maison, 5);
        }
        app::avancer_de(&mut a, 2);
        mobiliser(&mut a, "groupe-milice", en(20.0, -340.0));
        app::avancer_de(&mut a, 5);
        a
    };
    let (mut a, b) = (vivre(1), vivre(16));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let mut m = Monde::new(catalogue(""), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    placer(&mut c);
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(20));
    assert_eq!((levees(&mut a).len(), levees(&mut c).len()), (10, 10));
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris en pleine chute.
#[test]
fn meme_hash_et_reprise() {
    let vivre = |threads| {
        // Une poche dans la troisième maison, qui sort après la reprise.
        let mut a = monde_avec(threads, &poche(4, 0.002));
        commun::hacher_a_chaque_tick(&mut a);
        installer(&mut a, 0, 5);
        installer(&mut a, 3, 4);
        let (n, _) = navire(&mut a);
        let consigne = Consigne::Installer { zone: porte(1) };
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
        app::avancer_de(&mut a, 2);
        zombies_devant(&mut a, 0, 3);
        app::avancer_de(&mut a, secondes(18));
        a
    };
    let (mut a, b) = (vivre(1), vivre(16));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let [presents, _, mordus] = effectifs(&a);
    assert!(presents > 0 && presents + mordus < 9, "en pleine chute : {presents} et {mordus}");
    let mut m = Monde::new(catalogue(&poche(4, 0.002)), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 2, false);
    app::verifier(&mut c).unwrap();
    placer(&mut c);
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(30));
}
