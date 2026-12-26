//! Emplois des colons (A-15) : ceux qui vivent près d'une raffinerie en service et d'un hôpital y travaillent
//! d'eux-mêmes, chacun dans son métier d'abord, et le site va plus vite ; personne ne sort avec des zombies à côté ;
//! déterminisme et reprise.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, ProductionVue};
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::colons::{Colonies, Installes, Logement, Recensement, metier};
use beta1_server::determinisme::StateHash;
use beta1_server::emplois::Emplois;
use beta1_server::lieux::Lieux;
use beta1_server::meteo::Horloge;
use beta1_server::production::Production;
use beta1_server::tiles::terrain::case;
use beta1_server::tiles::{Donnees, Publication, TilesActives};
use beta1_server::unites::OrdreJoueur;
use beta1_server::zombies::{Zombie, Zombies};

const T: TileId = TileId { ix: 146, iy: 6837 };
const COMMUNE: u32 = 29_155;
const GRAINE: u64 = 2030;
const RAFFINERIE: Pos = Pos { tile: T, local: [300.0, 0.0] };
const HOPITAL: Pos = Pos { tile: T, local: [-300.0, 0.0] };
/// Deux maisons, de quoi loger tout le monde.
const MAISONS: [commun::Maison; 2] =
    [(3, [[0.0, -300.0], [10.0, -290.0]], 60), (5, [[40.0, -300.0], [50.0, -290.0]], 60)];
/// Colons de chacune.
const COLONS: u32 = 15;
/// Postes de la raffinerie : pas de quoi employer tout le monde.
const POSTES: u32 = 12;

/// Des lots d'une minute ; beaucoup de chimistes et de soignants.
const OBJETS: [(&str, &str); 5] = [
    (
        "lieux/raffinage.toml",
        r#"[lieu]
categorie = "raffineries"
noms = ["raffinerie"]
rayon = 80.0
garnison = 10
recettes = ["raffinage"]
[lieu.emploi]
postes = 12
metier = "chimiste"
"#,
    ),
    (
        "lieux/hopital.toml",
        "[lieu]\ncategorie = \"hopitaux\"\nrayon = 80.0\ngarnison = 10\n\
         [lieu.emploi]\npostes = 30\nmetier = \"soignant\"\n",
    ),
    (
        "recettes/raffinage.toml",
        "[recette]\nintrants = { \"petrole-brut\" = 60.0 }\nproduits = { \"gazole-routier\" = 30.0 }\nduree = 1.0\n",
    ),
    ("metiers/chimiste.toml", "[metier]\npart = 0.4\n"),
    ("metiers/soignant.toml", "[metier]\npart = 0.3\n"),
];

/// La raffinerie et l'hôpital, tenus chacun par dix sapeurs, et du brut pour la journée.
fn catalogue() -> Catalogue {
    let garnison = |p: Pos| {
        let (x, y, membres) = (146_500.0 + p.local[0], 6_837_500.0 + p.local[1], ["sapeur"; 10]);
        format!("[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nmembres = {membres:?}\n")
    };
    let scenario = format!(
        r#"[scenario]
graine = {GRAINE}
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
{}{}[[scenario.depots]]
zone = "LAMB93"
x = 146800.0
y = 6837500.0
rayon = 30.0
stocks = {{ "petrole-brut" = 5000.0 }}
"#,
        garnison(RAFFINERIE),
        garnison(HOPITAL)
    );
    commun::avec_objets("essai-emplois", &scenario, &OBJETS)
}

/// Le monde, et `colons` colons dans chaque maison.
fn monde(colons: u32, threads: usize) -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_village(t, &MAISONS, COMMUNE));
    let lieux = [("raffineries", "Raffinerie d'essai", RAFFINERIE), ("hopitaux", "Hôpital d'essai", HOPITAL)];
    commun::ecrire_les_lieux(&d, &lieux);
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let mut a = app::app(Monde::new(catalogue(), Some(p), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, secondes(2));
    let depuis = a.world().resource::<Tick>().0;
    for (b, [[x, y], _], _) in MAISONS.into_iter().filter(|_| colons > 0) {
        let logement = Logement { cle: (T, b), porte: [x + 5.0, y - 1.0], commune: COMMUNE, places: COLONS };
        a.world_mut().write_message(Installes { logement, nombre: colons, depuis, arrivee: depuis + 1 });
    }
    a
}

