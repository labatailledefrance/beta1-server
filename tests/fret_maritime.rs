//! Fret maritime (D-03, G-03) : un navire porte les stocks d'un port à un autre, par la haute mer ; une navette y
//! retourne tant qu'il reste de quoi charger ; un port sans garnison le fait attendre, et un navire sans de quoi
//! traverser attend un plein ; déterminisme et reprise.

mod commun;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::geodesie::geo_de;
use beta1_common::protocol::{Bout, Consigne, EtatFret, GenreAlerte, Liaison, Moyen, Port, Porte};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::lieux::Lieux;
use beta1_server::logistique::{Conteneur, Depot, Parts, Stock};
use beta1_server::meteo::Horloge;
use beta1_server::navires::fret::{LiaisonFret, cale_vue};
use beta1_server::navires::soutes::Soutes;
use beta1_server::navires::{Cale, Nage, Navire, OrdreNavire};
use beta1_server::tiles::Donnees;
use beta1_server::transports::Transports;
use beta1_server::unites::OrdreJoueur;
use beta1_server::unites::combat::Feu;

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le port du nord, sur la côte de la tile d'essai, tenu ou non ; celui du sud, dans l'autre bassin, tenu
/// d'office comme en outre-mer.
const NORD: Pos = Pos { tile: T, local: [0.0, -450.0] };
const SUD: Pos = Pos { tile: TileId { ix: 143, iy: 6829 }, local: [0.0, 0.0] };
/// Un autre port tenu d'office, dans le bassin de celui du nord : on y va sans prendre le large.
const PROCHE: Pos = Pos { tile: TileId { ix: 140, iy: 6836 }, local: [0.0, 0.0] };

/// Une tonne toutes les dix secondes.
const PORTS: [(&str, &str); 2] = [
    (
        "lieux/port.toml",
        "[lieu]\ncategorie = \"ports\"\nrayon = 400.0\ngarnison = 10\n[lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 60.0\n",
    ),
    (
        "lieux/port-d-importation.toml",
        "[lieu]\ncategorie = \"ports\"\nnoms = [\"port libre\"]\nrayon = 400.0\ngarnison = 1\n\
         [lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 60.0\n",
    ),
];
const CARGO: &str = "[navire]\nvitesse = 100.0\nvirage = 20.0\ntirant_eau = 6.0\nlongueur = 100.0\nlargeur = 20.0\n\
                     portee_bruit = 0.0\ncharge = 2000.0\n[navire.propulsion]\ncarburant = \"f-76\"\n\
                     reservoir = 100000.0\nconsommation = 100.0\n\
                     [navire.coque]\nseuils = [10.0, 30.0]\n\
                     [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";

/// `gardes` sapeurs au port du nord, un dépôt qui y a `stocks` (TOML), et un cargo de deux tonnes au large, dont les
/// cales prennent `cargaison`, sans grue nulle part.
fn catalogue(gardes: usize, stocks: &str, cargaison: &str) -> Catalogue {
    catalogue_de(gardes, stocks, &format!("charge = 2000.0\ncargaison = \"{cargaison}\"\n"), [false; 2])
}

/// Le même, avec ces `cales` (TOML) et des `grues`, ou non, au port du nord et aux ports libres ; d'un bassin à l'autre,
/// il faut doubler un cap.
fn catalogue_de(gardes: usize, stocks: &str, cales: &str, grues: [bool; 2]) -> Catalogue {
    let passage = |id: &str, (ix, iy): (i32, i32), suite: &str| {
        let g = geo_de(Pos::new(ix, iy, 0.0, 0.0)).unwrap();
        format!("[[ocean.passages]]\nid = \"{id}\"\nlatitude = {:.5}\nlongitude = {:.5}\n{suite}\n", g.lat, g.lon)
    };
    let porte = |b: &str| format!("porte = {{ zone = \"LAMB93\", bassin = \"{b}\" }}\nvers = [\"cap-d-essai\"]\n");
    let ocean = passage("essai-nord", (141, 6835), &porte("essai-nord"))
        + &passage("essai-sud", (141, 6831), &porte("essai-sud"))
        + &passage("cap-d-essai", (138, 6833), "vers = [\"iroise\"]\n");
    let membres = vec!["sapeur"; gardes];
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837300.0
membres = {membres:?}
[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837300.0
rayon = 30.0
stocks = {{ {stocks} }}
[[scenario.navires]]
zone = "LAMB93"
x = 143500.0
y = 6835500.0
type = "essai-fret-cargo"
"#
    );
    let cargo = CARGO.replace("charge = 2000.0\n", cales);
    // Une grue lève un conteneur par période de fret.
    let port = |k: usize| PORTS[k].1.to_owned() + if grues[k] { "conteneurs = 360.0\n" } else { "" };
    let (nord, libre) = (port(0), port(1));
    let mut objets = vec![(PORTS[0].0, nord.as_str()), (PORTS[1].0, libre.as_str())];
    objets.extend([
        ("oceans/essai-fret-large.toml", ocean.as_str()),
        ("navires/essai-fret-cargo.toml", cargo.as_str()),
        ("locales/fr/cargo.ftl", "navire-essai-fret-cargo = Cargo\n"),
    ]);
    commun::avec_objets("essai-fret", &scenario, &objets)
}

