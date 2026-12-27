//! Combattre le feu (A-06, D-02) : lances des engins de pompiers, équipes au bout de leurs tuyaux, ordre
//! Éteindre ; bombardier d'eau et écopage ; déterminisme et reprise. L'eau elle-même est dans `incendies.rs` et
//! `batiments.rs`.

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use crate::commun;
use beta1_common::carte::{self, Tuile};
use beta1_common::catalogue::{AeronefInitial, GroupeInitial};
use beta1_common::formation::NORD;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, MeteoLocale, PhaseVol};
use beta1_common::tile;
use beta1_server::aeronefs::{Aeronef, Emport, OrdreVol, Vol};
use beta1_server::app::{self, secondes};
use beta1_server::incendies::{Allumage, Incendies};
use beta1_server::meteo::Meteo;
use beta1_server::tiles::Publication;
use beta1_server::unites::flammes::Flammes;
use beta1_server::unites::{Feu, Mobile, Ordre, OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// D'où part l'avion.
const DEPART: TileId = TileId { ix: 139, iy: 6837 };
/// Forêt fermée de feuillus : une case y brûle un quart d'heure au moins.
const FUTAIE: u8 = 1;
/// Air saturé : ce qui brûle continue de brûler, sans rien gagner.
const MOITE: MeteoLocale = MeteoLocale { humidite: 100, ..MeteoLocale::CALME };
/// Sec, vent d'ouest de 6 m/s.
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

const MILIEU: Pos = Pos { tile: T, local: [1.0, 1.0] };

fn en(x: f32, y: f32) -> Pos {
    Pos { tile: T, local: [x, y] }
}

/// Une tile de forêt, sans zombie, et une unité de ce type au milieu.
fn monde(genre: &str, meteo: MeteoLocale, threads: usize) -> App {
    monde_de(&[(genre, MILIEU)], meteo, threads)
}

/// Une tile de forêt, sans zombie, et ces unités, numérotées dans l'ordre.
fn monde_de(unites: &[(&str, Pos)], meteo: MeteoLocale, threads: usize) -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_foret(t, FUTAIE));
    let mut m = commun::monde(Some(Arc::new(Publication::ouvrir(&d, 1).unwrap())), vec![T]);
    let groupe = |&(genre, position): &(&str, Pos)| GroupeInitial {
        position,
        cap: NORD,
        membres: vec![m.catalogue.id_unite(genre).unwrap()],
        rayon_degage: 0.0,
        regiment: None,
        navire: None,
    };
    let groupes = unites.iter().map(groupe).collect();
    let s = m.scenario.as_mut().unwrap();
    s.densite_zombies = 0.0;
    s.groupes = groupes;
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 2);
    commun::meteo(&mut a, meteo);
    app::avancer_de(&mut a, 38);
    a
}

/// Un feu de `n` × `n` cases, dont le coin est en `p`.
fn allumer(a: &mut App, p: Pos, [nx, ny]: [u32; 2]) {
    let cases =
        (0..nx).flat_map(|i| (0..ny).map(move |j| Allumage { pos: p.offset([2.0 * i as f32, 2.0 * j as f32]) }));
    a.world_mut().write_message_batch(cases);
}

fn en_feu(a: &App) -> usize {
    a.world().resource::<Incendies>().nb_en_feu()
}

/// Place, ordre et litres d'eau de la première unité.
fn unite(a: &mut App) -> (Pos, Ordre, u64) {
    numero(a, 0)
}

/// De même, de l'unité `n`.
fn numero(a: &mut App, n: u32) -> (Pos, Ordre, u64) {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre, &Feu)>();
    let (_, m, o, f) = q.iter(a.world()).find(|x| x.0.numero == n).unwrap();
    (m.pos, *o, f.armes[0].restant().into())
}

fn ordonner(a: &mut App, consigne: Consigne) {
    ordonner_a(a, 0, consigne);
}

fn ordonner_a(a: &mut App, n: u32, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
}

#[test]
fn a_portee_la_lance_eteint_sans_ordre() {
    for engin in ["camion-citerne-feux-forets", "fourgon-pompe"] {
        let mut a = monde(engin, MOITE, 1);
        let (depart, _, plein) = unite(&mut a);
        allumer(&mut a, en(25.0, 1.0), [4, 4]);
        // Le feu prend, et la lance l'arrose aussitôt.
        app::avancer_de(&mut a, secondes(1));
        assert!((1..16).contains(&en_feu(&a)), "{engin} : {} cases en feu", en_feu(&a));
        app::avancer_de(&mut a, secondes(60));
        let (p, o, reste) = unite(&mut a);
        assert_eq!(en_feu(&a), 0, "{engin}");
        assert_eq!((p, o), (depart, Ordre::Tenir), "{engin} n'a pas bougé");
        // Des jets de vingt litres, et plus rien une fois le feu éteint.
        let verse = plein - reste;
        assert!(verse > 0 && verse.is_multiple_of(20) && verse < 400, "{engin} : {verse} L");
    }
}

