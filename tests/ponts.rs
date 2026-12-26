//! Ponts d'envol : un NH90 se pose sur un PHA, l'y suit, y refait son plein et ses munitions,
//! y dépose ses passagers, et en repart ; un pont plein ou une mer trop forte fait attendre ; déterminisme.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte, MeteoLocale, PhaseVol};
use beta1_server::aeronefs::pont::SurPont;
use beta1_server::aeronefs::{Aeronef, OrdreVol, Reservoir, Soute, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::Depot;
use beta1_server::navires::{Nage, Navire};
use beta1_server::unites::{ABord, Feu, OrdreJoueur, Unite};

/// Tile d'essai, à terre ; au sud, la mer.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le PHA au large, à 3 km au sud.
const PHA: (f64, f64) = (146_500.0, 6_834_500.0);

/// Un PHA et sa soute d'aviation, `n` NH90 au quart de leur réservoir, un groupe à côté d'eux.
fn catalogue(n: usize) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-pont/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-pont/mod.toml"),
        "id = \"essai-pont\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let mut s = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]

[[scenario.navires]]
zone = "LAMB93"
x = {:.1}
y = {:.1}
type = "pha-mistral"
aviation = {{ "f-34" = 50000.0, "cartouche-7-62x51" = 100000.0 }}

[[scenario.groupes]]
zone = "LAMB93"
x = 146470.0
y = 6837550.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur"]
"#,
        PHA.0, PHA.1
    );
    for k in 0..n {
        let (x, y) = (146_500.0 + 30.0 * (k % 4) as f64, 6_837_550.0 + 30.0 * (k / 4) as f64);
        s += &format!(
            "\n[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\ntype = \"nh90-caiman-tth\"\ncarburant = 0.5\n"
        );
    }
    std::fs::write(d.join("essai-pont/scenarios/officiel.toml"), s).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-pont".to_owned()]).unwrap()
}

fn monde(n: usize, threads: usize) -> App {
    let m = Monde::new(catalogue(n), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais en {max} ticks ; {:?}", helicos(a));
}

/// Hélicoptères, par numéro.
fn helicos(a: &mut App) -> Vec<(u32, Vol, f32, OrdreVol, SurPont, u64)> {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Reservoir, &OrdreVol, &SurPont, &Feu)>();
    let mut v: Vec<_> =
        q.iter(a.world()).map(|(x, v, r, o, p, f)| (x.numero, *v, r.0, *o, *p, f.munitions())).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn pha(a: &mut App) -> (u32, Pos, f32) {
    let mut q = a.world_mut().query::<(&Navire, &Nage)>();
    q.iter(a.world()).map(|(n, x)| (n.numero, x.pos, x.cap)).next().unwrap()
}

#[test]
fn se_pose_suit_le_navire_se_ravitaille_et_repart() {
    let mut a = monde(1, 2);
    let (navire, ..) = pha(&mut a);
    let n = helicos(&mut a)[0].0;
    // Il a tiré : ses armes ne sont pas pleines.
    {
        let mut q = a.world_mut().query::<(&Aeronef, &mut Feu)>();
        let (_, mut f) = q.single_mut(a.world_mut()).unwrap();
        f.armes[0].munitions[0] = 100;
    }
    // Le groupe monte à bord, puis l'hélicoptère va au PHA.
    ordonner(&mut a, (0..10).collect(), Consigne::Embarquer { vehicule: n });
    jusqu_a(&mut a, 1200, "embarqués", |a| {
        a.world_mut().query::<&Soute>().iter(a.world()).map(|s| s.a_pied.len()).sum::<usize>() == 4
    });
    ordonner(&mut a, vec![n], Consigne::Embarquer { vehicule: navire });
    // Le navire est en route : il se pose sur un pont qui bouge.
    let but = Pos::new(150, 6830, 0.0, 0.0);
    ordonner(&mut a, vec![navire], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 6000, "appontage", |a| helicos(a)[0].1.phase == PhaseVol::Pose && helicos(a)[0].4.0.is_some());
    let sur_le_pont = |a: &mut App| {
        let ((_, p, cap), (_, v, ..)) = (pha(a), helicos(a)[0]);
        // Premier spot : 84 m devant le milieu, dans l'axe.
        let spot = p.offset([84.0 * cap.cos(), 84.0 * cap.sin()]);
        assert!(v.pos.distance(spot) < 0.1 && (v.hauteur - 22.0).abs() < 1e-3 && v.cap == cap, "{v:?} {spot:?}");
        p
    };
    let avant = sur_le_pont(&mut a);
    app::avancer_de(&mut a, 400);
    let apres = sur_le_pont(&mut a);
    assert!(avant.distance(apres) > 50.0, "le navire avance, l'hélicoptère avec lui");
    assert_eq!(helicos(&mut a)[0].3, OrdreVol::Tenir);
    // Les passagers passent à bord du PHA.
    ordonner(&mut a, vec![n], Consigne::Debarquer);
    app::avancer_de(&mut a, 3);
    let a_bord: Vec<u32> = a.world_mut().query::<(&Unite, &ABord)>().iter(a.world()).map(|(_, b)| b.vehicule).collect();
    assert_eq!(a_bord, vec![navire; 4]);
    // Il refait son plein et ses munitions sur la soute du navire, en route.
    jusqu_a(&mut a, 12_000, "plein", |a| helicos(a)[0].2 >= 2499.0 && helicos(a)[0].5 == 2400);
    let depots: Vec<Depot> = a.world_mut().query::<&Depot>().iter(a.world()).cloned().collect();
    assert_eq!(depots.len(), 1);
    assert_eq!(depots[0].navire, Some(navire));
    let cartouches = a.world().resource::<Catalogue>().id_ressource("cartouche-7-62x51").unwrap();
    assert!((depots[0].quantite(cartouches) - 98_900.0).abs() < 0.5, "{depots:?}");
    // Il repart se poser à terre, et rend son spot.
    let terre = Pos { tile: T, local: [0.0, 50.0] };
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: terre });
    jusqu_a(&mut a, 8000, "retour à terre", |a| {
        let h = helicos(a)[0];
        h.1.phase == PhaseVol::Pose && h.1.hauteur == 0.0
    });
    let h = helicos(&mut a)[0];
    assert!(h.1.pos.distance(terre) < 40.0 && h.4.0.is_none(), "{h:?}");
}

