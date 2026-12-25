//! Gravats d'un bâtiment effondré (B-02) : ils ferment son emprise et son tour après un délai fixé,
//! on n'y bâtit pas (ni sur un cratère), le génie les dégage depuis les bords de la ruine, et une partie reprise les
//! retrouve, tombés ou à venir. Les routes qu'ils coupent sont dans `coupures.rs`.

mod commun;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, ElementPose, RefusChantier, ZonePose};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::batiments::BatimentPerdu;
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::constructions::{Construction, PoseJugee};
use beta1_server::determinisme::StateHash;
use beta1_server::explosions::{Cratere, Crateres};
use beta1_server::tiles::terrain::{P_BATI, P_PIETON, P_ZOMBIE, Terrain, a_pied, case};
use beta1_server::tiles::{Gravats, Publication, TileActive, TilesActives};
use beta1_server::unites::{OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Une maison de 6,5 m de haut : ses gravats débordent d'une case tout autour (30 % de sa hauteur).
const MAISON: commun::Maison = (7, [[0.0, 40.0], [10.0, 48.0]], 65);
/// Cases que couvrent ses gravats : 7 × 6.
const CASES: u32 = 42;
/// Un immeuble de 40 m sur 20, haut de 9 m : de quoi se perdre dedans.
const IMMEUBLE: commun::Maison = (9, [[100.0, 100.0], [140.0, 120.0]], 90);
/// Des sapeurs, au nord de l'immeuble.
const SAPEURS: usize = 4;
/// Délai de la chute des gravats (ticks), compté du tick où l'effondrement est connu.
const CHUTE: u64 = secondes(2);

/// Mod `base` et un scénario d'essai : quatre sapeurs en (116, 140) de `T`, sans zombie.
fn catalogue() -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-gravats/scenarios")).unwrap();
    let modele = "id = \"essai-gravats\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n";
    std::fs::write(d.join("essai-gravats/mod.toml"), modele).unwrap();
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146616.0
y = 6837640.0
membres = ["sapeur", "sapeur", "sapeur", "sapeur"]
"#;
    std::fs::write(d.join("essai-gravats/scenarios/officiel.toml"), scenario).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-gravats".to_owned()]).unwrap()
}

fn publication() -> Arc<Publication> {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_batiments(t, &[MAISON, IMMEUBLE]));
    Arc::new(Publication::ouvrir(&d, 1).unwrap())
}

fn scene(p: &Arc<Publication>) -> Monde {
    Monde::new(catalogue(), Some(p.clone()), "officiel").unwrap()
}

