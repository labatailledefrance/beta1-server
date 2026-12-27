//! Zombies : peuplement à l'activation, errance, passages de tile, migration entre tiles inertes,
//! déterminisme.

mod commun;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_server::aeronefs::BruitRotor;
use beta1_server::app::{self, Monde};
use beta1_server::determinisme::StateHash;
use beta1_server::tiles::terrain::{self, P_PIETON, P_ZOMBIE};
use beta1_server::tiles::{DELAI_ACTIVATION, DELAI_DESACTIVATION, Donnees, Publication, TileActive, TilesActives};
use beta1_server::zombies::rangees::{self, Rangees};
use beta1_server::zombies::{Etat, LOT, PAR_CASE, Stocks, Zombies, migration};
use commun::{dossier, maintenir, monde, ouvrir};

const A: TileId = TileId { ix: 145, iy: 6838 };
/// Au nord de A : sa lisière sud est de la mer (tile d'essai), où passent les zombies.
const NORD: TileId = TileId { ix: 145, iy: 6839 };

/// Monde de deux tiles d'essai, avec `densite` zombies par habitant (42 habitants par tile).
fn monde_dense(tiles: Vec<TileId>, densite: f32) -> Monde {
    let mut m = monde(Some(ouvrir(&[&[A, NORD]])), tiles);
    if let Some(s) = &mut m.scenario {
        s.densite_zombies = densite;
    }
    m
}

/// (tile, zombies) de chaque tile active, dans l'ordre.
fn etat(a: &mut App) -> Vec<(TileId, Zombies)> {
    let actives: Vec<(TileId, Entity)> = a.world().resource::<TilesActives>().0.iter().map(|(t, e)| (*t, *e)).collect();
    actives.into_iter().filter_map(|(t, e)| a.world().get::<Zombies>(e).map(|z| (t, z.clone()))).collect()
}

/// Invariants : chaque zombie sur une case où il passe, occupation cohérente et bornée.
fn verifier_invariants(a: &mut App) {
    let actives: Vec<Entity> = a.world().resource::<TilesActives>().0.values().copied().collect();
    for e in actives {
        let tile = a.world().get::<TileActive>(e).unwrap().clone();
        let Some(z) = a.world().get::<Zombies>(e) else { continue };
        let mut occ = vec![0u8; z.occupation.len()];
        for zombie in &z.liste {
            let k = terrain::case(zombie.local).expect("position locale dans la tile");
            assert!(tile.terrain.passage[k] & P_ZOMBIE != 0, "zombie {} sur une case interdite", zombie.id);
            occ[k] += 1;
        }
        assert_eq!(occ, z.occupation, "occupation incohérente sur {:?}", tile.id);
        assert!(z.occupation.iter().all(|o| *o <= PAR_CASE));
    }
}

fn total(a: &mut App) -> usize {
    etat(a).iter().map(|(_, z)| z.liste.len()).sum()
}

