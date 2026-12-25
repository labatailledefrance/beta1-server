//! Colonnes, évitement et croisement des véhicules : en file sans se chevaucher, arrivée en
//! file, détour autour d'un véhicule arrêté et d'un cratère, arrêt devant un but occupé, rencontres
//! entre véhicules en marche, fantassins qui s'écartent, déterminisme et reprise.

mod commun;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::determinisme::StateHash;
use beta1_server::explosions::{Cratere, Crateres};
use beta1_server::sauvegarde::reprise::Reprise;
use beta1_server::tiles::Publication;
use beta1_server::unites::colonne::{INTERVALLE, distance_de_suivi};
use beta1_server::unites::evitement::distance_segment;
use beta1_server::unites::{Colonne, Gabarit, Mobile, OrdreJoueur, Unite};

/// Tile des groupes et sa voisine à l'est (tiles d'essai : bâti pour x < -300,
/// rivière en y = 0, mer en y = -500).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };

/// Mod `base` et un mod d'essai : un groupe par (x, y, membres), positions locales de `T` ; sans zombie.
fn catalogue(groupes: &[(f32, f32, &[&str])]) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-colonne/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-colonne/mod.toml"),
        "id = \"essai-colonne\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let mut s = String::from(
        "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
         tiles_actives = [{ zone = \"LAMB93\", x = [146, 147], y = [6837, 6837] }]\n",
    );
    for (x, y, membres) in groupes {
        let m: Vec<String> = membres.iter().map(|m| format!("\"{m}\"")).collect();
        s += &format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {}\ny = {}\nmembres = [{}]\n",
            146_500.0 + x,
            6_837_500.0 + y,
            m.join(", ")
        );
    }
    std::fs::write(d.join("essai-colonne/scenarios/officiel.toml"), s).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-colonne".to_owned()]).unwrap()
}

fn monde(threads: usize, groupes: &[(f32, f32, &[&str])]) -> App {
    let mut a = monde_de(&commun::ouvrir(&[&[T, EST]]), threads, groupes, None);
    app::avancer_de(&mut a, 40);
    a
}

/// Le monde des `groupes` sur `p`, neuf ou repris, avant son premier tick.
fn monde_de(
    p: &Arc<Publication>,
    threads: usize,
    groupes: &[(f32, f32, &[&str])],
    reprise: Option<Arc<Reprise>>,
) -> App {
    let mut m = Monde::new(catalogue(groupes), Some(p.clone()), "officiel").unwrap();
    m.reprise = reprise;
    app::app(m, threads, false)
}

