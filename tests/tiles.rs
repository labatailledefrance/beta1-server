//! Tiles : publication, terrain, activation à tick fixé. Tiles fabriquées avec
//! les encodeurs de beta1-common ; plus un essai sur les vraies tiles de Brest,
//! quand elles sont là (`data/generated/essai-ci/sortie`).

mod commun;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::GRID;
use beta1_server::app;
use beta1_server::determinisme::StateHash;
use beta1_server::tiles::terrain::{P_BATI, P_EAU, P_PIETON, P_ZOMBIE};
use beta1_server::tiles::{DELAI_ACTIVATION, Publication, Terrain, TileActive, TilesActives};
use commun::{
    dossier, ecrire_index, index_des_paquets, marees_cote, monde, ouvrir, publication, publication_de, tile_cote,
    tile_essai,
};

const A: TileId = TileId { ix: 145, iy: 6838 };
const B: TileId = TileId { ix: 146, iy: 6838 };
const MER: TileId = TileId { ix: 10, iy: 6000 };

#[test]
fn index_de_la_publication() {
    let p = ouvrir(&[&[A], &[B]]);
    assert_eq!(p.id, "abcd");
    assert_eq!(p.departements, ["D029"]);
    assert_eq!((p.len(), p.nb_paquets()), (2, 2));
    assert!(p.contient(A) && p.contient(B) && !p.contient(MER));
    assert_eq!(p.lire(A).unwrap().unwrap(), tile_essai(A));
    assert!(p.lire(MER).unwrap().is_none());
}

#[test]
fn publication_incomplete_refusee() {
    let d = dossier();
    publication(&d, &[&[A]]);
    std::fs::remove_file(d.join("COMPLET")).unwrap();
    let e = Publication::ouvrir(&d, 1).unwrap_err();
    assert!(e.to_string().contains("COMPLET"), "{e}");
}

/// Outre-mer : les paquets rangent les tiles par ix dans leur zone ; le serveur
/// les retrouve à leur place, zone comprise.
#[test]
fn tiles_d_outre_mer_dans_leur_zone() {
    let guadeloupe = TileId::from_zone(1, 650, 1790).unwrap();
    let p = ouvrir(&[&[A], &[guadeloupe]]);
    assert!(p.contient(guadeloupe));
    assert!(!p.contient(TileId { ix: 650, iy: 1790 }), "pas en métropole");
    assert_eq!(p.national.rank(guadeloupe), Some(1));
    let t = beta1_server::tiles::charger(Some(&p), guadeloupe, None).unwrap();
    assert!(t.dans_les_donnees);
}

#[test]
fn tile_en_double_refusee() {
    let d = dossier();
    publication(&d, &[&[A], &[A, B]]);
    let e = Publication::ouvrir(&d, 2).unwrap_err();
    assert!(e.to_string().contains("déjà dans un autre paquet"), "{e}");
}

#[test]
fn terrain_decode() {
    let t = Terrain::decoder(A, &tile_essai(A), None, None, None).unwrap();
    assert!(t.dans_les_donnees);
    assert_eq!(t.habitants, 42);
    assert!((t.part_bati - 0.2).abs() < 1e-4);
    // Bâti à l'ouest : personne ne passe.
    assert_eq!(t.passage(50, 100), P_BATI);
    // Terre libre : tout le monde.
    assert_eq!(t.passage(300, 100), P_ZOMBIE | P_PIETON);
    // Rivière : eau, piétons et zombies passent (ralentis).
    assert_eq!(t.passage(300, 250), P_ZOMBIE | P_PIETON | P_EAU);
    // Mer : de l'eau, ni piéton ni zombie (G-02) ; sans marées, pas d'estran.
    assert_eq!((t.passage(200, 0), t.passage(300, 0)), (P_EAU, P_ZOMBIE | P_PIETON));
    assert!(t.estran.is_empty());
    // Le bâti, moins ses cases de mer (j = 0).
    assert_eq!(t.compter(P_BATI), 100 * GRID - 100);
}

#[test]
fn terrain_refuse_une_tile_corrompue_ou_deplacee() {
    let mut b = tile_essai(A);
    let n = b.len();
    b[n / 2] ^= 1;
    assert!(Terrain::decoder(A, &b, None, None, None).unwrap_err().contains("empreinte"));
    assert!(Terrain::decoder(B, &tile_essai(A), None, None, None).unwrap_err().contains("en-tête"));
}

