//! Pistes sommaires (B-07) : des tronçons bâtis bout à bout font une piste, où se pose un A400M, et lui seul ; elle
//! raccourcit sous un cratère, ou quand un tronçon disparaît, et ses avions la suivent quand elle change de nom ; refusée
//! sur un terrain en pente ; déterminisme et reprise.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::{Rang, RefPiste};
use beta1_common::protocol::{Consigne, ElementPose, Forme, Patrouille, PhaseVol, RefusChantier, ZonePose};
use beta1_server::aeronefs::avion::Avion;
use beta1_server::aeronefs::{OrdreVol, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::pistes::PistesSommaires;
use beta1_server::constructions::{Construction, PoseJugee};
use beta1_server::determinisme::StateHash;
use beta1_server::explosions::{Cratere, Crateres};
use beta1_server::meteo::{Horloge, Meteo};
use beta1_server::tiles::{Donnees, Publication};
use beta1_server::unites::OrdreJoueur;

/// Tiles des deux pistes, à 3 km l'une de l'autre : du seuil d'où il part, l'avion est plus près encore de son but.
const A: TileId = TileId { ix: 146, iy: 6837 };
const B: TileId = TileId { ix: 149, iy: 6837 };
/// Tile dont le nord est en pente.
const COTEAU: TileId = TileId { ix: 147, iy: 6838 };
/// Tronçons de chacune, de 60 m : de quoi poser un A400M.
const TRONCONS: u32 = 15;

/// Dans chaque tile, une piste d'est en ouest sur l'axe y = 0, et un emplacement de gros porteur au nord ; `avion` sur
/// celui de [`A`].
fn catalogue(avion: &str) -> Catalogue {
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [145, 150], y = [6836, 6838] }]
"#,
    );
    let poser = |genre: &str, x: f64, y: f64| {
        format!(
            "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\ntype = \"{genre}\"\ncap = 90.0\n"
        )
    };
    for ouest in [146_100.0, 149_100.0] {
        for k in 0..TRONCONS {
            s += &poser("piste-sommaire", ouest + 30.0 + 60.0 * f64::from(k), 6_837_500.0);
        }
        s += &poser("emplacement-avion-gros-porteur", ouest + 450.0, 6_837_580.0);
    }
    s += &format!("[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146550.0\ny = 6837582.0\ntype = \"{avion}\"\n");
    commun::avec_scenario("essai-pistes", &s)
}

