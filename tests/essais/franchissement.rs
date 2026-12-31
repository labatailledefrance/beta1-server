//! Cours d'eau et ponts du génie (A-08, CONSTRUCTIONS.md, franchissement) : un fleuve arrête tout le monde, un gué
//! ralentit ; où un pont tient, un pont flottant bâti module après module et replié par la fin, un pont d'assaut
//! déplié et repris par son SPRAT ; déterminisme et reprise d'un instantané.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, ElementPose, RefusChantier, ZonePose};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::{Construction, PoseJugee};
use beta1_server::logistique::{Cargaison, Depot};
use beta1_server::tiles::terrain::{P_EAU, P_PIETON, case};
use beta1_server::tiles::{Publication, TileActive, TilesActives};
use beta1_server::unites::{Mobile, OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Où vont les unités, à l'est du cours d'eau (il commence à x = 0).
const EST: Pos = Pos { tile: T, local: [90.0, 100.0] };
/// Largeur du fleuve, en cases de 2 m : 40 m, cinq modules de pont flottant.
const FLEUVE: usize = 20;
/// Milieux des cinq modules, d'une berge à l'autre.
const MODULES: [f32; 5] = [-1.0, 9.0, 19.0, 29.0, 39.0];
/// Le chef et les huit sapeurs du groupe.
const GROUPE: std::ops::Range<u32> = 0..9;

/// Un groupe de ces membres, à 60 m à l'ouest du cours d'eau.
fn groupe(membres: &[&str]) -> String {
    format!("[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146440.0\ny = 6837600.0\nmembres = {membres:?}\n")
}

/// Un groupe du génie, et un dépôt qui a cinq modules de pont flottant.
fn genie() -> String {
    let depot = "[[scenario.depots]]\nzone = \"LAMB93\"\nx = 146470.0\ny = 6837600.0\nrayon = 80.0\n\
                 stocks = { \"modules-de-pont-flottant\" = 5.0 }\n";
    let membres = std::iter::once("chef-de-groupe").chain(std::iter::repeat_n("sapeur", 8));
    groupe(&membres.collect::<Vec<_>>()) + depot
}

/// Le pont flottant entier, bâti au départ.
fn pont() -> String {
    let module = |x: &f32| {
        let x = 146_500.0 + f64::from(*x);
        format!(
            "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837600.0\ntype = \"pont-flottant\"\n\
             cap = 90.0\n"
        )
    };
    MODULES.iter().map(module).collect()
}

/// Une plaine et un cours d'eau de `largeur` cases.
fn plaine(largeur: usize) -> Arc<Publication> {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_fleuve(t, largeur));
    Arc::new(Publication::ouvrir(&d, 4).unwrap())
}

/// Sans zombie dans cette plaine ; `plus` : la suite du scénario.
fn scene(plaine: &Arc<Publication>, plus: &str) -> Monde {
    let scenario = format!(
        "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
         tiles_actives = [{{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }}]\n{plus}"
    );
    Monde::new(commun::avec_scenario("essai-franchissement", &scenario), Some(plaine.clone()), "officiel").unwrap()
}

fn monde(threads: usize, largeur: usize, plus: &str) -> App {
    let mut a = app::app(scene(&plaine(largeur), plus), threads, false);
    app::avancer_de(&mut a, 40);
    assert!(a.should_exit().is_none());
    a
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Pose ces éléments (type, x), à l'ordonnée des unités, axe d'une berge à l'autre.
fn poser(a: &mut App, unites: Vec<u32>, elements: &[(&str, f32)]) {
    let c = a.world().resource::<Catalogue>();
    let element = |&(nom, x): &(&str, f32)| ElementPose {
        construction: c.id_construction(nom).unwrap().0,
        pos: Pos { tile: T, local: [x, 100.0] },
        cap: 0,
        niveau: 0,
    };
    let elements: Vec<ElementPose> = elements.iter().map(element).collect();
    let zone = ZonePose::de(&elements).unwrap();
    ordonner(a, unites, Consigne::Construire { elements, zone, jeton: 0 });
}

/// Abscisse d'une unité.
fn x(a: &mut App, numero: u32) -> f32 {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).find(|(u, _)| u.numero == numero).unwrap().1.pos.local[0]
}

fn constructions(a: &mut App) -> Vec<Construction> {
    let mut v: Vec<Construction> = a.world_mut().query::<&Construction>().iter(a.world()).cloned().collect();
    v.sort_unstable_by_key(|c| c.numero);
    v
}