fn actives(a: &App) -> Vec<TileId> {
    a.world().resource::<TilesActives>().0.keys().copied().collect()
}

#[test]
fn activation_a_tick_fixe() {
    let p = ouvrir(&[&[A, B]]);
    let mut a = app::app(monde(Some(p), vec![B, MER, A]), 2, false);
    // Demandées au tick 1, en service au tick 1 + DELAI.
    app::avancer_de(&mut a, DELAI_ACTIVATION);
    assert!(actives(&a).is_empty());
    app::avancer_de(&mut a, 1);
    // Triées par TileId (ix, puis iy).
    assert_eq!(actives(&a), [MER, A, B]);
    let mut q = a.world_mut().query::<&TileActive>();
    let mut vues: Vec<(TileId, bool, u64)> =
        q.iter(a.world()).map(|t| (t.id, t.terrain.dans_les_donnees, t.depuis)).collect();
    vues.sort_by_key(|v| v.0);
    let tick = DELAI_ACTIVATION + 1;
    assert_eq!(vues, [(MER, false, tick), (A, true, tick), (B, true, tick)]);
}

#[test]
fn hash_avec_tiles_independant_des_threads() {
    let p = ouvrir(&[&[A, B]]);
    let hash = |threads| {
        let mut a = app::app(monde(Some(p.clone()), vec![A, B]), threads, false);
        app::avancer_de(&mut a, 40);
        a.world().resource::<StateHash>().0
    };
    let sans = {
        let mut a = app::app(monde(None, vec![A, B]), 1, false);
        app::avancer_de(&mut a, 40);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(8));
    assert_ne!(hash(1), sans, "la publication entre dans le hash");
}

#[test]
fn tile_corrompue_arrete_le_serveur() {
    let d = dossier();
    publication(&d, &[&[A]]);
    let paquet = d.join("departements/D029/paquets/bloc_0.p07");
    let mut b = std::fs::read(&paquet).unwrap();
    let n = b.len();
    b[n - 40] ^= 0xFF;
    std::fs::write(&paquet, b).unwrap();
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let mut a = app::app(monde(Some(p), vec![A]), 1, false);
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    assert!(actives(&a).is_empty());
    assert!(matches!(a.should_exit(), Some(AppExit::Error(_))));
}

/// Vraies tiles de Brest (sortie de l'essai de la chaîne), si elles sont là.
#[test]
fn tiles_de_brest() {
    let sortie = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci/sortie");
    if !sortie.join("paquets").is_dir() {
        eprintln!("pas de tiles de Brest dans {} : essai sauté", sortie.display());
        return;
    }
    let d = dossier();
    std::fs::create_dir_all(d.join("departements")).unwrap();
    std::os::unix::fs::symlink(sortie.canonicalize().unwrap(), d.join("departements/D029")).unwrap();
    ecrire_index(&d, index_des_paquets(&sortie.join("paquets")));
    std::fs::write(d.join("COMPLET"), "").unwrap();
    let p = Publication::ouvrir(&d, 4).unwrap();
    assert_eq!(p.len(), 25);
    assert_eq!(p.national.tiles().iter().map(|t| u64::from(t.inhabitants)).sum::<u64>(), 83_422);
    let centre = TileId { ix: 146, iy: 6839 };
    let t = beta1_server::tiles::charger(Some(&p), centre, None).unwrap();
    let (bati, pieton, eau) = (t.compter(P_BATI), t.compter(P_PIETON), t.compter(P_EAU));
    eprintln!(
        "Brest ({}, {}) : bâti {bati}, piéton {pieton}, eau {eau}, part de bâti {:.2}",
        centre.ix, centre.iy, t.part_bati
    );
    assert!(bati > 1000 && pieton > 10_000, "bâti {bati}, piéton {pieton}");
}