#[test]
fn un_pont_plein_fait_attendre() {
    let mut a = monde(7, 2);
    let (navire, ..) = pha(&mut a);
    let tous: Vec<u32> = helicos(&mut a).iter().map(|h| h.0).collect();
    assert_eq!(tous.len(), 7);
    ordonner(&mut a, tous.clone(), Consigne::Embarquer { vehicule: navire });
    let poses = |a: &mut App| -> Vec<usize> {
        let v = helicos(a);
        (0..7).filter(|&k| v[k].1.phase == PhaseVol::Pose && v[k].4.0.is_some()).collect()
    };
    jusqu_a(&mut a, 4000, "six posés", |a| poses(a).len() == 6);
    app::avancer_de(&mut a, 200);
    let v = helicos(&mut a);
    // Six spots, six hélicoptères, chacun le sien ; le septième attend à côté, en vol.
    let mut spots: Vec<u8> = v.iter().filter_map(|h| h.4.0.map(|p| p.spot)).collect();
    spots.sort_unstable();
    assert_eq!(spots, (0..6).collect::<Vec<u8>>());
    let attend = v.iter().find(|h| h.4.0.is_none()).copied().unwrap();
    assert_eq!((attend.1.phase, attend.3), (PhaseVol::Croisiere, OrdreVol::Apponter { navire }));
    assert!(attend.1.pos.distance(pha(&mut a).1) < 200.0);
    // Un départ : il prend la place.
    let part = v.iter().find(|h| h.4.0.is_some()).unwrap().0;
    ordonner(&mut a, vec![part], Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, 50.0] } });
    jusqu_a(&mut a, 3000, "le septième", |a| {
        helicos(a).iter().any(|h| h.0 == attend.0 && h.1.phase == PhaseVol::Pose && h.4.0.is_some())
    });
}

