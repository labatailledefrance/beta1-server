//! Commandement (D-01) : une compagnie posée par le scénario, ordres décomposés par le chef,
//! ordre propre, détacher et rattacher, déterminisme.

mod commun;

use bevy::prelude::*;

use beta1_common::catalogue::{Echelon, FormationInitiale};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Monde};
use beta1_server::commandement::{Cible, OrdreRecu, Organigramme, OrganigrammeVu};
use beta1_server::determinisme::StateHash;
use beta1_server::unites::{DELAI_CHEMIN, MAX_LANCEMENTS, Ordre, Trajet, Unite};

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
    }];
    Monde { catalogue: c, publication: Some(p), scenario: Some(s), reprise: None }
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

#[test]
fn compagnie_deployee_avec_son_organigramme() {
    let mut a = monde(2);
    let o = a.world().resource::<Organigramme>().clone();
    // La compagnie, ses trois sections, leurs trois groupes : 13 formations.
    assert_eq!(o.formations.len(), 13);
    let cie = &o.formations[&0];
    assert_eq!((cie.echelon, cie.parent, cie.ordinal), (Echelon::Compagnie, None, 0));
    assert_eq!(cie.subordonnees, vec![1, 5, 9]);
    for (k, &s) in cie.subordonnees.iter().enumerate() {
        let x = &o.formations[&s];
        assert_eq!((x.echelon, x.parent, x.ordinal), (Echelon::Section, Some(0), k as u8 + 1));
        assert_eq!(x.subordonnees, vec![s + 1, s + 2, s + 3]);
        for (j, g) in x.subordonnees.iter().enumerate() {
            assert_eq!(o.formations[g].ordinal, j as u8 + 1);
        }
    }
    // 87 unités : six au commandement, neuf par groupe, chacune à sa formation, par rang.
    let u = unites(&mut a);
    assert_eq!(u.len(), 87);
    assert_eq!(membres(&mut a, 0).len(), 6);
    for g in [2, 3, 4, 6, 7, 8, 10, 11, 12] {
        let m: Vec<u16> = u.iter().filter(|(x, _)| x.formation == g).map(|(x, _)| x.rang).collect();
        assert_eq!(m, (0..9).collect::<Vec<u16>>(), "groupe {g}");
    }
    assert!(u.iter().all(|(_, o)| *o == Ordre::Tenir));
    // La vue de l'organigramme : toutes les formations, avec leurs membres.
    app::avancer_de(&mut a, 20);
    let vue = a.world().resource::<OrganigrammeVu>().0.clone();
    assert_eq!(vue.formations.len(), 13);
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
    let mut a = monde(2);
    let p = CENTRE.offset([0.0, 400.0]);
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: p });
    let u = unites(&mut a);
    // Toutes les unités rejoignent : chaque groupe son point, en dispositif face au nord.
    assert!(u.iter().all(|(_, o)| matches!(o, Ordre::Rejoindre { .. })));
    let centre_du_groupe = |g: u32| {
        let buts: Vec<Pos> = u.iter().filter(|(x, _)| x.formation == g).map(|(_, o)| but(o)).collect();
        let v = buts.iter().fold([0.0f32; 2], |s, &b| {
            let d = p.vector_to(b);
            [s[0] + d[0] / buts.len() as f32, s[1] + d[1] / buts.len() as f32]
        });
        p.offset(v)
    };
    // Les trois sections en ligne, à 120 m : leur 2e groupe (au milieu de la section).
    let milieux: Vec<Pos> = [3, 7, 11].map(centre_du_groupe).to_vec();
    assert!((milieux[0].distance(milieux[1]) - 120.0).abs() < 8.0, "{milieux:?}");
    assert!((milieux[1].distance(milieux[2]) - 120.0).abs() < 8.0, "{milieux:?}");
    assert!(p.vector_to(milieux[0])[0] < -100.0 && p.vector_to(milieux[2])[0] > 100.0);
    // Le commandement derrière le centre.
    let pc = centre_du_groupe(0);
    assert!(p.vector_to(pc)[1] < -40.0, "{:?}", p.vector_to(pc));
    let o = a.world().resource::<Organigramme>();
    assert!(o.formations[&0].propre);
    assert!(!o.formations[&5].propre && matches!(o.formations[&5].consigne, Consigne::Rejoindre { .. }));
}

#[test]
fn ordre_donne_plus_bas_jusqu_au_prochain_ordre_du_chef() {
    let mut a = monde(2);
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
    let mut a = monde(2);
    let p = CENTRE.offset([0.0, 300.0]);
    ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: p });
    let g = membres(&mut a, 3);
    let ordres_avant: Vec<Ordre> =
        unites(&mut a).iter().filter(|(u, _)| g[..3].contains(&u.numero)).map(|(_, o)| *o).collect();
    // Trois unités du 2e groupe détachées : un groupe ad hoc (13), leurs ordres gardés.
    ordonner(&mut a, Cible::Unites(g[..3].to_vec()), Consigne::Detacher);
    let o = a.world().resource::<Organigramme>().clone();
    let n = 13;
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

#[test]
fn deterministe_avec_des_ordres() {
    let jouer = |threads: usize| {
        let mut a = monde(threads);
        ordonner(&mut a, Cible::Formation(0), Consigne::Rejoindre { but: CENTRE.offset([0.0, 300.0]) });
        app::avancer_de(&mut a, 60);
        let g = membres(&mut a, 7);
        ordonner(&mut a, Cible::Unites(g[..2].to_vec()), Consigne::Detacher);
        ordonner(&mut a, Cible::Formation(1), Consigne::Tenir);
        app::avancer_de(&mut a, 60);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(jouer(1), jouer(4));
}

/// Chaque unité a son itinéraire à son tour, même quand beaucoup d'autres changent sans cesse de
/// but (H-02).
#[test]
fn un_ordre_a_son_itineraire_malgre_ceux_des_autres() {
    let jouer = |threads: usize| {
        let mut a = app::app(depart("regiment-infanterie"), threads, false);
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
        a.world().resource::<StateHash>().0
    };
    assert_eq!(jouer(1), jouer(4));
}

/// Un régiment ordonné d'un coup : ceux qui attendent leur itinéraire sont dans l'instantané, avec
/// leur tour ; la partie reprise est la même.
#[test]
fn reprise_avec_des_itineraires_en_attente() {
    let m = depart("regiment-infanterie");
    let (publication, scenario) = (m.publication.clone(), m.scenario.clone());
    let mut a = app::app(m, 4, false);
    app::avancer_de(&mut a, 40);
    let consigne = Consigne::Rejoindre { but: CENTRE.offset([0.0, 300.0]) };
    ordonner(&mut a, Cible::Formation(0), consigne);
    let reprise = commun::instantane(&mut a);
    let attendent = reprise.etat.valeur::<std::collections::BTreeMap<u32, u64>>("unites.itineraires_en_attente");
    assert!(attendent.unwrap().len() > 2 * MAX_LANCEMENTS);
    let m = Monde { catalogue: commun::base(), publication, scenario, reprise: Some(reprise) };
    let mut b = app::app(m, 4, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 100);
}