/// Passage de la case en (`x`, 101).
fn passage(a: &mut App, x: f32) -> u8 {
    let e = a.world().resource::<TilesActives>().0[&T];
    a.world().get::<TileActive>(e).unwrap().terrain.passage[case([x, 101.0]).unwrap()]
}

/// Ce que les dépôts ont de la ressource `nom`.
fn en_depot(a: &mut App, nom: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(nom).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).flat_map(|d| d.stock.lots.iter()).filter(|(x, _)| *x == r).map(|(_, q)| *q).sum()
}

/// Avance jusqu'à ce que `f` soit vrai, `max` ticks au plus.
fn jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("condition jamais remplie en {max} ticks : {:?}", constructions(a));
}

/// Un tick, où les chantiers servis touchent à leur fin : l'essai ne dure pas tout l'ouvrage.
fn presser(a: &mut App) {
    let mut q = a.world_mut().query::<&mut Construction>();
    for mut c in q.iter_mut(a.world_mut()) {
        if c.presents >= 4 && c.manque.is_empty() && !c.batie() {
            c.travail = if c.demontage { c.travail.min(20) } else { c.travail.max(c.duree - 20) };
        }
    }
    app::avancer_de(a, 1);
}

/// Presse les chantiers jusqu'à ce que `f` soit vrai ; rend l'ordre où les constructions ont été bâties, ou ont disparu.
fn presser_jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&[Construction]) -> bool) -> Vec<u32> {
    let mut ordre = Vec::new();
    let mut avant = constructions(a);
    for _ in 0..max {
        presser(a);
        let ici = constructions(a);
        for c in &avant {
            let devenue = ici.iter().find(|x| x.numero == c.numero);
            if devenue.is_none_or(|x| x.batie() && !c.batie()) {
                ordre.push(c.numero);
            }
        }
        avant = ici;
        if f(&avant) {
            return ordre;
        }
    }
    panic!("condition jamais remplie en {max} ticks : {avant:?}");
}

#[test]
fn un_fleuve_arrete_tout_le_monde() {
    // Chacun dans son monde : ensemble, le sapeur monterait dans le VT4.
    for unite in ["sapeur", "vt4"] {
        let mut a = monde(1, FLEUVE, &groupe(&[unite]));
        ordonner(&mut a, vec![0], Consigne::Rejoindre { but: EST });
        for _ in 0..20 * 90 {
            app::avancer_de(&mut a, 1);
            assert!(x(&mut a, 0) < 0.0, "{unite} dans l'eau");
        }
    }
}

#[test]
fn un_gue_se_passe_au_ralenti() {
    let mut a = monde(1, 2, &groupe(&["sapeur"]));
    ordonner(&mut a, vec![0], Consigne::Rejoindre { but: EST });
    let [mut a_sec, mut dans_l_eau] = [0u32; 2];
    jusqu_a(&mut a, 20 * 180, |a| {
        let x = x(a, 0);
        a_sec += u32::from((-14.0..-10.0).contains(&x));
        dans_l_eau += u32::from((0.0..4.0).contains(&x));
        x > 80.0
    });
    let rapport = dans_l_eau as f32 / a_sec as f32;
    let allure = a.world().resource::<Catalogue>().eaux().unwrap().allure;
    assert!((rapport * allure - 1.0).abs() < 0.1, "{dans_l_eau} ticks dans l'eau, {a_sec} à sec");
}

#[test]
fn ou_un_pont_tient() {
    let mut a = monde(1, FLEUVE, &genie());
    // Au milieu du fleuve sans rien avant lui ; un pont d'assaut trop court ; un pont flottant à sec ; puis le premier
    // module, depuis la berge, et celui qui le suit.
    let elements = [
        ("pont-flottant", 19.0),
        ("pont-assaut", 20.0),
        ("pont-flottant", -40.0),
        ("pont-flottant", -1.0),
        ("pont-flottant", 9.0),
    ];
    poser(&mut a, vec![], &elements);
    app::avancer_de(&mut a, 1);
    assert_eq!(constructions(&mut a).len(), 2);
    let messages = a.world().resource::<bevy::ecs::message::Messages<PoseJugee>>();
    let jugees: Vec<PoseJugee> = messages.get_cursor().read(messages).cloned().collect();
    let refus = vec![(0, RefusChantier::Appui), (1, RefusChantier::Terrain), (2, RefusChantier::Terrain)];
    assert_eq!(jugees[0].refus, refus);
}

