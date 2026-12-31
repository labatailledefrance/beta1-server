//! Commandement (D-01) : une compagnie posée par le scénario, ordres décomposés par le chef,
//! ordre propre, détacher et rattacher, parcours (D-02), déterminisme.

use bevy::prelude::*;

use crate::commun;
use beta1_common::catalogue::{Echelon, FormationInitiale};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Disposition, Parcours};
use beta1_server::aeronefs::{Aeronef, OrdreVol};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::parcours::{ParcoursSuivis, Suites};
use beta1_server::commandement::{Cible, OrdreRecu, Organigramme, OrganigrammeVu};
use beta1_server::navires::{Nage, Navire, OrdreNavire};
use beta1_server::tiles::Donnees;
use beta1_server::unites::{ABord, DELAI_CHEMIN, MAX_LANCEMENTS, Ordre, Trajet, Unite};

/// Tiles d'essai (Saint-Martin, à Brest), et sa voisine à l'est.
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Centre de la compagnie : (-100, 100) dans `T`, sur la terre.
const CENTRE: Pos = Pos { tile: T, local: [-100.0, 100.0] };

/// Une compagnie d'infanterie du mod `base` posée face au nord, sans zombie autour.
fn monde(threads: usize) -> App {
    let mut a = app::app(depart("compagnie-infanterie"), threads, false);
    // Activation des tiles, puis déploiement.
    app::avancer_de(&mut a, 40);
    a
}

/// Départ d'une partie où la formation `modele` est posée au centre, face au nord.
fn depart(modele: &str) -> Monde {
    let p = commun::ouvrir(&[&[T, EST]]);
    let c = commun::base();
    let mut s = c.scenario("officiel").unwrap().clone();
    s.tiles_actives = vec![T, EST];
    s.sans_zombie = vec![T, EST];
    s.groupes.clear();
    s.aeronefs.clear();
    s.navires.clear();
    s.constructions.clear();
    let modele = c.id_formation(modele).unwrap();
    s.formations = vec![FormationInitiale {
        modele,
        position: CENTRE,
        cap: 64,
        rayon_degage: 200.0,
        regiment: None,
        navire: None,
        places: vec![],
    }];
    Monde { catalogue: c, publication: Some(p), scenario: Some(s), saison: Default::default(), reprise: None }
}

fn unites(a: &mut App) -> Vec<(Unite, Ordre)> {
    let mut q = a.world_mut().query::<(&Unite, &Ordre)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, o)| (*u, *o)).collect();
    v.sort_by_key(|(u, _)| u.numero);
    v
}

fn ordonner(a: &mut App, cible: Cible, consigne: Consigne) {
    a.world_mut().write_message(OrdreRecu { origine: 0, cible, consigne });
    app::avancer_de(a, 1);
}

/// Numéros des unités de la formation `f` (membres directs).
fn membres(a: &mut App, f: u32) -> Vec<u32> {
    unites(a).iter().filter(|(u, _)| u.formation == f).map(|(u, _)| u.numero).collect()
}

fn but(o: &Ordre) -> Pos {
    match o {
        Ordre::Rejoindre { but } => *but,
        o => panic!("pas un ordre de rejoindre : {o:?}"),
    }
}

/// Milieu des buts des membres directs de la formation `f`, tous près de `p`.
fn milieu_des_buts(a: &mut App, f: u32, p: Pos) -> Pos {
    let buts: Vec<Pos> = unites(a).iter().filter(|(u, _)| u.formation == f).map(|(_, o)| but(o)).collect();
    let n = buts.len() as f32;
    let v = buts.iter().map(|&b| p.vector_to(b)).fold([0.0f32; 2], |s, d| [s[0] + d[0] / n, s[1] + d[1] / n]);
    p.offset(v)
}

