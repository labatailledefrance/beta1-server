//! Vue des unités de l'état réseau, tenue par différences : à chaque tick de l'état, elle est
//! égale à la vue recalculée en entier, pendant que les unités marchent, sont avariées, gagnent
//! ou perdent un composant, embarquent, tirent et tombent ; et une unité immobile n'est pas revue,
//! même armée : sa recherche de cible ne marque pas son feu changé.

mod commun;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Attelage, Consigne, Tache, U_EN_MARCHE, U_MORDUE, U_TIRE};
use beta1_server::app::{self, Monde, Tick};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::reseau::etat::{PERIODE_ETAT, VueUnites, vue_complete};
use beta1_server::reseau::itineraires::Cache;
use beta1_server::reseau::{ReseauPlugin, Shared};
use beta1_server::sante::Sante;
use beta1_server::tiles::TilesActives;
use beta1_server::unites::depannage::Remorque;
use beta1_server::unites::{Attelages, Feu, Mobile, Mordue, OrdreJoueur, Place, Unite};
use beta1_server::vehicules::Avaries;
use beta1_server::zombies::{Zombie, Zombies};

/// Tile des unités et sa voisine au nord (tiles d'essai : bâti pour i < 100, rivière en j = 250).
const T: TileId = TileId { ix: 146, iy: 6837 };
const NORD: TileId = TileId { ix: 146, iy: 6838 };

/// Un atelier au nord du Leclerc, un dépôt de pièces et un mécanicien.
const ATELIER: &str = r#"
[[scenario.constructions]]
type = "atelier-maintenance"
zone = "LAMB93"
x = 146600.0
y = 6837630.0
[[scenario.depots]]
zone = "LAMB93"
x = 146640.0
y = 6837630.0
rayon = 10.0
stocks = { "pieces-detachees" = 1000.0, "lubrifiants-et-liquides-techniques" = 100.0 }
[[scenario.groupes]]
zone = "LAMB93"
x = 146610.0
y = 6837600.0
rayon_degage = 0.0
membres = ["mecanicien"]
"#;

/// Mod `base` et un scénario d'essai : un VBCI et quatre fusiliers, un Leclerc à 100 m, sans zombie ; `plus` au scénario.
fn catalogue(plus: &str) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-vue/scenarios")).unwrap();
    std::fs::write(d.join("essai-vue/mod.toml"), "id = \"essai-vue\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n")
        .unwrap();
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6838] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
rayon_degage = 0.0
membres = ["vbci", "fusilier", "fusilier", "fusilier", "fusilier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146600.0
y = 6837600.0
rayon_degage = 0.0
membres = ["leclerc"]
"#;
    std::fs::write(d.join("essai-vue/scenarios/officiel.toml"), format!("{scenario}{plus}")).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-vue".to_owned()]).unwrap()
}

/// Monde avec le plugin réseau (sans écoute), après 40 ticks.
fn monde() -> App {
    monde_avec("")
}

/// Le même, `plus` ajouté au scénario.
fn monde_avec(plus: &str) -> App {
    let m = Monde::new(catalogue(plus), Some(commun::ouvrir(&[&[T, NORD]])), "officiel").unwrap();
    let shared = Arc::new(Shared::new(
        m.camera(),
        m.depart(),
        m.catalogue.octets().to_vec(),
        m.catalogue.affichage.octets().to_vec(),
    ));
    let mut a = app::app(m, 2, false);
    a.add_plugins(ReseauPlugin(shared));
    a.init_resource::<FeuxChanges>().add_systems(Last, compter_feux);
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, 40);
    a
}

/// Plus grand nombre de feux marqués changés en un tick.
#[derive(Resource, Debug, Default)]
struct FeuxChanges(usize);

fn compter_feux(changes: Query<(), Changed<Feu>>, mut n: ResMut<FeuxChanges>) {
    n.0 = n.0.max(changes.iter().count());
}

/// Ce qu'une suite de passages a montré.
#[derive(Debug, Default)]
struct Bilan {
    /// Plus grand nombre d'unités revues à un passage.
    revues: usize,
    /// Drapeaux vus sur au moins une unité.
    drapeaux: u8,
}

