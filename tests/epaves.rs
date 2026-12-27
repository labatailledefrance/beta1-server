//! Épaves des routes (B-05, SYSTEMES.md, véhicules) : elles ferment leurs cases, celles qui sont en travers coupent la
//! route une fois découvertes, aucune n'encombre une tile tenue au départ ; un engin en dégage une et en fait une
//! barricade. Celles qui peuvent repartir (véhicules civils trouvés) : une équipe la remet en route, y monte et la conduit ;
//! batterie à plat, il faut un véhicule à côté. Déterminisme et reprise d'un instantané.

mod commun;

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use beta1_common::geo::{Pos, TileId};
use beta1_common::graph::{RoadAttr, RoadGraph};
use beta1_common::protocol::{Consigne, CoupuresTile, ElementPose, RefusChantier, ZonePose};
use beta1_common::tile::sections::Road;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::{Construction, PoseJugee};
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::Depot;
use beta1_server::routes::coupures::DELAI;
use beta1_server::routes::grille::absolue;
use beta1_server::routes::vue::{PERIODE_VUE, VueCoupures};
use beta1_server::routes::{EN_SERVICE, Routes};
use beta1_server::tiles::terrain::{EpaveAuSol, P_PIETON, P_ZOMBIE, Terrain};
use beta1_server::tiles::{
    ActiverTile, DELAI_ACTIVATION, DELAI_DESACTIVATION, Debloquer, Publication, Rouverture, TileActive, TilesActives,
};
use beta1_server::unites::{Mobile, Ordre, OrdreJoueur, SansConducteur, Unite};
use beta1_server::vehicules::{Avaries, Carburant};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// La tile, telle qu'un scénario la désigne.
const LA_TILE: &str = "{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }";
/// Une épave tous les cent mètres, la moitié en travers.
const EPAVES: &str = r#"[epaves]
ecart = 100.0
parts = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0]
travers = 0.5
largeur_min = 5.0
libre = 1.6
empiete = 1.0
cout = 10
ressource = "vehicules-epaves"
[[epaves.modeles]]
modele = "epave-citadine"
longueur = 4.0
largeur = 1.75
hauteur = 1.3
poids = 1
pieces = 1
"#;
/// Un EBG, à 30 m au nord de la route.
const EBG: &str = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146460.0\ny = 6837530.0\nmembres = [\"ebg-vt\"]\n";

/// Deux chemins de 0 à 1 : la route qui traverse la tile d'ouest en est, et un détour par le nord (2).
fn graphe() -> RoadGraph {
    let au = |x: f32, y: f32| absolue(Pos { tile: T, local: [0.0; 2] }.offset([x, y])).map(|v| (v * 16.0) as i64);
    let noeuds = [au(-1400.0, 0.0), au(1400.0, 0.0), au(0.0, 1800.0)];
    let aretes: [(u32, u32, u32); 3] = [(0, 1, 2_800_000), (0, 2, 2_281_000), (2, 1, 2_281_000)];
    let bouts = |a: &(u32, u32, u32)| [a.0, a.1].map(|n| noeuds[n as usize].map(|v| v as i32));
    RoadGraph {
        nodes: noeuds.to_vec(),
        u: aretes.iter().map(|a| a.0).collect(),
        v: aretes.iter().map(|a| a.1).collect(),
        length_mm: aretes.iter().map(|a| a.2).collect(),
        ids: (1..=3).collect(),
        first_rank: vec![0; 3],
        attrs: vec![RoadAttr { nature: 2, importance: 3, width_dm: 60, ..Default::default() }; 3],
        structure_of: vec![None; 3],
        structures: vec![],
        geometry_start: (0..=3).map(|e| 2 * e).collect(),
        points: aretes.iter().flat_map(bouts).collect(),
        order: vec![2, 0, 1],
    }
}

/// La tile, le morceau de la route qui y passe, et le graphe.
fn publication() -> Arc<Publication> {
    let route = Road {
        id: 1,
        nature: 2,
        importance: 3,
        width_dm: 60,
        offset_dm: 9_000,
        length_dm: 28_000,
        points: vec![[-500.0, 0.0, 0.0], [500.0, 0.0, 0.0]],
        ..Road::default()
    };
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_route(t, &route));
    let compresser = |b: &[u8]| compress_to_vec(b, CompressionLevel::Fastest);
    std::fs::write(d.join("graphe.bin"), graphe().encode(compresser).unwrap()).unwrap();
    Arc::new(Publication::ouvrir(&d, 1).unwrap())
}