#[test]
fn compagnie_deployee_avec_son_organigramme() {
    let mut a = monde(1);
    let o = a.world().resource::<Organigramme>().clone();
    // La compagnie, ses trois sections, leurs trois groupes, l'équipe de mitrailleuse : 14 formations.
    assert_eq!(o.formations.len(), 14);
    let cie = &o.formations[&0];
    assert_eq!((cie.echelon, cie.parent, cie.ordinal), (Echelon::Compagnie, None, 0));
    assert_eq!(cie.subordonnees, vec![1, 5, 9, 13]);
    assert_eq!((o.formations[&13].echelon, o.formations[&13].parent), (Echelon::Equipe, Some(0)));
    for (k, &s) in cie.subordonnees[..3].iter().enumerate() {
        let x = &o.formations[&s];
        assert_eq!((x.echelon, x.parent, x.ordinal), (Echelon::Section, Some(0), k as u8 + 1));
        assert_eq!(x.subordonnees, vec![s + 1, s + 2, s + 3]);
        for (j, g) in x.subordonnees.iter().enumerate() {
            assert_eq!(o.formations[g].ordinal, j as u8 + 1);
        }
    }
    // 95 unités : six au commandement, deux à celui de chaque section, neuf par groupe, deux à la mitrailleuse, chacune à
    // sa formation, par rang.
    let u = unites(&mut a);
    assert_eq!(u.len(), 95);
    assert_eq!([0, 1, 5, 9, 13].map(|f| membres(&mut a, f).len()), [6, 2, 2, 2, 2]);
    for g in [2, 3, 4, 6, 7, 8, 10, 11, 12] {
        let m: Vec<u16> = u.iter().filter(|(x, _)| x.formation == g).map(|(x, _)| x.rang).collect();
        assert_eq!(m, (0..9).collect::<Vec<u16>>(), "groupe {g}");
    }
    assert!(u.iter().all(|(_, o)| *o == Ordre::Tenir));
    // La vue de l'organigramme : toutes les formations, avec leurs membres.
    app::avancer_de(&mut a, 20);
    let vue = a.world().resource::<OrganigrammeVu>().0.clone();
    assert_eq!(vue.formations.len(), 14);
    assert_eq!(vue.formations[0].1.membres.len(), 6);
    assert_eq!(vue.formations[2].1.membres.len(), 9);
    assert_eq!(vue.formations[2].1.parent, Some(1));
    // Une unité qui disparaît (le système de la vue ne la voit pas partir) : la vue suit à la
    // seconde suivante.
    let mut q = a.world_mut().query::<(Entity, &Unite)>();
    let e = q.iter(a.world()).find(|(_, u)| u.formation == 2).map(|(e, _)| e).unwrap();
    a.world_mut().despawn(e);
    app::avancer_de(&mut a, 20);
    let vue = a.world().resource::<OrganigrammeVu>().0.clone();
    assert_eq!(vue.formations[2].1.membres.len(), 8);
}

#[test]
fn ordre_a_la_compagnie_decompose_par_le_chef() {
    let mut a = monde(1);
    let p = CENTRE.offset([0.0, 400.0]);
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: p });
    let u = unites(&mut a);
    // Toutes les unités rejoignent : chaque groupe son point, en dispositif face au nord.
    assert!(u.iter().all(|(_, o)| matches!(o, Ordre::Rejoindre { .. })));
    // Les trois sections en ligne, à 120 m : leur 2e groupe (au milieu de la section).
    let milieux: Vec<Pos> = [3, 7, 11].map(|g| milieu_des_buts(&mut a, g, p)).to_vec();
    assert!((milieux[0].distance(milieux[1]) - 120.0).abs() < 8.0, "{milieux:?}");
    assert!((milieux[1].distance(milieux[2]) - 120.0).abs() < 8.0, "{milieux:?}");
    assert!(p.vector_to(milieux[0])[0] < -100.0 && p.vector_to(milieux[2])[0] > 100.0);
    // Le commandement derrière le centre.
    let pc = milieu_des_buts(&mut a, 0, p);
    assert!(p.vector_to(pc)[1] < -40.0, "{:?}", p.vector_to(pc));
    let o = a.world().resource::<Organigramme>();
    assert!(o.formations[&0].propre);
    assert!(!o.formations[&5].propre && matches!(o.formations[&5].consigne, Consigne::Rejoindre { .. }));
}

