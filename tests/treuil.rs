//! Treuil et élingue des hélicoptères : sans place où se poser, il se tient en vol stationnaire bas, on en descend un par
//! un et on y monte de même ; au-dessus d'un bâtiment, on passe par le toit ; un véhicule léger voyage suspendu sous lui.
//! Même hash à 1 et 8 threads.

mod commun;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, PhaseVol};
use beta1_server::aeronefs::treuil::charge;
use beta1_server::aeronefs::{Aeronef, OrdreVol, Soute, Vol};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::{self, Catalogue, TypeAeronef};
use beta1_server::determinisme::StateHash;
use beta1_server::tiles::terrain::{Batiment, P_PIETON, P_ZOMBIE, Terrain, case};
use beta1_server::tiles::{TileActive, TilesActives};
use beta1_server::unites::{ABord, Dedans, Mobile, OrdreJoueur, Unite};

/// Tile d'essai : bâtie à l'ouest de x = -300.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Une cour au milieu du bâti : 10 m de côté, trop étroite pour s'y poser, à plus de 100 m de toute place.
const COUR: [f32; 2] = [-451.0, 51.0];
/// Le groupe (0 à 7), un VT4 et un Griffon, l'hélicoptère, puis un autre.
const GROUPE: std::ops::Range<u32> = 0..8;
const VT4: u32 = 8;
const GRIFFON: u32 = 9;
const NH90: u32 = 10;
const AUTRE: u32 = 11;
/// Bâtiment d'essai.
const BATIMENT: Batiment = Batiment { id: 7, porte: [101.0, 101.0], capacite: 10, plancher: 0, hauteur: 12.0 };

fn catalogue() -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-treuil/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-treuil/mod.toml"),
        "id = \"essai-treuil\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.join("essai-treuil/scenarios/officiel.toml"),
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [145, 147], y = [6836, 6838] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146480.0
y = 6837580.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur", "fusilier", "fusilier", "fusilier", "mitrailleur"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146460.0
y = 6837550.0
membres = ["vt4", "griffon-vtt"]
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
type = "nh90-caiman-tth"
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837400.0
type = "nh90-caiman-tth"
"#,
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-treuil".to_owned()]).unwrap()
}

/// Le monde d'essai, la cour ouverte dans le bâti et le bâtiment posés sur la tile.
fn monde(threads: usize) -> App {
    let voisines: Vec<TileId> = (145..=147).flat_map(|ix| (6836..=6838).map(move |iy| TileId { ix, iy })).collect();
    let p = commun::ouvrir(&[&voisines]);
    let mut a = app::app(Monde::new(catalogue(), Some(p), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut t = a.world_mut().get_mut::<TileActive>(e).unwrap();
    let terrain: &mut Terrain = Arc::make_mut(&mut t.terrain);
    terrain.batiments = Arc::new(vec![BATIMENT]);
    for (i, j) in (-2..=2).flat_map(|i| (-2..=2).map(move |j| (i, j))) {
        let k = case([COUR[0] + 2.0 * i as f32, COUR[1] + 2.0 * j as f32]).unwrap();
        terrain.passage[k] = P_PIETON | P_ZOMBIE;
    }
    a
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) -> u64 {
    for k in 0..max {
        if f(a) {
            return k;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais en {max} ticks ; {:?}", helico(a));
}

fn helico(a: &mut App) -> (Vol, OrdreVol, Soute) {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &OrdreVol, &Soute)>();
    let (_, v, o, s) = q.iter(a.world()).find(|x| x.0.numero == NH90).unwrap();
    (*v, *o, s.clone())
}

fn autre(a: &mut App) -> Vol {
    *a.world_mut().query::<(&Aeronef, &Vol)>().iter(a.world()).find(|x| x.0.numero == AUTRE).unwrap().1
}

fn nh90(a: &App) -> TypeAeronef {
    let c = a.world().resource::<Catalogue>();
    c.aeronef(c.id_aeronef("nh90-caiman-tth").unwrap()).unwrap().clone()
}

/// En place au treuil.
fn en_place(a: &mut App) -> bool {
    let v = helico(a).0;
    v.phase == PhaseVol::Treuil && v.vz == 0.0
}

fn a_bord(a: &mut App) -> usize {
    a.world_mut().query::<&ABord>().iter(a.world()).count()
}

fn dedans(a: &mut App) -> usize {
    a.world_mut().query::<&Dedans>().iter(a.world()).count()
}

fn position(a: &mut App, numero: u32) -> Option<Pos> {
    a.world_mut().query::<(&Unite, &Mobile)>().iter(a.world()).find(|x| x.0.numero == numero).map(|x| x.1.pos)
}

/// Le groupe monte à bord, posé.
fn embarquer(a: &mut App) {
    ordonner(a, GROUPE.collect(), Consigne::Embarquer { vehicule: NH90 });
    jusqu_a(a, 3000, "embarquement", |a| a_bord(a) == GROUPE.len());
}

#[test]
fn sans_place_il_treuille() {
    let mut a = monde(2);
    let treuil = nh90(&a).treuil.unwrap();
    embarquer(&mut a);
    let cour = Pos { tile: T, local: COUR };
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but: cour });
    jusqu_a(&mut a, 3000, "treuil", en_place);
    let (v, o, _) = helico(&mut a);
    assert!((v.hauteur - treuil.hauteur).abs() < 0.2, "à {} m", v.hauteur);
    assert_eq!(o, OrdreVol::Treuiller { but: cour, toit: None });
    // Tenir : il y reste.
    ordonner(&mut a, vec![NH90], Consigne::Tenir);
    app::avancer_de(&mut a, 5);
    assert!(en_place(&mut a));
    // Un par un à la corde lisse, dans la cour.
    ordonner(&mut a, vec![NH90], Consigne::Debarquer);
    app::avancer_de(&mut a, 3);
    assert_eq!(a_bord(&mut a), 7);
    let descente = app::ticks_de(treuil.descente);
    let ticks = jusqu_a(&mut a, 10 * descente, "descente", |a| a_bord(a) == 0);
    assert!((6 * descente..7 * descente + 5).contains(&ticks), "{ticks} ticks");
    for n in GROUPE {
        let p = position(&mut a, n).unwrap();
        assert!(p.distance(cour) < 8.0, "unité {n} à {} m", p.distance(cour));
    }
    // On y remonte, un par un, plus lentement.
    ordonner(&mut a, vec![0, 1, 2], Consigne::Embarquer { vehicule: NH90 });
    jusqu_a(&mut a, 200, "premier au câble", |a| a_bord(a) == 1);
    let montee = app::ticks_de(treuil.montee);
    app::avancer_de(&mut a, montee / 2);
    assert_eq!(a_bord(&mut a), 1);
    jusqu_a(&mut a, 3 * montee, "montée", |a| a_bord(a) == 3);
    // Un autre ordre l'emmène.
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, 100.0] } });
    jusqu_a(&mut a, 3000, "posé", |a| helico(a).0.phase == PhaseVol::Pose);
    assert_eq!(a_bord(&mut a), 3);
}

