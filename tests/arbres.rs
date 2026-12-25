//! Arbres abattus par le souffle (B-04, G-05, B-05) : une bombe couche ceux qui l'entourent, ils
//! ferment les cases de leurs troncs une fois au sol, la recette retenue suffit à les retrouver, et une
//! partie reprise rejoue la même suite.

mod commun;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::arbres::{Arbre, barrees, coucher, semer};
use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::CELLS;
use beta1_common::tile::{self, SectionId};
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::arbres::Abattis;
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::determinisme::StateHash;
use beta1_server::explosions::Tir;
use beta1_server::tiles::terrain::{Terrain, a_pied};
use beta1_server::tiles::{Gravats, Publication, TileActive, TilesActives, charger};

/// Deux tiles d'essai couvertes d'une forêt de feuillus (hors du bâti, à l'ouest).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Classe de végétation d'une forêt fermée de feuillus.
const FEUILLUS: u8 = 1;
/// Délai au moins entre une explosion et la chute de ses arbres.
const CHUTE: u64 = secondes(2);

/// Mod `base` et un scénario d'essai vide : les deux tiles actives, ni unité ni zombie.
fn catalogue() -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-arbres/scenarios")).unwrap();
    let modele = "id = \"essai-arbres\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n";
    std::fs::write(d.join("essai-arbres/mod.toml"), modele).unwrap();
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }]
"#;
    std::fs::write(d.join("essai-arbres/scenarios/officiel.toml"), scenario).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-arbres".to_owned()]).unwrap()
}

fn publication(vegetation: u8) -> Arc<Publication> {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T, EST]], |t| commun::tile_vegetation(t, vegetation));
    Arc::new(Publication::ouvrir(&d, 1).unwrap())
}

fn scene(p: &Arc<Publication>) -> Monde {
    Monde::new(catalogue(), Some(p.clone()), "officiel").unwrap()
}

