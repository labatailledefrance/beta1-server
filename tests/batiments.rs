//! Bâtiments contenants (B-02) : entrer, combattre à l'intérieur, sortir.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Tick};
use beta1_server::determinisme::StateHash;
use beta1_server::tiles::terrain::Batiment;
use beta1_server::tiles::{TileActive, TilesActives};
use beta1_server::unites::{Dedans, Feu, Mobile, Mordue, OrdreJoueur, Unite};
use beta1_server::zombies::batiments::ZombiesDedans;
use beta1_server::zombies::chasse::Abattus;
use beta1_server::zombies::rangees::{self, Rangees};
use beta1_server::zombies::{Zombie, Zombies};

/// Tile du groupe du scénario officiel ; le groupe est à (-100, 100).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Bâtiment d'essai : sa porte, à 20 m du groupe, et sa capacité.
const BATIMENT: u64 = 7;
const PORTE: [f32; 2] = [-81.0, 101.0];
const CAPACITE: u32 = 4;

/// Monde du scénario officiel sur deux tiles d'essai, avec un bâtiment de quatre places
/// près du groupe.
fn monde(threads: usize) -> App {
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut t = a.world_mut().get_mut::<TileActive>(e).unwrap();
    Arc::make_mut(&mut t.terrain).batiments =
        Arc::new(vec![Batiment { id: BATIMENT, porte: PORTE, capacite: CAPACITE }]);
    sans_zombies(&mut a);
    a
}

fn sans_zombies(a: &mut App) {
    let mut q = a.world_mut().query::<&mut Zombies>();
    for mut z in q.iter_mut(a.world_mut()) {
        z.liste.clear();
        z.occupation.iter_mut().for_each(|o| *o = 0);
    }
    a.world_mut().resource_mut::<beta1_server::zombies::chasse::Bruits>().0.clear();
}

fn numeros(a: &mut App) -> Vec<u32> {
    let mut q = a.world_mut().query::<&Unite>();
    let mut v: Vec<u32> = q.iter(a.world()).map(|u| u.numero).collect();
    v.sort_unstable();
    v
}

