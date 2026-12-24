//! Unités surprises par la marée (A-11, D-02) : réflexe, unités cernées, hommes et moteurs noyés.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::GroupeInitial;
use beta1_common::formation::NORD;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::GenreAlerte;
use beta1_server::app::{self, secondes};
use beta1_server::determinisme::StateHash;
use beta1_server::meteo::{HEURE_FIXE, Horloge};
use beta1_server::tiles::terrain::case;
use beta1_server::tiles::{PERIODE_MAREE, Publication, TileActive, hauteur_maree};
use beta1_server::unites::maree::Surprises;
use beta1_server::unites::{Mobile, Ordre, Unite};
use beta1_server::vehicules::Avaries;

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Numéros : trois fantassins (groupe 0), puis un VBCI (groupe 1).
const VBCI: u32 = 3;

/// Au milieu de la ligne `j` de cases, à `x` m du centre de la tile.
fn ligne(j: usize, x: f32) -> Pos {
    Pos { tile: T, local: [x, (j as f32 + 0.5) * 2.0 - 500.0] }
}

/// Les deux groupes à terre (ligne 300) sur la tile de `fabrique`, sans zombie, `minutes` après une
/// basse mer de 3 m : la mer monte d'environ 1,50 m par heure à mi-marée.
fn monde(fabrique: fn(TileId) -> Vec<u8>, minutes: i64, threads: usize) -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], fabrique);
    commun::marees_cote(&d, &[(T, 3000)]);
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let extremes = p.marees.as_ref().unwrap().extremes(T, HEURE_FIXE, HEURE_FIXE + 13 * 3_600_000);
    let basse_mer = extremes.into_iter().find(|e| !e.2).unwrap().0;
    let mut m = commun::monde(Some(p), vec![T]);
    let genre = |id| m.catalogue.id_unite(id).unwrap();
    let groupe = |membres, x| GroupeInitial {
        position: ligne(300, x),
        cap: NORD,
        membres,
        rayon_degage: 0.0,
        regiment: None,
        navire: None,
    };
    let groupes = vec![
        groupe(vec![genre("chef-de-groupe"), genre("fusilier"), genre("fusilier")], 0.0),
        groupe(vec![genre("vbci")], 60.0),
    ];
    m.scenario.as_mut().unwrap().groupes = groupes;
    let mut a = app::app(m, threads, false);
    a.world_mut().resource_mut::<Horloge>().depart = basse_mer + minutes * 60_000;
    app::avancer_de(&mut a, 40);
    assert_eq!(unites(&mut a).len(), 4);
    a
}

fn unites(a: &mut App) -> Vec<(u32, Pos, Ordre)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, m, o)| (u.numero, m.pos, *o)).collect();
    v.sort_by_key(|x| x.0);
    v
}

fn placer(a: &mut App, numero: u32, pos: Pos) {
    let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
    for (u, mut m) in q.iter_mut(a.world_mut()) {
        if u.numero == numero {
            m.pos = pos;
        }
    }
}

/// Altitude (cm) de l'estran sous chaque unité ; `None` : à terre.
fn altitudes(a: &mut App) -> Vec<Option<i32>> {
    let v = unites(a);
    let mut q = a.world_mut().query::<&TileActive>();
    let t = q.iter(a.world()).find(|t| t.id == T).unwrap().terrain.clone();
    v.iter().map(|(_, p, _)| t.altitude_estran(case(p.local).unwrap())).collect()
}

fn marees(a: &App) -> Vec<u32> {
    commun::alertes(a).into_iter().filter(|x| x.1 == GenreAlerte::Maree).map(|x| x.0).collect()
}

/// À mi-marée, deux hommes et le VBCI attendent 15 cm au-dessus du niveau moyen, le troisième 2 m
/// plus haut ; la mer sera sur les premiers dans un quart d'heure.
fn au_bord_de_l_eau(threads: usize) -> App {
    let mut a = monde(commun::tile_cote, 180, threads);
    for (n, p) in [(0, ligne(41, 0.0)), (1, ligne(41, 4.0)), (2, ligne(60, 0.0)), (VBCI, ligne(41, 60.0))] {
        placer(&mut a, n, p);
    }
    a
}

