//! Feux de bâtiments (A-06) : ce qu'il en reste une fois éteints, d'une maison à l'autre et d'une tile à la voisine,
//! de la végétation à une maison. L'évacuation, l'eau et les flammes des armes sont dans `batiments.rs`.

use std::sync::Arc;

use bevy::ecs::message::Messages;
use bevy::prelude::*;

use crate::commun::{self, Maison};
use beta1_common::catalogue::Extinction;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{BATIMENT_EFFONDRE, BATIMENT_EVENTRE, MeteoLocale};
use beta1_server::app::{self, Tick, secondes};
use beta1_server::batiments::{
    BRULE, BatimentPerdu, BatimentRebati, BatimentsTile, Degats, EN_FEU, FeuxBatiments, INTACT,
};
use beta1_server::incendies::eau::Arrosage;
use beta1_server::incendies::{Allumage, Flammes};
use beta1_server::tiles::Publication;

const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Classes d'une cabane et d'une maison de pierre.
const LEGER: u8 = 0;
const MACONNERIE: u8 = 2;
/// Forêt fermée de feuillus : une case y brûle un quart d'heure au moins.
const FUTAIE: u8 = 1;

/// Deux tiles inertes que rend `fabrique`, à l'air saturé : la végétation en feu le reste, sans rien gagner.
fn monde(threads: usize, fabrique: impl Fn(TileId) -> Vec<u8>) -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T, EST]], fabrique);
    let mut a = app::app(commun::monde(Some(Arc::new(Publication::ouvrir(&d, 1).unwrap())), vec![]), threads, false);
    app::avancer_de(&mut a, 2);
    commun::meteo(&mut a, MeteoLocale { humidite: 100, ..MeteoLocale::CALME });
    a
}

/// Le feu connaît ces bâtiments de `T`, de 5 m de rayon : (centre, classe).
fn connus(a: &mut App, batiments: &[([f32; 2], u8)]) {
    let n = batiments.len();
    let (centres, classes) = batiments.iter().copied().unzip();
    let b = BatimentsTile::new((1..=n as u64).collect(), centres, vec![5.0; n], classes);
    a.world_mut().resource_mut::<FeuxBatiments>().tiles.insert(T, Arc::new(b));
}

/// Au tick suivant, ces bâtiments de `T` s'allument, ou s'éteignent d'eux-mêmes.
fn au_prochain_tick(a: &mut App, rangs: std::ops::Range<u32>, eteindre: bool) {
    let t = a.world().resource::<Tick>().0 + 1;
    let mut feux = a.world_mut().resource_mut::<FeuxBatiments>();
    for i in rangs {
        feux.programmer(t, T, i, eteindre);
    }
}

/// Feu de chaque bâtiment de la tile.
fn feux(a: &App, t: TileId) -> Vec<u8> {
    a.world().resource::<Degats>().tiles.get(&t).map(|e| e.feux.clone()).unwrap_or_default()
}

/// Bâtiments en feu, et brûlés.
fn comptes(a: &App) -> (u64, u64) {
    let f = a.world().resource::<FeuxBatiments>();
    (f.en_feu, f.brules)
}

/// Le feu éteint, une cabane s'est effondrée et une maison de pierre a ses murs ; ceux qui y sont restés le savent. Rebâtie,
/// elle est intacte.
#[test]
fn ce_qu_il_reste_d_un_batiment_brule() {
    let mut a = monde(1, commun::tile_essai);
    connus(&mut a, &[([0.0, 100.0], LEGER), ([200.0, 100.0], MACONNERIE)]);
    au_prochain_tick(&mut a, 0..2, false);
    app::avancer_de(&mut a, 1);
    assert_eq!((feux(&a, T), comptes(&a)), (vec![EN_FEU; 2], (2, 0)));
    au_prochain_tick(&mut a, 0..2, true);
    app::avancer_de(&mut a, 1);
    assert_eq!((feux(&a, T), comptes(&a)), (vec![BRULE; 2], (0, 2)));
    let etat = a.world().resource::<Degats>().tiles[&T].clone();
    assert_eq!((etat.etats, etat.pertes), (vec![BATIMENT_EFFONDRE, BATIMENT_EVENTRE], vec![u8::MAX, 128]));
    let perdus = a.world().resource::<Messages<BatimentPerdu>>();
    let perdus: Vec<(u64, bool)> = perdus.get_cursor().read(perdus).map(|p| (p.batiment, p.effondre)).collect();
    assert_eq!(perdus, [(1, true), (2, false)]);
    a.world_mut().write_message(BatimentRebati { tile: T, batiment: 2 });
    app::avancer_de(&mut a, 2);
    assert_eq!((feux(&a, T), comptes(&a)), (vec![BRULE, INTACT], (0, 1)));
}

