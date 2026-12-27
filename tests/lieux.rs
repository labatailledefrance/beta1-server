//! Garnisons des lieux (LOCATIONS, règles communes) : les stocks d'un lieu s'ouvrent avec sa garnison et se
//! ferment sans elle ; qui compte, qui ne compte pas ; l'hôpital et ses soignants ; déterminisme et reprise.

mod commun;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::lieux::Lieux;
use beta1_server::logistique::{Depot, Ferme};
use beta1_server::meteo::Horloge;
use beta1_server::sante::{Blesse, Blessure, Sante};
use beta1_server::tiles::Donnees;
use beta1_server::unites::{Garnisons, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };

/// Le lieu, au milieu de la tile d'essai.
const LIEU: Pos = Pos { tile: T, local: [0.0, 0.0] };

/// Un groupe par type d'unité de `membres`, de ce régiment s'il en a un, au lieu.
fn catalogue(membres: &[(&str, usize, Option<&str>)], gazole: bool) -> Catalogue {
    let groupes: String = membres
        .iter()
        .enumerate()
        .map(|(k, &(genre, n, regiment))| {
            let regiment = regiment.map(|r| format!("regiment = \"{r}\"\n")).unwrap_or_default();
            let x = 146_440.0 + 40.0 * k as f64;
            let membres = vec![genre; n];
            format!(
                "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837500.0\nmembres = {membres:?}\n{regiment}"
            )
        })
        .collect();
    scenario(&groupes, gazole)
}

/// Un scénario qui pose `objets`, et des stocks dans les raffineries et les hôpitaux, avec du `gazole` ou non dans
/// ceux-ci.
fn scenario(objets: &str, gazole: bool) -> Catalogue {
    let gazole = if gazole { ", \"gazole-routier\" = 100.0" } else { "" };
    commun::avec_scenario(
        "essai-lieux",
        &format!(
            r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
{objets}
[[scenario.stocks_lieux]]
categorie = "raffineries"
rayon = 300.0
stocks = {{ "gazole-routier" = 1000.0 }}
[[scenario.stocks_lieux]]
categorie = "hopitaux"
rayon = 100.0
stocks = {{ "eau-potable" = 500.0, "medicaments" = 100.0, "materiel-medical" = 100.0, "sang-et-produits-sanguins" = 50.0{gazole} }}
"#
        ),
    )
}

/// Le lieu est de cette catégorie, gardé par ces unités.
fn monde(categorie: &str, membres: &[(&str, usize, Option<&str>)], threads: usize) -> App {
    monde_de(categorie, catalogue(membres, true), threads)
}

fn monde_de(categorie: &str, catalogue: Catalogue, threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T]]);
    commun::ecrire_lieux(&publication.racine, categorie, &[("Lieu d'essai", LIEU)]);
    let mut a = app::app(Monde::new(catalogue, Some(publication), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, secondes(3));
    a
}

/// Gardes du lieu, et son dépôt ouvert ou non.
fn etat(a: &mut App) -> (u16, bool) {
    let gardes = a.world().resource::<Garnisons>().nombres.get(&0).copied().unwrap_or(0);
    let mut q = a.world_mut().query::<(&Depot, Has<Ferme>)>();
    (gardes, !q.iter(a.world()).find(|(d, _)| d.lieu == Some(0)).unwrap().1)
}

/// Numéros des unités de ce type, croissants.
fn du_genre(a: &mut App, id: &str) -> Vec<u32> {
    let genre = a.world().resource::<Catalogue>().id_unite(id).unwrap();
    let mut q = a.world_mut().query::<&Unite>();
    let mut v: Vec<u32> = q.iter(a.world()).filter(|u| u.genre == genre).map(|u| u.numero).collect();
    v.sort_unstable();
    v
}