/// Véhicules au sol, par numéro : (numéro, mobile, gabarit).
fn vehicules(a: &mut App) -> Vec<(u32, Mobile, Gabarit)> {
    let catalogue = a.world().resource::<Catalogue>().clone();
    let mut v: Vec<_> = a
        .world_mut()
        .query::<(&Unite, &Mobile)>()
        .iter(a.world())
        .filter_map(|(u, m)| Gabarit::de(&catalogue, u.genre).map(|g| (u.numero, *m, g)))
        .collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Distance entre les capsules de deux véhicules (négative s'ils se chevauchent).
fn jeu(a: (Mobile, Gabarit), b: (Mobile, Gabarit)) -> f32 {
    let axe = |m: Mobile, g: Gabarit, origine: Pos| {
        let c = origine.vector_to(m.pos);
        let (ux, uy) = (m.cap.cos() * g.demi_axe(), m.cap.sin() * g.demi_axe());
        ([c[0] - ux, c[1] - uy], [c[0] + ux, c[1] + uy])
    };
    let o = a.0.pos;
    let ((a0, a1), (b0, b1)) = (axe(a.0, a.1, o), axe(b.0, b.1, o));
    let croise = |p: [f32; 2], q: [f32; 2], r: [f32; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let secants = croise(a0, a1, b0) * croise(a0, a1, b1) < 0.0 && croise(b0, b1, a0) * croise(b0, b1, a1) < 0.0;
    let d = if secants {
        0.0
    } else {
        [
            distance_segment(a0, b0, b1),
            distance_segment(a1, b0, b1),
            distance_segment(b0, a0, a1),
            distance_segment(b1, a0, a1),
        ]
        .into_iter()
        .fold(f32::MAX, f32::min)
    };
    d - a.1.rayon() - b.1.rayon()
}

/// Aucun véhicule n'en chevauche un autre.
fn sans_chevauchement(a: &mut App, tick: u64) {
    let v = vehicules(a);
    for i in 0..v.len() {
        for j in i + 1..v.len() {
            let x = jeu((v[i].1, v[i].2), (v[j].1, v[j].2));
            assert!(x > 0.0, "tick {tick} : {} et {} se chevauchent ({x} m)", v[i].0, v[j].0);
        }
    }
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn arretes(a: &mut App) -> bool {
    vehicules(a).iter().all(|(_, m, _)| m.vitesse == [0.0; 2])
}

/// Avance tick par tick en vérifiant qu'aucun véhicule n'en chevauche un autre,
/// jusqu'à ce que `f` soit vrai (`max` ticks au plus) ; rend le nombre de ticks.
fn rouler(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) -> u64 {
    for k in 0..max {
        sans_chevauchement(a, k);
        if k > 60 && f(a) {
            return k;
        }
        app::avancer_de(a, 1);
    }
    panic!("condition jamais remplie en {max} ticks");
}

const QUATRE: &[&str] = &["leclerc", "vbci", "pvp", "gbc-180"];

#[test]
fn colonne_en_file_sans_chevauchement() {
    let mut a = monde(2, &[(0.0, 100.0, QUATRE)]);
    let but = Pos { tile: T, local: [300.0, 120.0] };
    ordonner(&mut a, vec![0, 1, 2, 3], Consigne::Rejoindre { but });
    // Rangés quand tous ont leur trajet : rangs 0 à 3, une seule colonne.
    app::avancer_de(&mut a, 40);
    let mut rangs: Vec<(u32, u16)> =
        a.world_mut().query::<&Colonne>().iter(a.world()).map(|c| (c.numero, c.rang)).collect();
    rangs.sort_unstable();
    assert_eq!(rangs.iter().map(|x| x.1).collect::<Vec<_>>(), [0, 1, 2, 3], "{rangs:?}");
    assert!(rangs.iter().all(|x| x.0 == rangs[0].0));
    rouler(&mut a, 20 * 120, arretes);
    // En file derrière la tête, arrêtée au point visé.
    let mut v = vehicules(&mut a);
    v.sort_unstable_by(|x, y| x.1.pos.distance(but).total_cmp(&y.1.pos.distance(but)));
    assert!(v[0].1.pos.distance(but) < 1.0, "tête à {} m du but", v[0].1.pos.distance(but));
    for w in v.windows(2) {
        let (d, voulu) = (w[0].1.pos.distance(w[1].1.pos), distance_de_suivi(w[0].2, w[1].2));
        assert!(d > voulu - 1.0 && d < voulu + INTERVALLE, "{} derrière {} à {d} m ({voulu} voulus)", w[1].0, w[0].0);
    }
}

#[test]
fn contourne_un_vehicule_arrete() {
    // Un Leclerc arrêté en travers du chemin du VBCI.
    let mut a = monde(2, &[(150.0, 100.0, &["leclerc"]), (0.0, 100.0, &["vbci"])]);
    let but = Pos { tile: T, local: [300.0, 100.0] };
    let leclerc = vehicules(&mut a)[0].1.pos;
    ordonner(&mut a, vec![1], Consigne::Rejoindre { but });
    let ticks = rouler(&mut a, 20 * 60, |a| vehicules(a)[1].1.pos.distance(but) < 1.0);
    // 300 m à 40 km/h : moins de 40 s, détour compris.
    assert!(ticks < 20 * 40, "{ticks} ticks");
    assert!(vehicules(&mut a)[0].1.pos.distance(leclerc) < 0.01, "le Leclerc n'a pas bougé");
}

/// Un cratère sur le chemin : le VBCI le contourne, le Leclerc le traverse (B-05).
#[test]
fn un_cratere_se_contourne_a_roues_et_se_traverse_a_chenilles() {
    let mut a = monde(2, &[(0.0, 100.0, &["vbci"]), (0.0, 200.0, &["leclerc"])]);
    let en = |x: f32, y: f32| Pos { tile: T, local: [x, y] };
    let crateres = [en(150.0, 100.0), en(150.0, 200.0)];
    for (id, pos) in (1..).zip(crateres) {
        a.world_mut().resource_mut::<Crateres>().creuser(Cratere { pos, rayon: 5.0, tick: 1, id });
    }
    for (unite, y) in [(0, 100.0), (1, 200.0)] {
        ordonner(&mut a, vec![unite], Consigne::Rejoindre { but: en(300.0, y) });
    }
    let mut au_plus_pres = [f32::MAX; 2];
    rouler(&mut a, 20 * 60, |a| {
        let v = vehicules(a);
        for (k, d) in au_plus_pres.iter_mut().enumerate() {
            *d = d.min(v[k].1.pos.distance(crateres[k]));
        }
        (0..2).all(|k| v[k].1.pos.distance(en(300.0, [100.0, 200.0][k])) < 1.0)
    });
    assert!(au_plus_pres[0] > 5.0, "le VBCI passe à {} m du centre", au_plus_pres[0]);
    assert!(au_plus_pres[1] < 1.0, "le Leclerc passe à {} m du centre", au_plus_pres[1]);
}

#[test]
fn but_occupe_il_s_arrete_devant() {
    let mut a = monde(2, &[(150.0, 100.0, &["leclerc"]), (0.0, 100.0, &["vbci"])]);
    let leclerc = vehicules(&mut a)[0].1.pos;
    ordonner(&mut a, vec![1], Consigne::Rejoindre { but: leclerc });
    rouler(&mut a, 20 * 60, arretes);
    let d = vehicules(&mut a)[1].1.pos.distance(leclerc);
    // Devant lui : moins de 20 m, sans le toucher.
    assert!(d < 20.0, "arrêté à {d} m");
}

#[test]
fn meme_hash_quel_que_soit_le_nombre_de_threads() {
    let hash = |threads| {
        let mut a = monde(threads, &[(150.0, 100.0, &["griffon-vtt"]), (0.0, 100.0, QUATRE)]);
        ordonner(&mut a, vec![1, 2, 3, 4], Consigne::Rejoindre { but: Pos { tile: T, local: [300.0, 100.0] } });
        app::avancer_de(&mut a, 800);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(4));
}

/// Où se pose un groupe du scénario en y = 100 : au centre de sa case de 2 m.
const AXE: f32 = 101.0;

/// Point à `x` m à l'est du centre de la tile d'essai, sur la ligne des groupes.
fn en(x: f32) -> Pos {
    Pos { tile: T, local: [x, AXE] }
}

/// Envoie chaque unité à son but, seule.
fn envoyer(a: &mut App, buts: &[(u32, Pos)]) {
    for &(unite, but) in buts {
        ordonner(a, vec![unite], Consigne::Rejoindre { but });
    }
}

/// Tous les véhicules sont à leur but, dans l'ordre de `buts`.
fn arrives(v: &[(u32, Mobile, Gabarit)], buts: &[(u32, Pos)]) -> bool {
    buts.iter().all(|(n, but)| v.iter().any(|x| x.0 == *n && x.1.pos.distance(*but) < 1.0))
}

/// De face : chacun serre à droite sans ralentir, puis revient à son axe.
#[test]
fn deux_vehicules_se_croisent_par_la_droite() {
    let mut a = monde(2, &[(0.0, 100.0, &["vbci"]), (300.0, 100.0, &["leclerc"])]);
    let buts = [(0, en(300.0)), (1, en(0.0))];
    envoyer(&mut a, &buts);
    let (mut vbci, mut leclerc) = (0.0f32, 0.0f32);
    let ticks = rouler(&mut a, 20 * 60, |a| {
        let v = vehicules(a);
        // À droite : au sud pour qui va vers l'est, au nord pour qui va vers l'ouest.
        vbci = vbci.max(AXE - v[0].1.pos.local[1]);
        leclerc = leclerc.max(v[1].1.pos.local[1] - AXE);
        arrives(&v, &buts)
    });
    assert!(vbci > 1.0 && leclerc > 1.0, "écarts : {vbci} m, {leclerc} m");
    // 300 m à 40 km/h, sans s'arrêter.
    assert!(ticks < 20 * 36, "{ticks} ticks");
}

#[test]
fn deux_colonnes_se_croisent() {
    let mut a = monde(2, &[(-150.0, 100.0, QUATRE), (350.0, 100.0, QUATRE)]);
    ordonner(&mut a, vec![0, 1, 2, 3], Consigne::Rejoindre { but: en(350.0) });
    ordonner(&mut a, vec![4, 5, 6, 7], Consigne::Rejoindre { but: en(-150.0) });
    rouler(&mut a, 20 * 180, |a| {
        let v = vehicules(a);
        let pres = |n: std::ops::Range<usize>, but: Pos| v[n].iter().any(|x| x.1.pos.distance(but) < 1.0);
        pres(0..4, en(350.0)) && pres(4..8, en(-150.0))
    });
}

/// Leurs routes ne se superposent pas : chacune passe d'un côté à l'autre de celle d'en face.
#[test]
fn deux_colonnes_se_croisent_de_biais() {
    let mut a = monde(2, &[(-150.0, 94.0, QUATRE), (350.0, 94.0, QUATRE)]);
    let buts = [Pos { tile: T, local: [350.0, 106.0] }, Pos { tile: T, local: [-150.0, 106.0] }];
    ordonner(&mut a, vec![0, 1, 2, 3], Consigne::Rejoindre { but: buts[0] });
    ordonner(&mut a, vec![4, 5, 6, 7], Consigne::Rejoindre { but: buts[1] });
    rouler(&mut a, 20 * 180, |a| {
        let v = vehicules(a);
        let pres = |n: std::ops::Range<usize>, but: Pos| v[n].iter().any(|x| x.1.pos.distance(but) < 1.0);
        pres(0..4, buts[0]) && pres(4..8, buts[1])
    });
}

/// Assez loin l'un de l'autre pour se croiser par la gauche, deux véhicules gardent leur côté, même quand un troisième
/// demande à l'un d'eux de serrer à droite.
#[test]
fn deux_colonnes_se_croisent_axes_decales() {
    let (aller, retour) = (["gbc-180", "vbci", "pvp", "leclerc"], ["pvp", "leclerc", "gbc-180", "vbci"]);
    let mut a = monde(2, &[(-143.0, 96.0, &aller), (350.0, 105.0, &retour)]);
    let buts = [Pos { tile: T, local: [350.0, 99.0] }, Pos { tile: T, local: [-150.0, 98.0] }];
    ordonner(&mut a, vec![0, 1, 2, 3], Consigne::Rejoindre { but: buts[0] });
    ordonner(&mut a, vec![4, 5, 6, 7], Consigne::Rejoindre { but: buts[1] });
    rouler(&mut a, 20 * 180, |a| {
        let v = vehicules(a);
        let pres = |n: std::ops::Range<usize>, but: Pos| v[n].iter().any(|x| x.1.pos.distance(but) < 1.0);
        pres(0..4, buts[0]) && pres(4..8, buts[1])
    });
}

/// Le plus rapide passe par la gauche, et se rabat.
#[test]
fn un_vehicule_en_double_un_plus_lent() {
    let mut a = monde(2, &[(-250.0, 100.0, &["pvp"]), (-210.0, 100.0, &["gbc-180"])]);
    let buts = [(0, en(450.0)), (1, en(400.0))];
    envoyer(&mut a, &buts);
    let (mut gauche, mut devant) = (0.0f32, None);
    rouler(&mut a, 20 * 120, |a| {
        let v = vehicules(a);
        let (pvp, camion) = (v[0].1.pos.local, v[1].1.pos.local);
        gauche = gauche.max(pvp[1] - AXE);
        if camion[0] > 100.0 && devant.is_none() {
            devant = Some((pvp[0] - camion[0], pvp[1] - AXE));
        }
        arrives(&v, &buts)
    });
    let (avance, ecart) = devant.unwrap();
    assert!(gauche > 1.0, "écart à gauche : {gauche} m");
    assert!(avance > 10.0 && ecart.abs() < 0.3, "devant de {avance} m, à {ecart} m de l'axe");
}

/// Quelqu'un arrive en face : on attend derrière, puis on double.
#[test]
fn on_ne_double_pas_quand_quelqu_un_arrive() {
    let mut a = monde(2, &[(-250.0, 100.0, &["pvp"]), (-210.0, 100.0, &["gbc-180"]), (100.0, 100.0, &["vbci"])]);
    let buts = [(0, en(450.0)), (1, en(400.0)), (2, en(-250.0))];
    envoyer(&mut a, &buts);
    let mut gauche = [0.0f32; 2];
    rouler(&mut a, 20 * 150, |a| {
        let v = vehicules(a);
        let (pvp, vbci) = (v[0].1.pos.local, v[2].1.pos.local);
        let k = usize::from(vbci[0] < pvp[0]);
        gauche[k] = gauche[k].max(pvp[1] - AXE);
        arrives(&v, &buts)
    });
    assert!(gauche[0] < 0.3, "à gauche de {} m face au VBCI", gauche[0]);
    assert!(gauche[1] > 1.0, "jamais doublé : {} m", gauche[1]);
}

/// À un carrefour, l'un laisse passer l'autre.
#[test]
fn deux_routes_se_coupent() {
    let mut a = monde(2, &[(0.0, 100.0, &["vbci"]), (150.0, 250.0, &["leclerc"])]);
    let buts = [(0, en(300.0)), (1, Pos { tile: T, local: [150.0, 40.0] })];
    envoyer(&mut a, &buts);
    let ticks = rouler(&mut a, 20 * 60, |a| arrives(&vehicules(a), &buts));
    assert!(ticks < 20 * 45, "{ticks} ticks");
}

/// À pied, on s'écarte de devant un véhicule en marche, de quelques pas.
#[test]
fn un_fantassin_s_ecarte_devant_un_vehicule() {
    let mut a = monde(2, &[(0.0, 100.0, &["vbci"]), (150.0, 100.0, &["fusilier"])]);
    let homme = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
        q.iter(a.world()).find(|(u, _)| u.numero == 1).map(|(_, m)| m.pos).unwrap()
    };
    let depart = homme(&mut a);
    let buts = [(0, en(300.0))];
    envoyer(&mut a, &buts);
    let mut au_plus_pres = f32::MAX;
    rouler(&mut a, 20 * 60, |a| {
        let p = homme(a);
        let v = vehicules(a);
        let (m, g) = (v[0].1, v[0].2);
        let axe = [m.cap.cos() * g.demi_axe(), m.cap.sin() * g.demi_axe()];
        let d = distance_segment(m.pos.vector_to(p), [-axe[0], -axe[1]], axe) - g.rayon();
        au_plus_pres = au_plus_pres.min(d);
        arrives(&v, &buts)
    });
    assert!(au_plus_pres > 0.3, "le VBCI passe à {au_plus_pres} m");
    let ecart = homme(&mut a).distance(depart);
    assert!(ecart < 5.0, "écarté de {ecart} m");
}

/// Un croisement en cours survit à une reprise, quel que soit le nombre de threads.
#[test]
fn un_croisement_reprend() {
    let groupes: &[(f32, f32, &[&str])] = &[(0.0, 100.0, &["vbci"]), (300.0, 100.0, &["leclerc"])];
    let p = commun::ouvrir(&[&[T, EST]]);
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let en_plein_croisement = |threads: usize| {
        let mut a = monde_de(&p, threads, groupes, None);
        app::avancer_de(&mut a, 40);
        envoyer(&mut a, &[(0, en(300.0)), (1, en(0.0))]);
        rouler(&mut a, 20 * 30, |a| {
            let v = vehicules(a);
            v[1].1.pos.local[0] - v[0].1.pos.local[0] < 20.0
        });
        a
    };
    let (a, mut b) = (en_plein_croisement(1), en_plein_croisement(8));
    assert_eq!(hash(&a), hash(&b));
    let reprise = commun::instantane(&mut b);
    let mut c = monde_de(&p, 4, groupes, Some(reprise));
    app::verifier(&mut c).unwrap();
    commun::avancer_ensemble(&mut b, &mut c, 400);
}
