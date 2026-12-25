use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Assise;
use beta1_common::rails::{NatureVoie, Niveau, Rails, Voie, point};

use super::chemin::{Chemin, Obstacle, Voies, chercher};
use super::*;

/// Un point à `x`, `y` m du centre d'une tile.
fn en(x: f32, y: f32) -> Pos {
    Pos { tile: TileId { ix: 600, iy: 6800 }, local: [0.0; 2] }.offset([x, y])
}

/// Un réseau de voies droites : ses nœuds, puis chaque voie (de, à) et où elle passe. Alimenté d'office à l'ouest de
/// x = 10 km, par une centrale au-delà.
fn reseau(noeuds: &[(f32, f32)], voies: &[(u32, u32, Niveau)]) -> Reseau {
    let noeuds = noeuds.iter().map(|&(x, y)| point(en(x, y)).unwrap()).collect();
    let voie = |&(de, a, niveau): &(u32, u32, Niveau)| Voie {
        de,
        a,
        nature: NatureVoie::Principale,
        voies: 1,
        niveau,
        points: vec![],
        altitudes: if niveau == Niveau::Pont { vec![100, 200] } else { vec![] },
    };
    let rails = Rails::new(noeuds, voies.iter().map(voie).collect()).unwrap();
    let ouest = |p: Pos| en(0.0, 0.0).vector_to(p)[0] < 10_000.0;
    Reseau::new(rails, |p| if ouest(p) { Source::Office } else { Source::Centrale(0) })
}

/// La halte la plus proche d'un point.
fn halte(r: &Reseau, x: f32, y: f32) -> Halte {
    let (voie, avance, _) = r.proches(en(x, y), 50.0).into_iter().min_by(|a, b| a.2.total_cmp(&b.2)).unwrap();
    Halte { voie, avance }
}

/// Le chemin d'un train de `longueur` m arrêté en `de`, jusqu'en `a` ; la centrale marche ou non.
fn aller(
    r: &Reseau,
    coupees: &VoiesCoupees,
    longueur: f32,
    (de, a): ((f32, f32), (f32, f32)),
    centrale: bool,
) -> Option<Chemin> {
    let courant = r.sources().iter().map(|s| centrale || *s == Source::Office).collect();
    let depart = r.poser(halte(r, de.0, de.1), longueur)?;
    chercher(&Voies { reseau: r, coupees, courant }, &depart, longueur, halte(r, a.0, a.1))
}

/// Où finit un train de `longueur` m qui suit ce chemin depuis `de` : son milieu.
fn arrivee(r: &Reseau, longueur: f32, de: (f32, f32), c: &Chemin) -> Pos {
    let mut t = r.poser(halte(r, de.0, de.1), longueur).unwrap();
    for e in &c.etapes {
        t = if e.demi_tour { r.retourner(&t, longueur) } else { r.resserrer(t, longueur) };
        t.parcours.extend(&e.suite);
        let avant: f32 = t.parcours[..t.parcours.len() - 1].iter().map(|p| r.longueur(p.voie)).sum();
        t.tete = avant + e.arret;
        // Les voies se suivent : la fin de l'une est le début de l'autre.
        for p in t.parcours.windows(2) {
            let (fin, debut) = (r.point(p[0], r.longueur(p[0].voie)).0, r.point(p[1], 0.0).0);
            assert!(fin.distance(debut) < 0.2, "{p:?}");
        }
        r.avancer(&mut t, longueur);
    }
    r.sur(&t.parcours, t.tete - longueur / 2.0).0
}

/// Trois voies bout à bout, de 0 à 3 km.
fn ligne() -> Reseau {
    let sol = Niveau::Sol;
    reseau(&[(0.0, 0.0), (1000.0, 0.0), (2000.0, 0.0), (3000.0, 0.0)], &[(0, 1, sol), (1, 2, sol), (2, 3, sol)])
}