/// Le pays est tombé, sans zombie ; `actives` et `tenues` : des tiles du scénario ; `plus` : sa suite.
fn scene(p: &Arc<Publication>, actives: &str, tenues: &str, plus: &str) -> Monde {
    scene_de(p, EPAVES, actives, tenues, plus)
}

/// La même, avec ces règles des épaves.
fn scene_de(p: &Arc<Publication>, epaves: &str, actives: &str, tenues: &str, plus: &str) -> Monde {
    let scenario = format!(
        "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = [\"LAMB93\"]\n\
         tiles_actives = [{actives}]\nsans_zombie = [{tenues}]\n{plus}"
    );
    let c = commun::avec_objets("essai-epaves", &scenario, &[("epaves/epaves.toml", epaves)]);
    Monde::new(c, Some(p.clone()), "officiel").unwrap()
}

fn terrain(a: &App) -> Arc<Terrain> {
    let e = a.world().resource::<TilesActives>().0[&T];
    a.world().get::<TileActive>(e).unwrap().terrain.clone()
}

/// Les épaves en travers de la tile.
fn en_travers(a: &App) -> Vec<EpaveAuSol> {
    terrain(a).epaves.iter().filter(|x| x.barre).cloned().collect()
}

/// Par où un camion va d'un bout de la route à l'autre.
fn chemin(a: &App) -> Vec<u32> {
    let camion = a.world().resource::<Catalogue>().id_itineraire("camion").unwrap();
    let r = a.world().resource::<Routes>().0.clone().unwrap();
    r.chemin(camion, 0, 1).unwrap().noeuds
}

/// Ce que les clients voient des coupures de la tile.
fn vue(a: &mut App) -> CoupuresTile {
    app::avancer_de(a, PERIODE_VUE);
    let v = a.world().resource::<VueCoupures>().0.clone();
    (*v[&T].1).clone()
}

/// Dégage ces épaves, au tick suivant.
fn degager(a: &mut App, epaves: &[EpaveAuSol]) {
    let cases = epaves.iter().map(|x| beta1_server::tiles::terrain::case(x.centre).unwrap() as u32).collect();
    a.world_mut().write_message(Debloquer { tile: T, cases, de: Rouverture::Epaves });
}

fn constructions(a: &mut App) -> Vec<Construction> {
    a.world_mut().query::<&Construction>().iter(a.world()).cloned().collect()
}

/// L'EBG bâtit cet élément ; rend le refus, s'il y en a un.
fn construire(a: &mut App, genre: &str, local: [f32; 2]) -> Option<RefusChantier> {
    let construction = a.world().resource::<Catalogue>().id_construction(genre).unwrap().0;
    let elements = vec![ElementPose { construction, pos: Pos { tile: T, local }, cap: 0, niveau: 0 }];
    let zone = ZonePose::de(&elements).unwrap();
    let consigne = Consigne::Construire { elements, zone, jeton: 1 };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![0], consigne });
    app::avancer_de(a, 1);
    let messages = a.world().resource::<bevy::ecs::message::Messages<PoseJugee>>();
    messages.get_cursor().read(messages).last().unwrap().refus.first().map(|r| r.1)
}

/// Avance jusqu'à ce que `f` soit vrai des constructions, en pressant celles où l'on travaille.
fn presser_jusqu_a(a: &mut App, f: impl Fn(&[Construction]) -> bool) {
    for _ in 0..20 * 180 {
        app::avancer_de(a, 1);
        let mut q = a.world_mut().query::<&mut Construction>();
        for mut c in q.iter_mut(a.world_mut()).filter(|c| c.presents > 0 && c.manque.is_empty() && !c.batie()) {
            c.travail = c.duree - 1;
        }
        if f(&constructions(a)) {
            return;
        }
    }
    panic!("jamais : {:?}", constructions(a));
}

fn en_depot(a: &mut App) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource("vehicules-epaves").unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).flat_map(|d| d.stock.lots.iter()).filter(|(x, _)| *x == r).map(|(_, q)| *q).sum()
}