#[test]
fn eteindre_va_d_un_foyer_a_l_autre_puis_tient() {
    let mut a = monde("camion-citerne-feux-forets", MOITE, 1);
    allumer(&mut a, en(201.0, 1.0), [3, 3]);
    allumer(&mut a, en(201.0, 121.0), [3, 3]);
    app::avancer_de(&mut a, secondes(1));
    ordonner(&mut a, Consigne::Eteindre { zone: en(201.0, 61.0) });
    app::avancer_de(&mut a, secondes(2));
    assert!(matches!(unite(&mut a).1, Ordre::Eteindre { but: Some(_), .. }));
    for _ in 0..240 {
        app::avancer_de(&mut a, secondes(1));
        // Jamais dans les flammes.
        let (p, o, _) = unite(&mut a);
        assert!(!a.world().resource::<Incendies>().proche(p, 5.0));
        if o == Ordre::Tenir {
            break;
        }
    }
    assert_eq!((en_feu(&a), unite(&mut a).1), (0, Ordre::Tenir));
}

#[test]
fn sans_eau_elle_attend_et_sans_lance_l_ordre_est_ignore() {
    let mut a = monde("camion-citerne-feux-forets", MOITE, 1);
    allumer(&mut a, en(201.0, 1.0), [3, 3]);
    let mut q = a.world_mut().query::<&mut Feu>();
    for mut f in q.iter_mut(a.world_mut()) {
        f.armes[0].munitions = Default::default();
    }
    let depart = unite(&mut a).0;
    let zone = en(201.0, 1.0);
    ordonner(&mut a, Consigne::Eteindre { zone });
    app::avancer_de(&mut a, secondes(20));
    assert_eq!(unite(&mut a), (depart, Ordre::Eteindre { zone, but: None }, 0));
    assert_eq!(en_feu(&a), 9);

    let mut a = monde("gbc-180", MOITE, 1);
    ordonner(&mut a, Consigne::Eteindre { zone });
    app::avancer_de(&mut a, secondes(2));
    let mut q = a.world_mut().query::<&Ordre>();
    assert_eq!(*q.single(a.world()).unwrap(), Ordre::Tenir);
}

/// Le feu est hors de portée de l'engin, pas de l'équipe ou de l'échelle qu'il alimente : son eau l'éteint.
#[test]
fn au_bout_de_ses_tuyaux_une_equipe_prend_l_eau_de_l_engin() {
    for (genre, x, feu) in [("sapeur-pompier", 65.0, 81.0), ("echelle-pompiers", 51.0, 97.0)] {
        let mut a = monde_de(&[("fourgon-pompe", MILIEU), (genre, en(x, 1.0))], MOITE, 1);
        let (engin, _, citerne) = numero(&mut a, 0);
        let (equipe, _, tuyaux) = numero(&mut a, 1);
        allumer(&mut a, en(feu, 1.0), [4, 4]);
        app::avancer_de(&mut a, secondes(120));
        assert_eq!(en_feu(&a), 0, "{genre}");
        let (p, o, reste) = numero(&mut a, 1);
        assert_eq!((p, o), (equipe, Ordre::Tenir), "{genre} n'a pas bougé");
        let (p, _, bu) = numero(&mut a, 0);
        assert_eq!(p, engin);
        // Rien ne se perd entre la citerne et le feu : l'équipe a versé plus que ne tiennent ses tuyaux.
        let verse = citerne + tuyaux - bu - reste;
        assert!(verse > 0 && verse < 800 && citerne > bu, "{genre} : {verse} L");
    }
}

#[test]
fn sans_engin_une_equipe_vide_ses_tuyaux() {
    let mut a = monde("sapeur-pompier", MOITE, 1);
    allumer(&mut a, en(17.0, 1.0), [8, 8]);
    app::avancer_de(&mut a, secondes(60));
    assert_eq!(unite(&mut a).2, 0);
    assert!(en_feu(&a) > 0);
}

