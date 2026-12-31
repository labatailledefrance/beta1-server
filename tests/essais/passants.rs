//! Gens dans les rues (A-14, A-15), colons ou habitants de l'outre-mer : ils sortent là où un joueur regarde, par les
//! rues, d'une porte à l'autre ; ni sans joueur, ni avec des zombies à côté ; et le monde n'en dépend pas.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::graph::{RoadAttr, RoadGraph};
use beta1_common::protocol::{Passant, Sortie};
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::colons::{Colonies, Installes, Logement, Mairies};
use beta1_server::passants::Passants;
use beta1_server::reseau::{ReseauPlugin, Shared};
use beta1_server::routes::grille::absolue;
use beta1_server::routes::{Reseau, Routes};
use beta1_server::tiles::terrain::case;
use beta1_server::tiles::{Publication, TilesActives};
use beta1_server::zombies::{Zombie, Zombies};

const T: TileId = TileId { ix: 146, iy: 6837 };
const COMMUNE: u32 = 29_155;
const MAISONS: [commun::Maison; 2] =
    [(3, [[0.0, -300.0], [10.0, -290.0]], 60), (5, [[40.0, -300.0], [50.0, -290.0]], 60)];
/// Colons de chaque maison : assez pour que plusieurs sortent chaque minute.
const COLONS: u32 = 3_000;

/// À La Réunion, deux immeubles au bord de la même rue : assez de monde pour que plusieurs sortent chaque minute.
const REUNION: TileId = TileId { ix: 3 * 2048 + 338, iy: 7_690 };
const IMMEUBLES: [commun::Maison; 2] =
    [(3, [[0.0, -300.0], [100.0, -200.0]], 600), (5, [[200.0, -300.0], [300.0, -200.0]], 600)];

const fn en(tile: TileId, x: f32, y: f32) -> Pos {
    Pos { tile, local: [x, y] }
}
const fn mairie(tile: TileId) -> Pos {
    en(tile, 400.0, -310.0)
}
const PORTES: [Pos; 2] = [en(T, 5.0, -301.0), en(T, 45.0, -301.0)];

/// Une rue droite dans la tile `t`, au sud des maisons et de la mairie.
fn rue(c: &Catalogue, t: TileId) -> Reseau {
    let bouts = [en(t, -450.0, -320.0), en(t, 450.0, -320.0)].map(|p| absolue(p).map(|x| (x * 16.0) as i64));
    let graphe = RoadGraph {
        nodes: bouts.to_vec(),
        u: vec![0],
        v: vec![1],
        length_mm: vec![900_000],
        ids: vec![1],
        first_rank: vec![0],
        attrs: vec![RoadAttr { nature: 2, importance: 4, ..Default::default() }],
        structure_of: vec![None],
        structures: Vec::new(),
        geometry_start: vec![0, 2],
        points: bouts.map(|p| p.map(|x| x as i32)).to_vec(),
        order: vec![0, 1],
    };
    Reseau::construire(graphe, c.itineraires())
}

/// Le monde, ses deux maisons pleines, sa rue et sa mairie ; et de quoi y regarder.
fn monde() -> (App, Arc<Shared>) {
    let (mut a, shared) = sans_colons(T);
    let depuis = tick(&a);
    for ((b, ..), porte) in MAISONS.into_iter().zip(PORTES) {
        let logement = Logement { cle: (T, b), porte: porte.local, commune: COMMUNE, places: COLONS };
        a.world_mut().write_message(Installes { logement, nombre: COLONS, depuis, arrivee: depuis + 1 });
    }
    app::avancer_de(&mut a, secondes(1));
    (a, shared)
}

/// Le monde sans colon, sa rue et sa mairie dans la tile `ici`.
fn sans_colons(ici: TileId) -> (App, Arc<Shared>) {
    let scenario = "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
                    tiles_actives = [{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }]\n";
    let c = commun::avec_scenario("essai-passants", scenario);
    let d = commun::dossier();
    let maisons = |t| if t == T { MAISONS } else { IMMEUBLES };
    commun::publication_de(&d, &[&[T], &[REUNION]], |t| commun::tile_village(t, &maisons(t), COMMUNE));
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let reseau = Arc::new(rue(&c, ici));
    let m = Monde::new(c, Some(p), "officiel").unwrap();
    let (catalogue, affichage) = (m.catalogue.octets().to_vec(), m.catalogue.affichage.octets().to_vec());
    let shared = Arc::new(Shared::new(m.camera(), m.depart(), catalogue, affichage));
    let mut a = app::app(m, 1, false);
    a.add_plugins(ReseauPlugin(shared.clone()));
    app::avancer_de(&mut a, secondes(2));
    a.insert_resource(Mairies([(COMMUNE, mairie(ici))].into()));
    a.insert_resource(Routes(Some(reseau)));
    (a, shared)
}

fn tick(a: &App) -> u64 {
    a.world().resource::<Tick>().0
}

/// Avance de `s` secondes sous les yeux d'un joueur, s'il `regarde` une tile : sans connexion, sa vue s'oublie à chaque
/// état.
fn avancer(a: &mut App, shared: &Shared, s: u64, regarde: Option<TileId>) {
    for _ in 0..secondes(s) {
        if let Some(t) = regarde {
            shared.poser_vue(1, en(t, 0.0, 0.0));
        }
        app::avancer_de(a, 1);
    }
}