fn monde(avion: &str, threads: usize) -> App {
    let d = commun::dossier();
    let toutes: Vec<TileId> = (145..=150).flat_map(|ix| (6836..=6838).map(move |iy| TileId { ix, iy })).collect();
    let tile = |t| if t == COTEAU { commun::tile_coteau(t) } else { commun::tile_fleuve(t, 0) };
    commun::publication_de(&d, &[&toutes], tile);
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let mut a = app::app(Monde::new(catalogue(avion), Some(p), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// L'avion : où il en est, ses pistes, son ordre.
fn avion(a: &mut App) -> (Vol, Avion, OrdreVol) {
    let (v, av, o) = a.world_mut().query::<(&Vol, &Avion, &OrdreVol)>().single(a.world()).unwrap();
    (*v, *av, *o)
}

/// Les pistes sommaires : ce qui les désigne, leur longueur.
fn pistes(a: &App) -> Vec<(RefPiste, f32)> {
    a.world().resource::<PistesSommaires>().pistes.iter().map(|x| (x.reference, x.piste.longueur.round())).collect()
}

/// Emplacements, d'ouest en est : leur numéro, où, et leur piste.
fn emplacements(a: &mut App) -> Vec<(u32, Pos, Option<RefPiste>)> {
    let genre = a.world().resource::<Catalogue>().id_construction("emplacement-avion-gros-porteur").unwrap();
    let mut q = a.world_mut().query::<&Construction>();
    let mut v: Vec<_> = q.iter(a.world()).filter(|c| c.genre == genre).map(|c| (c.numero, c.pos, c.piste)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Détruit le tronçon `k` de la piste de `tile`, d'ouest en est.
fn detruire(a: &mut App, tile: TileId, k: u32) {
    let ici = Pos { tile, local: [-370.0 + 60.0 * k as f32, 0.0] };
    let mut q = a.world_mut().query::<&mut Construction>();
    q.iter_mut(a.world_mut()).filter(|c| c.pos.distance(ici) < 1.0).for_each(|mut c| c.vie = 0.0);
    app::avancer_de(a, 25);
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Ordonne à l'avion de se poser sur la piste de [`B`] ; rend s'il l'accepte.
fn envoyer(a: &mut App) -> bool {
    let n = a.world_mut().query::<&beta1_server::aeronefs::Aeronef>().single(a.world()).unwrap().numero;
    ordonner(a, vec![n], Consigne::Rejoindre { but: Pos { tile: B, local: [50.0, 5.0] } });
    app::avancer_de(a, 60);
    let (v, av, o) = avion(a);
    let refuse = v.phase == PhaseVol::Pose && o == OrdreVol::Tenir;
    assert_eq!(refuse, av.destination.is_none(), "{av:?}, {o:?}");
    !refuse
}

fn jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("condition jamais remplie en {max} ticks");
}

#[test]
fn un_a400m_va_d_une_piste_sommaire_a_l_autre() {
    let mut a = monde("a400m", 2);
    let p = pistes(&a);
    assert_eq!(p.iter().map(|x| (x.0.tile, x.1)).collect::<Vec<_>>(), [(A, 900.0), (B, 900.0)]);
    let e = emplacements(&mut a);
    assert_eq!([e[0].2, e[1].2], [Some(p[0].0), Some(p[1].0)], "chaque emplacement, à sa piste");
    let (v, av, _) = avion(&mut a);
    assert_eq!((v.phase, av.emplacement, av.base_piste), (PhaseVol::Pose, Some(e[0].0), Some(p[0].0)));
    assert!(envoyer(&mut a));
    jusqu_a(&mut a, 30_000, |a| {
        let (v, av, _) = avion(a);
        v.phase == PhaseVol::Pose && av.emplacement == Some(e[1].0)
    });
    assert!(avion(&mut a).0.pos.distance(e[1].1) < 0.01);
}

#[test]
fn un_chasseur_n_en_veut_pas() {
    let mut a = monde("rafale-c", 2);
    assert!(!envoyer(&mut a));
}

#[test]
fn raccourcie_elle_ne_suffit_plus() {
    // Un tronçon de moins au milieu : deux pistes de 420 m.
    let mut a = monde("a400m", 2);
    detruire(&mut a, B, 7);
    assert_eq!(pistes(&a).iter().map(|x| x.1).collect::<Vec<_>>(), [900.0, 420.0, 420.0]);
    assert!(!envoyer(&mut a));
    // Un cratère au milieu : elle porte toujours son nom, mais on ne s'y pose plus.
    let mut a = monde("a400m", 2);
    let cratere = Cratere { pos: Pos { tile: B, local: [50.0, 0.0] }, rayon: 3.7, tick: 1, id: 1 };
    a.world_mut().resource_mut::<Crateres>().creuser(cratere);
    assert!(!envoyer(&mut a));
    assert_eq!(pistes(&a).len(), 2);
}

#[test]
fn l_avion_suit_sa_piste_qui_change_de_nom() {
    let mut a = monde("a400m", 2);
    let avant = pistes(&a)[0].0;
    let Rang::Sommaire(premier) = avant.rang else { panic!("{avant:?}") };
    detruire(&mut a, A, 0);
    let suite = RefPiste { rang: Rang::Sommaire(premier + 1), ..avant };
    assert!(pistes(&a).contains(&(suite, 840.0)), "{:?}", pistes(&a));
    assert_eq!(emplacements(&mut a)[0].2, Some(suite));
    let (_, av, _) = avion(&mut a);
    assert_eq!((av.base_piste, av.piste), (Some(suite), None));
    // Il en décolle encore.
    let n = a.world_mut().query::<&beta1_server::aeronefs::Aeronef>().single(a.world()).unwrap().numero;
    let centre = Pos { tile: TileId { ix: 148, iy: 6860 }, local: [0.0; 2] };
    ordonner(&mut a, vec![n], Consigne::Patrouiller(Patrouille { centre, rayon: 3000, axe: 0, forme: Forme::Cercle }));
    jusqu_a(&mut a, 12_000, |a| avion(a).0.phase == PhaseVol::Montee);
}

#[test]
fn pas_de_troncon_sur_un_terrain_en_pente() {
    let mut a = monde("a400m", 1);
    let construction = a.world().resource::<Catalogue>().id_construction("piste-sommaire").unwrap().0;
    // Du sud au nord : au pied du coteau, puis dans la pente.
    let element = |y| ElementPose { construction, pos: Pos { tile: COTEAU, local: [0.0, y] }, cap: 64, niveau: 0 };
    let elements = vec![element(-300.0), element(300.0)];
    let zone = ZonePose::de(&elements).unwrap();
    ordonner(&mut a, Vec::new(), Consigne::Construire { elements, zone, jeton: 4 });
    app::avancer_de(&mut a, 1);
    let messages = a.world().resource::<bevy::ecs::message::Messages<PoseJugee>>();
    let refus: Vec<_> = messages.get_cursor().read(messages).flat_map(|x| x.refus.clone()).collect();
    assert_eq!(refus, [(1, RefusChantier::Pente)]);
}

/// Sur une pente, la terre à mettre sous une construction allonge son chantier (CONSTRUCTIONS.md).
#[test]
fn le_remblai_allonge_le_chantier() {
    let mut a = monde("a400m", 1);
    let c = a.world().resource::<Catalogue>();
    let genre = c.id_construction("abri-modulaire").unwrap();
    let t = c.construction(genre).unwrap().clone();
    // Au pied du coteau, puis dans la pente de 5 %, l'axe dans le sens de la montée.
    let element =
        |y| ElementPose { construction: genre.0, pos: Pos { tile: COTEAU, local: [0.0, y] }, cap: 64, niveau: 0 };
    let elements = vec![element(-300.0), element(300.0)];
    let zone = ZonePose::de(&elements).unwrap();
    ordonner(&mut a, Vec::new(), Consigne::Construire { elements, zone, jeton: 5 });
    app::avancer_de(&mut a, 1);
    let mut q = a.world_mut().query::<&Construction>();
    let mut durees: Vec<(f32, u32)> =
        q.iter(a.world()).filter(|x| x.genre == genre).map(|x| (x.pos.local[1], x.duree)).collect();
    durees.sort_by(|a, b| a.0.total_cmp(&b.0));
    // La moitié de ce que le sol monte sous lui, sur toute son emprise.
    let terre = t.longueur * t.largeur * t.longueur * 0.05 / 2.0;
    let parts = |terre: f32| t.duree_sur(terre) * 20.0 * f32::from(t.batisseurs_min);
    let [(_, plat), (_, pente)] = durees[..] else { panic!("{durees:?}") };
    assert!((plat as f32 - parts(0.0)).abs() < 100.0, "{plat} pour {}", parts(0.0));
    assert!((pente as f32 / parts(terre) - 1.0).abs() < 0.01, "{pente} pour {}", parts(terre));
    assert!(pente > plat);
}

/// Même hash à 1 et 8 threads ; repris en vol, sa piste d'arrivée amputée de son premier tronçon, le monde continue à
/// l'identique.
#[test]
fn meme_hash_et_reprise() {
    let vol = |threads| {
        let mut a = monde("a400m", threads);
        assert!(envoyer(&mut a));
        detruire(&mut a, B, 0);
        a
    };
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let (a, mut b) = (vol(1), vol(8));
    assert_eq!(hash(&a), hash(&b));
    let mut m = Monde::new(catalogue("a400m"), b.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut b));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // La météo et l'heure ne sont pas de l'état : les mêmes, comme le serveur les relit au démarrage.
    c.world_mut().resource_mut::<Meteo>().prevision = b.world().resource::<Meteo>().prevision.clone();
    *c.world_mut().resource_mut::<Horloge>() = *b.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut b, &mut c, 200);
}