/// Dix personnes du génie ouvrent les stocks ; une de moins, et ils se ferment aussitôt.
#[test]
fn les_stocks_s_ouvrent_avec_la_garnison_et_se_ferment_sans_elle() {
    let mut a = monde("raffineries", &[("sapeur", 6, None), ("ouvrier", 4, None)], 2);
    assert_eq!(etat(&mut a), (10, true), "militaires et civils comptent ensemble");
    let version = a.world().resource::<Garnisons>().version;
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(a.world().resource::<Garnisons>().version, version, "rien de changé, rien à envoyer");
    let blesse = du_genre(&mut a, "sapeur")[0];
    a.world_mut().write_message(Blesse { unite: blesse, grave: true });
    app::avancer_de(&mut a, secondes(3));
    assert_eq!(etat(&mut a), (9, false), "un blessé grave ne garde rien");
}

/// Un lieu du scénario se tient et a ses stocks comme ceux de la publication, et compte dans leurs rangs.
#[test]
fn un_lieu_du_scenario_sert_comme_les_autres() {
    let pose = r#"[[scenario.lieux]]
categorie = "raffineries"
zone = "LAMB93"
x = 146500.0
y = 6837300.0
nom = "Dépôt ajouté""#;
    let mut a = monde_de("raffineries", scenario(pose, true), 1);
    let l = a.world().resource::<Lieux>();
    let au_rang = |rang| l.indice(commun::indice("raffineries"), rang).map(|k| (l.nom(k), l.exigee(k)));
    assert_eq!([0, 1, 2].map(au_rang), [Some(("Dépôt ajouté", 10)), Some(("Lieu d'essai", 10)), None]);
    let mut q = a.world_mut().query::<&Depot>();
    assert_eq!(q.iter(a.world()).filter(|d| d.lieu.is_some()).count(), 2);
}

/// Des fantassins, un véhicule du génie et la brigade portuaire ne tiennent pas une raffinerie.
#[test]
fn seul_le_genie_compte_et_la_brigade_portuaire_ne_tient_que_les_ports() {
    let brigade = Some("gtm-519");
    let mut a = monde("raffineries", &[("fusilier", 12, None), ("sapeur", 10, brigade), ("ouvrier", 9, None)], 1);
    assert_eq!(etat(&mut a), (9, false));
    let ports = |membres: &[(&str, usize, Option<&str>)]| {
        let a = monde("ports", membres, 1);
        a.world().resource::<Garnisons>().nombres.get(&0).copied()
    };
    assert_eq!(ports(&[("sapeur", 10, brigade)]), Some(10));
    assert_eq!(ports(&[("sapeur", 10, None)]), None);
    assert_eq!(ports(&[("sapeur", 10, Some("rg-6"))]), None, "un autre régiment du génie");
}

/// Un lieu sans type s'utilise sans garnison : personne n'y est compté.
#[test]
fn un_lieu_sans_type_est_libre() {
    let a = monde("mairies", &[("sapeur", 10, None)], 1);
    let lieux = a.world().resource::<Lieux>();
    assert_eq!((lieux.de("mairies").count(), lieux.exigee(0)), (1, 0));
    assert!(a.world().resource::<Garnisons>().nombres.is_empty());
}

/// Un dépôt que le scénario pose sur une mairie en est le stock (la FOB d'Ouessant) ; plus loin, il reste le sien.
#[test]
fn un_depot_pose_sur_la_mairie_est_son_stock() {
    let depot = |x: f64, rations: f32| {
        format!(
            "[[scenario.depots]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837500.0\nrayon = 50.0\n\
             stocks = {{ \"rations-de-combat\" = {rations:.1} }}\n"
        )
    };
    let scenario = format!(
        "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
         tiles_actives = [{{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }}]\n\
         [[scenario.stocks_lieux]]\ncategorie = \"mairies\"\nrayon = 60.0\nstocks = {{}}\n{}{}",
        depot(146_540.0, 300.0),
        depot(146_700.0, 20.0),
    );
    let mut a = monde_de("mairies", commun::avec_scenario("essai-mairie", &scenario), 1);
    let mut q = a.world_mut().query::<(&Depot, Has<Ferme>)>();
    let mut depots: Vec<(&Depot, bool)> = q.iter(a.world()).collect();
    depots.sort_unstable_by_key(|(d, _)| d.numero);
    let vus: Vec<_> = depots.iter().map(|(d, ferme)| (d.numero, d.lieu, d.mairie, !ferme, d.stock.lots[0].1)).collect();
    assert_eq!(vus, [(0, None, false, true, 20.0), (1, Some(0), true, true, 300.0)], "reprise, sans zombie");
    assert_eq!(depots[1].0.pos, LIEU);
}

