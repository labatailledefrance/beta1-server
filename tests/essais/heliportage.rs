//! Héliportage (G-06) : deux hélicoptères vident un PHA de sa compagnie à pied, par rotations ; un groupe qui a son
//! véhicule à bord et un blessé y restent. Dans l'autre sens, l'un d'eux va prendre à terre deux groupes, et n'attend pas
//! sans fin celui qui ne vient pas. Même hash à 1 et 8 threads, et après une reprise. Parti d'un PHA en marche, un
//! hélicoptère y revient se poser.

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, PhaseVol};
use beta1_server::aeronefs::heliportage::Heliportage;
use beta1_server::aeronefs::pont::SurPont;
use beta1_server::aeronefs::{Aeronef, OrdreVol, Soute, Vol};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::{Cible, OrdreRecu};
use beta1_server::meteo::Horloge;
use beta1_server::navires::{Nage, Navire};
use beta1_server::sante::{Blessure, Sante};
use beta1_server::tiles::Donnees;
use beta1_server::unites::{ABord, Mobile, Ordre, OrdreJoueur, Unite};

/// Tile d'essai (terre, mer sur sa rangée sud) et, au sud, une tile hors des données : la mer.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Où déposer : dans les terres, au nord.
const ZONE: Pos = Pos { tile: T, local: [0.0, 200.0] };
/// Où va la compagnie, une fois à terre.
const BUT: Pos = Pos { tile: T, local: [200.0, 350.0] };
/// Hommes de la compagnie ; puis trois hommes et leur véhicule.
const COMPAGNIE: usize = 95;
const GROUPE: usize = 4;
/// Formation de la compagnie : les groupes ad hoc sont numérotés d'abord.
const FORMATION: u32 = 1;

/// Une compagnie à pied et un groupe motorisé à bord du PHA.
const A_BORD: &str = r#"
[[scenario.formations]]
formation = "compagnie-infanterie"
zone = "LAMB93"
x = 0.0
y = 0.0
a_bord = "pha"

[[scenario.groupes]]
zone = "LAMB93"
x = 0.0
y = 0.0
rayon_degage = 0.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "vt4"]
a_bord = "pha"
"#;

/// Deux groupes à pied, à terre.
const A_TERRE: &str = r#"
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
rayon_degage = 0.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "fusilier", "fusilier", "fusilier", "fusilier", "fusilier"]

[[scenario.groupes]]
zone = "LAMB93"
x = 146560.0
y = 6837600.0
rayon_degage = 0.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "fusilier", "fusilier", "fusilier", "fusilier", "fusilier"]
"#;

/// Un PHA à 700 m au sud de la tile, deux NH90 sur son pont, et ces `unites`.
fn catalogue(unites: &str) -> Catalogue {
    let debut = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6836, 6837] }]