/// Groupée, la compagnie tient autour du but au lieu de s'étaler ; ses pertes ne la font pas bouger, et un parcours la garde
/// ainsi, jusqu'à un ordre de rejoindre ordinaire.
#[test]
fn une_disposition_choisie_serre_la_compagnie() {
    let mut a = monde(1);
    let p = CENTRE.offset([0.0, 400.0]);
    let etalement = |a: &mut App, p: Pos| {
        let distances = unites(a).iter().map(|(_, o)| but(o).distance(p)).collect::<Vec<_>>();
        distances.into_iter().fold(0.0f32, f32::max)
    };
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: p });
    let reglementaire = etalement(&mut a, p);
    ordonner(&mut a, Cible::Formation(0), Consigne::Former { but: p, disposition: Disposition::Groupee });
    let groupee = etalement(&mut a, p);
    assert!(groupee < 130.0 && groupee < reglementaire, "{groupee} m, {reglementaire} m en dispositif");
    // Chaque groupe garde sa place à lui.
    let milieux: Vec<Pos> = (2..13).filter(|g| ![5, 9].contains(g)).map(|g| milieu_des_buts(&mut a, g, p)).collect();
    for (k, m) in milieux.iter().enumerate() {
        assert!(milieux[..k].iter().all(|autre| autre.distance(*m) > 20.0), "{milieux:?}");
    }
    let mut q = a.world_mut().query::<(Entity, &Unite)>();
    let perdus: Vec<Entity> = q.iter(a.world()).filter(|(_, u)| u.formation == 3).map(|(e, _)| e).collect();
    for e in perdus {
        a.world_mut().despawn(e);
    }
    app::avancer_de(&mut a, secondes(1) + 2);
    assert_eq!(milieu_des_buts(&mut a, 7, p), milieux[4], "personne ne bouge");
    let points = vec![p.offset([0.0, -100.0]), p];
    ordonner(&mut a, Cible::Formation(0), Consigne::Parcourir(Parcours { points: points.clone(), boucle: false }));
    assert!(etalement(&mut a, points[0]) < 130.0, "le parcours garde la disposition");
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: p });
    assert!(etalement(&mut a, p) > 130.0, "un ordre ordinaire rend le dispositif");
}

/// Toute une compagnie sur camions monte à bord d'un seul ordre : chacun y a sa place, et y reste en route.
#[test]
fn une_compagnie_monte_dans_ses_vehicules() {
    let mut a = app::app(depart("compagnie-infanterie-camions"), 1, false);
    app::avancer_de(&mut a, 40);
    let c = commun::base();
    let a_pied = |a: &mut App| {
        let mut q = a.world_mut().query_filtered::<&Unite, Without<ABord>>();
        q.iter(a.world()).filter(|u| !c.est_vehicule(u.genre)).count()
    };
    assert_eq!(a_pied(&mut a), 95);
    ordonner(&mut a, Cible::Formation(0), Consigne::Monter);
    let vont = unites(&mut a).iter().filter(|(_, o)| matches!(o, Ordre::Embarquer { .. })).count();
    assert_eq!(vont, 95, "une place pour chacun");
    for _ in 0..60 {
        app::avancer_de(&mut a, secondes(5));
        if a_pied(&mut a) == 0 {
            break;
        }
    }
    assert_eq!(a_pied(&mut a), 0, "tous à bord");
    ordonner(&mut a, Cible::Formation(0), Consigne::Former { but: CENTRE, disposition: Disposition::Colonne });
    app::avancer_de(&mut a, secondes(10));
    assert_eq!(a_pied(&mut a), 0, "ils restent à bord");
}

/// Un groupe anéanti laisse un trou dans sa section : les autres se resserrent autour du même but, sans nouvel ordre.
#[test]
fn le_dispositif_se_resserre_apres_des_pertes() {
    let mut a = monde(1);
    let p = CENTRE.offset([0.0, 400.0]);
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: p });
    let ecart = |a: &mut App| milieu_des_buts(a, 2, p).distance(milieu_des_buts(a, 4, p));
    let (avant, voisin) = (ecart(&mut a), milieu_des_buts(&mut a, 7, p));
    assert!((avant - 80.0).abs() < 8.0, "trois groupes à 40 m les uns des autres : {avant}");
    let mut q = a.world_mut().query::<(Entity, &Unite)>();
    let perdus: Vec<Entity> = q.iter(a.world()).filter(|(_, u)| u.formation == 3).map(|(e, _)| e).collect();
    assert_eq!(perdus.len(), 9);
    for e in perdus {
        a.world_mut().despawn(e);
    }
    app::avancer_de(&mut a, secondes(1) + 2);
    let apres = ecart(&mut a);
    assert!((apres - 40.0).abs() < 8.0, "côte à côte : {apres}");
    assert_eq!(milieu_des_buts(&mut a, 7, p), voisin, "les autres sections ne bougent pas");
}

