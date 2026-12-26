//! Les humains face au feu (A-06, A-18, D-02) : réflexe de fuite, unités cernées, halte devant les
//! flammes, brûlures, fumée qui voile la vue et intoxique ; déterminisme et reprise. L'évacuation des bâtiments est dans `batiments.rs`.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::GroupeInitial;
use beta1_common::formation::NORD;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte, MeteoLocale};
use beta1_common::tile::sections::GRID;
use beta1_common::vue::Conditions;
use beta1_server::app::{self, secondes};
use beta1_server::batiments::FeuxBatiments;
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::incendies::fumee::Voiles;
use beta1_server::incendies::{Allumage, Incendies};
use beta1_server::meteo::{Horloge, Meteo};
use beta1_server::sante::{Blessure, Sante};
use beta1_server::tiles::terrain::case;
use beta1_server::tiles::{Donnees, Publication, TilesActives};
use beta1_server::unites::flammes::Flammes;
use beta1_server::unites::{Mobile, Ordre, OrdreJoueur, Unite};
use beta1_server::zombies::{Etat, Zombie, Zombies};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Numéros : trois fantassins (groupe 0), puis un VBCI (groupe 1).
const VBCI: u32 = 3;
/// Lande ligneuse : le combustible le plus rapide du mod `base`.
const LANDE: u8 = 6;
/// Première case de terre nue de la tile d'essai, et son abscisse (m).
const LISIERE: usize = 300;
const NU: f32 = 100.0;

/// Sec, vent d'ouest de 6 m/s : le feu court vers l'est.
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
/// Air saturé : ce qui brûle continue de brûler, sans rien gagner.
const MOITE: MeteoLocale = MeteoLocale { humidite: 100, ..MeteoLocale::CALME };

fn en(x: f32, y: f32) -> Pos {
    Pos { tile: T, local: [x, y] }
}

/// Les deux groupes à terre sur une tile de lande jusqu'à la case `lisiere`, sans zombie.
fn monde(lisiere: usize, meteo: MeteoLocale, threads: usize) -> App {
    monde_de(None, lisiere, meteo, threads)
}

/// De même, avec ce catalogue au lieu de celui de `base`.
fn monde_de(catalogue: Option<Catalogue>, lisiere: usize, meteo: MeteoLocale, threads: usize) -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_lisiere(t, LANDE, lisiere));
    let mut m = commun::monde(Some(Arc::new(Publication::ouvrir(&d, 1).unwrap())), vec![T]);
    if let Some(c) = catalogue {
        m.catalogue = c;
    }
    let genre = |id| m.catalogue.id_unite(id).unwrap();
    let groupe = |membres, x| GroupeInitial {
        position: en(x, 101.0),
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
    let s = m.scenario.as_mut().unwrap();
    s.groupes = groupes;
    s.densite_zombies = 0.0;
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 2);
    commun::meteo(&mut a, meteo);
    app::avancer_de(&mut a, 38);
    assert_eq!(unites(&mut a).len(), 4);
    a
}

fn unites(a: &mut App) -> Vec<(u32, Pos, Ordre)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, m, o)| (u.numero, m.pos, *o)).collect();
    v.sort_by_key(|x| x.0);
    v
}

fn numeros(a: &mut App) -> Vec<u32> {
    unites(a).iter().map(|x| x.0).collect()
}

fn placer(a: &mut App, places: &[(u32, Pos)]) {
    let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
    for (u, mut m) in q.iter_mut(a.world_mut()) {
        if let Some((_, p)) = places.iter().find(|x| x.0 == u.numero) {
            m.pos = *p;
        }
    }
}

fn blessures(a: &mut App) -> Vec<(u32, Blessure)> {
    let mut q = a.world_mut().query::<(&Unite, &Sante)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, s)| (u.numero, s.blessure)).collect();
    v.sort_by_key(|x| x.0);
    v
}

