//! Incendies : propagation sous le vent, pluie, coupe-feu, passage d'une tile à
//! l'autre, zombies enflammés, déterminisme ; frappe d'un avion sur les vraies tiles.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::meteo::{Grille, Prevision};
use beta1_common::protocol::MeteoLocale;
use beta1_common::tile::sections::GRID;
use beta1_server::app::{self, Monde};
use beta1_server::determinisme::StateHash;
use beta1_server::incendies::{Allumage, Incendies};
use beta1_server::meteo::{Horloge, Meteo};
use beta1_server::tiles::Publication;

/// Trois tiles d'ouest en est (tiles d'essai : bâti pour i < 100, rivière en j = 250, mer en j = 0).
const O: TileId = TileId { ix: 146, iy: 6837 };
const C: TileId = TileId { ix: 147, iy: 6837 };
const E: TileId = TileId { ix: 148, iy: 6837 };
/// Lande ligneuse : le combustible le plus rapide du mod `base`.
const LANDE: u8 = 6;

fn monde(veg: u8, meteo: MeteoLocale, threads: usize) -> App {
    monde_de(meteo, threads, |t| commun::tile_vegetation(t, veg))
}

fn monde_de(meteo: MeteoLocale, threads: usize, fabrique: impl Fn(TileId) -> Vec<u8>) -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[O, C, E]], fabrique);
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let mut m: Monde = commun::monde(Some(p), vec![O, C, E]);
    if let Some(s) = &mut m.scenario {
        s.densite_zombies = 0.0;
    }
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 2);
    // Prévision uniforme sur la Bretagne.
    let depart = a.world().resource::<Horloge>().depart;
    let g = Grille { sud: 46_000, ouest: -7_000, pas: 500, lignes: 8, colonnes: 12 };
    let mut pr = Prevision::new(depart - 3_600_000, 6 * 3_600_000, 4, vec![g]).unwrap();
    pr.valeurs.iter_mut().for_each(|v| *v = meteo);
    a.world_mut().resource_mut::<Meteo>().prevision = Some(Arc::new(pr));
    app::avancer_de(&mut a, 20);
    a
}

/// Sec, vent d'ouest de 6 m/s (l'air va vers l'est).
const SEC: MeteoLocale =
    MeteoLocale { vent: [12, 0], rafales: 16, temperature: 30, humidite: 30, nuages: 0, pluie: 0, neige: 0 };

/// Cases touchées (en feu ou brûlées), en m depuis `p`, toutes tiles.
fn touchees(a: &App, p: Pos) -> Vec<[f32; 2]> {
    let inc = a.world().resource::<Incendies>();
    let mut v = Vec::new();
    for (t, f) in &inc.tiles {
        let cases = f.en_feu.keys().copied().chain(f.cases_brulees());
        for k in cases {
            let local = [(k as usize % GRID) as f32 * 2.0 - 499.0, (k as usize / GRID) as f32 * 2.0 - 499.0];
            v.push(p.vector_to(Pos { tile: *t, local }));
        }
    }
    v
}

#[test]
fn le_feu_court_sous_le_vent_et_passe_dans_la_tile_voisine() {
    let mut a = monde_de(SEC, 4, |t| commun::tile_foret(t, LANDE));
    // Près du bord est de la tile du milieu.
    let p = Pos { tile: C, local: [470.0, 100.0] };
    a.world_mut().write_message(Allumage { pos: p });
    app::avancer_de(&mut a, 20 * 300);
    let t = touchees(&a, p);
    let est = t.iter().map(|d| d[0]).fold(0.0, f32::max);
    let ouest = t.iter().map(|d| -d[0]).fold(0.0, f32::max);
    eprintln!("{} cases touchées ; {est:.0} m vers l'est, {ouest:.0} m vers l'ouest", t.len());
    assert!(est > 40.0, "sous le vent : {est} m en 5 min");
    assert!(est > 8.0 * ouest.max(2.0), "contre le vent, il recule à peine : {ouest} m");
    assert!(a.world().resource::<Incendies>().tiles.get(&E).is_some_and(|f| !f.en_feu.is_empty() || f.nb_brulees > 0));
}