/// Monde de l'essai, ses tiles en service.
fn monde(p: &Arc<Publication>, threads: usize) -> App {
    let mut a = app::app(scene(p), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Les arbres de la tile `t`, semés comme le fait un client.
fn arbres(c: &Catalogue, p: &Publication, t: TileId) -> Vec<Arbre> {
    let octets = p.lire(t).unwrap().unwrap();
    let occupation = tile::decode(&octets, true).unwrap().section(SectionId::Occupation).unwrap().unwrap();
    semer(t, &occupation, None, c.peuplements())
}

/// Un grand arbre de `T`, loin des bords et de la rivière.
fn un_arbre(c: &Catalogue, p: &Publication) -> Arbre {
    let bien_place = |a: &Arbre| !a.sous_etage && a.pos.iter().all(|x| (50.0..250.0).contains(x));
    arbres(c, p, T).into_iter().find(bien_place).unwrap()
}

/// Tire l'arme `bombe` sur `pos`, qui y explose dans `dans` ticks.
fn tirer(a: &mut App, bombe: &str, pos: Pos, dans: u64) {
    let b = a.world().resource::<Catalogue>().id_bombe(bombe).unwrap();
    let tick = a.world().resource::<Tick>().0 + dans;
    a.world_mut().write_message(Tir { pos, bombe: b, tick, id: 7 });
}

fn terrain(a: &App, t: TileId) -> Arc<Terrain> {
    let e = a.world().resource::<TilesActives>().0[&t];
    a.world().get::<TileActive>(e).unwrap().terrain.clone()
}

/// Cases que ferment les arbres tombés sur `t` : celles que retient le domaine des tiles, et le terrain
/// le dit aussi.
fn fermees(a: &App, t: TileId) -> BTreeSet<u32> {
    let retenues = a.world().resource::<Gravats>().tiles.get(&t);
    let cases: BTreeSet<u32> = retenues.iter().flat_map(|g| g.cases.cases()).collect();
    let terrain = terrain(a, t);
    assert!((0..CELLS as u32).all(|k| terrain.ensevelie(k) == cases.contains(&k)));
    assert!(cases.iter().all(|&k| !a_pied(terrain.passage[k as usize])));
    cases
}

/// Souffles retenus sur `t`.
fn souffles(a: &App, t: TileId) -> usize {
    a.world().resource::<Abattis>().tiles.get(&t).map_or(0, |x| x.souffles.len())
}

/// Ce qu'un client tire de la seule recette : arbres couchés et cases praticables barrées de `t`, par
/// les arbres des deux tiles.
fn rejouer(a: &App, p: &Publication, t: TileId) -> (usize, BTreeSet<u32>) {
    let c = a.world().resource::<Catalogue>();
    let abattis = a.world().resource::<Abattis>();
    let intact = charger(Some(p), t, None).unwrap();
    let (mut couches_ici, mut cases) = (0, BTreeSet::new());
    for (&de, recette) in &abattis.tiles {
        let v = arbres(c, p, de);
        let mut couches = vec![None; v.len()];
        for s in &recette.souffles {
            assert!(!coucher(s, de, &v, c.essences(), &mut couches).is_empty(), "un souffle retenu pour rien");
        }
        for (x, sens) in v.iter().zip(&couches).filter_map(|(x, s)| Some((x, (*s)?))) {
            couches_ici += usize::from(de == t);
            let barrees = barrees(de, x, sens, c.essences());
            cases.extend(barrees.into_iter().filter(|(tile, _)| *tile == t).map(|(_, k)| k));
        }
    }
    cases.retain(|&k| a_pied(intact.passage[k as usize]));
    (couches_ici, cases)
}

/// Une bombe au pied d'un arbre : une fois au sol, il ferme les cases de son tronc, comme ceux qui
/// l'entourent ; plus loin, la forêt est debout. La même bombe au même endroit n'a plus rien à abattre.
#[test]
fn une_bombe_couche_les_arbres_tout_pres() {
    let p = publication(FEUILLUS);
    let mut a = monde(&p, 2);
    let arbre = un_arbre(a.world().resource::<Catalogue>(), &p);
    let impact = Pos { tile: T, local: [arbre.pos[0] - 4.0, arbre.pos[1]] };
    tirer(&mut a, "aasm-hammer", impact, 20);
    app::avancer_de(&mut a, 20 + CHUTE);
    assert_eq!((souffles(&a, T), fermees(&a, T).len()), (0, 0), "ils tombent encore");
    app::avancer_de(&mut a, CHUTE);
    assert_eq!((souffles(&a, T), souffles(&a, EST)), (1, 0));
    let cases = fermees(&a, T);
    // Son tronc s'étend vers l'est, à l'opposé de la bombe.
    let tronc = barrees(T, &arbre, [1.0, 0.0], a.world().resource::<Catalogue>().essences());
    assert!(tronc.len() > 3 && tronc.iter().all(|(t, k)| *t == T && cases.contains(k)), "{tronc:?} {cases:?}");
    let (couches, rejouees) = rejouer(&a, &p, T);
    assert_eq!(cases, rejouees, "la recette suffit à les retrouver");
    assert!((1..200).contains(&couches), "{couches} arbres");

    let version = a.world().resource::<Abattis>().version;
    tirer(&mut a, "aasm-hammer", impact, 20);
    app::avancer_de(&mut a, 20 + 2 * CHUTE);
    assert_eq!((souffles(&a, T), a.world().resource::<Abattis>().version), (1, version));
    assert_eq!(fermees(&a, T), cases);
}

/// Dans la lande, les buissons plient ; en prairie, il n'y a rien à abattre.
#[test]
fn ni_les_buissons_ni_la_prairie_ne_barrent_rien() {
    for vegetation in [6, 0] {
        let mut a = monde(&publication(vegetation), 1);
        tirer(&mut a, "aasm-hammer", Pos { tile: T, local: [100.0, 100.0] }, 5);
        app::avancer_de(&mut a, 5 + 2 * CHUTE);
        assert_eq!((souffles(&a, T), fermees(&a, T).len()), (0, 0), "végétation {vegetation}");
    }
}

/// Une arme nucléaire à 4 km de là couche la forêt entière, vers l'est, après le passage du front.
#[test]
fn une_arme_nucleaire_couche_la_foret() {
    let p = publication(FEUILLUS);
    let mut a = monde(&p, 8);
    tirer(&mut a, "asmp-a", Pos { tile: T, local: [-4000.0, 0.0] }.normalized(), 5);
    app::avancer_de(&mut a, 5 + CHUTE + secondes(3));
    assert_eq!((souffles(&a, T), souffles(&a, EST)), (0, 0), "le front est encore en route");
    app::avancer_de(&mut a, secondes(14));
    for t in [T, EST] {
        assert_eq!(souffles(&a, t), 1);
        let (couches, cases) = rejouer(&a, &p, t);
        assert!(couches > 40_000, "{couches} arbres couchés");
        assert!(cases.len() > CELLS / 5, "{} cases barrées", cases.len());
        assert_eq!(fermees(&a, t), cases);
    }
}

/// Des arbres encore debout, puis au sol : la partie reprise rejoue la même suite, quel que soit le
/// nombre de threads.
#[test]
fn reprise_avant_et_apres_la_chute() {
    let p = publication(FEUILLUS);
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let jusqu_ici = |threads: usize, ticks: u64| {
        let mut a = monde(&p, threads);
        tirer(&mut a, "aasm-hammer", Pos { tile: T, local: [100.0, 100.0] }, 5);
        app::avancer_de(&mut a, ticks);
        a
    };
    let reprendre = |de: &mut App| {
        let mut m = scene(&p);
        m.reprise = Some(commun::instantane(de));
        let mut c = app::app(m, 4, false);
        app::verifier(&mut c).unwrap();
        c
    };
    // Le souffle en route, puis son calcul en cours.
    for ticks in [10, 5 + CHUTE] {
        let (a, mut b) = (jusqu_ici(1, ticks), jusqu_ici(8, ticks));
        assert_eq!(hash(&a), hash(&b));
        let mut c = reprendre(&mut b);
        commun::avancer_ensemble(&mut b, &mut c, 2 * CHUTE);
        assert_eq!((souffles(&b, T), souffles(&c, T)), (1, 1));
        assert!(!fermees(&b, T).is_empty());
        assert_eq!(fermees(&b, T), fermees(&c, T));
        // Au sol : le terrain relu dans la publication, où la forêt est debout, les reprend.
        let mut d = reprendre(&mut c);
        assert_eq!(terrain(&d, T).passage, terrain(&c, T).passage);
        commun::avancer_ensemble(&mut c, &mut d, 10);
    }
}