/// Tant que personne n'y est allé, on croit la route libre ; la tile en service, les épaves en travers la coupent, et on
/// s'en souvient quand il n'y a plus personne.
#[test]
fn on_decouvre_les_barrages_en_arrivant() {
    let mut a = app::app(scene(&publication(), "", "", ""), 2, false);
    app::avancer_de(&mut a, EN_SERVICE + DELAI);
    assert_eq!(chemin(&a), [0, 1]);
    a.world_mut().write_message(ActiverTile(T));
    app::avancer_de(&mut a, DELAI_ACTIVATION + DELAI + 5);
    let (t, barrages) = (terrain(&a), en_travers(&a));
    assert_eq!((t.epaves.len(), barrages.len()), (10, 7));
    for &k in t.epaves.iter().flat_map(|x| &x.cases) {
        assert_eq!((t.passage[k as usize] & (P_PIETON | P_ZOMBIE), t.encombree(k)), (0, true));
    }
    assert_eq!(chemin(&a), [0, 2, 1], "par le détour");
    let v = vue(&mut a);
    assert_eq!((v.barrages, v.epaves_degagees), (barrages.iter().map(|x| x.centre).collect(), vec![]));
    app::avancer_de(&mut a, DELAI_DESACTIVATION + 5);
    assert!(a.world().resource::<TilesActives>().0.is_empty());
    assert_eq!(chemin(&a), [0, 2, 1], "toujours là");
}

#[test]
fn aucune_epave_dans_une_tile_tenue() {
    let mut a = app::app(scene(&publication(), LA_TILE, LA_TILE, ""), 2, false);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 5);
    assert!(terrain(&a).epaves.is_empty());
    // Sans personne, elle s'endort avant que le réseau routier soit en service.
    app::avancer_de(&mut a, EN_SERVICE + DELAI);
    assert_eq!(chemin(&a), [0, 1]);
}

/// Un EBG tire de côté la dernière épave qui barre la route, puis en fait une barricade.
#[test]
fn un_engin_rouvre_la_route_et_fait_une_barricade() {
    let mut a = app::app(scene(&publication(), LA_TILE, "", EBG), 2, false);
    app::avancer_de(&mut a, EN_SERVICE + DELAI);
    assert_eq!(chemin(&a), [0, 2, 1]);
    // La plus proche de lui reste, les autres sont dégagées d'un coup.
    let mut barrages = en_travers(&a);
    let mut rangs: Vec<u32> = barrages.iter().map(|x| x.rang).collect();
    rangs.sort_unstable();
    let k = barrages.iter().position(|x| x.centre[0].abs() < 10.0).unwrap();
    let derniere = barrages.remove(k);
    degager(&mut a, &barrages);
    app::avancer_de(&mut a, 3 + DELAI);
    assert_eq!(chemin(&a), [0, 2, 1], "il en reste une");

    let [x, y] = derniere.centre;
    assert_eq!(construire(&mut a, "deblaiement-itineraire", [x, y + 40.0]), Some(RefusChantier::Rien));
    assert_eq!(construire(&mut a, "sacs-de-sable", [x, y]), Some(RefusChantier::Terrain), "sur une épave");
    assert_eq!(construire(&mut a, "deblaiement-itineraire", [x + 2.0, y]), None);
    presser_jusqu_a(&mut a, <[Construction]>::is_empty);
    app::avancer_de(&mut a, 3 + DELAI);
    assert_eq!(en_depot(&mut a), 1.0, "elle reste à côté");
    assert_eq!(chemin(&a), [0, 1], "la route est rouverte");
    let t = terrain(&a);
    assert!(t.epaves.iter().all(|x| !x.barre));
    assert!(derniere.cases.iter().all(|&k| t.passage[k as usize] & P_PIETON != 0));
    let v = vue(&mut a);
    assert_eq!((v.barrages.len(), v.epaves_degagees), (0, rangs));

    assert_eq!(construire(&mut a, "barricade-epaves", [x, y + 30.0]), None);
    presser_jusqu_a(&mut a, |c| c.iter().any(Construction::batie));
    assert_eq!(en_depot(&mut a), 0.0);
}

/// Toutes les épaves au bord peuvent repartir, à demi abîmées au plus ; `a_plat` : la batterie à plat.
fn qui_repartent(a_plat: bool) -> String {
    let batterie = if a_plat { 1.0 } else { 0.0 };
    format!(
        "{EPAVES}unite = \"citadine\"\n[epaves.remise]\npart = 1.0\nbatterie = {batterie:.1}\ncles = 0.0\na_sec = 0.0\n\
         reste = 0.5\ndegats = 0.4\nduree = 30.0\nduree_cles = 60.0\nduree_batterie = 10.0\ncables = 15.0\n"
    )
}