/// Monde de l'essai, sa tile en service.
fn monde(threads: usize) -> App {
    let mut a = app::app(scene(&publication()), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Le bâtiment s'effondre au tick suivant.
fn effondrer(a: &mut App, (batiment, [bas, haut], _): commun::Maison) {
    let centre = Pos { tile: T, local: [(bas[0] + haut[0]) / 2.0, (bas[1] + haut[1]) / 2.0] };
    a.world_mut().write_message(BatimentPerdu { tile: T, batiment, centre, rayon: 5.0, effondre: true });
}

fn terrain(a: &App) -> Arc<Terrain> {
    let e = a.world().resource::<TilesActives>().0[&T];
    a.world().get::<TileActive>(e).unwrap().terrain.clone()
}

/// Passage de la case de (x, y).
fn passage(a: &App, x: f32, y: f32) -> u8 {
    terrain(a).passage[case([x, y]).unwrap()]
}

/// Cases sous les gravats, et cases dégagées : ce que retient le domaine, et le terrain le dit aussi.
fn gravats(a: &App) -> (u32, u32) {
    let t = terrain(a);
    let retenus = a.world().resource::<Gravats>().tiles.get(&T).cloned();
    let (cases, degagees) = retenus.map(|g| (g.cases, g.deblayees)).unwrap_or_default();
    let fermees = (0..t.passage.len() as u32).filter(|&k| t.ensevelie(k)).count() as u32;
    assert_eq!(fermees, cases.len());
    (cases.len(), degagees.len())
}

fn constructions(a: &mut App) -> Vec<Construction> {
    let mut v: Vec<Construction> = a.world_mut().query::<&Construction>().iter(a.world()).cloned().collect();
    v.sort_unstable_by_key(|c| c.numero);
    v
}

/// Ordonne à `unites` de bâtir ces éléments d'une seule pose ; rend les refus.
fn construire(a: &mut App, unites: Vec<u32>, elements: &[(&str, [f32; 2])]) -> Vec<(u16, RefusChantier)> {
    let c = a.world().resource::<Catalogue>();
    let element = |&(id, local): &(&str, [f32; 2])| {
        let construction = c.id_construction(id).unwrap().0;
        ElementPose { construction, pos: Pos { tile: T, local }, cap: 0, niveau: 0 }
    };
    let elements: Vec<ElementPose> = elements.iter().map(element).collect();
    let zone = ZonePose::de(&elements).unwrap();
    let consigne = Consigne::Construire { elements, zone, jeton: 1 };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
    app::avancer_de(a, 1);
    let messages = a.world().resource::<bevy::ecs::message::Messages<PoseJugee>>();
    messages.get_cursor().read(messages).last().unwrap().refus.clone()
}

/// Le bâtiment tombe, ses gravats ferment son emprise et son tour au tick fixé, pas avant : ni piéton
/// ni zombie n'y marche, on voit par-dessus.
#[test]
fn un_batiment_effondre_se_couvre_de_gravats() {
    let mut a = monde(2);
    assert_ne!(passage(&a, 5.0, 45.0) & P_BATI, 0, "debout, il coupe la vue");
    assert!(a_pied(passage(&a, 11.0, 45.0)), "contre son mur, on passe");
    effondrer(&mut a, MAISON);
    app::avancer_de(&mut a, 1 + CHUTE);
    assert_eq!(gravats(&a), (0, 0), "la poussière retombe");
    app::avancer_de(&mut a, 1);
    assert_eq!(gravats(&a), (CASES, 0));
    for (x, y) in [(5.0, 45.0), (11.0, 45.0), (-1.0, 39.0)] {
        assert_eq!(passage(&a, x, y) & (P_PIETON | P_ZOMBIE | P_BATI), 0, "({x}, {y})");
    }
    assert!(a_pied(passage(&a, 13.0, 45.0)), "au-delà, la rue est libre");
    assert_ne!(passage(&a, 120.0, 110.0) & P_BATI, 0, "l'autre bâtiment est debout");
}

/// Rien ne se bâtit sur les gravats, sauf leur déblaiement, qui ne se pose que là.
#[test]
fn sur_les_gravats_seul_le_deblaiement_se_pose() {
    let mut a = monde(1);
    let (ruine, rue) = ([4.0, 44.0], [40.0, 44.0]);
    let debout = construire(&mut a, vec![], &[("deblaiement", ruine), ("deblaiement", rue)]);
    assert_eq!(debout, [(0, RefusChantier::Rien), (1, RefusChantier::Rien)], "rien à dégager");
    effondrer(&mut a, MAISON);
    app::avancer_de(&mut a, 2 + CHUTE);
    // Une tente au bord, dont l'emprise mord sur les gravats.
    assert_eq!(construire(&mut a, vec![], &[("tente", [13.0, 44.0])]), [(0, RefusChantier::Terrain)]);
    let refus = construire(&mut a, vec![], &[("deblaiement", ruine), ("deblaiement", rue)]);
    assert_eq!(refus, [(1, RefusChantier::Rien)]);
    assert_eq!(constructions(&mut a).len(), 1);
}

/// Rien ne se bâtit sur un cratère (B-05), sauf de quoi le combler ; à côté, si.
#[test]
fn sur_un_cratere_seul_le_comblement_se_pose() {
    let mut a = monde(1);
    let pos = Pos { tile: T, local: [40.0, 44.0] };
    a.world_mut().resource_mut::<Crateres>().creuser(Cratere { pos, rayon: 3.7, tick: 1, id: 1 });
    let refus = construire(&mut a, vec![], &[("tente", [44.0, 44.0]), ("tente", [60.0, 44.0])]);
    assert_eq!(refus, [(0, RefusChantier::Cratere)]);
    assert!(construire(&mut a, vec![], &[("comblement", [40.0, 44.0])]).is_empty());
    assert_eq!(constructions(&mut a).len(), 2);
}

/// Une ligne de déblaiements de l'ouest de la ruine jusqu'à son cœur : le plus proche des sapeurs est
/// le dernier, qu'ils ne peuvent pas atteindre ; ils commencent par le bord, et avancent.
#[test]
fn le_genie_degage_une_ruine_depuis_ses_bords() {
    let mut a = monde(2);
    let sapeurs: Vec<u32> = a.world_mut().query::<&Unite>().iter(a.world()).map(|u| u.numero).collect();
    assert_eq!(sapeurs.len(), SAPEURS);
    effondrer(&mut a, IMMEUBLE);
    app::avancer_de(&mut a, 2 + CHUTE);
    let avant = gravats(&a).0;
    let ligne = [116.0, 108.0, 100.0].map(|x| ("deblaiement", [x, 110.0]));
    let refus = construire(&mut a, sapeurs, &ligne);
    assert!(refus.is_empty(), "{refus:?}");
    for x in [100.0, 108.0, 116.0] {
        // Les sapeurs arrivent à pied d'œuvre : le travail est abrégé, il a son essai ailleurs.
        let arrives = (0..secondes(120)).any(|_| {
            app::avancer_de(&mut a, 1);
            let mut q = a.world_mut().query::<&mut Construction>();
            let au_travail = q.iter_mut(a.world_mut()).find(|c| usize::from(c.presents) == SAPEURS);
            au_travail.is_some_and(|mut c| {
                assert_eq!(c.pos.local[0], x, "le chantier du bord d'abord");
                c.travail = c.duree - 1;
                true
            })
        });
        assert!(arrives, "personne au chantier de x = {x}");
        app::avancer_de(&mut a, 2);
        assert!(a_pied(passage(&a, x + 1.0, 111.0)), "dégagé en {x}");
    }
    assert!(constructions(&mut a).is_empty(), "faits, ils disparaissent");
    // Trois carrés de 4 × 4 cases, moins la colonne de l'ouest, hors de la ruine.
    assert_eq!(gravats(&a), (avant - 44, 44));
    assert!((95..120).step_by(2).all(|x| a_pied(passage(&a, x as f32, 111.0))), "un passage jusqu'au cœur");
    // Sur la place dégagée, on bâtit de nouveau.
    let refus = construire(&mut a, vec![], &[("sacs-de-sable", [108.0, 110.0])]);
    assert!(refus.is_empty(), "{refus:?}");
}

/// Des gravats à venir, puis tombés : la partie reprise rejoue la même suite, quel que soit le nombre
/// de threads.
#[test]
fn reprise_avant_et_apres_la_chute() {
    let p = publication();
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let jusqu_ici = |threads: usize| {
        let mut a = app::app(scene(&p), threads, false);
        app::avancer_de(&mut a, 40);
        effondrer(&mut a, MAISON);
        app::avancer_de(&mut a, 10);
        a
    };
    let (a, mut b) = (jusqu_ici(1), jusqu_ici(8));
    assert_eq!(hash(&a), hash(&b));
    let reprendre = |de: &mut App| {
        let mut m = scene(&p);
        m.reprise = Some(commun::instantane(de));
        let mut c = app::app(m, 4, false);
        app::verifier(&mut c).unwrap();
        c
    };
    let mut c = reprendre(&mut b);
    commun::avancer_ensemble(&mut b, &mut c, CHUTE);
    assert_eq!((gravats(&b), gravats(&c)), ((CASES, 0), (CASES, 0)));
    // Tombés : le terrain relu dans la publication, où le bâtiment est debout, les reprend.
    let mut d = reprendre(&mut c);
    assert_eq!(terrain(&d).passage, terrain(&c).passage);
    commun::avancer_ensemble(&mut c, &mut d, 40);
}