#[test]
fn par_mer_forte_il_attend_a_cote_du_navire() {
    let mut a = monde(1, 2);
    commun::meteo(&mut a, MeteoLocale { vagues: 50, ..MeteoLocale::CALME });
    let (navire, ..) = pha(&mut a);
    let n = helicos(&mut a)[0].0;
    ordonner(&mut a, vec![n], Consigne::Embarquer { vehicule: navire });
    app::avancer_de(&mut a, 2400);
    let h = helicos(&mut a)[0];
    assert_eq!((h.1.phase, h.3, h.4.0), (PhaseVol::Croisiere, OrdreVol::Apponter { navire }, None));
    assert!(h.1.pos.distance(pha(&mut a).1) < 200.0, "à côté du navire : {:?}", h.1);
    assert!(commun::alertes(&a).contains(&(n, GenreAlerte::MerForte)));
    // À sa réserve de carburant, il se pose quand même.
    for mut r in a.world_mut().query::<&mut Reservoir>().iter_mut(a.world_mut()) {
        r.0 = 500.0;
    }
    jusqu_a(&mut a, 3000, "appontage", |a| helicos(a)[0].1.phase == PhaseVol::Pose && helicos(a)[0].4.0.is_some());
}

/// En patrouille, ses mitrailleuses vides : il va de lui-même refaire ses munitions au plus
/// proche, ici le pont du PHA, le seul à en avoir.
#[test]
fn a_court_de_munitions_la_patrouille_rentre_au_pont() {
    use beta1_common::protocol::{Forme, Patrouille};
    let mut a = monde(1, 2);
    let (navire, ..) = pha(&mut a);
    let n = helicos(&mut a)[0].0;
    let centre = Pos { tile: T, local: [0.0, 100.0] };
    let circuit = Patrouille { centre, rayon: 300, axe: 0, forme: Forme::Cercle };
    ordonner(&mut a, vec![n], Consigne::Patrouiller(circuit));
    app::avancer_de(&mut a, 1200);
    assert!(matches!(helicos(&mut a)[0].3, OrdreVol::Patrouiller { .. }), "il patrouille tant qu'il a des munitions");
    let mut q = a.world_mut().query::<&mut Feu>();
    for mut f in q.iter_mut(a.world_mut()).filter(|f| f.armes.len() == 2) {
        f.armes.iter_mut().for_each(|x| x.munitions = [0; 4]);
    }
    app::avancer_de(&mut a, 2);
    assert_eq!(helicos(&mut a)[0].3, OrdreVol::Apponter { navire });
    jusqu_a(&mut a, 8000, "réarmé", |a| helicos(a)[0].5 == 2400);
    assert!(helicos(&mut a)[0].4.0.is_some());
}

/// Même hash d'état à 1 et 8 threads ; repris d'un instantané pris en plein vol vers le pont
/// d'un navire en route, le monde rejoue la même suite, jusqu'au pont.
#[test]
fn hash_independant_des_threads_et_reprise_exacte() {
    let p = commun::ouvrir(&[&[T]]);
    let voisines: Vec<TileId> = (145..149).flat_map(|ix| (6836..6839).map(move |iy| TileId { ix, iy })).collect();
    let lancer = |m: Monde, threads: usize| {
        let mut a = app::app(m, threads, false);
        commun::maintenir(&mut a, voisines.clone());
        a
    };
    let scene = |threads: usize| {
        let mut a = lancer(Monde::new(catalogue(2), Some(p.clone()), "officiel").unwrap(), threads);
        app::avancer_de(&mut a, 40);
        let (navire, ..) = pha(&mut a);
        let n: Vec<u32> = helicos(&mut a).iter().map(|h| h.0).collect();
        ordonner(&mut a, n, Consigne::Embarquer { vehicule: navire });
        ordonner(&mut a, vec![navire], Consigne::Rejoindre { but: Pos::new(150, 6830, 0.0, 0.0) });
        app::avancer_de(&mut a, 700);
        a
    };
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let (a, mut b) = (scene(1), scene(8));
    assert_eq!(hash(&a), hash(&b));
    assert!(helicos(&mut b).iter().all(|h| h.1.phase != PhaseVol::Pose && h.4.0.is_some()));
    let mut m = Monde::new(catalogue(2), Some(p.clone()), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut b));
    let mut c = lancer(m, 4);
    app::verifier(&mut c).unwrap();
    commun::avancer_ensemble(&mut b, &mut c, 2000);
    assert!(helicos(&mut c).iter().all(|h| h.1.phase == PhaseVol::Pose && h.4.0.is_some()));
}