/// Trois fusiliers au nord de la route (numéros 0 à 2) et un VT4 (numéro 3).
const EQUIPE: &str = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146460.0\ny = 6837520.0\n\
                      membres = [\"fusilier\", \"fusilier\", \"fusilier\"]\n\
                      [[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146460.0\ny = 6837560.0\nmembres = [\"vt4\"]\n";

/// L'équipe, sur la tile en service, et l'épave au bord la plus proche d'elle.
fn equipe(p: &Arc<Publication>, a_plat: bool, threads: usize) -> (App, EpaveAuSol) {
    let mut a = app::app(scene_de(p, &qui_repartent(a_plat), LA_TILE, "", EQUIPE), threads, false);
    app::avancer_de(&mut a, 40);
    let t = terrain(&a);
    let au_bord = t.epaves.iter().filter(|x| x.trouvee.is_some());
    let x = au_bord.min_by_key(|x| (x.centre[0] + 40.0).abs() as u32).unwrap().clone();
    assert!(!x.barre);
    (a, x)
}

fn ordonner(a: &mut App, unites: &[u32], consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: unites.to_vec(), consigne });
    app::avancer_de(a, 1);
}

/// Où sont les unités au sol, et ce qu'elles font, par numéro.
fn au_sol(a: &mut App) -> BTreeMap<u32, (Unite, Pos, Ordre)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    q.iter(a.world()).map(|(u, m, o)| (u.numero, (*u, m.pos, *o))).collect()
}

/// Avance jusqu'à ce que `f` soit vrai, `duree` secondes au plus.
fn jusqu_a(a: &mut App, duree: u64, quoi: &str, f: impl Fn(&mut App) -> bool) {
    for _ in 0..duree * 4 {
        if f(a) {
            return;
        }
        app::avancer_de(a, 5);
    }
    panic!("pas en {duree} s : {quoi} ; {:?}", au_sol(a));
}

/// Celles qui travaillent à remettre une épave en route.
fn a_l_ouvrage(a: &mut App) -> Vec<u32> {
    let travaille = |o: &Ordre| matches!(o, Ordre::RemettreEnRoute { travail: Some(_), .. });
    au_sol(a).into_iter().filter(|(_, (.., o))| travaille(o)).map(|(n, _)| n).collect()
}

/// Une équipe remet une épave en route : une seule personne y travaille, l'épave quitte la chaussée sans rien laisser, la
/// voiture entre en jeu dans l'état où on l'a trouvée et dans leur formation ; elles y montent, et l'une d'elles conduit.
#[test]
fn une_epave_repart() {
    let (mut a, x) = equipe(&publication(), false, 2);
    let pos = Pos { tile: T, local: x.centre };
    let formation = au_sol(&mut a)[&0].0.formation;
    ordonner(&mut a, &[0, 1, 2], Consigne::RemettreEnRoute { pos, epave: x.rang });
    jusqu_a(&mut a, 400, "on y travaille", |a| !a_l_ouvrage(a).is_empty());
    assert_eq!((a_l_ouvrage(&mut a).len(), au_sol(&mut a).len()), (1, 4));
    // Le numéro suivant est celui de la voiture.
    jusqu_a(&mut a, 40, "la voiture", |a| au_sol(a).contains_key(&4));
    let (voiture, ou, _) = au_sol(&mut a)[&4];
    let citadine = a.world().resource::<Catalogue>().unites().iter().position(|t| t.id == "citadine").unwrap();
    assert_eq!((usize::from(voiture.genre.0), voiture.formation), (citadine, formation));
    assert!(ou.distance(pos) < 0.1);
    let etat = x.trouvee.unwrap();
    let litres =
        a.world_mut().query::<(&Unite, &Carburant)>().iter(a.world()).find(|(u, _)| u.numero == 4).unwrap().1.litres;
    assert!((litres - 45.0 * etat.reservoir).abs() < 1e-3 && litres > 0.0, "{litres} L");
    assert_eq!(a.world().resource::<Avaries>().perte(4), etat.perte);
    app::avancer_de(&mut a, 5);
    assert!(terrain(&a).epaves.iter().all(|e| e.rang != x.rang), "elle n'est plus là");
    assert_eq!((vue(&mut a).epaves_degagees, en_depot(&mut a)), (vec![x.rang], 0.0));

    // Tous à bord : elle roule ; tous descendus, elle ne bouge plus.
    let sans_conducteur = |a: &App| a.world().resource::<SansConducteur>().0.contains(&4);
    jusqu_a(&mut a, 60, "tous à bord", |a| au_sol(a).len() == 2);
    app::avancer_de(&mut a, 2);
    assert!(!sans_conducteur(&a));
    let cote = x.centre[1].signum();
    let but = pos.offset([0.0, 30.0 * cote]);
    ordonner(&mut a, &[4], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 120, "la voiture est arrivée", |a| au_sol(a)[&4].1.distance(but) < 5.0);
    ordonner(&mut a, &[4], Consigne::Debarquer);
    jusqu_a(&mut a, 30, "tous à terre", |a| au_sol(a).len() == 5);
    app::avancer_de(&mut a, 2);
    assert!(sans_conducteur(&a));
    let ici = au_sol(&mut a)[&4].1;
    ordonner(&mut a, &[4], Consigne::Rejoindre { but: pos });
    app::avancer_de(&mut a, 200);
    assert!(au_sol(&mut a)[&4].1.distance(ici) < 0.5, "personne au volant");
    // Envoyée avec un blindé, elle reste là, et il ne l'attend pas.
    let but = pos.offset([-30.0, 40.0 * cote]);
    ordonner(&mut a, &[3, 4], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 200, "le blindé est arrivé", |a| au_sol(a)[&3].1.distance(but) < 25.0);
    assert!(au_sol(&mut a)[&4].1.distance(ici) < 0.5);
}

