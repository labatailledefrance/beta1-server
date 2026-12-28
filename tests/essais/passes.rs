//! Hélicoptères armés (D-02) : passe de tir le long d'un axe, sans le survoler, repli au dépôt quand il n'a plus rien à
//! tirer, réarmement ; frappes guidées par un aéronef en vol ; ce que des nuages bas empêchent ; déterminisme.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte, MeteoLocale, PhaseVol};
use beta1_server::aeronefs::{Aeronef, Emport, OrdreVol, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::frappes::{BombeEnVol, BombesEnVol, Largage};
use beta1_server::unites::OrdreJoueur;

/// Numéro de l'hélicoptère : le scénario ne pose que lui.
const TIGRE: u32 = 0;
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Tile frappée, à 3 km à l'est du dépôt.
const CIBLE: TileId = TileId { ix: 149, iy: 6837 };

/// Nuages à 40 m du sol : trop bas pour lui.
const NUAGES: MeteoLocale = MeteoLocale { plafond: 2, ..MeteoLocale::CALME };

/// Trente roquettes de rechange.
const RECHANGE: &str = ", \"roquettes-68\" = 30.0";

/// Un Tigre HAP plein et armé au milieu de `T`, sur son dépôt, qui a du carburant et `rechange` (stock en TOML).
fn monde(rechange: &str, threads: usize) -> App {
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
type = "tigre-hap"
chargement = "roquettes-68-44"
[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
rayon = 200.0
stocks = {{ "f-34" = 5000.0{rechange} }}
"#
    );
    let tiles: Vec<TileId> = (146..=150).map(|ix| TileId { ix, iy: 6837 }).collect();
    let catalogue = commun::avec_scenario("essai-passes", &scenario);
    let m = Monde::new(catalogue, Some(commun::ouvrir(&[&tiles])), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn tigre(a: &mut App) -> (Vol, OrdreVol, u16) {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &OrdreVol, &Emport)>();
    q.iter(a.world()).find(|x| x.0.numero == TIGRE).map(|(_, v, o, e)| (*v, *o, e.nombre)).unwrap()
}

/// L'axe frappé : 300 m d'ouest en est.
fn axe() -> [Pos; 2] {
    [-150.0, 150.0].map(|x| Pos { tile: CIBLE, local: [x, 100.0] })
}

fn frapper(a: &mut App, [de, fin]: [Pos; 2]) {
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![TIGRE],
        consigne: Consigne::Frapper { de, a: fin },
    });
}

/// Avance jusqu'à ce que `f` soit vrai, `max` ticks au plus ; rend les bombes vues en vol, par numéro.
fn jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) -> BTreeMap<u32, BombeEnVol> {
    let mut vues = BTreeMap::new();
    for _ in 0..max {
        if f(a) {
            return vues;
        }
        app::avancer_de(a, 1);
        vues.extend(a.world().resource::<BombesEnVol>().0.iter().map(|b| (b.numero, *b)));
    }
    panic!("condition jamais remplie en {max} ticks");
}

#[test]
fn il_tire_sur_l_axe_sans_le_survoler_puis_rentre_se_rearmer() {
    let mut a = monde(RECHANGE, 1);
    assert_eq!(tigre(&mut a).2, 44);
    let [de, fin] = axe();
    frapper(&mut a, [de, fin]);
    let tirees = jusqu_a(&mut a, 6000, |a| tigre(a).2 == 0);
    assert_eq!(tirees.len(), 44);
    let portee = a.world().resource::<Catalogue>().bombe(tirees.values().next().unwrap().bombe);
    let (portee, precision) = portee.map(|b| (b.portee_largage, b.precision)).unwrap();
    for b in tirees.values() {
        let rel = de.vector_to(b.pos);
        assert!((-precision..=300.0 + precision).contains(&rel[0]) && rel[1].abs() <= precision, "{rel:?}");
        // Tirée de loin, en croisière.
        let d = b.de.distance(b.pos);
        assert!((portee / 2.0..=portee + precision).contains(&d), "tirée à {d} m");
        assert!(b.hauteur > 50.0, "tirée à {} m de haut", b.hauteur);
    }
    // Des deux bouts de l'axe.
    let (ouest, est) = (tirees.values().map(|b| de.vector_to(b.pos)[0]), tirees.values().map(|b| b.pos.distance(fin)));
    assert!(ouest.fold(f32::MAX, f32::min) < 50.0 && est.fold(f32::MAX, f32::min) < 50.0);
    // Plus rien à tirer : il rentre au dépôt, sans ordre, s'y pose et prend ce qu'il y reste.
    app::avancer_de(&mut a, 2);
    assert!(matches!(tigre(&mut a).1, OrdreVol::Poser { .. }), "{:?}", tigre(&mut a).1);
    jusqu_a(&mut a, 6000, |a| tigre(a).0.phase == PhaseVol::Pose);
    let (v, o, _) = tigre(&mut a);
    assert!(v.pos.distance(Pos { tile: T, local: [0.0, 50.0] }) < 200.0 && o == OrdreVol::Tenir);
    jusqu_a(&mut a, 1000, |a| tigre(a).2 == 30);
}