#[test]
fn la_riviere_arrete_le_feu() {
    // Vent du sud : le feu monte vers la rivière (j = 250, y = 1 m) et s'y arrête.
    let sud = MeteoLocale { vent: [0, 12], ..SEC };
    let mut a = monde(LANDE, sud, 4);
    let p = Pos { tile: C, local: [0.0, -40.0] };
    a.world_mut().write_message(Allumage { pos: p });
    app::avancer_de(&mut a, 20 * 300);
    let inc = a.world().resource::<Incendies>();
    let f = &inc.tiles[&C];
    let nord = f.en_feu.keys().copied().chain(f.cases_brulees()).filter(|k| *k as usize / GRID > 250).count();
    let sud = f.en_feu.keys().copied().chain(f.cases_brulees()).filter(|k| *k as usize / GRID < 250).count();
    assert!(sud > 100, "{sud} cases au sud de la rivière");
    assert_eq!(nord, 0, "la rivière est un coupe-feu");
}

#[test]
fn sous_la_pluie_rien_ne_se_propage() {
    let pluie = MeteoLocale { pluie: 80, humidite: 98, ..SEC };
    let mut a = monde(LANDE, pluie, 4);
    let p = Pos { tile: C, local: [0.0, 100.0] };
    a.world_mut().write_message(Allumage { pos: p });
    app::avancer_de(&mut a, 20 * 60);
    let inc = a.world().resource::<Incendies>();
    assert_eq!(inc.allumees, 1, "seule la case allumée a brûlé");
    assert_eq!(inc.nb_en_feu(), 0, "la pluie l'a éteinte");
}

#[test]
fn rien_ne_brule_sans_vegetation() {
    let mut a = monde(0, SEC, 4);
    a.world_mut().write_message(Allumage { pos: Pos { tile: C, local: [0.0, 100.0] } });
    app::avancer_de(&mut a, 40);
    assert_eq!(a.world().resource::<Incendies>().allumees, 0);
}

#[test]
fn le_feu_est_deterministe() {
    let hash = |threads| {
        let mut a = monde(LANDE, SEC, threads);
        a.world_mut().write_message(Allumage { pos: Pos { tile: C, local: [300.0, 100.0] } });
        app::avancer_de(&mut a, 20 * 120);
        assert!(a.world().resource::<Incendies>().allumees > 50);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(8));
}

/// Une bombe larguée est une unité en vol : numéro neuf dans la suite des unités, position
/// qui descend vers le point d'impact, puis explosion au tick prévu et retrait.
#[test]
fn la_bombe_en_vol_a_un_numero_et_descend() {
    use beta1_server::app::Tick;
    use beta1_server::catalogue::{Catalogue, IdBombe};
    use beta1_server::frappes::{Bilan, BombesEnVol, Largage};
    use beta1_server::unites::ProchaineUnite;
    let mut a = monde(0, SEC, 1);
    let bombe = a.world().resource::<Catalogue>().bombes().iter().position(|b| b.id == "aasm-hammer").unwrap();
    let avant = a.world().resource::<ProchaineUnite>().0;
    let de = Pos { tile: O, local: [0.0, 0.0] };
    let vise = Pos { tile: E, local: [0.0, 0.0] };
    a.world_mut().write_message(Largage {
        aeronef: 3,
        bombe: IdBombe(bombe as u16),
        de,
        hauteur: 3000.0,
        vise,
        rang: 0,
        balistique: false,
    });
    app::avancer_de(&mut a, 1);
    let b = a.world().resource::<BombesEnVol>().0[0];
    assert_eq!((b.numero, b.tireur), (avant, 3));
    assert_eq!(a.world().resource::<ProchaineUnite>().0, avant + 1);
    let mut hauteur = f32::MAX;
    let mut distance = f32::MAX;
    while a.world().resource::<BombesEnVol>().0.len() == 1 {
        let t = a.world().resource::<Tick>().0;
        let (p, h, _) = b.position(t);
        assert!(h <= hauteur && p.distance(b.pos) <= distance);
        (hauteur, distance) = (h, p.distance(b.pos));
        app::avancer_de(&mut a, 1);
    }
    assert_eq!(a.world().resource::<Tick>().0, b.impact);
    assert_eq!(a.world().resource::<Bilan>().explosions, 1);
}
