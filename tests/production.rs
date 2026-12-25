//! Production (A-09) et arrivages (G-03) : un site tenu et alimenté transforme ce qu'on lui livre, lot après
//! lot ; une raffinerie s'y met d'elle-même, une usine attend qu'on lui dise quoi faire ; les ports d'outre-mer
//! reçoivent leurs importations ; déterminisme et reprise.

mod commun;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId, ZONE_STRIDE};
use beta1_common::protocol::{Consigne, EtatProduction, GenreAlerte, ProductionVue};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::lieux::Lieux;
use beta1_server::logistique::Depot;
use beta1_server::meteo::Horloge;
use beta1_server::production::Production;
use beta1_server::tiles::Donnees;
use beta1_server::unites::OrdreJoueur;

const T: TileId = TileId { ix: 146, iy: 6837 };
/// L'usine et la raffinerie, chacune hors de l'emprise de l'autre, et un port d'outre-mer.
const USINE: Pos = Pos { tile: T, local: [-300.0, 0.0] };
const RAFFINERIE: Pos = Pos { tile: T, local: [300.0, 0.0] };
const PORT: Pos = Pos { tile: TileId { ix: 3 * ZONE_STRIDE + 345, iy: 7690 }, local: [0.0, 0.0] };

/// Des lots d'une minute, un arrivage toutes les 90 s (86,4 s, à la période du dessus).
const OBJETS: [(&str, &str); 6] = [
    (
        "lieux/usine-pieces.toml",
        r#"[lieu]
categorie = "armement"
rayon = 80.0
garnison = 10
recettes = ["chenilles", "pieces-detachees"]
[lieu.groupes]
ressource = "gazole-routier"
par_heure = 60.0
"#,
    ),
    (
        "lieux/raffinage.toml",
        r#"[lieu]
categorie = "raffineries"
noms = ["raffinerie"]
rayon = 80.0
garnison = 10
recettes = ["raffinage"]
"#,
    ),
    (
        "lieux/port-d-importation.toml",
        r#"[lieu]
categorie = "ports"
noms = ["port d'essai"]
rayon = 80.0
garnison = 10
[lieu.arrivages]
periode = 0.001
stocks = { "petrole-brut" = 100.0 }
"#,
    ),
    (
        "recettes/chenilles.toml",
        "[recette]\nintrants = { \"acier\" = 6.0 }\nproduits = { \"chenilles\" = 2.0 }\nduree = 1.0\n",
    ),
    (
        "recettes/pieces-detachees.toml",
        r#"[recette]
intrants = { "acier" = 12.0, "cuivre" = 6.0 }
produits = { "pieces-detachees" = 10.0 }
duree = 1.0
"#,
    ),
    (
        "recettes/raffinage.toml",
        "[recette]\nintrants = { \"petrole-brut\" = 60.0 }\nproduits = { \"gazole-routier\" = 30.0 }\nduree = 1.0\n",
    ),
];

/// Un site : combien de sapeurs, et ce qu'a son dépôt (TOML).
type Site = (usize, &'static str);

fn catalogue(usine: Site, raffinerie: Site) -> Catalogue {
    let site = |p: Pos, (gardes, stocks): Site| {
        let (x, y) = (146_500.0 + p.local[0], 6_837_500.0 + p.local[1]);
        let membres = vec!["sapeur"; gardes];
        format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nmembres = {membres:?}\n\
             [[scenario.depots]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nrayon = 30.0\nstocks = {{ {stocks} }}\n"
        )
    };
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
{}{}"#,
        site(USINE, usine),
        site(RAFFINERIE, raffinerie)
    );
    commun::avec_objets("essai-production", &scenario, &OBJETS)
}

fn monde(usine: Site, raffinerie: Site, threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T]]);
    commun::ecrire_les_lieux(
        &publication.racine,
        &[
            ("armement", "Usine d'essai", USINE),
            ("raffineries", "Raffinerie d'essai", RAFFINERIE),
            ("ports", "Port d'essai", PORT),
        ],
    );
    app::app(Monde::new(catalogue(usine, raffinerie), Some(publication), "officiel").unwrap(), threads, false)
}

/// Le site de cette catégorie, tel que le voit le client.
fn site(a: &App, categorie: &str) -> Option<ProductionVue> {
    let vue = a.world().resource::<Production>().vue(a.world().resource::<Lieux>());
    vue.into_iter().find(|s| s.categorie == commun::indice(categorie))
}

/// Quantité de cette ressource aux dépôts autour de `p`.
fn stock(a: &mut App, p: Pos, ressource: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(ressource).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).filter(|d| d.pos.tile == p.tile && d.pos.distance(p) < 80.0).map(|d| d.quantite(r)).sum()
}

fn manque(a: &App, ressource: &str) -> EtatProduction {
    EtatProduction::Manque(a.world().resource::<Catalogue>().id_ressource(ressource).unwrap().0)
}

/// Un joueur choisit ce que fait l'usine.
fn choisir(a: &mut App, recette: Option<&str>) {
    let recettes = a.world().resource::<Catalogue>().recettes();
    let recette = recette.map(|n| recettes.iter().position(|r| r.id == n).unwrap() as u16);
    let consigne = Consigne::Produire { categorie: commun::indice("armement"), rang: 0, recette };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![], consigne });
}

fn genres(a: &App) -> Vec<GenreAlerte> {
    commun::alertes(a).into_iter().map(|x| x.1).collect()
}

const RIEN: Site = (1, "");