/// Envoyée éteindre, une équipe ne va pas plus loin que ses tuyaux : elle fait ce qu'elle peut, puis attend son engin.
#[test]
fn une_equipe_ne_quitte_pas_son_engin() {
    let mut a = monde_de(&[("fourgon-pompe", MILIEU), ("sapeur-pompier", en(1.0, 21.0))], MOITE, 1);
    allumer(&mut a, en(81.0, 1.0), [3, 3]);
    allumer(&mut a, en(201.0, 1.0), [3, 3]);
    app::avancer_de(&mut a, secondes(1));
    let zone = en(141.0, 1.0);
    ordonner_a(&mut a, 1, Consigne::Eteindre { zone });
    for _ in 0..240 {
        app::avancer_de(&mut a, secondes(1));
        assert!(numero(&mut a, 1).0.distance(MILIEU) < 80.0);
    }
    assert_eq!(en_feu(&a), 9, "le plus loin brûle encore");
    let (p, o, _) = numero(&mut a, 1);
    assert_eq!(o, Ordre::Eteindre { zone, but: None });
    assert!(p.distance(MILIEU) < 25.0, "revenue près de l'engin : {p:?}");
    // L'engin avance : à eux deux, ils finissent.
    ordonner_a(&mut a, 0, Consigne::Eteindre { zone });
    app::avancer_de(&mut a, secondes(180));
    assert_eq!((en_feu(&a), numero(&mut a, 0).1, numero(&mut a, 1).1), (0, Ordre::Tenir, Ordre::Tenir));
}

#[test]
fn un_pompier_respire_dans_la_fumee() {
    let ici = en(241.0, 125.0);
    let mut a = monde_de(&[("sapeur-pompier", ici), ("fusilier", ici.offset([0.0, 4.0]))], MOITE, 1);
    allumer(&mut a, en(1.0, 1.0), [75, 125]);
    app::avancer_de(&mut a, secondes(22));
    assert_eq!(a.world().resource::<Flammes>().enfumees.iter().copied().collect::<Vec<_>>(), [1]);
}

/// Une équipe et son engin combattent un feu qui court : même état quel que soit le nombre de threads.
#[test]
fn equipes_deterministes() {
    let hash = |threads| {
        let unites = [
            ("fourgon-pompe", MILIEU),
            ("sapeur-pompier", en(5.0, 11.0)),
            ("sapeur-pompier", en(5.0, 13.0)),
            ("echelle-pompiers", en(1.0, 31.0)),
        ];
        let mut a = monde_de(&unites, SEC, threads);
        commun::hacher_a_chaque_tick(&mut a);
        allumer(&mut a, en(101.0, 1.0), [3, 3]);
        app::avancer_de(&mut a, secondes(1));
        for n in 0..4 {
            ordonner_a(&mut a, n, Consigne::Eteindre { zone: en(101.0, 1.0) });
        }
        app::avancer_de(&mut a, secondes(60));
        assert!(numero(&mut a, 0).2 < 3000, "l'engin donne son eau");
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(8));
}

/// Un feu qui court, une lance qui le combat : même état quel que soit le nombre de threads.
#[test]
fn lances_deterministes() {
    let hash = |threads| {
        let mut a = monde("camion-citerne-feux-forets", SEC, threads);
        commun::hacher_a_chaque_tick(&mut a);
        allumer(&mut a, en(101.0, 1.0), [3, 3]);
        app::avancer_de(&mut a, secondes(1));
        ordonner(&mut a, Consigne::Eteindre { zone: en(101.0, 1.0) });
        app::avancer_de(&mut a, secondes(60));
        assert!(unite(&mut a).2 < 4000, "elle arrose");
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(8));
}

/// La carte de fond d'une mer de 4 km de côté, à 2 km à l'est du feu.
fn mer(racine: &Path) {
    let (x, y) = carte::repere(T.ix + 4, T.iy, 2);
    let mut t = Tuile::vide();
    t.classe.fill(carte::MER);
    let octets = t.encode(|b| compress_to_vec(b, CompressionLevel::Fastest));
    let paquet = tile::encode_pack(&[(x, y, &octets)]);
    let d = racine.join("carte/n2");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(format!("{}_{}.p07", x.div_euclid(16), y.div_euclid(16))), paquet).unwrap();
}

fn publication() -> Arc<Publication> {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[DEPART, T]], |t| commun::tile_foret(t, FUTAIE));
    mer(&d);
    Arc::new(Publication::ouvrir(&d, 1).unwrap())
}

