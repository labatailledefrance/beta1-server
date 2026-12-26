//! Incendies : propagation sous le vent et sur les pentes, pluie, coupe-feu, eau et retardant, tempête de feu, passage
//! d'une tile à l'autre, zombies enflammés, déterminisme ; frappe d'un avion sur les vraies tiles.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::Extinction;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::MeteoLocale;
use beta1_common::tile::sections::GRID;
use beta1_server::app::{self, Monde};
use beta1_server::determinisme::StateHash;
use beta1_server::incendies::eau::Arrosage;
use beta1_server::incendies::{Allumage, Incendies};
use beta1_server::meteo::Meteo;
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

fn monde_de(m: MeteoLocale, threads: usize, fabrique: impl Fn(TileId) -> Vec<u8>) -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[O, C, E]], fabrique);
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let mut x: Monde = commun::monde(Some(p), vec![O, C, E]);
    if let Some(s) = &mut x.scenario {
        s.densite_zombies = 0.0;
    }
    let mut a = app::app(x, threads, false);
    app::avancer_de(&mut a, 2);
    commun::meteo(&mut a, m);
    app::avancer_de(&mut a, 20);
    a
}

/// Sec, vent d'ouest de 6 m/s (l'air va vers l'est).
const SEC: MeteoLocale = MeteoLocale {
    vent: [12, 0],
    rafales: 16,
    temperature: 30,
    humidite: 30,
    nuages: 0,
    pluie: 0,
    neige: 0,
    ..MeteoLocale::CALME
};