fn allumer(a: &mut App, cases: impl IntoIterator<Item = Pos>) {
    for pos in cases {
        a.world_mut().write_message(Allumage { pos });
    }
}

fn alertes(a: &App) -> Vec<u32> {
    commun::alertes(a).into_iter().filter(|x| x.1 == GenreAlerte::Incendie).map(|x| x.0).collect()
}

/// Dans la lande, à 40 m de la terre nue, un front de feu de 150 m arrive de l'ouest, à 20 m.
fn devant_le_front(threads: usize) -> App {
    let mut a = monde(LISIERE, SEC, threads);
    placer(&mut a, &[(0, en(60.0, 101.0)), (1, en(60.0, 105.0)), (2, en(60.0, 109.0)), (VBCI, en(60.0, 150.0))]);
    allumer(&mut a, (0..75).map(|k| en(41.0, 51.0 + 2.0 * k as f32)));
    a
}

#[test]
fn devant_le_feu_on_gagne_la_terre_nue() {
    let mut a = devant_le_front(2);
    app::avancer_de(&mut a, secondes(6));
    let buts: Vec<Pos> = unites(&mut a)
        .iter()
        .map(|x| match x.2 {
            Ordre::Rejoindre { but } => but,
            o => panic!("unité {} : {o:?}", x.0),
        })
        .collect();
    assert!(buts.iter().all(|b| b.local[0] >= NU), "{buts:?}");
    // Chacune sa place.
    assert!(buts[0].distance(buts[1]) >= 3.0 && buts[1].distance(buts[2]) >= 3.0, "{buts:?}");
    app::avancer_de(&mut a, secondes(144));
    let v = unites(&mut a);
    assert!(v.iter().all(|x| x.1.local[0] >= NU - 2.0), "{v:?}");
    assert!(blessures(&mut a).iter().all(|b| b.1 == Blessure::Aucune));
    assert_eq!(alertes(&a), Vec::<u32>::new());
    // Le feu connaît les bâtiments de la tile qui brûle.
    assert!(a.world().resource::<FeuxBatiments>().tiles.contains_key(&T));
}

#[test]
fn au_milieu_des_flammes_on_est_cerne() {
    let mut a = monde(GRID, MOITE, 2);
    placer(&mut a, &[(0, en(1.0, 101.0)), (1, en(4.0, 101.0)), (2, en(1.0, 104.0)), (VBCI, en(201.0, 101.0))]);
    let cercle = |r: f32| (0..90).map(move |k| (r, k as f32 * std::f32::consts::TAU / 90.0));
    allumer(&mut a, [12.0, 14.0].into_iter().flat_map(cercle).map(|(r, x)| en(1.0 + r * x.cos(), 101.0 + r * x.sin())));
    app::avancer_de(&mut a, secondes(7));
    let f = a.world().resource::<Flammes>().clone();
    assert_eq!(f.cernees.iter().copied().collect::<Vec<_>>(), [0, 1, 2]);
    assert!(f.prises.is_empty());
    // Elles tiennent, faute de mieux ; une alerte par groupe. Le VBCI est loin du feu.
    assert!(unites(&mut a).iter().all(|x| x.2 == Ordre::Tenir));
    assert_eq!(alertes(&a), [0]);
}