#[test]
fn un_point_le_long_d_une_voie() {
    let r = reseau(&[(0.0, 0.0), (1000.0, 0.0), (1000.0, 500.0)], &[(0, 1, Niveau::Pont), (1, 2, Niveau::Tunnel)]);
    let pont = halte(&r, 250.0, 0.0);
    let p = Passage { voie: pont.voie, vers: true };
    assert!((r.longueur(pont.voie) - 1000.0).abs() < 0.1 && (pont.avance - 250.0).abs() < 0.1);
    // Le tablier monte de 10 à 20 m ; pris à l'envers, il descend.
    let (ici, assise) = r.point(p, 250.0);
    assert!(ici.distance(en(250.0, 0.0)) < 0.1);
    assert_eq!(assise, Assise::Tablier(125));
    assert_eq!(r.point(p.retour(), 250.0).1, Assise::Tablier(175));
    assert!(r.point(p.retour(), 250.0).0.distance(en(750.0, 0.0)) < 0.1);
    assert_eq!(r.point(Passage { voie: halte(&r, 1000.0, 300.0).voie, vers: true }, 10.0).1, Assise::Tunnel);
    assert!(r.proches(en(500.0, 80.0), 50.0).is_empty());
}

#[test]
fn un_train_se_pose_devant_sa_gare() {
    let r = ligne();
    // Son milieu devant la gare, à cheval sur deux voies ; et la même place, vu de l'autre bout.
    let t = r.poser(halte(&r, 1950.0, 0.0), 300.0).unwrap();
    assert_eq!(t.parcours.len(), 2);
    assert!(r.sur(&t.parcours, t.tete - 150.0).0.distance(en(1950.0, 0.0)) < 0.2);
    let inverse = r.retourner(&t, 300.0);
    assert!(r.sur(&inverse.parcours, inverse.tete).0.distance(r.sur(&t.parcours, t.tete - 300.0).0) < 0.2);
    let encore = r.retourner(&inverse, 300.0);
    assert_eq!(encore.parcours, t.parcours);
    assert!((encore.tete - t.tete).abs() < 0.1);
    // Au bout de la ligne, il se décale ; plus long qu'elle, il n'y tient pas.
    let bout = r.poser(halte(&r, 2990.0, 0.0), 300.0).unwrap();
    assert!(r.sur(&bout.parcours, bout.tete).0.distance(en(3000.0, 0.0)) < 0.2);
    assert!(r.poser(halte(&r, 1950.0, 0.0), 3100.0).is_none());
}

#[test]
fn d_une_gare_a_l_autre() {
    let (r, c) = (ligne(), VoiesCoupees::default());
    let voyage = ((500.0, 0.0), (2500.0, 0.0));
    let trajet = aller(&r, &c, 200.0, voyage, true).unwrap();
    assert_eq!((trajet.etapes.len(), trajet.obstacle), (1, None));
    assert!(arrivee(&r, 200.0, voyage.0, &trajet).distance(en(2500.0, 0.0)) < 0.5);
    // Dans l'autre sens aussi, et à une gare au bout de la voie : la tête au bout.
    let retour = aller(&r, &c, 200.0, ((2500.0, 0.0), (30.0, 0.0)), true).unwrap();
    assert_eq!(retour.etapes.len(), 1);
    assert!(arrivee(&r, 200.0, (2500.0, 0.0), &retour).distance(en(100.0, 0.0)) < 0.5);
    // Sur la même voie.
    let ici = aller(&r, &c, 200.0, ((200.0, 0.0), (800.0, 0.0)), true).unwrap();
    assert!(ici.etapes.iter().all(|e| e.suite.is_empty()));
    assert!(arrivee(&r, 200.0, (200.0, 0.0), &ici).distance(en(800.0, 0.0)) < 0.5);
}