/// Avance de `ticks` ticks ; à chaque tick de l'état, la vue par différences est la vue complète.
fn avancer_en_comparant(a: &mut App, cache: &mut Cache, ticks: u64) -> Bilan {
    let mut b = Bilan::default();
    for _ in 0..ticks {
        app::avancer_de(a, 1);
        let tick = a.world().resource::<Tick>().0;
        if !tick.is_multiple_of(PERIODE_ETAT) {
            continue;
        }
        let (unites, itineraires) = vue_complete(a.world_mut(), cache);
        let v = a.world().resource::<VueUnites>();
        assert_eq!(**v.unites(), unites, "unités au tick {tick}");
        assert_eq!(**v.itineraires(), itineraires, "itinéraires au tick {tick}");
        b.revues = b.revues.max(v.revues());
        b.drapeaux |= unites.iter().fold(0, |d, u| d | u.drapeaux);
    }
    b
}

/// Numéro, entité et position des unités d'un type.
fn unites(a: &mut App, genre: &str) -> Vec<(u32, Entity, Pos)> {
    let g = commun::base().id_unite(genre).unwrap();
    let mut q = a.world_mut().query::<(Entity, &Unite, &Mobile)>();
    let mut v: Vec<_> =
        q.iter(a.world()).filter(|(_, u, _)| u.genre == g).map(|(e, u, m)| (u.numero, e, m.pos)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Pose des zombies en arc de cercle autour de `centre`, à `rayon` m, tournés vers lui.
fn poser_zombies(a: &mut App, centre: Pos, rayon: f32, ids: std::ops::Range<u32>) {
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let n = ids.len() as f32;
    for (k, id) in ids.enumerate() {
        let x = std::f32::consts::PI * (0.25 + 0.5 * k as f32 / n);
        let Pos { tile, local } = centre.offset([rayon * x.cos(), rayon * x.sin()]).normalized();
        let e = a.world().resource::<TilesActives>().0[&tile];
        let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
        let c = beta1_server::tiles::terrain::case(local).unwrap();
        z.occupation[c] += 1;
        z.liste.push(Zombie::new(id, genre, local, x + std::f32::consts::PI));
    }
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

#[test]
fn la_vue_par_differences_est_la_vue_complete() {
    let mut a = monde();
    // Le cache de la référence, gardé comme celui de la vue d'un passage à l'autre.
    let mut c = Cache::default();
    // Au repos : la vue de départ faite, plus personne n'est revu.
    avancer_en_comparant(&mut a, &mut c, 40);
    a.world_mut().resource_mut::<FeuxChanges>().0 = 0;
    let calme = avancer_en_comparant(&mut a, &mut c, 40).revues;
    let total = a.world().resource::<VueUnites>().unites().len();
    eprintln!("au repos : {calme} unités revues au plus sur {total}");
    assert_eq!(total, 6);
    assert_eq!(calme, 0, "une unité immobile n'est pas revue");
    assert_eq!(a.world().resource::<FeuxChanges>().0, 0, "la recherche de cible ne marque pas le feu changé");

    // Le Leclerc part vers le nord : position, intention, trajet, itinéraire.
    let (leclerc, _, p) = unites(&mut a, "leclerc")[0];
    ordonner(&mut a, vec![leclerc], Consigne::Rejoindre { but: p.offset([0.0, 150.0]) });
    let b = avancer_en_comparant(&mut a, &mut c, 60);
    assert!(b.drapeaux & U_EN_MARCHE != 0, "le Leclerc a roulé");

    // Le VBCI est avarié, puis réparé.
    let (vbci, _, _) = unites(&mut a, "vbci")[0];
    a.world_mut().resource_mut::<Avaries>().0.insert(vbci, 90);
    avancer_en_comparant(&mut a, &mut c, 10);
    let perte = |a: &App| {
        let v = a.world().resource::<VueUnites>();
        v.unites().iter().find(|u| u.numero == vbci).and_then(|u| u.vehicule).map(|e| e.perte)
    };
    assert_eq!(perte(&a), Some(90));
    a.world_mut().resource_mut::<Avaries>().0.remove(&vbci);
    avancer_en_comparant(&mut a, &mut c, 10);
    assert_eq!(perte(&a), Some(0));

    // Il remorque le Leclerc, puis le dételle.
    let attelages = |a: &App| {
        let v = a.world().resource::<VueUnites>();
        [vbci, leclerc].map(|n| v.unites().iter().find(|u| u.numero == n).and_then(|u| u.vehicule).unwrap().attelage)
    };
    let genre = commun::base().id_unite("leclerc").unwrap();
    let remorque = Remorque { numero: leclerc, genre, place: Place::Barre };
    a.world_mut().resource_mut::<Attelages>().0.insert(vbci, remorque);
    avancer_en_comparant(&mut a, &mut c, 10);
    assert_eq!(attelages(&a), [Attelage::Tracteur, Attelage::Remorque]);
    a.world_mut().resource_mut::<Attelages>().0.clear();
    avancer_en_comparant(&mut a, &mut c, 10);
    assert_eq!(attelages(&a), [Attelage::Libre; 2]);

    // Composants facultatifs ajoutés puis retirés sans marque de changement : morsure, feu, santé.
    let fusiliers = unites(&mut a, "fusilier");
    assert_eq!(fusiliers.len(), 4);
    let e = fusiliers[0].1;
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let mordu = |a: &App| {
        let v = a.world().resource::<VueUnites>();
        v.unites().iter().find(|u| u.numero == fusiliers[0].0).map(|u| u.drapeaux & U_MORDUE != 0)
    };
    a.world_mut().entity_mut(e).insert(Mordue { depuis: 0, au: u64::MAX, genre });
    avancer_en_comparant(&mut a, &mut c, 4);
    assert_eq!(mordu(&a), Some(true));
    a.world_mut().entity_mut(e).remove::<Mordue>();
    avancer_en_comparant(&mut a, &mut c, 4);
    assert_eq!(mordu(&a), Some(false));
    a.world_mut().entity_mut(e).remove::<Feu>();
    avancer_en_comparant(&mut a, &mut c, 4);
    a.world_mut().entity_mut(e).remove::<Sante>();
    avancer_en_comparant(&mut a, &mut c, 4);

    // Deux fusiliers embarquent dans le VBCI : ils sortent de la vue.
    ordonner(&mut a, vec![fusiliers[2].0, fusiliers[3].0], Consigne::Embarquer { vehicule: vbci });
    avancer_en_comparant(&mut a, &mut c, 200);
    assert_eq!(unites(&mut a, "fusilier").len(), 2, "deux fusiliers à bord");
    assert_eq!(a.world().resource::<VueUnites>().unites().len(), 4);

    // Des zombies sur les deux autres : ils tirent, puis tombent.
    poser_zombies(&mut a, fusiliers[1].2, 25.0, 1000..1040);
    let b = avancer_en_comparant(&mut a, &mut c, 400);
    let debout = unites(&mut a, "fusilier").len();
    eprintln!("combat : {b:?}, {debout} fusiliers debout");
    assert!(b.drapeaux & U_TIRE != 0, "ils ont tiré");
    assert!(a.world().resource::<FeuxChanges>().0 > 0, "un coup marque le feu changé");
    assert!(debout < 2, "un fusilier au moins est tombé");
}

/// Rien de lui ne change quand il se met au travail, ni quand il le quitte : la vue le montre quand même.
#[test]
fn un_mecanicien_se_voit_au_travail() {
    let mut a = monde_avec(ATELIER);
    let mut cache = Cache::default();
    let (char, ..) = unites(&mut a, "leclerc")[0];
    let (mecanicien, ..) = unites(&mut a, "mecanicien")[0];
    let tache = |a: &App| {
        let v = a.world().resource::<VueUnites>();
        v.unites().iter().find(|u| u.numero == mecanicien).unwrap().tache
    };
    avancer_en_comparant(&mut a, &mut cache, 40);
    assert_eq!(tache(&a), Tache::Tenir);
    a.world_mut().resource_mut::<Avaries>().0.insert(char, 40);
    avancer_en_comparant(&mut a, &mut cache, 60);
    assert_eq!(tache(&a), Tache::Reparer);
    a.world_mut().resource_mut::<Avaries>().0.remove(&char);
    avancer_en_comparant(&mut a, &mut cache, 60);
    assert_eq!(tache(&a), Tache::Tenir);
}