fn monde(gardes: usize, stocks: &str, threads: usize) -> App {
    monde_de(catalogue(gardes, stocks, "mixte"), threads)
}

fn monde_de(catalogue: Catalogue, threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T]]);
    let lieux = [("ports", "Port d'essai", NORD), ("ports", "Port libre", SUD), ("ports", "Port libre", PROCHE)];
    commun::ecrire_les_lieux(&publication.racine, &lieux);
    let m = Monde::new(catalogue, Some(publication), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    commun::sans_garnison(&mut a, "port-d-importation");
    app::avancer_de(&mut a, 40);
    a
}

/// Un joueur ordonne : du nord au port `vers`.
fn liaison(a: &mut App, vers: Pos, ressources: &[&str], navette: bool) {
    let c = a.world().resource::<Catalogue>();
    let mut ressources: Vec<u16> = ressources.iter().map(|r| c.id_ressource(r).unwrap().0).collect();
    ressources.sort_unstable();
    let port = |p: Pos| {
        let lieux = a.world().resource::<Lieux>();
        let (k, _) = lieux.de("ports").find(|x| x.1.distance(p) < 1.0).unwrap();
        lieux.rang(k).map(|(categorie, rang)| Port { categorie, rang })
    };
    let consigne = Consigne::Fret(Liaison { de: port(NORD), vers: port(vers), ressources, navette });
    ordre(a, consigne);
}

fn ordre(a: &mut App, consigne: Consigne) {
    let mut q = a.world_mut().query::<&Navire>();
    let n = q.single(a.world()).unwrap().numero;
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
}

/// Le cargo : ce qu'il a à bord de cette ressource, et où il en est, tels que le client les voit.
fn a_bord(a: &mut App, ressource: &str) -> (f32, Option<(bool, EtatFret)>) {
    let r = a.world().resource::<Catalogue>().id_ressource(ressource).unwrap().0;
    let mut q = a.world_mut().query::<(&Navire, &Cale, &LiaisonFret, &Soutes, Option<&Feu>)>();
    let navire = q.single(a.world()).unwrap();
    let Some(vue) = cale_vue(a.world().resource::<Catalogue>(), navire) else { return (0.0, None) };
    let quantite = vue.lots.iter().find(|x| x.0 == r).map_or(0.0, |x| x.1);
    (quantite, vue.liaison.map(|l| (l.decharge, l.etat)))
}

/// Quantité de cette ressource aux dépôts d'un port.
fn stock(a: &mut App, port: Pos, ressource: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(ressource).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).filter(|d| d.pos.distance(port) < 400.0).map(|d| d.quantite(r)).sum()
}

/// Avance de dix secondes en dix secondes jusqu'à `f`, une demi-heure au plus.
fn jusqu_a(a: &mut App, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..180 {
        if f(a) {
            return;
        }
        app::avancer_de(a, secondes(10));
    }
    panic!("{quoi} : jamais, {:?}", a_bord(a, "acier"));
}