#[test]
fn dans_les_flammes_on_brule_puis_on_meurt() {
    let mut a = monde(GRID, MOITE, 2);
    let brasier = en(1.0, 101.0);
    // Le VBCI est dans le feu aussi : il protège ceux qu'il porte, et n'est pas une personne.
    let places = [(0, brasier), (1, en(-199.0, 101.0)), (2, en(-199.0, 105.0)), (VBCI, en(13.0, 101.0))];
    placer(&mut a, &places);
    allumer(&mut a, [brasier, en(13.0, 101.0)]);
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(a.world().resource::<Flammes>().prises.iter().copied().collect::<Vec<_>>(), [0]);
    let mut blesse = false;
    for _ in 0..240 {
        // Retenu dans le feu : il en serait sorti de lui-même.
        placer(&mut a, &places);
        app::avancer_de(&mut a, secondes(1));
        blesse |= blessures(&mut a).contains(&(0, Blessure::Aucune)) != numeros(&mut a).contains(&0);
    }
    assert!(blesse);
    assert_eq!(numeros(&mut a), [1, 2, VBCI]);
    assert!(blessures(&mut a).iter().all(|b| b.1 == Blessure::Aucune), "les autres n'ont rien");
    assert!(a.world().resource::<Flammes>().prises.is_empty());
}

#[test]
fn en_marche_on_s_arrete_devant_les_flammes() {
    let mut a = monde(LISIERE, MOITE, 2);
    placer(&mut a, &[(0, en(41.0, 101.0)), (1, en(-199.0, 101.0)), (2, en(-199.0, 105.0)), (VBCI, en(-199.0, 150.0))]);
    // Un mur de flammes de 200 m de long, d'est en ouest de x = 80 à x = 86.
    allumer(&mut a, (0..100).flat_map(|j| (0..3).map(move |i| en(81.0 + 2.0 * i as f32, 1.0 + 2.0 * j as f32))));
    let but = en(121.0, 101.0);
    let consigne = Consigne::Rejoindre { but };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![0], consigne });
    for _ in 0..90 {
        app::avancer_de(&mut a, secondes(1));
        let p = unites(&mut a)[0].1;
        assert!(!a.world().resource::<Incendies>().brule(p), "{p:?}");
    }
    let (_, p, ordre) = unites(&mut a)[0];
    assert!((60.0..80.0).contains(&p.local[0]), "{p:?}");
    assert!(matches!(ordre, Ordre::Rejoindre { but: b } if b.distance(but) < 5.0), "{ordre:?}");
    assert!(a.world().resource::<Flammes>().arretees.contains(&0));
    assert_eq!(alertes(&a), [0]);
    // Les flammes viennent à elle : elle s'en écarte.
    allumer(&mut a, (0..20).map(|j| en(p.local[0] + 2.0, 81.0 + 2.0 * j as f32)));
    app::avancer_de(&mut a, secondes(6));
    let ordre = unites(&mut a)[0].2;
    assert!(matches!(ordre, Ordre::Rejoindre { but: b } if b.local[0] < p.local[0]), "{ordre:?}");
}

/// Dans la maille qui brûle, hors des flammes et sans qu'elles viennent ; loin, au vent.
const FUMEE: Pos = Pos { tile: T, local: [241.0, 125.0] };
const AU_VENT: Pos = Pos { tile: T, local: [-375.0, 125.0] };

/// Quatre hectares de lande en feu, que rien n'étend : deux fantassins dans la fumée, un et le VBCI au vent.
fn sous_la_fumee(catalogue: Option<Catalogue>, threads: usize) -> App {
    let mut a = monde_de(catalogue, 325, MOITE, threads);
    let places = [(0, FUMEE), (1, FUMEE.offset([0.0, 4.0])), (2, AU_VENT), (VBCI, AU_VENT.offset([0.0, 40.0]))];
    placer(&mut a, &places);
    allumer(&mut a, (0..75 * 125).map(|k| en(1.0 + 2.0 * (k % 75) as f32, 1.0 + 2.0 * (k / 75) as f32)));
    app::avancer_de(&mut a, secondes(12));
    a
}