/// Deux navires d'un groupe naval, un PHA et un ferry plus rapide que lui, et un ferry seul ; deux hélicoptères d'une
/// patrouille et un seul ; deux soldats.
fn flotte(threads: usize) -> App {
    let navire = |y: f64, genre: &str, suite: &str| {
        format!(
            "[[scenario.navires]]\nzone = \"LAMB93\"\nx = 143500.0\ny = {y:.1}\ntype = \"{genre}\"\ncap = 270.0\n{suite}"
        )
    };
    let helicoptere = |x: f64, suite: &str| {
        format!(
            "[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837600.0\ntype = \"nh90-caiman-tth\"\n\
             carburant = 1.0\n{suite}"
        )
    };
    let scenario = [
        "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
         tiles_actives = [{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }]\n",
        "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146400.0\ny = 6837700.0\nmembres = [\"fusilier\", \"fusilier\"]\n",
        &navire(6_835_500.0, "pha-mistral", "groupe = \"escorte\"\n"),
        &navire(6_836_500.0, "ferry", "groupe = \"escorte\"\n"),
        &navire(6_834_500.0, "ferry", ""),
        &helicoptere(146_450.0, "patrouille = \"alpha\"\n"),
        &helicoptere(146_550.0, "patrouille = \"alpha\"\n"),
        &helicoptere(146_650.0, ""),
    ]
    .concat();
    let c = commun::avec_scenario("flotte-constituee", &scenario);
    let mut a = app::app(Monde::new(c, Some(commun::ouvrir(&[&[T]])), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Navires : numéro, ordre, vitesse ; du groupe, puis le ferry seul.
fn navires(a: &mut App) -> Vec<(u32, OrdreNavire, f32)> {
    let mut q = a.world_mut().query::<(&Navire, &OrdreNavire, &Nage)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(n, o, x)| (n.numero, *o, x.vitesse)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Aéronefs : numéro, ordre ; de la patrouille, puis l'hélicoptère seul.
fn aeronefs(a: &mut App) -> Vec<(u32, OrdreVol)> {
    let mut q = a.world_mut().query::<(&Aeronef, &OrdreVol)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(x, o)| (x.numero, *o)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Membres directs de chaque formation qui n'est pas dissoute, tels que les clients les voient.
fn membres_vus(a: &mut App) -> Vec<(u32, Echelon, Vec<u32>)> {
    app::avancer_de(a, secondes(1));
    let vue = a.world().resource::<OrganigrammeVu>().0.clone();
    let vues = vue.formations.iter().map(|(_, f)| f).filter(|f| !f.dissoute);
    vues.map(|f| (f.numero, f.echelon, f.membres.cases().collect())).collect()
}

/// Où va le groupe naval : au large, à l'ouest.
const LARGE: Pos = Pos { tile: TileId { ix: 139, iy: 6835 }, local: [0.0, 0.0] };

#[test]
fn un_groupe_naval_et_une_patrouille_obeissent_d_un_bloc() {
    let mut a = flotte(1);
    let (n, x) = (navires(&mut a), aeronefs(&mut a));
    let soldats: Vec<u32> = unites(&mut a).iter().map(|(u, _)| u.numero).collect();
    assert_eq!((n.len(), x.len(), soldats.len()), (3, 3, 2));
    // Le groupe naval, la patrouille, puis le groupe à terre ; un navire et un aéronef seuls ne sont de rien.
    let attendu = [
        (0, Echelon::GroupeNaval, vec![n[0].0, n[1].0]),
        (1, Echelon::Patrouille, vec![x[0].0, x[1].0]),
        (2, Echelon::Groupe, soldats.clone()),
    ];
    assert_eq!(membres_vus(&mut a), attendu);
    // Le groupe naval part ensemble, à l'allure du PHA ; le ferry seul, à la sienne.
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: LARGE });
    ordonner(&mut a, Cible::Unites(vec![n[2].0]), Consigne::Rejoindre { but: LARGE.offset([0.0, -2000.0]) });
    let mut vitesses = [0.0f32; 3];
    for _ in 0..90 {
        app::avancer_de(&mut a, secondes(1));
        for (v, (_, o, vitesse)) in vitesses.iter_mut().zip(navires(&mut a)) {
            assert!(matches!(o, OrdreNavire::Rejoindre { .. }), "{o:?}");
            *v = v.max(vitesse);
        }
    }
    let c = a.world().resource::<Catalogue>();
    let [lent, rapide] = ["pha-mistral", "ferry"].map(|t| c.navire(c.id_navire(t).unwrap()).unwrap().vitesse);
    assert!(rapide > lent + 1.0);
    assert!((vitesses[0] - lent).abs() < 0.1 && (vitesses[1] - lent).abs() < 0.1, "{vitesses:?}");
    assert!((vitesses[2] - rapide).abs() < 0.1, "{vitesses:?}");
    // La patrouille décolle ; l'hélicoptère seul reste.
    let zone = CENTRE.offset([0.0, -50.0]);
    ordonner(&mut a, Cible::Formation(1), Consigne::Rejoindre { but: zone });
    app::avancer_de(&mut a, 2);
    let ordres: Vec<bool> = aeronefs(&mut a).iter().map(|(_, o)| matches!(o, OrdreVol::Poser { .. })).collect();
    assert_eq!(ordres, [true, true, false]);
    assert!(unites(&mut a).iter().all(|(_, o)| *o == Ordre::Tenir));
    // En boucle sur deux points, ses deux hélicoptères volent ensemble : ils partent du même.
    let points = vec![zone, zone.offset([800.0, 0.0])];
    let boucle = Consigne::Parcourir(Parcours { points: points.clone(), boucle: true });
    ordonner(&mut a, Cible::Formation(1), boucle.clone());
    // Un groupe mêlé : le chef mène le soldat de point en point, l'hélicoptère suit les points seul.
    ordonner(&mut a, Cible::Unites(vec![soldats[0], x[2].0]), boucle);
    app::avancer_de(&mut a, 2);
    let ordres: Vec<OrdreVol> = aeronefs(&mut a).iter().map(|x| x.1).collect();
    assert_eq!(ordres, [0, 0, 0].map(|k| OrdreVol::Passer { but: points[k], boucle: true }));
    let suivis: Vec<Cible> = a.world().resource::<ParcoursSuivis>().0.iter().map(|s| s.cible.clone()).collect();
    assert_eq!(suivis, [Cible::Unites(vec![soldats[0]])]);
    let suites = a.world().resource::<Suites>().0.clone();
    let suite = |n: u32| suites[&n].points.clone();
    assert_eq!([suite(x[0].0), suite(x[1].0), suite(soldats[0])], [1, 1, 1].map(|k| vec![points[k]]));
}

/// Détachés, des navires font un groupe naval et des aéronefs une patrouille ; une patrouille entre dans un groupe
/// naval, une troupe à terre non.
#[test]
fn navires_et_aeronefs_se_detachent_et_se_rattachent() {
    let mut a = flotte(1);
    let (n, x) = (navires(&mut a), aeronefs(&mut a));
    let soldats: Vec<u32> = unites(&mut a).iter().map(|(u, _)| u.numero).collect();
    ordonner(&mut a, Cible::Unites(vec![n[1].0, n[2].0]), Consigne::Detacher);
    ordonner(&mut a, Cible::Unites(vec![x[2].0]), Consigne::Detacher);
    let attendu = [
        (0, Echelon::GroupeNaval, vec![n[0].0]),
        (1, Echelon::Patrouille, vec![x[0].0, x[1].0]),
        (2, Echelon::Groupe, soldats.clone()),
        (3, Echelon::GroupeNaval, vec![n[1].0, n[2].0]),
        (4, Echelon::Patrouille, vec![x[2].0]),
    ];
    assert_eq!(membres_vus(&mut a), attendu);
    // La patrouille entre dans le nouveau groupe naval ; ni le groupe à terre, ni l'autre groupe naval, ni un soldat.
    for f in [1, 2, 0] {
        ordonner(&mut a, Cible::Formation(f), Consigne::Rattacher { formation: 3 });
    }
    ordonner(&mut a, Cible::Unites(soldats[..1].to_vec()), Consigne::Rattacher { formation: 3 });
    // Un navire n'entre pas dans une patrouille ; l'hélicoptère seul, si, et la sienne se dissout.
    ordonner(&mut a, Cible::Unites(vec![n[0].0]), Consigne::Rattacher { formation: 1 });
    ordonner(&mut a, Cible::Unites(vec![x[2].0]), Consigne::Rattacher { formation: 1 });
    let o = a.world().resource::<Organigramme>().clone();
    let parents: Vec<Option<u32>> = o.formations.values().map(|f| f.parent).collect();
    assert_eq!(parents, [None, Some(3), None, None, None]);
    assert!(o.formations[&4].dissoute);
    let mut attendu = attendu.to_vec();
    attendu[1].2.push(x[2].0);
    attendu.pop();
    assert_eq!(membres_vus(&mut a), attendu);
    // Un ordre au groupe naval vaut pour sa patrouille.
    ordonner(&mut a, Cible::Formation(3), Consigne::Rejoindre { but: CENTRE });
    app::avancer_de(&mut a, 2);
    assert!(aeronefs(&mut a).iter().all(|(_, o)| matches!(o, OrdreVol::Poser { .. })));
}

/// Même hash à 1 et 4 threads ; un instantané garde qui est de quel groupe.
#[test]
fn groupes_constitues_dans_l_etat() {
    let vivre = |threads: usize| {
        let mut a = flotte(threads);
        commun::hacher_a_chaque_tick(&mut a);
        let n = navires(&mut a)[2].0;
        ordonner(&mut a, Cible::Unites(vec![n]), Consigne::Rattacher { formation: 0 });
        ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: LARGE });
        app::avancer_de(&mut a, 60);
        a
    };
    let (mut a, b) = (vivre(1), vivre(4));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let publication = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(a.world().resource::<Catalogue>().clone(), publication, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    commun::avancer_ensemble(&mut a, &mut c, 100);
    assert_eq!(membres_vus(&mut c)[0].2.len(), 3);
}

#[test]
fn ordre_donne_plus_bas_jusqu_au_prochain_ordre_du_chef() {
    let mut a = monde(1);
    // La 2e section (5) tient ailleurs : un ordre à elle.
    let ailleurs = CENTRE.offset([200.0, -50.0]);
    ordonner(&mut a, Cible::Formation(5), Consigne::Rejoindre { but: ailleurs });
    assert!(a.world().resource::<Organigramme>().formations[&5].propre);
    // Deux unités du 1er groupe reçoivent un ordre à elles.
    let g = membres(&mut a, 2);
    ordonner(&mut a, Cible::Unites(g[..2].to_vec()), Consigne::Batir { zone: CENTRE });
    assert!(a.world().resource::<Organigramme>().propres.contains(&g[0]));
    // Un fusilier rattaché à la compagnie : le chef repasse, la 2e section garde son ordre.
    let avant: Vec<(Unite, Ordre)> = unites(&mut a).into_iter().filter(|(u, _)| u.formation == 6).collect();
    ordonner(&mut a, Cible::Unites(vec![g[8]]), Consigne::Rattacher { formation: 0 });
    let apres: Vec<(Unite, Ordre)> = unites(&mut a).into_iter().filter(|(u, _)| u.formation == 6).collect();
    assert_eq!(avant, apres);
    // Un nouvel ordre à la compagnie remplace tout, même ce qui était donné plus bas.
    ordonner(&mut a, Cible::Formation(0), Consigne::Tenir);
    let o = a.world().resource::<Organigramme>().clone();
    assert!(o.propres.is_empty() && !o.formations[&5].propre);
    assert!(unites(&mut a).iter().all(|(_, o)| *o == Ordre::Tenir));
}

#[test]
fn detacher_puis_rattacher() {
    let mut a = monde(1);
    let p = CENTRE.offset([0.0, 300.0]);
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: p });
    let g = membres(&mut a, 3);
    let ordres_avant: Vec<Ordre> =
        unites(&mut a).iter().filter(|(u, _)| g[..3].contains(&u.numero)).map(|(_, o)| *o).collect();
    // Trois unités du 2e groupe détachées : un groupe ad hoc (14), leurs ordres gardés.
    ordonner(&mut a, Cible::Unites(g[..3].to_vec()), Consigne::Detacher);
    let o = a.world().resource::<Organigramme>().clone();
    let n = 14;
    assert_eq!(
        (o.formations[&n].echelon, o.formations[&n].modele, o.formations[&n].parent),
        (Echelon::Groupe, None, None)
    );
    assert_eq!(membres(&mut a, n), g[..3].to_vec());
    assert_eq!(membres(&mut a, 3).len(), 6);
    let ordres: Vec<Ordre> =
        unites(&mut a).iter().filter(|(u, _)| g[..3].contains(&u.numero)).map(|(_, o)| *o).collect();
    assert_eq!(ordres, ordres_avant);
    // Le groupe ad hoc rattaché à la 3e section : il prend sa place du dispositif.
    ordonner(&mut a, Cible::Formation(n), Consigne::Rattacher { formation: 9 });
    let o = a.world().resource::<Organigramme>().clone();
    assert_eq!(o.formations[&9].subordonnees, vec![10, 11, 12, n]);
    assert_eq!(o.formations[&n].parent, Some(9));
    assert!(matches!(o.formations[&n].consigne, Consigne::Rejoindre { .. }));
    // Ses unités rattachées au 2e groupe : le groupe ad hoc, vide, est dissous.
    ordonner(&mut a, Cible::Unites(g[..3].to_vec()), Consigne::Rattacher { formation: 3 });
    let o = a.world().resource::<Organigramme>().clone();
    assert!(o.formations[&n].dissoute);
    assert_eq!(o.formations[&9].subordonnees, vec![10, 11, 12]);
    assert_eq!(membres(&mut a, 3).len(), 9);
    // Elles rejoignent le point de leur groupe, avec lui.
    let u = unites(&mut a);
    let buts: Vec<Pos> = u.iter().filter(|(x, _)| x.formation == 3).map(|(_, o)| but(o)).collect();
    assert!(buts.iter().all(|b| b.distance(buts[0]) < 15.0), "{buts:?}");
    // Une formation ne se rattache ni à elle-même, ni sous l'une des siennes, ni à un échelon égal.
    let avant = a.world().resource::<Organigramme>().clone();
    ordonner(&mut a, Cible::Formation(0), Consigne::Rattacher { formation: 1 });
    ordonner(&mut a, Cible::Formation(1), Consigne::Rattacher { formation: 5 });
    assert_eq!(a.world().resource::<Organigramme>().formations, avant.formations);
}