/// Une rangée de maisons le long de chaque bord est et ouest : d'une tile à l'autre, leurs centres sont à 16 m.
fn rangees() -> Vec<Maison> {
    let maison = |k: u64| {
        let (x, y) = (if k < 10 { -498.0 } else { 486.0 }, -200.0 + 14.0 * (k % 10) as f32);
        (k + 1, [[x, y], [x + 12.0, y + 12.0]], 60)
    };
    (0..20).map(maison).collect()
}

/// Le feu court le long d'une rue et passe dans la tile voisine, dont il ne connaissait pas les maisons ; à 970 m, l'autre
/// rangée ne risque rien. Même état à 1 et 8 threads.
#[test]
fn le_feu_passe_d_une_maison_a_l_autre_et_d_une_tile_a_l_autre() {
    let vivre = |threads| {
        let maisons = rangees();
        let mut a = monde(threads, |t| commun::tile_batiments(t, &maisons));
        commun::hacher_a_chaque_tick(&mut a);
        a.world_mut().write_message(Flammes { pos: Pos { tile: T, local: [492.0, -130.0] }, rayon: 30.0 });
        for _ in 0..40 {
            app::avancer_de(&mut a, secondes(30));
            if feux(&a, EST).iter().filter(|f| **f != INTACT).count() >= 3 {
                break;
            }
        }
        a
    };
    let a = vivre(1);
    let touchees = |t| feux(&a, t).iter().map(|f| *f != INTACT).collect::<Vec<_>>();
    let (ici, est) = (touchees(T), touchees(EST));
    let n = |v: &[bool]| v.iter().filter(|x| **x).count();
    assert!(n(&ici[10..]) >= 3 && n(&est[..10]) >= 3, "{ici:?} puis {est:?}");
    assert_eq!((n(&ici[..10]), n(&est[10..])), (0, 0));
    assert_eq!(commun::hash(&a), commun::hash(&vivre(8)));
}

/// Des arbres qui brûlent contre ses murs allument une maison en quelques minutes ; mouillée, non ; à cent mètres, non plus.
#[test]
fn la_vegetation_en_feu_allume_les_maisons_seches_qu_elle_leche() {
    let mut a = monde(1, |t| commun::tile_foret(t, FUTAIE));
    let maisons: Vec<_> =
        (0..30).map(|k| ([-270.0 + 60.0 * (k % 10) as f32, 200.0 * (k / 10) as f32], MACONNERIE)).collect();
    connus(&mut a, &maisons);
    for (k, &(local, _)) in maisons.iter().enumerate() {
        let centre = Pos { tile: T, local };
        if (10..20).contains(&k) {
            let extinction = Extinction { rayon: 3.0, duree: 900.0, retardant: false };
            a.world_mut().write_message(Arrosage { pos: centre, litres: 100.0, extinction });
        }
        if k < 20 {
            a.world_mut().write_message(Allumage { pos: centre.offset([7.0, 0.0]) });
        }
    }
    app::avancer_de(&mut a, secondes(300));
    let prises: Vec<usize> = feux(&a, T).chunks(10).map(|r| r.iter().filter(|f| **f != INTACT).count()).collect();
    assert!(prises[0] >= 6, "{prises:?}");
    assert_eq!(prises[1..], [0, 0], "mouillées, puis loin du feu");
}