#[test]
fn dans_la_fumee_on_ne_voit_plus_et_on_s_intoxique() {
    let base = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/mods/base/sante/sante.toml")).unwrap();
    let sante = base.replace("risque_fumee = 0.012", "risque_fumee = 1.0");
    assert_ne!(base, sante);
    let scenario = "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\ntiles_actives = []\n";
    let c = commun::avec_objets("essai-fumee", scenario, &[("sante/sante.toml", &sante)]);
    let mut a = sous_la_fumee(Some(c), 2);
    let voiles = a.world().resource::<Voiles>();
    let vue = |p| voiles.conditions(Conditions::PLEIN_JOUR, p).distance(400.0, None);
    assert!(vue(FUMEE) < 60.0, "{} m dans la fumée", vue(FUMEE));
    assert!(vue(AU_VENT) > 300.0, "{} m au vent", vue(AU_VENT));
    let enfumees = |a: &App| -> Vec<u32> { a.world().resource::<Flammes>().enfumees.iter().copied().collect() };
    app::avancer_de(&mut a, secondes(12));
    assert_eq!(enfumees(&a), [0, 1]);
    // Une alerte par groupe.
    let alertes = |a: &App| commun::alertes(a).into_iter().filter(|x| x.1 == GenreAlerte::Fumee).count();
    assert_eq!(alertes(&a), 1);
    app::avancer_de(&mut a, secondes(120));
    let b = blessures(&mut a);
    assert!(b[..2].iter().any(|x| matches!(x.1, Blessure::Legere { .. })), "{b:?}");
    assert!(b[..2].iter().all(|x| !matches!(x.1, Blessure::Grave { .. })), "{b:?}");
    assert!(b[2..].iter().all(|x| x.1 == Blessure::Aucune), "{b:?}");
    // Tout a brûlé : plus de fumée, plus d'alerte.
    app::avancer_de(&mut a, secondes(120));
    assert!(a.world().resource::<Voiles>().est_vide() && enfumees(&a).is_empty() && alertes(&a) == 0);
}

#[test]
fn les_zombies_ne_voient_pas_dans_la_fumee() {
    let mut a = sous_la_fumee(None, 2);
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    // À 90 m au sud des uns et des autres, tournés vers eux.
    let groupes = [(10, FUMEE), (20, AU_VENT)];
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for (premier, p) in groupes {
        for k in 0..4 {
            let local = [p.local[0] + 4.0 * k as f32 - 6.0, p.local[1] - 90.0];
            z.occupation[case(local).unwrap()] += 1;
            z.liste.push(Zombie::new(premier + k, genre, local, std::f32::consts::FRAC_PI_2));
        }
    }
    let mut chassent = std::collections::BTreeSet::new();
    for _ in 0..secondes(2) {
        app::avancer_de(&mut a, 1);
        let z = a.world().get::<Zombies>(e).unwrap();
        chassent.extend(z.liste.iter().filter(|z| z.etat == Etat::Chasse).map(|z| z.id));
    }
    assert!(chassent.iter().any(|id| *id >= 20), "au clair, ils voient : {chassent:?}");
    assert!(chassent.iter().all(|id| *id >= 20), "dans la fumée, non : {chassent:?}");
}

#[test]
fn meme_hash_et_reprise() {
    verifier_hash_et_reprise(devant_le_front);
}

#[test]
fn meme_hash_et_reprise_dans_la_fumee() {
    verifier_hash_et_reprise(|threads| sous_la_fumee(None, threads));
}

fn verifier_hash_et_reprise(scene: impl Fn(usize) -> App) {
    let mut a = scene(1);
    let mut b = scene(8);
    for x in [&mut a, &mut b] {
        app::avancer_de(x, secondes(12));
    }
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    let mut m = commun::monde(a.world().resource::<Donnees>().0.clone(), vec![T]);
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 2, false);
    app::verifier(&mut c).unwrap();
    // La météo et l'heure ne sont pas de l'état : les mêmes, comme le serveur les relit au démarrage.
    c.world_mut().resource_mut::<Meteo>().prevision = a.world().resource::<Meteo>().prevision.clone();
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    // Jusqu'à la lecture des bâtiments de la tile (30 s), et au-delà.
    commun::avancer_ensemble(&mut a, &mut c, secondes(25));
}