/// Colons à l'ouvrage dans un lieu de cette catégorie, et ceux d'entre eux qui sont du métier.
fn equipe(a: &App, categorie: &str) -> (u32, u32) {
    let (k, _) = a.world().resource::<Lieux>().de(categorie).next().unwrap();
    a.world().resource::<Emplois>().0.get(&k).map_or((0, 0), |e| (e.ouvriers, e.qualifies))
}

/// La raffinerie, telle que la voit le client.
fn raffinerie(a: &App) -> Option<ProductionVue> {
    a.world().resource::<Production>().vue(a.world().resource::<Lieux>()).into_iter().next()
}

/// Colons qui ont ce métier.
fn du_metier(a: &App, id: &str) -> u32 {
    let c = a.world().resource::<Catalogue>();
    let sait = |n: u32| metier(c, GRAINE, n).and_then(|m| c.metier(m)).is_some_and(|m| m.id == id);
    a.world().resource::<Colonies>().colons().filter(|(_, x)| sait(x.numero)).count() as u32
}

/// Colons qui ont un poste, et l'expérience de tous.
fn au_travail(a: &App) -> (u32, f32) {
    let t = a.world().resource::<Tick>().0;
    let c = a.world().resource::<Colonies>();
    let postes = c.colons().filter(|(_, x)| x.poste.is_some_and(|p| p.fin > t)).count();
    (postes as u32, c.colons().map(|(_, x)| x.experience).sum())
}

/// Les soignants vont tous à l'hôpital, même engagés d'abord à la raffinerie ; elle prend les chimistes, puis les autres,
/// jusqu'à son dernier poste, et va plus vite que sans eux. Arrêtée, elle rend ses gens.
#[test]
fn chacun_a_son_metier() {
    let mut a = monde(COLONS, 2);
    app::avancer_de(&mut a, secondes(3 * 60 + 15));
    let (chimistes, soignants) = (du_metier(&a, "chimiste"), du_metier(&a, "soignant"));
    assert!(chimistes > 0 && soignants > 0, "{chimistes} chimistes, {soignants} soignants");
    assert_eq!(equipe(&a, "hopitaux"), (soignants, soignants), "personne d'autre n'y sert");
    let attendue = (POSTES.min(2 * COLONS - soignants), POSTES.min(chimistes));
    assert_eq!(equipe(&a, "raffineries"), attendue);
    let vue = raffinerie(&a).unwrap();
    assert_eq!((vue.ouvriers, vue.qualifies), attendue);
    let (postes, experience) = au_travail(&a);
    assert_eq!(postes, soignants + attendue.0);
    assert!(experience > 0.0);
    assert_eq!(a.world().resource::<Recensement>().communes[&COMMUNE].travaillent, postes);
    let mut seule = monde(0, 2);
    app::avancer_de(&mut seule, secondes(3 * 60 + 15));
    let lots = raffinerie(&seule).unwrap().lots;
    assert!(lots >= 2 && vue.lots > lots, "{} lots avec eux, {lots} sans", vue.lots);

    let consigne = Consigne::Produire { categorie: commun::indice("raffineries"), rang: 0, recette: None };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![], consigne });
    app::avancer_de(&mut a, secondes(100));
    assert_eq!((equipe(&a, "raffineries"), raffinerie(&a)), ((0, 0), None));
    assert_eq!(au_travail(&a).0, soignants);
}

/// Un zombie dans la tile : tout le monde reste chez soi.
#[test]
fn personne_ne_sort_avec_un_zombie_a_cote() {
    let mut a = monde(COLONS, 2);
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let (e, local) = (a.world().resource::<TilesActives>().0[&T], [-490.0, 490.0]);
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    z.occupation[case(local).unwrap()] += 1;
    z.liste.push(Zombie::new(90_000, genre, local, 0.0));
    app::avancer_de(&mut a, secondes(75));
    assert_eq!(au_travail(&a), (0, 0.0));
    assert!(a.world().resource::<Emplois>().0.is_empty());
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris entre deux engagements.
#[test]
fn meme_hash_et_reprise() {
    let vivre = |threads| {
        let mut a = monde(COLONS, threads);
        app::avancer_de(&mut a, secondes(75));
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let donnees = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(catalogue(), donnees, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(70));
    app::avancer_de(&mut b, secondes(70));
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    assert!(au_travail(&c).0 > 0);
}