/// Avance, sous les yeux d'un joueur, jusqu'à ce que `n` personnes soient dehors dans la tile `t` : leurs chemins se
/// cherchent en tâche de fond, au temps réel.
fn attendre(a: &mut App, shared: &Shared, t: TileId, n: usize) -> Vec<Passant> {
    for _ in 0..200 {
        avancer(a, shared, 1, Some(t));
        if let Some(v) = dehors(a, t).filter(|v| v.len() >= n) {
            return v;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("toujours moins de {n} personnes dehors : {:?}", dehors(a, t));
}

/// Ceux qui sont dehors ; `None` : la tile n'est pas suivie.
fn dehors(a: &App, t: TileId) -> Option<Vec<Passant>> {
    a.world().resource::<Passants>().0.get(&t).map(|(_, x)| x.passants.clone())
}

#[test]
fn ils_sortent_sous_les_yeux_d_un_joueur() {
    let (mut a, shared) = monde();
    avancer(&mut a, &shared, 3, None);
    assert_eq!(dehors(&a, T), None, "personne ne regarde");
    let vus = attendre(&mut a, &shared, T, 4);
    let colonies = a.world().resource::<Colonies>();
    for p in &vus {
        let chez = MAISONS.iter().position(|m| colonies.habitants((T, m.0)).iter().any(|c| c.numero == p.numero));
        let porte = PORTES[chez.expect("un habitant")];
        let points = p.trajet.points();
        let (debut, fin) = (points[0], points[points.len() - 1]);
        let (ici, la) = if p.retour { (fin, debut) } else { (debut, fin) };
        assert!(ici.distance(porte) < 0.2, "{p:?}");
        let buts = match p.sortie {
            Sortie::Mairie => vec![mairie(T)],
            Sortie::Voisin => PORTES.into_iter().filter(|x| *x != porte).collect(),
            Sortie::Travail => vec![],
        };
        assert!(buts.iter().any(|b| b.distance(la) < 0.2), "{p:?}");
        // Par la rue.
        assert!(points.iter().any(|x| (x.local[1] + 320.0).abs() < 0.2), "{p:?}");
    }
    // Le joueur s'en va : la tile n'est plus suivie.
    avancer(&mut a, &shared, 2, None);
    assert_eq!(dehors(&a, T), None);
}

#[test]
fn personne_dehors_avec_un_zombie_a_cote() {
    let (mut a, shared) = monde();
    attendre(&mut a, &shared, T, 1);
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    let ici = [-400.0, 400.0];
    z.occupation[case(ici).unwrap()] += 1;
    z.liste.push(Zombie::new(90_000, genre, ici, 0.0));
    avancer(&mut a, &shared, 2, Some(T));
    assert_eq!(dehors(&a, T), Some(vec![]));
}

#[test]
fn le_monde_ne_depend_pas_de_qui_regarde() {
    let (mut vu, joueur) = monde();
    commun::hacher_a_chaque_tick(&mut vu);
    attendre(&mut vu, &joueur, T, 4);
    avancer(&mut vu, &joueur, 65, Some(T));
    let (mut seul, personne) = monde();
    commun::hacher_a_chaque_tick(&mut seul);
    let ticks = tick(&vu) - tick(&seul);
    app::avancer_de(&mut seul, ticks);
    assert!(dehors(&seul, T).is_none() && personne.vues().centres().is_empty());
    let hash = |a: &App| (tick(a), commun::hash(a));
    assert_eq!(hash(&vu), hash(&seul));
}

/// Outre-mer, personne n'a de dossier : ceux qu'on voit se déduisent des immeubles.
#[test]
fn outre_mer_les_habitants_sortent_de_chez_eux() {
    let (mut a, shared) = sans_colons(REUNION);
    commun::hacher_a_chaque_tick(&mut a);
    let vus = attendre(&mut a, &shared, REUNION, 4);
    assert!(a.world().resource::<Colonies>().est_vide());
    let portes = [50.0, 250.0].map(|x| en(REUNION, x, -301.0));
    for p in &vus {
        let points = p.trajet.points();
        let bouts = [points[0], points[points.len() - 1]];
        let (ici, la) = if p.retour { (bouts[1], bouts[0]) } else { (bouts[0], bouts[1]) };
        assert!(portes.iter().any(|x| x.distance(ici) < 2.0), "de chez soi : {p:?}");
        match p.sortie {
            Sortie::Mairie => assert!(la.distance(mairie(REUNION)) < 0.2, "{p:?}"),
            Sortie::Voisin => assert!(portes.iter().any(|x| x.distance(la) < 2.0) && ici.distance(la) > 100.0, "{p:?}"),
            Sortie::Travail => panic!("aucun bâtiment où travailler : {p:?}"),
        }
    }
    let (mut seul, _) = sans_colons(REUNION);
    commun::hacher_a_chaque_tick(&mut seul);
    let ticks = tick(&a) - tick(&seul);
    app::avancer_de(&mut seul, ticks);
    assert_eq!(dehors(&seul, REUNION), None, "personne ne regarde");
    assert_eq!(commun::hash(&a), commun::hash(&seul), "le monde n'en dépend pas");
}