/// Il charge un peu de tout à la mesure de ses cales, passe la haute mer, laisse tout au port de l'autre bassin ;
/// rien ne se perd, et l'ordre est fini.
#[test]
fn d_un_port_a_l_autre() {
    let mut a = monde(10, r#""acier" = 3000.0, "cuivre" = 1000.0"#, 2);
    liaison(&mut a, SUD, &[], false);
    let total = |a: &mut App, r: &str| stock(a, NORD, r) + a_bord(a, r).0 + stock(a, SUD, r);
    jusqu_a(&mut a, "chargé", |a| a_bord(a, "acier").1.is_some_and(|(decharge, _)| decharge));
    let (acier, cuivre) = (a_bord(&mut a, "acier").0, a_bord(&mut a, "cuivre").0);
    assert!((acier - 1500.0).abs() < 5.0 && (cuivre - 500.0).abs() < 5.0, "{acier} et {cuivre}");
    let mut au_large = false;
    jusqu_a(&mut a, "déchargé", |a| {
        assert!((total(a, "acier") - 3000.0).abs() < 0.1 && (total(a, "cuivre") - 1000.0).abs() < 0.1);
        au_large |= a.world_mut().query::<&Nage>().iter(a.world()).next().is_none();
        a_bord(a, "acier") == (0.0, None)
    });
    assert!(au_large, "par la haute mer");
    assert_eq!((stock(&mut a, SUD, "acier"), stock(&mut a, SUD, "cuivre")), (acier, cuivre));
    let mut q = a.world_mut().query::<(&Nage, &OrdreNavire)>();
    let (nage, o) = q.single(a.world()).unwrap();
    assert!(*o == OrdreNavire::Tenir && nage.pos.distance(SUD) <= 3000.0, "{o:?} {nage:?}");
}

/// Un pétrolier n'emporte que des liquides, un vraquier que le reste (G-03).
#[test]
fn chacun_sa_cargaison() {
    for (cargaison, pris, laisse) in [("liquide", "petrole-brut", "acier"), ("seche", "acier", "petrole-brut")] {
        let mut a = monde_de(catalogue(10, r#""acier" = 1000.0, "petrole-brut" = 1000.0"#, cargaison), 2);
        liaison(&mut a, PROCHE, &[], false);
        jusqu_a(&mut a, cargaison, |a| stock(a, PROCHE, pris) == 1000.0);
        assert_eq!((stock(&mut a, NORD, laisse), stock(&mut a, PROCHE, laisse)), (1000.0, 0.0), "{cargaison}");
    }
}

/// Palettes et conteneurs passent d'un port à l'autre tels quels (A-09), là où des grues lèvent les conteneurs. Sans
/// grue au départ, ils restent à quai ; sans grue à l'arrivée, l'équipage les ouvre et débarque leurs palettes.
#[test]
fn palettes_et_conteneurs_a_bord() {
    for (grues, pleins, vides, laisses) in
        [([true, true], 2, 0.0, 0), ([true, false], 0, 2.0, 0), ([false, true], 0, 0.0, 2)]
    {
        let mut a = monde_de(catalogue_de(10, r#""acier" = 1000.0"#, "charge = 30000.0\n", grues), 2);
        let c = a.world().resource::<Catalogue>();
        let r = |nom| c.id_ressource(nom).unwrap();
        let (acier, cuivre, vide) = (r("acier"), r("cuivre"), r("conteneurs-maritimes-20-pieds"));
        let plein = Conteneur { contenu: vec![(cuivre, 4000.0)] };
        let mut q = a.world_mut().query::<&mut Depot>();
        let mut d = q.iter_mut(a.world_mut()).find(|d| d.pos.distance(NORD) < 400.0).unwrap();
        d.stock.ajouter_parts(acier, Parts { palettes: 3000.0, ..Parts::default() });
        d.stock.conteneurs = vec![plein.clone(); 2];

        liaison(&mut a, PROCHE, &[], false);
        jusqu_a(&mut a, "chargé", |a| a_bord(a, "acier").1.is_some_and(|(decharge, _)| decharge));
        let cale = a.world_mut().query::<&Cale>().single(a.world()).unwrap().stock.clone();
        assert_eq!(cale.parts(acier), Parts { vrac: 1000.0, caisses: 0.0, palettes: 3000.0 }, "{grues:?}");
        assert_eq!(cale.conteneurs, vec![plein.clone(); 2 - laisses], "{grues:?}");

        jusqu_a(&mut a, "déchargé", |a| a_bord(a, "acier") == (0.0, None));
        let mut au_port = |port: Pos| {
            let mut q = a.world_mut().query::<&Depot>();
            let mut s = Stock::default();
            q.iter(a.world()).filter(|d| d.pos.distance(port) < 400.0).for_each(|d| s.absorber(d.stock.clone()));
            s
        };
        let (la, ici) = (au_port(PROCHE), au_port(NORD));
        assert_eq!(la.parts(acier), Parts { vrac: 1000.0, caisses: 0.0, palettes: 3000.0 }, "{grues:?}");
        assert_eq!((la.conteneurs.len(), la.quantite(vide)), (pleins, vides), "{grues:?}");
        assert_eq!(la.parts(cuivre).palettes, 4000.0 * vides, "{grues:?}");
        assert_eq!((ici.conteneurs.len(), ici.quantite(acier)), (laisses, 0.0), "{grues:?}");
    }
}

/// Une navette fait autant de voyages qu'il en faut, pour la seule ressource demandée, puis attend au port de
/// chargement ; tout autre ordre y met fin.
#[test]
fn une_navette_vide_le_port() {
    let mut a = monde(10, r#""acier" = 3000.0, "cuivre" = 3000.0"#, 2);
    liaison(&mut a, PROCHE, &["cuivre"], true);
    jusqu_a(&mut a, "le port vidé", |a| a_bord(a, "cuivre") == (0.0, Some((false, EtatFret::RienACharger))));
    assert_eq!(stock(&mut a, PROCHE, "cuivre"), 3000.0);
    assert_eq!((stock(&mut a, NORD, "acier"), stock(&mut a, PROCHE, "acier")), (3000.0, 0.0));
    // Même au port sans rien à charger, il a son ordre : c'est un flux, pas un navire libre.
    let cuivre = a.world().resource::<Catalogue>().id_ressource("cuivre").unwrap().0;
    let vus = a.world().resource::<Transports>().0.1.clone();
    assert_eq!((vus.parcs[0].moyen, vus.parcs[0].total, vus.parcs[0].attente), (Moyen::Navire, 1, 0));
    let f = &vus.flux[0];
    assert!(f.permanent && f.porte == Porte::Ressources(vec![cuivre]), "{f:?}");
    assert!(matches!((f.de, f.vers), (Some(Bout::Port(de)), Some(Bout::Port(vers))) if de != vers), "{f:?}");
    ordre(&mut a, Consigne::Tenir);
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(a_bord(&mut a, "cuivre"), (0.0, None));
    assert_eq!(a.world().resource::<Transports>().0.1.parcs[0].attente, 1);
}

/// Devant un port qui n'a pas sa garnison, il attend, les cales vides.
#[test]
fn sans_garnison_il_attend() {
    let mut a = monde(9, r#""acier" = 3000.0"#, 2);
    liaison(&mut a, SUD, &[], false);
    jusqu_a(&mut a, "au port", |a| a_bord(a, "acier").1 == Some((false, EtatFret::SansGarnison)));
    app::avancer_de(&mut a, secondes(30));
    assert_eq!(a_bord(&mut a, "acier"), (0.0, Some((false, EtatFret::SansGarnison))));
    assert_eq!(stock(&mut a, NORD, "acier"), 3000.0);
}

/// Chargé, il n'a pas de quoi traverser : il attend au port et le dit. Dès qu'un dépôt du port a de quoi faire son
/// plein, il le fait, part sans autre ordre, et brûle ce que la traversée demande.
#[test]
fn sans_carburant_il_attend_un_plein() {
    let mut a = monde(10, r#""acier" = 1000.0"#, 2);
    let mut q = a.world_mut().query::<&mut Soutes>();
    q.single_mut(a.world_mut()).unwrap().carburant = 500.0;
    liaison(&mut a, SUD, &["acier"], false);
    jusqu_a(&mut a, "il attend", |a| a_bord(a, "acier") == (1000.0, Some((true, EtatFret::SansCarburant))));
    app::avancer_de(&mut a, secondes(60));
    let soutes = |a: &mut App| *a.world_mut().query::<&Soutes>().single(a.world()).unwrap();
    assert!(soutes(&mut a).attend && soutes(&mut a).carburant > 0.0, "{:?}", soutes(&mut a));
    assert!(commun::alertes(&a).iter().any(|x| x.1 == GenreAlerte::TraverseeSansCarburant));
    let f76 = a.world().resource::<Catalogue>().id_ressource("f-76").unwrap();
    let mut q = a.world_mut().query::<&mut Depot>();
    q.iter_mut(a.world_mut()).find(|d| d.pos.distance(NORD) < 400.0).unwrap().ajouter(f76, 3000.0);
    jusqu_a(&mut a, "déchargé", |a| stock(a, SUD, "acier") == 1000.0);
    let reste = soutes(&mut a);
    assert!(!reste.attend && reste.carburant > 0.0 && reste.carburant < 3000.0, "{reste:?}");
    assert!(commun::alertes(&a).iter().all(|x| x.1 != GenreAlerte::TraverseeSansCarburant));
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris pendant le chargement.
#[test]
fn meme_hash_et_reprise() {
    const STOCKS: &str = r#""acier" = 3000.0, "cuivre" = 1000.0"#;
    let vivre = |threads| {
        let mut a = monde(10, STOCKS, threads);
        liaison(&mut a, SUD, &[], true);
        jusqu_a(&mut a, "en chargement", |a| a_bord(a, "acier").0 > 0.0);
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let donnees = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(catalogue(10, STOCKS, "mixte"), donnees, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    commun::sans_garnison(&mut c, "port-d-importation");
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(60));
    app::avancer_de(&mut b, secondes(60));
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    assert_eq!(a_bord(&mut a, "acier"), a_bord(&mut c, "acier"));
}