/// Batterie à plat, rien ne se passe tant qu'aucun véhicule n'est à côté pour les câbles.
#[test]
fn batterie_a_plat() {
    let (mut a, x) = equipe(&publication(), true, 2);
    let pos = Pos { tile: T, local: x.centre };
    ordonner(&mut a, &[0], Consigne::RemettreEnRoute { pos, epave: x.rang });
    let pres = |a: &mut App| x.emprise.distance(au_sol(a)[&0].1) < 2.0;
    jusqu_a(&mut a, 400, "le fusilier y est", pres);
    app::avancer_de(&mut a, 200);
    assert!(a_l_ouvrage(&mut a).is_empty());
    // Dix mètres à l'écart de la route.
    ordonner(&mut a, &[3], Consigne::Rejoindre { but: pos.offset([0.0, 10.0 * x.centre[1].signum()]) });
    jusqu_a(&mut a, 200, "on y travaille", |a| a_l_ouvrage(a) == [0]);
    jusqu_a(&mut a, 50, "la voiture", |a| au_sol(a).contains_key(&4));
}

/// Une épave dégagée ne revient pas à la reprise, et la route reste coupée par les autres ; même suite à un et à huit
/// threads.
#[test]
fn reprise() {
    let p = publication();
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let jusqu_ici = |threads: usize| {
        let mut a = app::app(scene(&p, LA_TILE, "", EBG), threads, false);
        app::avancer_de(&mut a, 40);
        let premiere = en_travers(&a).remove(0);
        degager(&mut a, &[premiere]);
        app::avancer_de(&mut a, 5);
        a
    };
    let (a, mut b) = (jusqu_ici(1), jusqu_ici(8));
    assert_eq!(hash(&a), hash(&b));
    let mut m = scene(&p, LA_TILE, "", EBG);
    m.reprise = Some(commun::instantane(&mut b));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    assert_eq!((terrain(&c).epaves.len(), terrain(&c).passage == terrain(&b).passage), (9, true));
    commun::avancer_ensemble(&mut b, &mut c, 40);
}

/// Une équipe à l'ouvrage, puis la voiture qui entre en jeu : même suite après une reprise, à un et à huit threads.
#[test]
fn reprise_d_une_remise_en_route() {
    let p = publication();
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let jusqu_ici = |threads: usize| {
        let (mut a, x) = equipe(&p, false, threads);
        let pos = Pos { tile: T, local: x.centre };
        ordonner(&mut a, &[0, 1, 2], Consigne::RemettreEnRoute { pos, epave: x.rang });
        jusqu_a(&mut a, 400, "on y travaille", |a| !a_l_ouvrage(a).is_empty());
        app::avancer_de(&mut a, 100);
        a
    };
    let (a, mut b) = (jusqu_ici(1), jusqu_ici(8));
    assert_eq!(hash(&a), hash(&b));
    let mut m = scene_de(&p, &qui_repartent(false), LA_TILE, "", EQUIPE);
    m.reprise = Some(commun::instantane(&mut b));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // Trente secondes de travail, puis tous à bord.
    commun::avancer_ensemble(&mut b, &mut c, 900);
    assert!(au_sol(&mut c).contains_key(&4));
}
