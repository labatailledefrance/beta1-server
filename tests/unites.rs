//! Unités : déploiement du scénario, ordre comme état désiré, déterminisme.

mod commun;

use bevy::prelude::*;

use beta1_server::app::{self, Tick};
use beta1_server::determinisme::StateHash;
use beta1_server::unites::{Mobile, Ordre, Unite};

/// Monde du scénario officiel, sans données (tout est mer) : le groupe est posé en ligne.
fn monde(threads: usize) -> App {
    let m = beta1_server::app::Monde::new(commun::base(), None, "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    // Activation de la tile du groupe, puis déploiement.
    app::avancer_de(&mut a, 40);
    a
}

fn unites(a: &mut App) -> Vec<(Unite, Mobile, Ordre)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, m, o)| (*u, *m, *o)).collect();
    v.sort_by_key(|(u, _, _)| u.numero);
    v
}

fn donner(a: &mut App, numero: u32, ordre: Ordre) {
    let mut q = a.world_mut().query::<(&Unite, &mut Ordre)>();
    for (u, mut o) in q.iter_mut(a.world_mut()) {
        if u.numero == numero {
            *o = ordre;
        }
    }
}

fn pousser(a: &mut App, numero: u32, d: [f32; 2]) {
    let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
    for (u, mut m) in q.iter_mut(a.world_mut()) {
        if u.numero == numero {
            m.pos = m.pos.offset(d);
        }
    }
}

#[test]
fn groupe_du_scenario_deploye() {
    let mut a = monde(2);
    let u = unites(&mut a);
    let membres = commun::base().scenario("officiel").unwrap().groupes[0].membres.clone();
    assert_eq!(u.len(), membres.len());
    for (k, (unite, _, ordre)) in u.iter().enumerate() {
        assert_eq!((unite.numero, unite.rang, unite.groupe, unite.genre), (k as u32, k as u16, 0, membres[k]));
        // Sans ordre, il tient sa position.
        assert_eq!(*ordre, Ordre::Tenir);
    }
}

#[test]
fn sans_ordre_on_ne_bouge_pas() {
    let mut a = monde(2);
    let avant = unites(&mut a);
    app::avancer_de(&mut a, 100);
    let apres = unites(&mut a);
    for (x, y) in avant.iter().zip(&apres) {
        assert_eq!(x.1.pos, y.1.pos);
    }
}

#[test]
fn rejoindre_a_la_vitesse_de_marche_puis_y_rester() {
    let mut a = monde(2);
    let depart = unites(&mut a)[0].1.pos;
    let but = depart.offset([14.0, 0.0]);
    donner(&mut a, 0, Ordre::Rejoindre { but });
    // 14 m à 1,4 m/s : 10 s, soit 200 ticks.
    app::avancer_de(&mut a, 180);
    let d = unites(&mut a)[0].1.pos.distance(but);
    assert!((1.0..2.0).contains(&d), "à 9 s : {d} m du but");
    app::avancer_de(&mut a, 30);
    let u = unites(&mut a)[0];
    assert!(u.1.pos.distance(but) < 0.06, "à 10,5 s : {} m du but", u.1.pos.distance(but));
    assert!(u.1.cap.abs() < 1e-3, "cap vers l'est : {}", u.1.cap);
    // L'état désiré reste : poussée de 5 m, l'unité revient.
    pousser(&mut a, 0, [0.0, 5.0]);
    app::avancer_de(&mut a, 80);
    assert!(unites(&mut a)[0].1.pos.distance(but) < 0.06);
    // Les autres n'ont pas bougé.
    assert_eq!(unites(&mut a)[1].2, Ordre::Tenir);
}

#[test]
fn le_dernier_ordre_l_emporte() {
    let mut a = monde(2);
    let depart = unites(&mut a)[0].1.pos;
    donner(&mut a, 0, Ordre::Rejoindre { but: depart.offset([100.0, 0.0]) });
    app::avancer_de(&mut a, 20);
    let ici = unites(&mut a)[0].1.pos;
    donner(&mut a, 0, Ordre::Tenir);
    app::avancer_de(&mut a, 20);
    assert_eq!(unites(&mut a)[0].1.pos, ici);
}

#[test]
fn hash_d_etat_independant_des_threads_avec_des_unites() {
    let hash = |threads| {
        let mut a = monde(threads);
        let depart = unites(&mut a)[3].1.pos;
        donner(&mut a, 3, Ordre::Rejoindre { but: depart.offset([-30.0, 41.5]) });
        app::avancer_de(&mut a, 300);
        assert_eq!(a.world().resource::<Tick>().0, 340);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(8));
}

/// Vraies tiles de Brest, si elles sont là : chaque membre sur une case praticable à pied.
#[test]
fn groupe_de_brest_sur_des_cases_praticables() {
    use std::path::Path;
    use std::sync::Arc;

    use beta1_server::app::Monde;
    use beta1_server::tiles::terrain::{P_EAU, P_PIETON, case};
    use beta1_server::tiles::{Publication, TileActive, TilesActives};

    let sortie = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci/sortie");
    if !sortie.join("paquets").is_dir() {
        eprintln!("pas de tiles de Brest : essai sauté");
        return;
    }
    let d = commun::dossier();
    std::fs::create_dir_all(d.join("departements")).unwrap();
    std::os::unix::fs::symlink(sortie.canonicalize().unwrap(), d.join("departements/D029")).unwrap();
    commun::ecrire_index(&d, commun::index_des_paquets(&sortie.join("paquets")));
    std::fs::write(d.join("COMPLET"), "").unwrap();
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let m = Monde::new(commun::base(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 8, false);
    app::avancer_de(&mut a, 60);
    let u = unites(&mut a);
    assert_eq!(u.len(), 8);
    let actives = a.world().resource::<TilesActives>().0.clone();
    for (unite, m, _) in &u {
        let e = actives[&m.pos.tile];
        let t = a.world().get::<TileActive>(e).unwrap();
        let k = case(m.pos.local).unwrap();
        let p = t.terrain.passage[k];
        assert!(p & P_PIETON != 0 && p & P_EAU == 0, "unité {} sur une case {p:#x}", unite.numero);
    }
    let centre = commun::base().scenario("officiel").unwrap().groupes[0].position;
    let loin = u.iter().map(|(_, m, _)| m.pos.distance(centre)).fold(0.0f32, f32::max);
    eprintln!("Brest : groupe posé à {loin:.1} m au plus du point du scénario");
    assert!(loin < 100.0);
}