#[test]
fn au_bord_de_l_eau_on_remonte_au_sec() {
    let mut a = au_bord_de_l_eau(2);
    app::avancer_de(&mut a, PERIODE_MAREE - 40 + 1);
    let ordres = unites(&mut a);
    let but = |n: u32| match ordres[n as usize].2 {
        Ordre::Rejoindre { but } => Some(but),
        _ => None,
    };
    // Le troisième a encore le temps ; les autres ont chacun leur place.
    assert_eq!(ordres[2].2, Ordre::Tenir);
    let buts = [but(0).unwrap(), but(1).unwrap(), but(VBCI).unwrap()];
    assert!(buts[0].distance(buts[1]) >= 3.0, "{buts:?}");
    app::avancer_de(&mut a, secondes(120));
    // Au-dessus de la prochaine pleine mer (environ 2,90 m), ou hors de l'estran.
    let h = altitudes(&mut a);
    for n in [0, 1, VBCI as usize] {
        assert!(h[n].is_none_or(|h| h >= 290), "{h:?}");
    }
    assert_eq!(h[2], Some(205));
    assert_eq!(marees(&a), Vec::<u32>::new());
    // Au sec, le réflexe ne les déplace plus.
    let apres = unites(&mut a);
    app::avancer_de(&mut a, PERIODE_MAREE);
    assert_eq!(unites(&mut a)[..2].iter().map(|x| x.2).collect::<Vec<_>>(), [apres[0].2, apres[1].2]);
}

#[test]
fn meme_hash_a_un_et_huit_threads() {
    let hash = |threads| {
        let mut a = au_bord_de_l_eau(threads);
        app::avancer_de(&mut a, PERIODE_MAREE + secondes(30));
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(8));
}

#[test]
fn sur_un_banc_la_mer_cerne() {
    // La mer couvrira le banc (50 cm) dans moins de dix minutes, et rien n'en dépasse.
    let mut a = monde(commun::tile_banc, 200, 2);
    app::avancer_de(&mut a, PERIODE_MAREE - 40 + secondes(1));
    assert_eq!(a.world().resource::<Surprises>().cernees.iter().copied().collect::<Vec<_>>(), [0, 1, 2, VBCI]);
    // Elles tiennent, faute de mieux ; une alerte par groupe.
    assert!(unites(&mut a).iter().all(|x| x.2 == Ordre::Tenir));
    assert_eq!(marees(&a), [0, VBCI]);
}

#[test]
fn pris_par_la_mer_on_se_noie() {
    let mut a = monde(commun::tile_cote, 180, 2);
    // Sous 2,50 m d'eau : le VBCI noie son moteur aussitôt, les hommes perdent pied.
    let fond = ligne(12, 0.0);
    for (n, p) in [(0, fond), (1, ligne(12, 8.0)), (VBCI, ligne(12, 60.0))] {
        placer(&mut a, n, p);
    }
    app::avancer_de(&mut a, 40);
    assert!(a.world().resource::<Avaries>().immobilise(VBCI));
    assert_eq!(a.world().resource::<Surprises>().noyades.keys().copied().collect::<Vec<_>>(), [0, 1]);
    assert_eq!(marees(&a), [0]);
    assert!(commun::alertes(&a).contains(&(VBCI, GenreAlerte::VehiculeImmobilise)));

    // Repris d'un instantané, le compte de la noyade continue.
    let p = a.world().resource::<beta1_server::tiles::Donnees>().0.clone();
    let mut m = commun::monde(p, vec![T]);
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 2, false);
    app::verifier(&mut b).unwrap();
    *b.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut b, 40);

    // Le premier est retenu au fond ; le second regagne la grève à la minute de marée suivante.
    for _ in 0..secondes(330) / 200 {
        app::avancer_de(&mut a, 200);
        placer(&mut a, 0, fond);
    }
    assert_eq!(unites(&mut a).iter().map(|x| x.0).collect::<Vec<_>>(), [1, 2, VBCI]);
    assert!(altitudes(&mut a)[0].is_none_or(|h| h >= 290));
    assert!(a.world().resource::<Surprises>().noyades.is_empty());
}

#[test]
fn la_mer_monte_bien() {
    // Ce que supposent les essais : l'eau autour du niveau moyen trois heures après la basse mer.
    let a = monde(commun::tile_cote, 180, 1);
    let (w, h) = (a.world(), a.world().resource::<Horloge>());
    let p = w.resource::<beta1_server::tiles::Donnees>().0.clone();
    let mer = |tick| hauteur_maree(p.as_deref(), h, tick, T).unwrap();
    assert!((-40..=5).contains(&mer(0)), "{}", mer(0));
    assert!((25..=60).contains(&(mer(secondes(1200)) - mer(0))));
}