/// Points d'un parcours autour du centre, à 25 m les uns des autres.
fn points() -> Vec<Pos> {
    [[0.0, 25.0], [25.0, 25.0], [25.0, 0.0]].map(|d| CENTRE.offset(d)).to_vec()
}

/// Rangs des `combien` prochains points de passage où l'unité `n` est envoyée, au plus près de ses
/// buts successifs.
fn passages(a: &mut App, n: u32, combien: usize) -> Vec<usize> {
    let (mut vus, mut dernier) = (Vec::new(), None);
    for _ in 0..150 * combien {
        let b = unites(a).iter().find(|(u, _)| u.numero == n).map(|(_, o)| but(o)).unwrap();
        if dernier != Some(b) {
            dernier = Some(b);
            let p = points();
            vus.push((0..p.len()).min_by(|&i, &j| p[i].distance(b).total_cmp(&p[j].distance(b))).unwrap());
        }
        if vus.len() == combien {
            return vus;
        }
        app::avancer_de(a, 20);
    }
    panic!("{combien} points attendus, {vus:?} passés");
}

#[test]
fn un_parcours_point_par_point_puis_en_boucle() {
    let mut a = monde(1);
    let g = membres(&mut a, 2);
    let parcourir = |boucle| Consigne::Parcourir(Parcours { points: points(), boucle });
    // Une fois : le dernier point n'est plus qu'un ordre de rejoindre.
    ordonner(&mut a, Cible::Unites(g[..2].to_vec()), parcourir(false));
    assert_eq!(a.world().resource::<Suites>().0[&g[0]].points, points()[1..]);
    assert_eq!(passages(&mut a, g[0], 3), [0, 1, 2]);
    assert!(a.world().resource::<ParcoursSuivis>().0.is_empty());
    assert!(a.world().resource::<Suites>().0.is_empty());
    // En boucle : du dernier, on revient au premier.
    ordonner(&mut a, Cible::Unites(g[..2].to_vec()), parcourir(true));
    assert_eq!(passages(&mut a, g[0], 4), [0, 1, 2, 0]);
    assert_eq!(a.world().resource::<ParcoursSuivis>().0.len(), 1);
}

