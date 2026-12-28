//! Départ d'une partie (G-06) : une formation dont le scénario place chaque groupe, et ce que chacun fait dès les
//! premières secondes (monter la garde, patrouiller, faire la navette), sans qu'aucun joueur ait donné d'ordre ; et la
//! chaîne de commandement des régiments (D-01).

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Destination};
use beta1_server::aeronefs::{Aeronef, OrdreVol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{Catalogue, Erreurs};
use beta1_server::commandement::ouverture::TICK;
use beta1_server::commandement::{Cible, OrdreRecu, Organigramme};
use beta1_server::unites::{Mobile, Ordre, Postee, Unite};

/// Tile de l'essai.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Formations, dans l'ordre où le scénario les numérote : la patrouille, le groupe ad hoc, la section et ses groupes.
const PATROUILLE: u32 = 0;
const CAMION: u32 = 1;
const SECTION: u32 = 2;

const DEBUT: &str = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
"#;

/// Une section dont on place l'état-major et deux des trois groupes, un camion, deux hélicoptères, une tour et deux dépôts.
const SCENARIO: &str = r#"
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837700.0
membres = ["gbc-180"]
ordre = { navette = { de = { x = 146400, y = 6837705 }, ressource = "bois", vers = { x = 146600, y = 6837700 } } }
[[scenario.formations]]
formation = "section-infanterie"
zone = "LAMB93"
x = 146500.0
y = 6837600.0
regiment = "ri-51"
places = [
  { x = -60.0, y = 0.0, cap = 90.0 },
  { x = -30.0, y = 20.0, cap = 180.0, ordre = { poster = { x = 146510, y = 6837605 } } },
  { x = 30.0, y = -40.0, ordre = { rejoindre = { x = 146560, y = 6837640 } } },
]
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837450.0
type = "nh90-caiman-tth"
patrouille = "veille"
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146540.0
y = 6837450.0
type = "nh90-caiman-tth"
patrouille = "veille"
[[scenario.constitues]]
nom = "veille"
regiment = "rhc-1"
ordre = { patrouiller = { x = 146500, y = 6837500, rayon = 800 } }
[[scenario.depots]]
zone = "LAMB93"
x = 146400.0
y = 6837700.0
rayon = 30.0
stocks = { bois = 20000.0, f-34 = 1000.0 }
[[scenario.depots]]
zone = "LAMB93"
x = 146600.0
y = 6837700.0
rayon = 30.0
stocks = {}
[[scenario.constructions]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
type = "tour-de-guet"
"#;

fn monde(threads: usize) -> App {
    let c = commun::avec_scenario("essai-ouverture", &format!("{DEBUT}{SCENARIO}"));
    let p = commun::ouvrir(&[&[T]]);
    app::app(Monde::new(c, Some(p), "officiel").unwrap(), threads, false)
}

/// Unités au sol de la formation `f`, par rang.
fn unites(a: &mut App, f: u32) -> Vec<(u32, Mobile, Ordre)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    let siennes = q.iter(a.world()).filter(|(u, ..)| u.formation == f);
    let mut v: Vec<_> = siennes.map(|(u, m, o)| (u.rang, u.numero, *m, *o)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v.into_iter().map(|(_, n, m, o)| (n, m, o)).collect()
}

fn vols(a: &mut App) -> Vec<OrdreVol> {
    a.world_mut().query::<(&Aeronef, &OrdreVol)>().iter(a.world()).map(|(_, o)| *o).collect()
}

#[test]
fn chacun_a_sa_place() {
    let mut a = monde(1);
    app::avancer_de(&mut a, 40);
    let centre = Pos { tile: T, local: [0.0, 100.0] };
    // L'état-major et deux groupes là où le scénario les met, à leur cap ; le dernier où le dispositif le range.
    for (f, place, cap) in [(2, [-60.0, 0.0], 0), (3, [-30.0, 20.0], 192), (4, [30.0, -40.0], 64), (5, [40.0, 0.0], 64)]
    {
        let chef = unites(&mut a, f)[0].1;
        let d = chef.pos.distance(centre.offset(place));
        assert!(d < 2.0, "formation {f} : son chef à {d} m de sa place");
        assert_eq!(chef.cap, beta1_common::geo::cap_radians(cap), "formation {f}");
    }
    // Personne n'a encore d'ordre ; la patrouille et la section sont de leur régiment.
    assert!((CAMION..6).all(|f| unites(&mut a, f).iter().all(|x| x.2 == Ordre::Tenir)));
    let (o, c) = (a.world().resource::<Organigramme>(), a.world().resource::<Catalogue>());
    let regiment = |f: u32| o.formations[&f].regiment;
    assert_eq!([PATROUILLE, SECTION, 5].map(regiment), ["rhc-1", "ri-51", "ri-51"].map(|r| c.id_regiment(r)));
}

#[test]
fn la_partie_s_ouvre_au_travail() {
    let mut a = monde(1);
    app::avancer_de(&mut a, TICK + 2);
    // Le premier groupe va à la tour, le deuxième à son point ; le troisième n'a rien à faire.
    assert!(unites(&mut a, 3).iter().all(|x| matches!(x.2, Ordre::Poster { .. })));
    assert!(unites(&mut a, 4).iter().all(|x| matches!(x.2, Ordre::Rejoindre { .. })));
    assert!(unites(&mut a, 5).iter().all(|x| x.2 == Ordre::Tenir));
    let camion = unites(&mut a, CAMION)[0].2;
    assert!(
        matches!(camion, Ordre::Charger { depot: 0, vers: Destination::Depot(1), navette: true, .. }),
        "{camion:?}"
    );
    let circuits = vols(&mut a);
    assert!(circuits.len() == 2 && circuits.iter().all(|o| matches!(o, OrdreVol::Patrouiller { .. })), "{circuits:?}");
    // La tour se garnit.
    app::avancer_de(&mut a, 1200);
    assert_eq!(a.world_mut().query::<&Postee>().iter(a.world()).count(), 4);
}

#[test]
fn un_joueur_change_tout() {
    let mut a = monde(1);
    app::avancer_de(&mut a, TICK + 20);
    let ordre = OrdreRecu { origine: 1, cible: Cible::Formation(SECTION), consigne: Consigne::Tenir };
    a.world_mut().write_message(ordre);
    app::avancer_de(&mut a, 200);
    // Donnés une fois, les ordres du départ ne reviennent pas.
    assert!((SECTION..6).all(|f| unites(&mut a, f).iter().all(|x| x.2 == Ordre::Tenir)));
}

#[test]
fn meme_depart_sur_plusieurs_threads() {
    let mondes = [1, 8].map(|threads| {
        let mut a = monde(threads);
        commun::hacher_a_chaque_tick(&mut a);
        app::avancer_de(&mut a, TICK + 200);
        commun::hash(&a)
    });
    assert_eq!(mondes[0], mondes[1]);
}

/// Ce que dit le chargement du scénario d'essai où `avant` devient `apres`, avec ces objets en plus.
fn refus(avant: &str, apres: &str, objets: &[(&str, &str)]) -> String {
    assert!(SCENARIO.contains(avant), "{avant}");
    let scenario = format!("{DEBUT}{}", SCENARIO.replace(avant, apres));
    let r: Result<Catalogue, Erreurs> = commun::essayer_objets("essai-ouverture", &scenario, objets);
    r.err().map_or_else(String::new, |e| e.to_string())
}

#[test]
fn ce_qui_ne_tient_pas_est_refuse() {
    for (avant, apres, dit) in [
        ("nom = \"veille\"", "nom = \"garde\"", "aucun navire, aucun aéronef n'est de « garde »"),
        ("regiment = \"rhc-1\"", "regiment = \"rhc-9\"", "aucun régiment « rhc-9 »"),
        ("rayon = 800", "rayon = 50", "rayon de 50 m"),
        ("ressource = \"bois\"", "ressource = \"or\"", "« or »"),
        (
            "{ rejoindre = { x = 146560, y = 6837640 } }",
            "{ parcourir = { points = [{ x = 1, y = 1 }] } }",
            "1 points, de 2",
        ),
        ("x = -60.0", "x = -9e9", "places[0] : position hors de la zone"),
    ] {
        let r = refus(avant, apres, &[]);
        assert!(r.contains(dit), "{apres} : {r}");
    }
    // Une chaîne de commandement qui tourne en rond, un commandement que personne ne connaît.
    let fichier = "commandements/ema.toml";
    let r = refus("bois", "bois", &[(fichier, "[commandement]\nparent = \"cfot\"\n")]);
    assert!(r.contains("cette chaîne de commandement tourne en rond"), "{r}");
    let r = refus("bois", "bois", &[(fichier, "[commandement]\nparent = \"otan\"\n")]);
    assert!(r.contains("aucun commandement « otan »"), "{r}");
}

/// L'organigramme du site : de chaque régiment du mod `base`, on remonte jusqu'à l'état-major des armées.
#[test]
fn tout_regiment_a_son_commandement() {
    let c = commun::base();
    for r in c.regiments() {
        let mut k = r.commandement;
        let mut chaine = Vec::new();
        while let Some(x) = k.and_then(|k| c.commandement(k)) {
            chaine.push(x.id.as_str());
            k = x.parent;
        }
        assert_eq!(chaine.last(), Some(&"ema"), "{} : {chaine:?}", r.id);
    }
}