#[test]
fn estran_et_maree() {
    use beta1_common::catalogue::SurchargeMaree;
    use beta1_server::meteo::Horloge;
    use beta1_server::tiles::{PERIODE_MAREE, hauteur_maree};
    let d = dossier();
    publication_de(&d, &[&[A, B]], tile_cote);
    marees_cote(&d, &[(A, 3000), (B, 1000)]);
    let mut p = Publication::ouvrir(&d, 1).unwrap();
    // Surcharge du mod : B prend les constantes de A.
    p.surcharger_marees(&[SurchargeMaree { id: "essai".into(), source: A, tiles: vec![B] }]);
    let m = p.marees.as_ref().unwrap();
    assert_eq!(m.constantes(B).unwrap().ondes, m.constantes(A).unwrap().ondes);
    let mut t = beta1_server::tiles::charger(Some(&p), A, None).unwrap();
    // La grève de -3 m à +4 m (j de 10 à 79), sauf le mur ; couverte jusqu'à la première marée.
    assert_eq!(t.estran.len(), 70 * GRID - 1);
    assert_eq!(t.couvertes, t.estran.len());
    assert_eq!(t.passage(200, 30), P_ZOMBIE | P_EAU);
    // Basse mer : la grève se découvre ; la mer reste de l'eau, le mur un mur.
    t.maree(-400);
    assert_eq!(
        (t.passage(200, 10), t.passage(200, 79), t.passage(200, 80)),
        (P_ZOMBIE | P_PIETON, P_ZOMBIE | P_PIETON, P_ZOMBIE | P_PIETON)
    );
    assert_eq!((t.passage(200, 5), t.passage(300, 40)), (P_EAU, P_BATI));
    // Un hélicoptère se pose au-dessus de la plus haute mer s'il y a la place à portée ; sinon, sur la grève.
    let poser = |j: usize| {
        let centre = Pos { tile: A, local: [-99.0, 2.0 * j as f32 - 499.0] };
        let p = beta1_server::aeronefs::zones::case_libre(&t, centre, &[], &[]).unwrap();
        ((p.local[1] + 499.0) / 2.0).round() as usize
    };
    assert_eq!((poser(60), poser(20)), (84, 20));
    // Mi-marée à 0 : les cases sous 0 (j de 10 à 39) sont couvertes.
    t.maree(0);
    assert_eq!((t.passage(200, 39), t.passage(200, 40)), (P_ZOMBIE | P_EAU, P_ZOMBIE | P_PIETON));
    // Altitude interpolée : -3 m au bord de la mer, sans relief en mer.
    assert_eq!(t.altitude([0.0, -480.0]), Some(-3.0));
    assert_eq!(t.altitude([0.0, -490.0]), None);

    // En jeu : mise en service avec la marée de la dernière minute, puis une fois par minute.
    let p = Arc::new(p);
    let mut a = app::app(monde(Some(p.clone()), vec![A]), 2, false);
    commun::maintenir(&mut a, vec![A]);
    let couvertes = |a: &mut App| {
        let mut q = a.world_mut().query::<&TileActive>();
        q.iter(a.world()).map(|t| t.terrain.couvertes).next().unwrap()
    };
    let attendu = |tick| {
        let h = hauteur_maree(Some(&p), &Horloge::default(), tick, A).unwrap();
        t.estran.partition_point(|c| c.altitude < h)
    };
    app::avancer_de(&mut a, DELAI_ACTIVATION + 1);
    assert_eq!(couvertes(&mut a), attendu(0));
    app::avancer_de(&mut a, PERIODE_MAREE * 10 - DELAI_ACTIVATION - 1);
    assert_eq!(couvertes(&mut a), attendu(PERIODE_MAREE * 10));
    assert_ne!(attendu(0), attendu(PERIODE_MAREE * 10), "la mer a bougé en 10 min");

    // Repris entre deux marées, l'estran n'attend pas la minute suivante pour se découvrir.
    app::avancer_de(&mut a, PERIODE_MAREE / 2);
    let mut m = monde(Some(p.clone()), vec![A]);
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 2, false);
    commun::maintenir(&mut b, vec![A]);
    app::avancer_de(&mut b, 1);
    assert_eq!(couvertes(&mut b), attendu(PERIODE_MAREE * 10));
    app::avancer_de(&mut a, 1);
    commun::avancer_ensemble(&mut a, &mut b, PERIODE_MAREE);
    assert_eq!((couvertes(&mut a), couvertes(&mut b)), (attendu(PERIODE_MAREE * 11), attendu(PERIODE_MAREE * 11)));
}