#[test]
fn par_le_toit_d_un_batiment() {
    let mut a = monde(2);
    let treuil = nh90(&a).treuil.unwrap();
    embarquer(&mut a);
    ordonner(&mut a, vec![NH90, AUTRE], Consigne::Entrer { tile: T, batiment: BATIMENT.id });
    // Débarquer, donné en route : ils descendront une fois en place.
    app::avancer_de(&mut a, secondes(5));
    ordonner(&mut a, vec![NH90], Consigne::Debarquer);
    jusqu_a(&mut a, 3000, "au-dessus du toit", en_place);
    let v = helico(&mut a).0;
    assert!((v.hauteur - treuil.hauteur - BATIMENT.hauteur).abs() < 0.2, "à {} m", v.hauteur);
    assert!(v.pos.distance(Pos { tile: T, local: BATIMENT.porte }) <= 0.5);
    jusqu_a(&mut a, 2000, "tous dans le bâtiment", |a| dedans(a) == GROUPE.len());
    // Évacués par le toit : ceux qui attendent leur tour restent dedans.
    ordonner(&mut a, GROUPE.collect(), Consigne::Embarquer { vehicule: NH90 });
    let max = GROUPE.len() as u64 * app::ticks_de(treuil.montee) + 200;
    app::avancer_de(&mut a, 2);
    jusqu_a(&mut a, max, "évacuation", |a| {
        assert_eq!(dedans(a) + a_bord(a), GROUPE.len());
        a_bord(a) == GROUPE.len()
    });
    // L'autre attend son tour en vol, à l'écart ; la place libre, il la prend.
    let (v, w) = (helico(&mut a).0, autre(&mut a));
    assert_eq!((v.phase, w.phase), (PhaseVol::Treuil, PhaseVol::Croisiere));
    assert!((40.0..=60.0).contains(&w.pos.distance(v.pos)), "à {} m", w.pos.distance(v.pos));
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, -100.0] } });
    jusqu_a(&mut a, 1000, "à son tour", |a| autre(a).phase == PhaseVol::Treuil);
    assert_ne!(helico(&mut a).0.phase, PhaseVol::Treuil);
}

#[test]
fn un_vehicule_leger_sous_elingue() {
    let mut a = monde(2);
    let t = nh90(&a);
    // Le Griffon est trop lourd, le VT4 passe.
    ordonner(&mut a, vec![VT4, GRIFFON], Consigne::Embarquer { vehicule: NH90 });
    jusqu_a(&mut a, 3000, "accroché", |a| !helico(a).2.vehicules.is_empty());
    app::avancer_de(&mut a, secondes(20));
    assert_eq!(helico(&mut a).2.vehicules.iter().map(|v| v.0).collect::<Vec<_>>(), [VT4]);
    assert!(position(&mut a, GRIFFON).is_some());
    let but = Pos { tile: TileId { ix: 147, ..T }, local: [0.0, 200.0] };
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 1000, "en croisière", |a| helico(a).0.phase == PhaseVol::Croisiere);
    app::avancer_de(&mut a, 20);
    let (v, _, s) = helico(&mut a);
    assert!((v.vitesse[0].hypot(v.vitesse[1]) - t.elingue.unwrap().vitesse).abs() < 0.1);
    assert!(charge(&t, &s).is_some());
    // Il dépose sa charge au point demandé, puis se pose à l'écart.
    jusqu_a(&mut a, 3000, "charge déposée", |a| helico(a).2.vehicules.is_empty());
    let depose = position(&mut a, VT4).unwrap();
    assert!(depose.distance(but) < 3.0, "à {} m", depose.distance(but));
    jusqu_a(&mut a, 3000, "posé", |a| helico(a).0.phase == PhaseVol::Pose);
    let v = helico(&mut a).0;
    assert!((20.0..60.0).contains(&v.pos.distance(depose)), "à {} m", v.pos.distance(depose));
}

#[test]
fn meme_hash_au_treuil() {
    let hash = |threads| {
        let mut a = monde(threads);
        embarquer(&mut a);
        ordonner(&mut a, vec![NH90], Consigne::Entrer { tile: T, batiment: BATIMENT.id });
        ordonner(&mut a, vec![NH90], Consigne::Debarquer);
        app::avancer_de(&mut a, secondes(100));
        ordonner(&mut a, GROUPE.collect(), Consigne::Embarquer { vehicule: NH90 });
        app::avancer_de(&mut a, secondes(50));
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(8));
}