[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "pha-mistral"
nom = "pha"
aviation = { "f-34" = 50000.0 }
"#;
    let helicos = r#"[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "nh90-caiman-tth"
pont = "pha"

[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "nh90-caiman-tth"
pont = "pha"
"#;
    commun::avec_scenario("essai-heliportage", &format!("{debut}{unites}\n{helicos}"))
}

fn monde(unites: &str, threads: usize) -> App {
    let m = Monde::new(catalogue(unites), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Hélicoptères, par numéro : (numéro, vol, ordre, passagers, héliportage en cours, navire sous eux).
type Helico = (u32, Vol, OrdreVol, usize, bool, Option<u32>);

fn helicos(a: &mut App) -> Vec<Helico> {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &OrdreVol, &Soute, &Heliportage, &SurPont)>();
    let mut v: Vec<Helico> = q
        .iter(a.world())
        .map(|(x, v, o, s, h, p)| (x.numero, *v, *o, s.nombre(), h.0.is_some(), p.0.map(|p| p.navire)))
        .collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Combien sont à bord de `n`.
fn a_bord(a: &mut App, n: u32) -> usize {
    a.world_mut().query::<&ABord>().iter(a.world()).filter(|b| b.vehicule == n).count()
}

/// Ceux qui sont à terre : numéro, position.
fn a_terre(a: &mut App) -> Vec<(u32, Pos)> {
    a.world_mut().query::<(&Unite, &Mobile)>().iter(a.world()).map(|(u, m)| (u.numero, m.pos)).collect()
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais en {max} ticks ; {:?}", helicos(a));
}

/// Lance l'héliportage des deux NH90, la compagnie devant ensuite aller à [`BUT`] ; rend le numéro du PHA.
fn lancer(a: &mut App) -> u32 {
    let h = helicos(a);
    let pha = h[0].5.expect("posé sur le pont");
    assert_eq!(h[1].5, Some(pha));
    assert_eq!(a_bord(a, pha), COMPAGNIE + GROUPE);
    let consigne = Consigne::Rejoindre { but: BUT };
    a.world_mut().write_message(OrdreRecu { origine: 0, cible: Cible::Formation(FORMATION), consigne });
    ordonner(a, vec![h[0].0, h[1].0], Consigne::Transborder { navire: pha, plage: ZONE });
    app::avancer_de(a, 2);
    pha
}

#[test]
fn la_compagnie_a_terre_par_rotations() {
    let mut a = monde(A_BORD, 1);
    // Un blessé garde son lit.
    let mut q = a.world_mut().query::<(&Unite, &mut Sante)>();
    let (_, mut s) = q.iter_mut(a.world_mut()).find(|(u, _)| u.numero == 20).unwrap();
    s.blessure = Blessure::Convalescence { fin: u64::MAX, amputee: false };
    let pha = lancer(&mut a);
    let t = a.world().resource::<Catalogue>();
    let t = t.aeronef(t.id_aeronef("nh90-caiman-tth").unwrap()).unwrap().clone();
    let chargement = app::ticks_de(t.heliportage.unwrap().chargement);
    // Le temps d'un embarquement, puis des groupes entiers.
    app::avancer_de(&mut a, chargement - secondes(5));
    assert!(helicos(&mut a).iter().all(|h| h.3 == 0 && h.4));
    app::avancer_de(&mut a, secondes(7));
    let pris: Vec<usize> = helicos(&mut a).iter().map(|h| h.3).collect();
    assert!(pris.iter().all(|&n| (9..=usize::from(t.places)).contains(&n)), "{pris:?}");
    assert_eq!(a_bord(&mut a, pha), COMPAGNIE + GROUPE - pris.iter().sum::<usize>());
    // Déposés près de la zone, ils suivent leur compagnie.
    jusqu_a(&mut a, secondes(180), "première dépose", |a| !a_terre(a).is_empty());
    let premiers = a_terre(&mut a);
    for (n, p) in &premiers {
        assert!(p.distance(ZONE) < 120.0, "{n} à {} m", p.distance(ZONE));
    }
    // Ceux d'un second hélicoptère, posé un instant plus tard, ne l'ont pas encore reçue.
    app::avancer_de(&mut a, 2);
    let mut q = a.world_mut().query_filtered::<(&Unite, &Ordre), With<Mobile>>();
    for (u, o) in q.iter(a.world()).filter(|(u, _)| premiers.iter().any(|(n, _)| *n == u.numero)) {
        assert!(matches!(o, Ordre::Rejoindre { but } if but.distance(BUT) < 250.0), "{} : {o:?}", u.numero);
    }
    // Jusqu'au dernier valide ; le groupe attend son véhicule, qui ne vole pas. Les hélicoptères restent sur le pont.
    jusqu_a(&mut a, secondes(1500), "héliportage fini", |a| helicos(a).iter().all(|h| !h.4));
    assert_eq!(a_terre(&mut a).len(), COMPAGNIE - 1);
    assert_eq!(a_bord(&mut a, pha), GROUPE + 1);
    for h in helicos(&mut a) {
        assert_eq!((h.1.phase, h.2, h.3, h.5), (PhaseVol::Pose, OrdreVol::Tenir, 0, Some(pha)));
    }
}

/// Le seul navire du monde : sa position, sa vitesse (m/s).
fn navire(a: &mut App) -> (Pos, f32) {
    let mut q = a.world_mut().query::<(&Navire, &Nage)>();
    q.iter(a.world()).map(|(_, n)| (n.pos, n.vitesse)).next().unwrap()
}

/// Il rattrape le navire, descend sur son spot en avançant avec lui, et s'y pose sans à-coup.
#[test]
fn il_apponte_sur_un_navire_en_marche() {
    let mut a = monde("", 1);
    let h = helicos(&mut a)[0];
    let pha = h.5.expect("posé sur le pont");
    ordonner(&mut a, vec![h.0], Consigne::Rejoindre { but: ZONE });
    ordonner(&mut a, vec![pha], Consigne::Rejoindre { but: Pos::new(139, 6836, 0.0, -200.0) });
    app::avancer_de(&mut a, secondes(120));
    assert_eq!(helicos(&mut a)[0].5, None, "il a quitté le pont");
    ordonner(&mut a, vec![h.0], Consigne::Embarquer { vehicule: pha });
    jusqu_a(&mut a, secondes(240), "en descente", |a| {
        let h = helicos(a)[0];
        h.1.phase == PhaseVol::Descente && h.5 == Some(pha)
    });
    // Vu du navire, il ne saute pas, jusqu'au contact compris.
    let vu_du_navire = |a: &mut App| navire(a).0.vector_to(helicos(a)[0].1.pos);
    let mut avant = vu_du_navire(&mut a);
    jusqu_a(&mut a, secondes(60), "posé", |a| {
        let ici = vu_du_navire(a);
        let saut = (ici[0] - avant[0]).hypot(ici[1] - avant[1]);
        assert!(saut < 0.5, "un saut de {saut} m");
        avant = ici;
        helicos(a)[0].1.phase == PhaseVol::Pose
    });
    assert!(navire(&mut a).1 > 5.0, "le navire est toujours en marche");
}

#[test]
fn un_autre_ordre_l_arrete() {
    let mut a = monde(A_BORD, 1);
    let pha = lancer(&mut a);
    let n: Vec<u32> = helicos(&mut a).iter().map(|h| h.0).collect();
    jusqu_a(&mut a, secondes(200), "en route", |a| helicos(a).iter().all(|h| h.3 > 0));
    ordonner(&mut a, vec![n[0]], Consigne::Embarquer { vehicule: pha });
    app::avancer_de(&mut a, 2);
    assert_eq!(helicos(&mut a).iter().map(|h| h.4).collect::<Vec<_>>(), [false, true]);
    // Chargé, il commence par la zone.
    ordonner(&mut a, vec![n[0]], Consigne::Transborder { navire: pha, plage: ZONE });
    app::avancer_de(&mut a, 2);
    assert_eq!(helicos(&mut a)[0].2, OrdreVol::Poser { but: ZONE });
}

#[test]
fn meme_hash_et_reprise() {
    let mut a = monde(A_BORD, 1);
    commun::hacher_a_chaque_tick(&mut a);
    let mut b = monde(A_BORD, 8);
    commun::hacher_a_chaque_tick(&mut b);
    lancer(&mut a);
    lancer(&mut b);
    commun::avancer_ensemble(&mut a, &mut b, secondes(100));
    // Repris en vol, passagers à bord.
    let mut m = Monde::new(catalogue(A_BORD), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(120));
    assert!(!a_terre(&mut a).is_empty());
    assert_ne!(commun::hash(&a), 0);
}

/// L'ordre Rembarquer donné à deux groupes et à un hélicoptère : il va les prendre là où ils se rassemblent, sans engin de
/// débarquement, et reste sur le pont quand plus personne n'attend.
#[test]
fn deux_groupes_rembarquent_par_les_airs() {
    let (mut a, mut b) = (monde(A_TERRE, 1), monde(A_TERRE, 1));
    let h = helicos(&mut a);
    let (helico, pha) = (h[0].0, h[0].5.expect("posé sur le pont"));
    let groupes: Vec<u32> = a_terre(&mut a).iter().map(|x| x.0).collect();
    assert_eq!(groupes.len(), 16);
    let zone = Pos { tile: T, local: [0.0, 60.0] };
    for x in [&mut a, &mut b] {
        let tous = groupes.iter().copied().chain([helico]).collect();
        ordonner(x, tous, Consigne::Rembarquer { navire: pha, plage: zone });
    }
    app::avancer_de(&mut a, 2);
    app::avancer_de(&mut b, 2);
    assert_eq!(helicos(&mut a).iter().map(|h| h.4).collect::<Vec<_>>(), [true, false]);
    commun::avancer_ensemble(&mut a, &mut b, secondes(90));
    jusqu_a(&mut a, secondes(600), "un groupe à bord", |a| a_bord(a, helico) >= 8);
    jusqu_a(&mut a, secondes(1500), "tous sur le navire", |a| a_bord(a, pha) == 16);
    // Plus personne n'attend : l'ordre est fini, l'hélicoptère sur le pont.
    jusqu_a(&mut a, secondes(90), "fini", |a| !helicos(a)[0].4);
    let h = helicos(&mut a)[0];
    assert_eq!((h.1.phase, h.2, h.3, h.5), (PhaseVol::Pose, OrdreVol::Tenir, 0, Some(pha)));
}

/// Un homme ne vient pas : passé quelques minutes, l'hélicoptère emmène les autres et revient pour lui ; seul à se faire
/// attendre, il tient sa position, et l'héliportage finit sans lui.
#[test]
fn celui_qui_ne_vient_pas_n_est_pas_attendu_sans_fin() {
    let un_groupe = &A_TERRE[..A_TERRE.rfind("[[scenario.groupes]]").unwrap()];
    let mut a = monde(un_groupe, 1);
    let h = helicos(&mut a);
    let (helico, pha) = (h[0].0, h[0].5.expect("posé sur le pont"));
    let groupe: Vec<u32> = a_terre(&mut a).iter().map(|x| x.0).collect();
    assert_eq!(groupe.len(), 8);
    let absent = *groupe.iter().max().unwrap();
    // Ramené sans cesse à 250 m de là : il n'arrivera jamais.
    let retenir = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
        let mut m = q.iter_mut(a.world_mut()).find(|x| x.0.numero == absent).expect("à terre").1;
        m.pos = Pos { tile: T, local: [250.0, 100.0] };
    };
    let zone = Pos { tile: T, local: [0.0, 60.0] };
    ordonner(
        &mut a,
        groupe.iter().copied().chain([helico]).collect(),
        Consigne::Rembarquer { navire: pha, plage: zone },
    );
    app::avancer_de(&mut a, 2);
    assert!(helicos(&mut a)[0].4);
    jusqu_a(&mut a, secondes(900), "les autres sur le navire", |a| {
        retenir(a);
        a_bord(a, pha) == 7
    });
    assert!(helicos(&mut a)[0].4, "il reste quelqu'un à prendre");
    jusqu_a(&mut a, secondes(900), "fini", |a| {
        retenir(a);
        !helicos(a)[0].4
    });
    let h = helicos(&mut a)[0];
    assert_eq!((h.1.phase, h.2, h.3, h.5), (PhaseVol::Pose, OrdreVol::Tenir, 0, Some(pha)));
    let mut q = a.world_mut().query::<(&Unite, &Ordre)>();
    let ordre = q.iter(a.world()).find(|x| x.0.numero == absent).map(|x| *x.1);
    assert_eq!(ordre, Some(Ordre::Tenir));
}