/// Des stocks pour un seul type de lieu ne vont qu'à lui ; les autres de sa catégorie gardent les leurs.
#[test]
fn des_stocks_pour_un_type_de_lieu() {
    let scenario = "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
                    tiles_actives = [{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }]\n\
                    [[scenario.stocks_lieux]]\ncategorie = \"aerien\"\nlieu = \"aeroport\"\nrayon = 3000.0\n\
                    stocks = { \"jet-a1\" = 40.0 }\n\
                    [[scenario.stocks_lieux]]\ncategorie = \"aerien\"\nrayon = 300.0\nstocks = { \"f-34\" = 20.0 }\n";
    let publication = commun::ouvrir(&[&[T]]);
    let noms = [("Aéroport de Brest-Bretagne", LIEU), ("Base aérienne 118", LIEU.offset([100.0, 0.0]))];
    commun::ecrire_lieux(&publication.racine, "aerien", &noms);
    let c = commun::avec_scenario("essai-aeroport", scenario);
    let mut a = app::app(Monde::new(c, Some(publication), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 2);
    let mut q = a.world_mut().query::<&Depot>();
    let mut vus: Vec<_> = q.iter(a.world()).map(|d| (d.lieu, d.rayon, d.stock.lots.len(), d.stock.lots[0].1)).collect();
    vus.sort_unstable_by_key(|x| x.0);
    assert_eq!(vus, [(Some(0), 3000.0, 1, 40.0), (Some(1), 300.0, 1, 20.0)]);
}

/// Un hôpital opère autant de blessés que ses soignants en suivent, et personne sans garnison, sans eux ou
/// sans courant : la carte n'a pas de communes, il n'a que ses groupes électrogènes.
#[test]
fn un_hopital_opere_avec_ses_soignants() {
    let operes = |sapeurs: usize, infirmiers: usize, gazole: bool| {
        let mut membres = vec![("sapeur", sapeurs, None), ("fusilier", 8, None)];
        if infirmiers > 0 {
            membres.push(("infirmier", infirmiers, None));
        }
        let mut a = monde_de("hopitaux", catalogue(&membres, gazole), 2);
        app::avancer_de(&mut a, secondes(8));
        for unite in du_genre(&mut a, "fusilier") {
            a.world_mut().write_message(Blesse { unite, grave: true });
        }
        app::avancer_de(&mut a, secondes(5));
        let mut q = a.world_mut().query::<&Sante>();
        q.iter(a.world()).filter(|s| matches!(s.blessure, Blessure::Operee { .. })).count()
    };
    assert_eq!(operes(10, 1, true), 5, "cinq lits par infirmier");
    assert_eq!(operes(10, 2, true), 8);
    assert_eq!(operes(10, 0, true), 0, "sans soignant");
    assert_eq!(operes(9, 2, true), 0, "sans garnison");
    assert_eq!(operes(10, 2, false), 0, "sans courant");
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris juste avant la perte du lieu.
#[test]
fn meme_hash_et_reprise() {
    let gardes = [("sapeur", 10, None), ("fusilier", 3, None)];
    let vivre = |threads| {
        let mut a = monde("raffineries", &gardes, threads);
        assert!(etat(&mut a).1);
        let unite = du_genre(&mut a, "sapeur")[0];
        a.world_mut().write_message(Blesse { unite, grave: true });
        app::avancer_de(&mut a, 1);
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let mut m = Monde::new(catalogue(&gardes, true), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(3));
    app::avancer_de(&mut b, secondes(3));
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    assert_eq!((etat(&mut a), etat(&mut c)), ((9, false), (9, false)));
}