#[test]
fn un_autre_ordre_fait_quitter_le_parcours() {
    let mut a = monde(1);
    let suivis =
        |a: &App| -> Vec<Cible> { a.world().resource::<ParcoursSuivis>().0.iter().map(|s| s.cible.clone()).collect() };
    let parcourir = || Consigne::Parcourir(Parcours { points: points(), boucle: true });
    let (g, h) = (membres(&mut a, 2), membres(&mut a, 3));
    ordonner(&mut a, Cible::Unites(g[..3].to_vec()), parcourir());
    // Une seule reçoit un autre ordre : les autres continuent.
    ordonner(&mut a, Cible::Unites(vec![g[0]]), Consigne::Tenir);
    assert_eq!(suivis(&a), [Cible::Unites(g[1..3].to_vec())]);
    // La section (1) part à son tour : elle emmène tout son monde, et sa suite est montrée.
    ordonner(&mut a, Cible::Formation(1), parcourir());
    assert_eq!(suivis(&a), [Cible::Formation(1)]);
    app::avancer_de(&mut a, 1);
    assert!(a.world().resource::<Suites>().0.contains_key(&h[0]));
    // Un ordre à l'un de ses groupes : il la quitte, elle continue sans lui.
    ordonner(&mut a, Cible::Formation(3), Consigne::Tenir);
    app::avancer_de(&mut a, 1);
    assert_eq!(suivis(&a), [Cible::Formation(1)]);
    let suites = a.world().resource::<Suites>().0.clone();
    assert!(!suites.contains_key(&h[0]) && suites.contains_key(&g[0]));
    // Un ordre à la compagnie remplace tout.
    ordonner(&mut a, Cible::Formation(0), Consigne::Tenir);
    assert!(suivis(&a).is_empty());
    assert!(unites(&mut a).iter().all(|(_, o)| *o == Ordre::Tenir));
}