/// Avance jusqu'à ce que toutes les tiles actives soient peuplées ([`LOT`] zombies par tick).
fn peuplees(a: &mut App) {
    for _ in 0..200 {
        if etat(a).iter().all(|(_, z)| z.peuplement.is_none()) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("peuplement sans fin");
}

#[test]
fn peuplement_a_la_mise_en_service() {
    let mut a = app::app(monde_dense(vec![A], 10.0), 2, false);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    let e = etat(&mut a);
    assert_eq!(e.len(), 1);
    let (_, z) = &e[0];
    // 42 habitants × 10.
    assert_eq!(z.liste.len() as u32 + z.sans_place, 420);
    assert_eq!(z.sans_place, 0);
    let tile = a.world().resource::<TilesActives>().0[&A];
    let terrain = a.world().get::<TileActive>(tile).unwrap().terrain.clone();
    for zombie in &z.liste {
        let k = terrain::case(zombie.local).unwrap();
        assert!(terrain.passage[k] & P_PIETON != 0, "placé hors de la terre ouverte");
    }
    // Identifiants uniques, attribués dans l'ordre.
    let ids: Vec<u32> = z.liste.iter().map(|z| z.id).collect();
    assert_eq!(ids, (0..420).collect::<Vec<_>>());
    verifier_invariants(&mut a);
}

#[test]
fn outre_mer_sans_zombies() {
    // Même tile, mais en zone UTM 40S (La Réunion) : hors des zones peuplées.
    let reunion = TileId::from_zone(3, 300, 7650).unwrap();
    let d = dossier();
    commun::publication(&d, &[&[reunion]]);
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let mut a = app::app(monde(Some(p), vec![reunion]), 1, false);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    let e = etat(&mut a);
    assert_eq!(e.len(), 1);
    assert!(e[0].1.liste.is_empty());
}

#[test]
fn errance_et_passages_de_tile() {
    // Densité forte : certains zombies, placés loin du bâti, errent jusqu'à la lisière nord de A.
    let mut a = app::app(monde_dense(vec![A, NORD], 60.0), 4, false);
    maintenir(&mut a, vec![A, NORD]);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    peuplees(&mut a);
    let depart: Vec<(TileId, Vec<[f32; 2]>)> =
        etat(&mut a).into_iter().map(|(t, z)| (t, z.liste.iter().map(|z| z.local).collect())).collect();
    let n = total(&mut a);
    assert_eq!(n, 2 * 42 * 60);
    // 3 000 ticks : 2 min 30 s de simulation.
    for _ in 0..30 {
        app::avancer_de(&mut a, 100);
        verifier_invariants(&mut a);
        assert_eq!(total(&mut a), n, "un zombie s'est perdu ou dédoublé");
    }
    let fin = etat(&mut a);
    // Ils ont bougé.
    let bouges = fin[0].1.liste.iter().zip(&depart[0].1).filter(|(z, p)| z.local != **p).count();
    assert!(bouges > n / 4, "{bouges} zombies ont bougé");
    // Des zombies de A sont passés dans la tile du nord (identifiants < 2 520).
    let venus_de_a = fin.iter().find(|(t, _)| *t == NORD).unwrap().1.liste.iter().filter(|z| z.id < 2520).count();
    assert!(venus_de_a > 0, "aucun passage de A vers le nord");
}

/// Loin de tout humain (A-01), les zombies naissent en veille profonde : à chaque tick, un vingtième d'entre eux
/// fait un pas, aussi long que ceux d'une seconde.
#[test]
fn loin_des_humains_un_pas_par_seconde() {
    let mut a = app::app(monde_dense(vec![A, NORD], 10.0), 2, false);
    maintenir(&mut a, vec![A, NORD]);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    peuplees(&mut a);
    assert!(etat(&mut a).iter().all(|(_, z)| z.eveil.nul()));
    let ou = |a: &mut App| -> BTreeMap<u32, Pos> {
        etat(a).iter().flat_map(|(t, z)| z.liste.iter().map(|z| (z.id, Pos { tile: *t, local: z.local }))).collect()
    };
    let mut avant = ou(&mut a);
    let mut pas = BTreeMap::<u32, u32>::new();
    for _ in 0..20 {
        app::avancer_de(&mut a, 1);
        let ici = ou(&mut a);
        let mut bouges = 0;
        for (id, p) in &ici {
            let d = avant[id].distance(*p);
            // De l'eau à la terre, de 0,16 à 0,59 m.
            assert!(d < 0.6, "zombie {id} : {d} m");
            if d > 0.0 {
                bouges += 1;
                *pas.entry(*id).or_default() += 1;
            }
        }
        assert!(bouges <= ici.len().div_ceil(20), "{bouges} pas en un tick");
        avant = ici;
    }
    assert!(pas.values().all(|n| *n == 1), "un seul pas par seconde");
    assert!(pas.len() > avant.len() / 2, "{} ont bougé sur {}", pas.len(), avant.len());
    verifier_invariants(&mut a);
}

#[test]
fn bord_d_une_tile_inactive() {
    // A seule : personne ne sort, la tile du nord est inactive.
    let mut a = app::app(monde_dense(vec![A], 60.0), 2, false);
    maintenir(&mut a, vec![A]);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    peuplees(&mut a);
    let n = total(&mut a);
    app::avancer_de(&mut a, 3000);
    assert_eq!(total(&mut a), n);
    verifier_invariants(&mut a);
}

/// Une tile se peuple par lots de [`LOT`] zombies par tick ; pendant ce temps, elle compte tous
/// les siens et reste inerte pour ses voisines.
#[test]
fn peuplement_par_lots() {
    let mut a = app::app(monde_dense(vec![A, NORD], 60.0), 2, false);
    maintenir(&mut a, vec![A, NORD]);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    let e = etat(&mut a);
    let places: usize = e.iter().map(|(_, z)| z.liste.len()).sum();
    assert_eq!(places, LOT as usize, "un lot au premier tick, pour les deux tiles");
    assert!(e.iter().all(|(_, z)| z.total() == 42 * 60), "chaque tile compte tous les siens");
    assert!(e.iter().any(|(_, z)| z.peuplement.is_some() && !z.accueille()));
    app::avancer_de(&mut a, 5);
    let e = etat(&mut a);
    assert!(e.iter().all(|(_, z)| z.peuplement.is_none() && z.liste.len() == 42 * 60), "peuplées en 6 ticks");
    verifier_invariants(&mut a);
}

/// Sans demande, une tile se désactive au bout d'une minute : ses zombies sont rangés à leur
/// place (au 1/64 m), son compteur les reprend ; réactivée, elle les remet où ils étaient.
/// Même hash d'état à 1 et 4 threads, tout le long.
#[test]
fn desactivation_puis_reactivation() {
    let cycle = |threads| {
        let mut a = app::app(monde_dense(vec![A], 10.0), threads, false);
        app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
        let rang = a.world().resource::<Donnees>().0.as_ref().unwrap().national.rank(A).unwrap();
        assert_eq!(a.world().resource::<Stocks>().n(rang), 0, "le compteur vidé à l'activation");
        // Tick par tick jusqu'à la désactivation : les dernières positions.
        let mut avant = Vec::new();
        let mut n = 0;
        while a.world().resource::<TilesActives>().0.contains_key(&A) {
            avant = etat(&mut a)[0].1.liste.iter().map(|z| (z.local, z.genre)).collect();
            app::avancer_de(&mut a, 1);
            n += 1;
            assert!(n < DELAI_DESACTIVATION + 10, "toujours active");
        }
        assert!(n + 2 >= DELAI_DESACTIVATION, "désactivée trop tôt : {n} ticks");
        assert_eq!(avant.len(), 420);
        assert_eq!(a.world().resource::<Stocks>().n(rang), 420, "le compteur les reprend");
        let r = a.world().resource::<Rangees>().de(A).unwrap().clone();
        assert_eq!((r.places(), r.a_placer), (420, 0));
        for (k, (local, genre)) in avant.iter().enumerate() {
            let (l, _, g) = rangees::decoder(&r.octets, k);
            assert_eq!(g, *genre);
            assert!((l[0] - local[0]).abs() <= 1.0 / 64.0 && (l[1] - local[1]).abs() <= 1.0 / 64.0, "{l:?} {local:?}");
        }
        // Réactivée : chacun à sa place rangée, dans le même ordre (à un pas près : ils ont
        // déjà marché pendant le tick de leur retour).
        maintenir(&mut a, vec![A]);
        let mut n = 0;
        while etat(&mut a).is_empty() {
            app::avancer_de(&mut a, 1);
            n += 1;
            assert!(n <= 2 * DELAI_ACTIVATION + 1, "pas réactivée");
        }
        assert!(a.world().resource::<Rangees>().de(A).is_none());
        assert_eq!(a.world().resource::<Stocks>().n(rang), 0);
        let apres = etat(&mut a);
        let z = &apres[0].1;
        assert_eq!((z.liste.len(), z.total(), z.peuplement.is_none()), (420, 420, true));
        for (k, zombie) in z.liste.iter().enumerate() {
            let (l, _, _) = rangees::decoder(&r.octets, k);
            assert!((l[0] - zombie.local[0]).hypot(l[1] - zombie.local[1]) < 1.0, "{l:?} {:?}", zombie.local);
        }
        verifier_invariants(&mut a);
        // Elle tient tant qu'on la demande.
        app::avancer_de(&mut a, DELAI_DESACTIVATION + 20);
        assert!(a.world().resource::<TilesActives>().0.contains_key(&A));
        a.world().resource::<StateHash>().0
    };
    assert_eq!(cycle(1), cycle(4));
}

/// Zombies du compteur de `t`.
fn compteur(a: &App, t: TileId) -> u32 {
    let rang = a.world().resource::<Donnees>().0.as_ref().unwrap().national.rank(t).unwrap();
    a.world().resource::<Stocks>().n(rang)
}

/// Tous les zombies du monde : ceux des tiles actives et ceux des compteurs.
fn tous(a: &mut App) -> u64 {
    etat(a).iter().map(|(_, z)| u64::from(z.total())).sum::<u64>() + a.world().resource::<Stocks>().total()
}

/// Un rotor tourne au centre de `t`, entendu à `portee` m, pendant `ticks` ticks : personne ne se perd.
fn gronder(a: &mut App, t: TileId, portee: f32, ticks: u64) {
    let n = tous(a);
    for _ in 0..ticks.div_ceil(20) {
        a.world_mut().write_message(BruitRotor { de: Pos { tile: t, local: [0.0; 2] }, portee });
        app::avancer_de(a, 20);
        assert_eq!(tous(a), n, "un zombie s'est perdu ou dédoublé");
    }
}

/// Un bruit dans une tile active attire ceux d'une tile inerte voisine : une part d'entre eux, une fois
/// par minute, entre par le bord commun en courant vers lui (A-01).
#[test]
fn un_bruit_fait_venir_ceux_des_tiles_inertes() {
    let mut a = app::app(monde_dense(vec![A], 60.0), 2, false);
    maintenir(&mut a, vec![A]);
    app::avancer_de(&mut a, 20);
    peuplees(&mut a);
    let depart = compteur(&a, NORD);
    assert_eq!(depart, 42 * 60);
    let fait = a.world().resource::<app::Tick>().0;
    gronder(&mut a, A, 3000.0, migration::PERIODE - 20 - fait);
    assert_eq!(compteur(&a, NORD), depart, "une fois par minute seulement");
    let avant: std::collections::BTreeSet<u32> = etat(&mut a)[0].1.liste.iter().map(|z| z.id).collect();
    // Au tick même de la migration, avant qu'ils ne soient loin du bord.
    let reste = migration::PERIODE - a.world().resource::<app::Tick>().0;
    app::avancer_de(&mut a, reste);
    let venus = depart - compteur(&a, NORD);
    assert!((50..=51).contains(&venus), "2 % de {depart} : {venus}");
    let z = etat(&mut a).remove(0).1;
    let nouveaux: Vec<_> = z.liste.iter().filter(|z| !avant.contains(&z.id)).collect();
    assert_eq!(nouveaux.len() as u32, venus);
    for x in nouveaux {
        assert!(x.local[1] > 470.0 && x.etat == Etat::Attire, "par le nord, vers le bruit : {x:?}");
    }
    verifier_invariants(&mut a);
    // Sans bruit, plus personne ne vient.
    let reste = compteur(&a, NORD);
    app::avancer_de(&mut a, 2 * migration::PERIODE);
    assert_eq!(compteur(&a, NORD), reste);
}

/// Dans l'autre sens, un zombie attiré hors des tiles actives rejoint le compteur de la tile où il
/// entre ; ceux qui errent font demi-tour.
#[test]
fn un_zombie_attire_sort_des_tiles_actives() {
    let mut a = app::app(monde_dense(vec![A], 60.0), 2, false);
    maintenir(&mut a, vec![A]);
    app::avancer_de(&mut a, 20);
    peuplees(&mut a);
    app::avancer_de(&mut a, 400);
    assert_eq!(compteur(&a, NORD), 42 * 60);
    gronder(&mut a, NORD, 3000.0, 700);
    assert!(compteur(&a, NORD) > 42 * 60, "personne n'est passé");
    verifier_invariants(&mut a);
}

/// Une tile rangée note ceux qui en partent dans son journal ; réactivée, elle n'a plus qu'eux en moins.
/// L'instantané garde le journal. Même hash d'état à 1 et 4 threads, tout le long.
#[test]
fn une_tile_rangee_se_vide_vers_le_bruit() {
    let cycle = |threads| {
        let mut a = app::app(monde_dense(vec![A, NORD], 20.0), threads, false);
        maintenir(&mut a, vec![A]);
        app::avancer_de(&mut a, 20);
        peuplees(&mut a);
        // Au nord, plus personne ne la demande : elle se range, puis se vide vers le bruit.
        gronder(&mut a, A, 400.0, DELAI_DESACTIVATION + 40);
        assert!(a.world().resource::<Rangees>().de(NORD).is_some(), "rangée");
        let ranges = compteur(&a, NORD);
        gronder(&mut a, A, 3000.0, 3 * migration::PERIODE);
        let reste = compteur(&a, NORD);
        let journal = a.world().resource::<Rangees>().journal(NORD);
        assert!(reste < ranges);
        assert_eq!((journal.arrivees, journal.departs), ([0; 4], [0, 0, ranges - reste, 0]), "par le bord sud");
        commun::instantane(&mut a);
        maintenir(&mut a, vec![NORD]);
        app::avancer_de(&mut a, 20 + 2 * DELAI_ACTIVATION);
        peuplees(&mut a);
        assert_eq!(compteur(&a, NORD), 0);
        assert_eq!(tous(&mut a), 2 * 42 * 20);
        verifier_invariants(&mut a);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(cycle(1), cycle(4));
}

#[test]
fn hash_avec_zombies_independant_des_threads() {
    let hash = |threads| {
        let mut a = app::app(monde_dense(vec![A, NORD], 20.0), threads, false);
        app::avancer_de(&mut a, 600);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(8));
}

/// Vraies tiles de Brest, si elles sont là : la ville et ses abords actifs (16 tiles),
/// peuplement et coût d'un tick.
#[test]
fn zombies_de_brest() {
    let sortie = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci/sortie");
    if !sortie.join("paquets").is_dir() {
        eprintln!("pas de tiles de Brest : essai sauté");
        return;
    }
    let d = dossier();
    std::fs::create_dir_all(d.join("departements")).unwrap();
    std::os::unix::fs::symlink(sortie.canonicalize().unwrap(), d.join("departements/D029")).unwrap();
    commun::ecrire_index(&d, commun::index_des_paquets(&sortie.join("paquets")));
    std::fs::write(d.join("COMPLET"), "").unwrap();
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let brest = (144..=147).flat_map(|ix| (6837..=6840).map(move |iy| TileId { ix, iy })).collect();
    let m = monde(Some(p.clone()), brest);
    let d = m.depart();
    let depart: u64 = p.national.tiles().iter().map(|t| d.zombies(t.tile, t.inhabitants) as u64).sum();
    let mut a = app::app(m, 8, false);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    peuplees(&mut a);
    let n = total(&mut a);
    let sans: u32 = etat(&mut a).iter().map(|(_, z)| z.sans_place).sum();
    // Tiles actives ou inertes : personne ne se perd. Les 9 tiles inertes gardent leur compteur.
    let inertes = a.world().resource::<Stocks>().total();
    assert_eq!(n as u64 + sans as u64 + inertes, depart);
    assert!(inertes > 0);
    eprintln!("Brest : {depart} zombies au départ, dont {inertes} sur les tiles inertes");
    let debut = std::time::Instant::now();
    app::avancer_de(&mut a, 200);
    let ms = debut.elapsed().as_secs_f64() * 1000.0 / 200.0;
    eprintln!("Brest, 16 tiles : {n} zombies placés, {sans} sans place, {ms:.2} ms par tick (profil de test)");
    assert!(n > 10_000);
    verifier_invariants(&mut a);
}