/// Une raffinerie tenue raffine sans qu'on le lui dise, jusqu'à la dernière goutte de brut.
#[test]
fn une_raffinerie_raffine_d_elle_meme() {
    let mut a = monde(RIEN, (10, r#""petrole-brut" = 90.0"#), 2);
    app::avancer_de(&mut a, secondes(35));
    let s = site(&a, "raffineries").unwrap();
    assert_eq!((s.lots, s.etat), (0, EtatProduction::Marche));
    assert!((100..200).contains(&s.avancement), "la moitié du lot : {}", s.avancement);
    assert_eq!(stock(&mut a, RAFFINERIE, "gazole-routier"), 0.0, "rien avant la fin du lot");
    app::avancer_de(&mut a, secondes(40));
    assert_eq!(site(&a, "raffineries").unwrap().lots, 1);
    assert_eq!(stock(&mut a, RAFFINERIE, "gazole-routier"), 30.0);
    assert!(!genres(&a).contains(&GenreAlerte::UsineArretee));
    app::avancer_de(&mut a, secondes(75));
    let s = site(&a, "raffineries").unwrap();
    assert_eq!((s.lots, s.etat), (1, manque(&a, "petrole-brut")));
    assert!((120..135).contains(&s.avancement), "ce qui est fait reste fait : {}", s.avancement);
    assert!(stock(&mut a, RAFFINERIE, "petrole-brut") < 0.01);
    assert!(genres(&a).contains(&GenreAlerte::UsineArretee));
}

/// Vingt personnes vont deux fois plus vite que dix ; neuf ne font rien.
#[test]
fn le_personnel_fait_l_allure() {
    let lots = |gardes| {
        let mut a = monde(RIEN, (gardes, r#""petrole-brut" = 500.0"#), 2);
        app::avancer_de(&mut a, secondes(35));
        let s = site(&a, "raffineries").unwrap();
        (s.lots, s.etat)
    };
    assert_eq!(lots(20), (1, EtatProduction::Marche));
    assert_eq!(lots(9), (0, EtatProduction::SansGarnison));
}

/// Une usine attend un choix, le suit, et en change en perdant son lot ; seules ses recettes comptent.
#[test]
fn une_usine_fait_ce_qu_on_lui_demande() {
    let mut a = monde((10, r#""acier" = 30.0, "cuivre" = 3.0, "gazole-routier" = 20.0"#), RIEN, 2);
    choisir(&mut a, Some("raffinage"));
    app::avancer_de(&mut a, secondes(25));
    assert_eq!(site(&a, "armement"), None);
    assert_eq!(stock(&mut a, USINE, "acier"), 30.0);
    choisir(&mut a, Some("chenilles"));
    app::avancer_de(&mut a, secondes(75));
    assert_eq!(site(&a, "armement").unwrap().lots, 1);
    assert_eq!(stock(&mut a, USINE, "chenilles"), 2.0);
    // Du cuivre pour un demi-lot : l'acier l'attend, il ne part pas d'un coup.
    choisir(&mut a, Some("pieces-detachees"));
    app::avancer_de(&mut a, secondes(75));
    let s = site(&a, "armement").unwrap();
    assert_eq!((s.lots, s.etat), (1, manque(&a, "cuivre")));
    assert!((120..135).contains(&s.avancement), "{}", s.avancement);
    assert!(stock(&mut a, USINE, "acier") > 10.0);
    assert_eq!(stock(&mut a, USINE, "pieces-detachees"), 0.0);
    choisir(&mut a, None);
    app::avancer_de(&mut a, secondes(15));
    assert_eq!(site(&a, "armement"), None);
    assert!(!genres(&a).contains(&GenreAlerte::UsineArretee));
}

/// Sans courant ni gazole pour ses groupes, une usine tenue ne touche pas à ses matières.
#[test]
fn sans_courant_rien_ne_se_fait() {
    let mut a = monde((10, r#""acier" = 30.0"#), RIEN, 2);
    choisir(&mut a, Some("chenilles"));
    app::avancer_de(&mut a, secondes(45));
    let s = site(&a, "armement").unwrap();
    assert_eq!((s.lots, s.avancement, s.etat), (0, 0, EtatProduction::SansCourant));
    assert_eq!(stock(&mut a, USINE, "acier"), 30.0);
    assert!(!genres(&a).contains(&GenreAlerte::UsineArretee), "l'alerte du courant suffit");
}

/// Un port d'outre-mer reçoit ses importations au début de la partie, puis à chaque période, dans un seul dépôt.
#[test]
fn les_arrivages_vont_au_depot_du_port() {
    let mut a = monde(RIEN, RIEN, 2);
    app::avancer_de(&mut a, secondes(12));
    assert_eq!(stock(&mut a, PORT, "petrole-brut"), 100.0);
    assert!(genres(&a).contains(&GenreAlerte::Arrivage));
    app::avancer_de(&mut a, secondes(90));
    assert_eq!(stock(&mut a, PORT, "petrole-brut"), 200.0);
    let (port, _) = a.world().resource::<Lieux>().de("ports").next().unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    assert_eq!(q.iter(a.world()).filter(|d| d.lieu == Some(port)).count(), 1);
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris au milieu d'un lot.
#[test]
fn meme_hash_et_reprise() {
    let sites: [Site; 2] = [(12, r#""acier" = 30.0, "gazole-routier" = 20.0"#), (15, r#""petrole-brut" = 500.0"#)];
    let vivre = |threads| {
        let mut a = monde(sites[0], sites[1], threads);
        choisir(&mut a, Some("chenilles"));
        app::avancer_de(&mut a, secondes(35));
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let donnees = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(catalogue(sites[0], sites[1]), donnees, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(60));
    app::avancer_de(&mut b, secondes(60));
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    let lots = |a: &App| ["armement", "raffineries"].map(|c| site(a, c).unwrap().lots);
    assert_eq!((lots(&a), lots(&c)), ([1, 2], [1, 2]));
}