/// Cases touchées (en feu ou brûlées), en m depuis `p`, toutes tiles.
fn touchees(a: &App, p: Pos) -> Vec<[f32; 2]> {
    let inc = a.world().resource::<Incendies>();
    let mut v = Vec::new();
    for (t, f) in inc.iter() {
        let cases = f.cases_en_feu().chain(f.cases_brulees());
        for k in cases {
            let local = [(k as usize % GRID) as f32 * 2.0 - 499.0, (k as usize / GRID) as f32 * 2.0 - 499.0];
            v.push(p.vector_to(Pos { tile: t, local }));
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
    assert!(a.world().resource::<Incendies>().tuile(E).is_some_and(|f| f.nb_en_feu > 0 || f.nb_brulees > 0));
}

#[test]
fn le_feu_monte_les_pentes() {
    // Sans vent, sur un versant de 20° qui monte vers le nord.
    let sans_vent = MeteoLocale { vent: [0, 0], rafales: 0, ..SEC };
    let mut a = monde_de(sans_vent, 4, |t| commun::tile_versant(t, LANDE, 73));
    let p = Pos { tile: C, local: [1.0, 1.0] };
    a.world_mut().write_message(Allumage { pos: p });
    app::avancer_de(&mut a, 20 * 300);
    let t = touchees(&a, p);
    let vers = |d: [f32; 2]| t.iter().map(|v| v[0] * d[0] + v[1] * d[1]).fold(0.0, f32::max);
    let (haut, bas, cote) = (vers([0.0, 1.0]), vers([0.0, -1.0]), vers([1.0, 0.0]));
    eprintln!("en 5 min : {haut:.0} m vers le haut, {bas:.0} m vers le bas, {cote:.0} m de côté");
    assert!(haut > 30.0 && haut > 2.0 * cote.max(2.0), "{haut} m vers le haut, {cote} m de côté");
    assert!(haut > 4.0 * bas.max(2.0), "{haut} m vers le haut, {bas} m vers le bas");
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
    let f = inc.tuile(C).expect("feu de la tile du milieu");
    let nord = f.cases_en_feu().chain(f.cases_brulees()).filter(|k| *k as usize / GRID > 250).count();
    let sud = f.cases_en_feu().chain(f.cases_brulees()).filter(|k| *k as usize / GRID < 250).count();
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

/// Un feu de lande sous le vent passe d'une tile active à une tile inerte : repris d'un instantané,
/// il y brûle au même rythme. Le combustible, qui n'est pas sauvé, se relit avant le premier tick.
#[test]
fn reprise_exacte_d_un_incendie_en_tile_inerte() {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[O, C, E]], |t| commun::tile_foret(t, LANDE));
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let monde = |reprise| {
        let mut m = commun::monde(Some(p.clone()), vec![C]);
        m.reprise = reprise;
        m
    };
    let mut a = app::app(monde(None), 2, false);
    commun::maintenir(&mut a, vec![C]);
    app::avancer_de(&mut a, 2);
    commun::meteo(&mut a, SEC);
    app::avancer_de(&mut a, 20);
    a.world_mut().write_message(Allumage { pos: Pos { tile: C, local: [470.0, 100.0] } });
    let touche = |a: &App, t| a.world().resource::<Incendies>().tuile(t).is_some_and(|f| f.nb_en_feu > 0);
    while !touche(&a, E) {
        app::avancer_de(&mut a, 1);
        assert!(a.world().resource::<app::Tick>().0 < 20 * 600, "le feu n'atteint pas la tile inerte");
    }
    // Le feu vient d'y entrer, puis il y court.
    for _ in 0..2 {
        let mut b = app::app(monde(Some(commun::instantane(&mut a))), 8, false);
        commun::maintenir(&mut b, vec![C]);
        app::verifier(&mut b).unwrap();
        // La météo n'est pas de l'état : la même prévision, comme le serveur la relit au démarrage.
        let prevision = a.world().resource::<Meteo>().prevision.clone();
        b.world_mut().resource_mut::<Meteo>().prevision = prevision;
        commun::avancer_ensemble(&mut a, &mut b, 20 * 30);
    }
}

/// Une ligne de 200 m du nord au sud, mouillée pour `duree` secondes à 30 m sous le vent d'un feu de
/// lande ; rend jusqu'où il va vers l'est en cinq minutes (m, depuis la ligne).
fn devant_une_ligne(duree: f32, retardant: bool) -> f32 {
    let mut a = monde_de(SEC, 4, |t| commun::tile_foret(t, LANDE));
    let p = Pos { tile: C, local: [0.0, 100.0] };
    for k in -10..=10 {
        let pos = p.offset([30.0, 10.0 * k as f32]);
        a.world_mut().write_message(Arrosage {
            pos,
            litres: 500.0,
            extinction: Extinction { rayon: 9.0, duree, retardant },
        });
    }
    a.world_mut().write_message(Allumage { pos: p });
    app::avancer_de(&mut a, 20 * 300);
    touchees(&a, p).iter().map(|d| d[0] - 30.0).fold(f32::MIN, f32::max)
}

#[test]
fn une_ligne_mouillee_arrete_le_feu_tant_qu_elle_l_est() {
    for retardant in [false, true] {
        let est = devant_une_ligne(3600.0, retardant);
        assert!((-12.0..0.0).contains(&est), "le feu bute sur la ligne : {est} m");
    }
    let est = devant_une_ligne(60.0, false);
    assert!(est > 9.0, "sèche avant la fin du feu, elle brûle : {est} m");
}

#[test]
fn l_eau_eteint_ce_qui_brule() {
    let mut a = monde(LANDE, SEC, 4);
    let p = Pos { tile: C, local: [0.0, 100.0] };
    a.world_mut().write_message(Allumage { pos: p });
    app::avancer_de(&mut a, 20 * 20);
    let n = a.world().resource::<Incendies>().nb_en_feu();
    assert!(n > 1, "{n} cases en feu");
    let extinction = Extinction { rayon: 40.0, duree: 600.0, retardant: false };
    a.world_mut().write_message(Arrosage { pos: p, litres: 5000.0, extinction });
    app::avancer_de(&mut a, 1);
    assert_eq!(a.world().resource::<Incendies>().nb_en_feu(), 0);
    app::avancer_de(&mut a, 20 * 60);
    let inc = a.world().resource::<Incendies>();
    assert_eq!((inc.nb_en_feu(), inc.nb_brulees()), (0, n as u64), "rien ne reprend");
}

/// Un incendie dense de plus d'un demi-kilomètre carré aspire l'air autour de lui.
#[test]
fn tempete_de_feu() {
    let essai = |threads| {
        let mut a = monde_de(SEC, threads, |t| commun::tile_foret(t, LANDE));
        let lignes = (0..GRID).flat_map(|j| (0..GRID / 2).map(move |i| (2 * i, j)));
        a.world_mut().write_message_batch(
            lignes.map(|(i, j)| Allumage {
                pos: Pos { tile: C, local: [i as f32 * 2.0 - 499.0, j as f32 * 2.0 - 499.0] },
            }),
        );
        app::avancer_de(&mut a, 20 * 20);
        let vent = |x| a.world().resource::<Incendies>().tempete.vent(Pos { tile: C, local: [x, 0.0] }.normalized())[0];
        assert!(vent(-600.0) > 1.0 && vent(600.0) < -1.0, "{} et {} m/s", vent(-600.0), vent(600.0));
        a.world().resource::<StateHash>().0
    };
    assert_eq!(essai(1), essai(8));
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

/// Sonde sur les vraies tiles du Finistère (publication locale, sautée sans elle ; lancée à la
/// main : `cargo test --release --test incendies -- --ignored --nocapture`) : ce que coûte au
/// tick l'instantané d'un très grand incendie, celui d'un tir de M51 à dix têtes.
#[test]
#[ignore]
fn sonde_instantane_d_une_frappe_nucleaire() {
    use beta1_server::catalogue::Catalogue;
    use beta1_server::explosions::Tir;
    use std::time::Instant;

    let racine =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/beta1-local-tiles/0de50050-marees");
    if !racine.join("COMPLET").is_file() {
        eprintln!("pas de publication locale : sonde sautée");
        return;
    }
    let p = Arc::new(Publication::ouvrir(&racine, 8).unwrap());
    let mut a = app::app(commun::monde(Some(p), vec![]), 8, false);
    a.insert_resource(beta1_server::determinisme::HashParTick(false));
    app::avancer_de(&mut a, 2);
    commun::meteo(&mut a, SEC);
    let bombe = a.world().resource::<Catalogue>().id_bombe("m51").unwrap();
    for k in 0..10 {
        let pos = Pos::new(170 + 15 * (k % 5), 6810 + 15 * (k / 5), 0.0, 0.0);
        a.world_mut().write_message(Tir { pos, bombe, tick: 100, id: k as u64 });
    }
    app::avancer_de(&mut a, 110);
    for minutes in [0, 2, 5] {
        app::avancer_de(&mut a, 20 * 60 * minutes);
        let inc = a.world().resource::<Incendies>();
        let (tiles, feu, brulees, agenda) = (inc.nb_tiles(), inc.nb_en_feu(), inc.nb_brulees(), inc.programmes());
        let t = Instant::now();
        let copie = inc.clone();
        let clone = t.elapsed();
        drop(copie);
        let t = Instant::now();
        let etat = beta1_server::etat::relever(a.world_mut());
        let releve = t.elapsed();
        let t = Instant::now();
        let mut w = beta1_common::codec::Writer::default();
        etat.ecrire(&mut w);
        eprintln!(
            "{minutes} min : {tiles} tiles, {feu} en feu, {brulees} brûlées, {agenda} programmés ; clone {clone:.1?}, \
             relevé {releve:.1?}, écriture {:.1?}, {} Mo",
            t.elapsed(),
            w.buf.len() / 1_000_000
        );
    }
}