/// Une section en patrouille : la même partie à 1 et 4 threads, et reprise d'un instantané.
#[test]
fn une_section_patrouille_et_reprend() {
    let jouer = |threads: usize| {
        let m = depart("compagnie-infanterie");
        let (publication, scenario) = (m.publication.clone(), m.scenario.clone());
        let mut a = app::app(m, threads, false);
        commun::hacher_a_chaque_tick(&mut a);
        app::avancer_de(&mut a, 40);
        let consigne = Consigne::Parcourir(Parcours { points: points(), boucle: true });
        ordonner(&mut a, Cible::Formation(1), consigne);
        let mut secondes = 0;
        while a.world().resource::<ParcoursSuivis>().0[0].etapes.etape == 0 {
            app::avancer_de(&mut a, 20);
            secondes += 1;
            assert!(secondes < 200, "toujours au premier point");
        }
        (a, publication, scenario)
    };
    let (mut a, publication, scenario) = jouer(1);
    let (b, ..) = jouer(4);
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(
        Monde { catalogue: commun::base(), publication, scenario, saison: Default::default(), reprise },
        4,
        false,
    );
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 200);
    assert_eq!(a.world().resource::<ParcoursSuivis>(), b.world().resource::<ParcoursSuivis>());
}

#[test]
fn deterministe_avec_des_ordres() {
    let jouer = |threads: usize| {
        let mut a = monde(threads);
        commun::hacher_a_chaque_tick(&mut a);
        ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: CENTRE.offset([0.0, 300.0]) });
        app::avancer_de(&mut a, 60);
        let g = membres(&mut a, 7);
        ordonner(&mut a, Cible::Unites(g[..2].to_vec()), Consigne::Detacher);
        ordonner(&mut a, Cible::Formation(1), Consigne::Tenir);
        app::avancer_de(&mut a, 60);
        commun::hash(&a)
    };
    assert_eq!(jouer(1), jouer(4));
}