/// Un Canadair plein, en vol à 7 km à l'ouest du feu, cap à l'est, et l'ordre d'arroser un axe de 300 m
/// dont la première moitié brûle. Il est posé dans un monde sans données, où il ne lui faut ni piste ni
/// emplacement, et mis en vol ; le monde de l'essai en est la reprise, avec la publication.
fn canadair(publication: &Arc<Publication>, threads: usize) -> App {
    let mut m = commun::monde(None, vec![DEPART]);
    let genre = m.catalogue.id_aeronef("canadair-cl415").unwrap();
    let s = m.scenario.as_mut().unwrap();
    s.densite_zombies = 0.0;
    s.aeronefs = vec![AeronefInitial {
        genre,
        position: Pos { tile: DEPART, local: [0.0; 2] },
        cap: 0,
        carburant: 1.0,
        cargaison: Vec::new(),
        chargement: 0,
        pont: None,
        groupe: None,
    }];
    let mut sans_donnees = app::app(m, 1, false);
    // Sa tile entre en service, et il y paraît.
    app::avancer_de(&mut sans_donnees, secondes(1));
    let mut q = sans_donnees.world_mut().query::<&mut Vol>();
    let mut v = q.single_mut(sans_donnees.world_mut()).unwrap();
    (v.phase, v.hauteur, v.cap) = (PhaseVol::Croisiere, 500.0, 0.0);
    let mut a = reprendre(&mut sans_donnees, publication, threads);
    // L'état repris est posé.
    app::verifier(&mut a).unwrap();
    commun::meteo(&mut a, MOITE);
    allumer(&mut a, en(-151.0, 1.0), [86, 2]);
    let mut q = a.world_mut().query::<&Aeronef>();
    let unites = vec![q.single(a.world()).unwrap().numero];
    let consigne = Consigne::Frapper { de: en(-150.0, 2.0), a: en(150.0, 2.0) };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
    a
}

/// Le monde repris de l'instantané de `a`, avec cette publication.
fn reprendre(a: &mut App, publication: &Arc<Publication>, threads: usize) -> App {
    let mut m = commun::monde(Some(publication.clone()), vec![]);
    m.reprise = Some(commun::instantane(a));
    app::app(m, threads, false)
}

fn avion(a: &mut App) -> (Vol, Emport, OrdreVol) {
    let mut q = a.world_mut().query::<(&Vol, &Emport, &OrdreVol)>();
    let (v, e, o) = q.single(a.world()).unwrap();
    (*v, *e, *o)
}

/// Avance jusqu'à ce que `f` soit vrai, `max` secondes au plus.
fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, secondes(1));
    }
    panic!("{quoi} : jamais en {max} s ; {} cases en feu, {:?}", en_feu(a), avion(a));
}

#[test]
fn le_canadair_arrose_ecope_et_recommence() {
    let p = publication();
    let mut a = canadair(&p, 1);
    app::avancer_de(&mut a, secondes(3));
    assert_eq!((en_feu(&a), avion(&mut a).1.nombre), (172, 12));
    jusqu_a(&mut a, 300, "première passe", |a| avion(a).1.nombre == 0);
    app::avancer_de(&mut a, secondes(10));
    // Les largages se dispersent : il peut en rester un peu.
    assert!(en_feu(&a) < 40, "{} cases en feu", en_feu(&a));
    // L'axe n'est pas couvert : il va écoper en mer, au ras de l'eau, et revient.
    jusqu_a(&mut a, 900, "écopage", |a| avion(a).1.nombre == 12);
    let (v, _, o) = avion(&mut a);
    assert!(v.hauteur < 30.0 && en(0.0, 0.0).vector_to(v.pos)[0] > 1500.0, "{v:?}");
    assert!(matches!(o, OrdreVol::Frapper { .. }));
    allumer(&mut a, en(31.0, 1.0), [58, 2]);
    app::avancer_de(&mut a, secondes(3));
    assert!(en_feu(&a) >= 116);
    jusqu_a(&mut a, 900, "seconde passe", |a| avion(a).1.nombre == 0);
    app::avancer_de(&mut a, secondes(10));
    assert!(en_feu(&a) < 40, "{} cases en feu", en_feu(&a));
}

/// Repris pendant la recherche du plan d'eau, puis en route vers lui : même suite, à 1 et 8 threads.
#[test]
fn reprise_d_un_bombardier_d_eau() {
    let p = publication();
    let mut a = canadair(&p, 1);
    app::avancer_de(&mut a, secondes(2));
    for _ in 0..2 {
        let mut b = reprendre(&mut a, &p, 8);
        app::verifier(&mut b).unwrap();
        let prevision = a.world().resource::<Meteo>().prevision.clone();
        b.world_mut().resource_mut::<Meteo>().prevision = prevision;
        commun::avancer_ensemble(&mut a, &mut b, secondes(10));
        jusqu_a(&mut a, 300, "première passe", |a| avion(a).1.nombre == 0);
    }
}