#[test]
fn sans_munition_au_depot_il_reste_ou_il_est_et_ne_repart_pas() {
    let mut a = monde("", 1);
    frapper(&mut a, axe());
    jusqu_a(&mut a, 6000, |a| tigre(a).2 == 0);
    app::avancer_de(&mut a, 2);
    let (v, o, _) = tigre(&mut a);
    assert!(o == OrdreVol::Tenir && v.phase == PhaseVol::Croisiere);
    // Posé, vide : l'ordre de frapper ne le fait pas décoller.
    let but = Pos { tile: T, local: [0.0, 50.0] };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![TIGRE], consigne: Consigne::Rejoindre { but } });
    jusqu_a(&mut a, 6000, |a| tigre(a).0.phase == PhaseVol::Pose);
    frapper(&mut a, axe());
    app::avancer_de(&mut a, 40);
    let (v, o, _) = tigre(&mut a);
    assert!(o == OrdreVol::Tenir && v.phase == PhaseVol::Pose);
}

#[test]
fn un_aeronef_en_vol_guide_les_bombes_des_autres() {
    let mut a = monde("", 1);
    let [vise, _] = axe();
    // Écart le plus grand de vingt bombes guidées au laser, larguées par un autre.
    let ecart = |a: &mut App| {
        let catalogue = a.world().resource::<Catalogue>();
        let bombe = catalogue.id_bombe("gbu").unwrap();
        let largage = |rang| Largage { aeronef: 99, bombe, de: vise, hauteur: 3000.0, vise, rang, balistique: false };
        a.world_mut().write_message_batch((0..20).map(largage));
        app::avancer_de(a, 1);
        let vol = &a.world().resource::<BombesEnVol>().0;
        assert_eq!(vol.len(), 20);
        vol.iter().map(|b| b.pos.distance(vise)).fold(0.0, f32::max)
    };
    // Posé, le Tigre ne désigne rien.
    let sans = ecart(&mut a);
    jusqu_a(&mut a, 1000, |a| a.world().resource::<BombesEnVol>().0.is_empty());
    let but = Pos { tile: CIBLE, local: [0.0, -200.0] };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![TIGRE], consigne: Consigne::Rejoindre { but } });
    jusqu_a(&mut a, 1000, |a| tigre(a).0.phase == PhaseVol::Croisiere);
    let avec = ecart(&mut a);
    assert!(sans > 20.0 && avec < 5.0, "{sans} m sans guidage, {avec} m avec");
    // Des nuages lui cachent le point visé : il ne désigne plus rien.
    jusqu_a(&mut a, 1000, |a| a.world().resource::<BombesEnVol>().0.is_empty());
    commun::meteo(&mut a, NUAGES);
    let cache = ecart(&mut a);
    assert!(cache > 20.0, "{cache} m sous les nuages");
}

#[test]
fn sous_des_nuages_bas_il_attend() {
    let mut a = monde("", 1);
    commun::meteo(&mut a, NUAGES);
    let alerte = |a: &App| commun::alertes(a).contains(&(TIGRE, GenreAlerte::PlafondBas));
    frapper(&mut a, axe());
    app::avancer_de(&mut a, 60);
    // Au sol, il garde son ordre, et le dit.
    let (v, o, _) = tigre(&mut a);
    assert!(v.phase == PhaseVol::Pose && matches!(o, OrdreVol::Frapper { .. }), "{v:?} {o:?}");
    assert!(alerte(&a));
    // Le ciel se lève : il y va.
    commun::meteo(&mut a, MeteoLocale::CALME);
    jusqu_a(&mut a, 6000, |a| tigre(a).2 < 44);
    // Il se referme au milieu de la passe : il s'arrête là, sans rien tirer de plus.
    commun::meteo(&mut a, NUAGES);
    app::avancer_de(&mut a, 2);
    let (avant, _, reste) = tigre(&mut a);
    app::avancer_de(&mut a, 700);
    let (apres, o, encore) = tigre(&mut a);
    assert!(reste > 0 && encore == reste, "{reste} puis {encore}");
    assert!(apres.pos.distance(avant.pos) < 1_200.0 && apres.elan.vitesse == [0.0; 2], "il freine : {apres:?}");
    assert!(matches!(o, OrdreVol::Frapper { .. }) && alerte(&a));
}

#[test]
fn hash_d_etat_independant_des_threads_pendant_la_passe() {
    let hash = |threads| {
        let mut a = monde(RECHANGE, threads);
        commun::hacher_a_chaque_tick(&mut a);
        frapper(&mut a, axe());
        app::avancer_de(&mut a, 1000);
        (tigre(&mut a).2, commun::hash(&a))
    };
    let (reste, h) = hash(1);
    assert!(reste < 44, "aucune roquette tirée");
    assert_eq!((reste, h), hash(8));
}