/// Chaque unité a son itinéraire à son tour, même quand beaucoup d'autres changent sans cesse de
/// but (H-02).
#[test]
fn un_ordre_a_son_itineraire_malgre_ceux_des_autres() {
    let jouer = |threads: usize| {
        let mut a = app::app(depart("regiment-infanterie"), threads, false);
        commun::hacher_a_chaque_tick(&mut a);
        app::avancer_de(&mut a, 40);
        let derniere = unites(&mut a).last().unwrap().0.numero;
        assert!(derniere as usize > 256);
        let en_marche = |a: &mut App, but: Pos| {
            let mut q = a.world_mut().query::<(&Unite, &Trajet)>();
            q.iter(a.world()).any(|(u, t)| u.numero == derniere && t.pour == Some(but))
        };
        let mien = CENTRE.offset([50.0, 50.0]);
        let mut delai = None;
        for k in 0..200u64 {
            if k.is_multiple_of(4) {
                let but = CENTRE.offset([(k % 97) as f32, 100.0 + (k % 31) as f32]);
                let cible = Cible::Unites((0..256).collect());
                a.world_mut().write_message(OrdreRecu { origine: 0, cible, consigne: Consigne::Rejoindre { but } });
            }
            if k == 40 {
                let cible = Cible::Unites(vec![derniere]);
                let consigne = Consigne::Rejoindre { but: mien };
                a.world_mut().write_message(OrdreRecu { origine: 0, cible, consigne });
            }
            app::avancer_de(&mut a, 1);
            if en_marche(&mut a, mien) {
                delai.get_or_insert(k - 40);
            }
        }
        // Une fournée de 256 devant elle, au plus.
        let au_plus = DELAI_CHEMIN + (256 / MAX_LANCEMENTS) as u64 + 1;
        assert!(delai.is_some_and(|d| d <= au_plus), "itinéraire en {delai:?} ticks, {au_plus} au plus");
        commun::hash(&a)
    };
    assert_eq!(jouer(1), jouer(4));
}

/// Un régiment ordonné d'un coup : ceux qui attendent leur itinéraire sont dans l'instantané, avec
/// leur tour ; la partie reprise est la même.
#[test]
fn reprise_avec_des_itineraires_en_attente() {
    let m = depart("regiment-infanterie");
    let (publication, scenario) = (m.publication.clone(), m.scenario.clone());
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    let consigne = Consigne::Rejoindre { but: CENTRE.offset([0.0, 300.0]) };
    ordonner(&mut a, Cible::Formation(0), consigne);
    let reprise = commun::instantane(&mut a);
    let attendent = reprise.etat.valeur::<std::collections::BTreeMap<u32, u64>>("unites.itineraires_en_attente");
    assert!(attendent.unwrap().len() > 2 * MAX_LANCEMENTS);
    let m =
        Monde { catalogue: commun::base(), publication, scenario, saison: Default::default(), reprise: Some(reprise) };
    let mut b = app::app(m, 4, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 100);
}