#[test]
fn un_pont_flottant_avance_depuis_la_berge() {
    let mut a = monde(1, FLEUVE, &genie());
    poser(&mut a, GROUPE.collect(), &MODULES.map(|x| ("pont-flottant", x)));
    let baties = presser_jusqu_a(&mut a, 20 * 600, |c| c.iter().all(Construction::batie));
    let numeros: Vec<u32> = constructions(&mut a).iter().map(|c| c.numero).collect();
    assert_eq!((numeros.len(), &baties), (5, &numeros), "depuis la berge, l'un après l'autre");
    assert_eq!(en_depot(&mut a, "modules-de-pont-flottant"), 0.0);
    app::avancer_de(&mut a, 2);
    assert_eq!(passage(&mut a, 20.0) & (P_PIETON | P_EAU), P_PIETON, "on y passe à sec");
    // Un sapeur passe en face.
    ordonner(&mut a, vec![1], Consigne::Rejoindre { but: EST });
    jusqu_a(&mut a, 20 * 180, |a| x(a, 1) > 85.0);
}

#[test]
fn un_pont_flottant_se_replie_par_la_fin() {
    let mut a = monde(1, FLEUVE, &(genie() + &pont()));
    // Un seul module désigné : tout le pont se replie. Ses modules ont les premiers numéros.
    let groupe: Vec<u32> = GROUPE.map(|n| n + 5).collect();
    ordonner(&mut a, groupe.clone(), Consigne::Demonter { constructions: vec![1], annuler: false });
    let replies = presser_jusqu_a(&mut a, 20 * 600, <[Construction]>::is_empty);
    assert_eq!(replies, vec![4, 3, 2, 1, 0]);
    app::avancer_de(&mut a, 3);
    assert_eq!(en_depot(&mut a, "modules-de-pont-flottant"), 10.0);
    assert_eq!(passage(&mut a, 20.0) & (P_PIETON | P_EAU), P_EAU, "l'eau est revenue");
    assert!(groupe.iter().all(|&n| x(&mut a, n) < 0.0), "personne n'est resté sur l'eau");
}

#[test]
fn un_sprat_deplie_son_pont_et_le_reprend() {
    let mut a = monde(1, 8, &(groupe(&["sprat"]) + &groupe(&["vt4"])));
    let travures = |a: &mut App| -> f32 {
        let mut q = a.world_mut().query::<(&Unite, &Cargaison)>();
        q.iter(a.world()).find(|(u, _)| u.numero == 0).unwrap().1.stock.lots.iter().map(|l| l.1).sum()
    };
    assert_eq!(travures(&mut a), 2.0, "il part avec un pont");
    poser(&mut a, vec![0], &[("pont-assaut", 8.0)]);
    presser_jusqu_a(&mut a, 20 * 180, |c| c.first().is_some_and(Construction::batie));
    assert_eq!(travures(&mut a), 0.0);
    ordonner(&mut a, vec![1], Consigne::Rejoindre { but: EST });
    jusqu_a(&mut a, 20 * 120, |a| x(a, 1) > 80.0);
    let pont = constructions(&mut a)[0].numero;
    ordonner(&mut a, vec![0], Consigne::Demonter { constructions: vec![pont], annuler: false });
    presser_jusqu_a(&mut a, 20 * 120, <[Construction]>::is_empty);
    app::avancer_de(&mut a, 3);
    assert_eq!(en_depot(&mut a, "travures-de-pont"), 2.0, "entières, à recharger");
    let mut q = a.world_mut().query::<&Depot>();
    assert!(q.iter(a.world()).all(|d| d.pos.local[0] < 0.0), "de son côté de l'eau");
}

#[test]
fn meme_hash_quel_que_soit_le_nombre_de_threads() {
    let hash = |threads| {
        let mut a = monde(threads, FLEUVE, &genie());
        commun::hacher_a_chaque_tick(&mut a);
        poser(&mut a, GROUPE.collect(), &MODULES.map(|x| ("pont-flottant", x)));
        presser_jusqu_a(&mut a, 20 * 600, |c| c.iter().filter(|c| c.batie()).count() == 2);
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(16));
}

/// Un instantané pris pendant que le pont se replie et qu'une unité y passe : le monde repris retrouve les cases du pont,
/// et ses unités, leur chemin.
#[test]
fn reprise_exacte_sur_un_pont() {
    let (plaine, plus) = (plaine(FLEUVE), genie() + &pont());
    let mut a = app::app(scene(&plaine, &plus), 1, false);
    app::avancer_de(&mut a, 40);
    ordonner(&mut a, vec![5], Consigne::Rejoindre { but: EST });
    ordonner(&mut a, (6..14).collect(), Consigne::Demonter { constructions: vec![4], annuler: false });
    jusqu_a(&mut a, 20 * 180, |a| x(a, 5) > 5.0);
    let mut m = scene(&plaine, &plus);
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 4, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 600);
}