/// Unités entrées, par numéro, avec leur position.
fn dedans(a: &mut App) -> Vec<(u32, Pos)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Dedans)>();
    let mut v: Vec<(u32, Pos)> = q.iter(a.world()).map(|(u, m, _)| (u.numero, m.pos)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn porte() -> Pos {
    Pos { tile: T, local: PORTE }
}

/// Pose `n` zombies devant la porte, à moins de 50 cm.
fn zombies_a_la_porte(a: &mut App, n: u32) {
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for k in 0..n {
        let local = [PORTE[0] + 0.1 * k as f32, PORTE[1] - 0.2];
        let c = beta1_server::tiles::terrain::case(local).unwrap();
        z.occupation[c] += 1;
        z.liste.push(Zombie::new(90_000 + k, genre, local, 0.0));
    }
}

fn entres(a: &App) -> u32 {
    a.world().resource::<ZombiesDedans>().nombre(T, BATIMENT)
}

/// Le groupe envoyé au bâtiment y entre jusqu'à sa capacité, par numéro ; les autres
/// attendent devant ; entrés, ils se tiennent devant la porte ; un autre ordre les en fait
/// sortir, `Tenir` les y laisse.
#[test]
fn entrer_jusqu_a_la_capacite_puis_sortir() {
    let mut a = monde(2);
    let tous = numeros(&mut a);
    assert_eq!(tous.len(), 8);
    ordonner(&mut a, tous.clone(), Consigne::Entrer { tile: T, batiment: BATIMENT });
    app::avancer_de(&mut a, 20 * 20);
    let d = dedans(&mut a);
    // Les premiers arrivés entrent.
    assert_eq!(d.len(), CAPACITE as usize, "{d:?}");
    assert!(d.iter().all(|(_, p)| p.distance(porte()) < 1e-3));
    // Les autres attendent devant.
    let mut q = a.world_mut().query_filtered::<(&Unite, &Mobile), Without<Dedans>>();
    assert!(q.iter(a.world()).all(|(_, m)| m.pos.distance(porte()) < 6.0));
    // Tenir : ils restent dedans.
    ordonner(&mut a, vec![d[0].0], Consigne::Tenir);
    app::avancer_de(&mut a, 20);
    assert_eq!(dedans(&mut a).len(), CAPACITE as usize);
    // Rejoindre : le premier sort, un de ceux qui attendaient entre à sa place.
    let premier = d[0].0;
    ordonner(&mut a, vec![premier], Consigne::Rejoindre { but: porte().offset([30.0, 0.0]) });
    app::avancer_de(&mut a, 20 * 20);
    let d: Vec<u32> = dedans(&mut a).iter().map(|x| x.0).collect();
    assert!(!d.contains(&premier), "{d:?}");
    assert_eq!(d.len(), CAPACITE as usize, "{d:?}");
}

/// Entrer jusqu'à la capacité : les quatre premiers dedans.
fn quatre_dedans(threads: usize) -> App {
    let mut a = monde(threads);
    let tous = numeros(&mut a);
    ordonner(&mut a, tous[..CAPACITE as usize].to_vec(), Consigne::Entrer { tile: T, batiment: BATIMENT });
    ordonner(&mut a, tous[CAPACITE as usize..].to_vec(), Consigne::Rejoindre { but: porte().offset([0.0, 80.0]) });
    app::avancer_de(&mut a, 20 * 20);
    assert_eq!(dedans(&mut a).len(), CAPACITE as usize);
    a
}

/// Des zombies arrivés à la porte entrent au lieu de mordre ; les occupants armés les
/// abattent à l'intérieur, sur leurs munitions ; les corps tombent devant la porte.
#[test]
fn les_zombies_entrent_et_les_occupants_les_abattent() {
    let mut a = quatre_dedans(2);
    let avant = a.world().resource::<Abattus>().0;
    let tires = |a: &mut App| -> u64 {
        let mut q = a.world_mut().query_filtered::<&Feu, With<Dedans>>();
        q.iter(a.world()).map(Feu::total).sum()
    };
    let t0 = tires(&mut a);
    zombies_a_la_porte(&mut a, 6);
    app::avancer_de(&mut a, 2);
    assert!(entres(&a) > 0, "des zombies entrés");
    app::avancer_de(&mut a, 20 * 5);
    assert_eq!(entres(&a), 0, "tous abattus");
    assert_eq!(a.world().resource::<Abattus>().0 - avant, 6);
    assert!(tires(&mut a) > t0, "munitions consommées");
    let mut q = a.world_mut().query_filtered::<&Unite, (With<Dedans>, With<Mordue>)>();
    assert_eq!(q.iter(a.world()).count(), 0, "personne de mordu");
}

/// Sans armes, les zombies entrés exposent les occupants, qui deviennent zombies devant la
/// porte et entrent à leur tour ; le bâtiment vide, ses zombies en sortent.
#[test]
fn sans_armes_les_occupants_sont_exposes_puis_les_zombies_sortent() {
    let mut a = quatre_dedans(2);
    let mut q = a.world_mut().query_filtered::<Entity, With<Dedans>>();
    for e in q.iter(a.world()).collect::<Vec<_>>() {
        a.world_mut().entity_mut(e).remove::<Feu>();
    }
    // Les autres, restés dehors, abattraient les zombies qui sortent.
    let mut q = a.world_mut().query_filtered::<Entity, (With<Unite>, Without<Dedans>)>();
    for e in q.iter(a.world()).collect::<Vec<_>>() {
        a.world_mut().despawn(e);
    }
    zombies_a_la_porte(&mut a, 6);
    app::avancer_de(&mut a, 20 * 10);
    let mut q = a.world_mut().query_filtered::<&Unite, With<Mordue>>();
    assert!(q.iter(a.world()).count() > 0, "des occupants mordus");
    // Assez longtemps pour que tous soient zombies : le bâtiment se vide.
    app::avancer_de(&mut a, 20 * 120);
    assert!(dedans(&mut a).is_empty());
    assert_eq!(entres(&a), 0, "zombies sortis");
    // Sans plus aucun humain, la tile s'est désactivée (A-01) : ses zombies sont rangés à leur place.
    let mut q = a.world_mut().query::<(&TileActive, &Zombies)>();
    let mut places: Vec<Pos> =
        q.iter(a.world()).flat_map(|(t, z)| z.liste.iter().map(move |z| Pos { tile: t.id, local: z.local })).collect();
    for (t, r) in a.world().resource::<Rangees>().toutes() {
        places.extend((0..r.places() as usize).map(|k| Pos { tile: *t, local: rangees::decoder(&r.octets, k).0 }));
    }
    let devant = places.iter().filter(|p| p.distance(porte()) < 400.0).count();
    assert!(devant >= 10, "{devant} zombies dehors (6 entrés, 4 occupants)");
}

/// Même hash d'état à 1 et 8 threads, avec un combat à l'intérieur ; l'instantané
/// garde occupants et zombies entrés.
#[test]
fn combat_interieur_deterministe_et_sauvegarde() {
    use beta1_server::sauvegarde::format::Sauver;
    use beta1_server::sauvegarde::{Etat, photographier};
    let mut hashes = Vec::new();
    for threads in [1, 8] {
        let mut a = quatre_dedans(threads);
        zombies_a_la_porte(&mut a, 30);
        app::avancer_de(&mut a, 30);
        let etat = photographier(a.world_mut()).unwrap();
        assert!(etat.unites.iter().filter(|u| u.dedans.is_some()).count() > 0);
        assert!(!etat.zombies_dedans.is_empty(), "zombies entrés dans l'instantané");
        let mut w = beta1_common::codec::Writer::default();
        etat.ecrire(&mut w);
        let octets = w.buf;
        let mut r = beta1_common::codec::Reader::new(&octets);
        assert_eq!(Etat::lire(&mut r).unwrap(), etat);
        app::avancer_de(&mut a, 20 * 10);
        hashes.push((a.world().resource::<Tick>().0, a.world().resource::<StateHash>().0));
    }
    assert_eq!(hashes[0], hashes[1]);
}

/// Réflexe d'abri : un groupe sans ordre, chargé par plus de zombies qu'il n'a de
/// membres, entre de lui-même dans le bâtiment voisin ; un nouvel ordre l'annule.
#[test]
fn le_groupe_charge_se_met_a_l_abri() {
    use beta1_server::unites::Ordre;
    use beta1_server::zombies::Etat;
    let mut a = monde(2);
    // Assez de place pour tout le groupe.
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut t = a.world_mut().get_mut::<TileActive>(e).unwrap();
    Arc::make_mut(&mut t.terrain).batiments = Arc::new(vec![Batiment { id: BATIMENT, porte: PORTE, capacite: 10 }]);
    let chef = {
        let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
        q.iter(a.world()).min_by_key(|(u, _)| (u.rang, u.numero)).map(|(_, m)| m.pos).unwrap()
    };
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for k in 0..20u32 {
        let local = chef.offset([-45.0 + (k % 10) as f32 * 2.0, 40.0 + (k / 10) as f32 * 2.0]).local;
        let c = beta1_server::tiles::terrain::case(local).unwrap();
        z.occupation[c] += 1;
        let mut x = Zombie::new(80_000 + k, genre, local, 0.0);
        (x.etat, x.but, x.alerte, x.fin) = (Etat::Chasse, chef, 1, 1_000_000);
        z.liste.push(x);
    }
    app::avancer_de(&mut a, 20 * 3);
    let mut q = a.world_mut().query::<&Ordre>();
    let ordres: Vec<Ordre> = q.iter(a.world()).copied().collect();
    assert!(ordres.iter().all(|o| matches!(o, Ordre::Entrer { batiment: BATIMENT, .. })), "{ordres:?}");
    // Un nouvel ordre l'annule ; le réflexe ne revient pas sur un groupe qui a un ordre.
    let tous = numeros(&mut a);
    ordonner(&mut a, tous, Consigne::Rejoindre { but: porte().offset([0.0, 60.0]) });
    app::avancer_de(&mut a, 20 * 2);
    let mut q = a.world_mut().query::<&Ordre>();
    assert!(q.iter(a.world()).all(|o| matches!(o, Ordre::Rejoindre { .. })));
}