#[test]
fn un_aiguillage_a_l_envers_demande_un_demi_tour() {
    let sol = Niveau::Sol;
    // Une fourche : le tronc de 0 à 1 km, deux branches vers l'est.
    let noeuds = [(0.0, 0.0), (1000.0, 0.0), (3000.0, 300.0), (3000.0, -300.0)];
    let r = reseau(&noeuds, &[(0, 1, sol), (1, 2, sol), (1, 3, sol)]);
    let c = VoiesCoupees::default();
    let voyage = ((2500.0, 225.0), (2500.0, -225.0));
    let chemin = aller(&r, &c, 300.0, voyage, true).unwrap();
    assert_eq!(chemin.etapes.len(), 2);
    assert!(chemin.etapes[1].demi_tour, "il rebrousse chemin sur le tronc");
    assert!(arrivee(&r, 300.0, voyage.0, &chemin).distance(en(2500.0, -225.0)) < 1.0);
    // Trop long pour dégager l'aiguillage sur le tronc : aucune voie.
    assert!(aller(&r, &c, 998.0, voyage, true).is_none());
}

#[test]
fn ce_qui_empeche_de_passer() {
    let sol = Niveau::Sol;
    let r = reseau(&[(0.0, 0.0), (9000.0, 0.0), (15_000.0, 0.0)], &[(0, 1, sol), (1, 2, sol)]);
    let mut c = VoiesCoupees::default();
    let voyage = ((500.0, 0.0), (14_000.0, 0.0));
    let obstacle = |c: &VoiesCoupees, centrale| aller(&r, c, 200.0, voyage, centrale).unwrap().obstacle;
    assert_eq!(obstacle(&c, true), None);
    assert_eq!(obstacle(&c, false), Some(Obstacle::Courant), "la seconde voie est à l'est");
    let h = halte(&r, 5000.0, 0.0);
    c.couper(h.voie, Coupure { avance: h.avance, pos: en(5000.0, 0.0) }, 7);
    assert_eq!((obstacle(&c, true), c.version()), (Some(Obstacle::Coupure), 7));
    // Une gare avant la coupure se rejoint ; une déviation l'évite.
    assert_eq!(aller(&r, &c, 200.0, ((500.0, 0.0), (4000.0, 0.0)), true).unwrap().obstacle, None);
    let noeuds = [(0.0, 0.0), (1000.0, 0.0), (5000.0, 0.0), (3000.0, 800.0), (6000.0, 0.0)];
    let deux = reseau(&noeuds, &[(0, 1, sol), (1, 2, sol), (1, 3, sol), (3, 2, sol), (2, 4, sol)]);
    let mut c = VoiesCoupees::default();
    let h = halte(&deux, 3000.0, 0.0);
    c.couper(h.voie, Coupure { avance: h.avance, pos: en(3000.0, 0.0) }, 7);
    let par_ailleurs = aller(&deux, &c, 200.0, ((500.0, 0.0), (5500.0, 0.0)), true).unwrap();
    assert_eq!((par_ailleurs.obstacle, par_ailleurs.etapes[0].suite.len()), (None, 3));
}

#[test]
fn une_coupure_se_repare() {
    let mut c = VoiesCoupees::default();
    c.couper(3, Coupure { avance: 40.0, pos: en(40.0, 0.0) }, 7);
    c.couper(3, Coupure { avance: 40.5, pos: en(40.5, 0.0) }, 8);
    c.couper(3, Coupure { avance: 90.0, pos: en(90.0, 0.0) }, 9);
    assert_eq!((c.sur(3).len(), c.version()), (2, 9), "deux cratères au même endroit n'en font qu'une");
    let e = Emprise::new(en(41.0, 1.0), 0, 10.0, 10.0);
    assert!(c.sous(&e));
    assert_eq!((c.reparer(&e, 20), c.version()), (1, 20));
    assert!(!c.sous(&e));
    assert_eq!((c.reparer(&e, 21), c.version(), c.iter().count()), (0, 20, 1));
}
