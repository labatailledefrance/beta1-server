//! Trains (D-03) : d'une gare à l'autre avec quelqu'un pour conduire, du courant et des voies entières ; on y monte
//! en gare, on en descend aussi en pleine voie ; ils portent les stocks ; une bombe coupe la voie, que seul le
//! régiment de chemin de fer répare ; déterminisme et reprise.

use bevy::prelude::*;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use crate::commun;
use crate::commun::joueur::{Joueur, en_ligne};
use beta1_common::catalogue::IMMOBILISE;
use beta1_common::communes::{Centrale, Commune, Communes};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    Assise, Consigne, ElementPose, EtatFret, EtatTrain, GenreAlerte, Liaison, Port, ZonePose,
};
use beta1_common::rails::{NatureVoie, Niveau, Rails, Voie, point};
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::Construction;
use beta1_server::explosions::{Crateres, Tir};
use beta1_server::lieux::Lieux;
use beta1_server::logistique::Depot;
use beta1_server::meteo::Horloge;
use beta1_server::rails::VoiesCoupees;
use beta1_server::routes::vue::{PERIODE_VUE, VueCoupures};
use beta1_server::tiles::Donnees;
use beta1_server::trains::fret::{Wagons, wagons_vus};
use beta1_server::trains::{Avarie, OrdreTrain, Roulage, Train};
use beta1_server::unites::{ABord, Mobile, OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// La gare, dans la tile d'essai, et sa voie qui passe à 20 m ; une autre à cinq kilomètres, tenue d'office.
const GARE: Pos = Pos { tile: T, local: [0.0, 120.0] };
const LIBRE: Pos = Pos { tile: TileId { ix: 151, iy: 6837 }, local: [0.0, 120.0] };
/// La commune de la gare, sans centrale, et celle de l'autre, dont la centrale est à l'arrêt.
const OUEST: u32 = 29_155;
const EST: u32 = 29_019;

const OBJETS: [(&str, &str); 6] = [
    ("locales/fr/essai-trains.ftl", "lieu-gare-libre = Gare libre\n"),
    (
        "lieux/gare.toml",
        "[lieu]\ncategorie = \"gares\"\nrayon = 300.0\ngarnison = 10\n\
         [lieu.escale]\nportee = 300.0\ndebit = 360.0\npassages = 60.0\n",
    ),
    (
        "lieux/gare-libre.toml",
        "[lieu]\ncategorie = \"gares\"\nnoms = [\"gare libre\"]\nrayon = 300.0\ngarnison = 1\n\
         [lieu.escale]\nportee = 300.0\ndebit = 360.0\npassages = 60.0\n",
    ),
    // Quarante mètres, deux tonnes de fret, trois personnes et un véhicule ; un dans chaque gare.
    (
        "trains/train-de-fret.toml",
        "[train]\nvitesse = 300.0\nacceleration = 3.0\npassagers = 3\nvehicules = 1\ncharge = 2000.0\n\
         portee_bruit = 100.0\npart_des_gares = 1.0\nseuils = [15.0, 40.0]\n\
         [[train.voitures]]\nmodele = \"locomotive-electrique\"\nlongueur = 20.0\n\
         [[train.voitures]]\nmodele = \"wagon-plat\"\nlongueur = 20.0\n",
    ),
    (
        "trains/train-de-passagers.toml",
        "[train]\nvitesse = 100.0\nacceleration = 0.5\npassagers = 100\nvehicules = 0\ncharge = 0.0\n\
         portee_bruit = 100.0\npart_des_gares = 0.0\nseuils = [15.0, 40.0]\n\
         [[train.voitures]]\nmodele = \"rame-electrique\"\nlongueur = 26.5\n",
    ),
    (
        "constructions/reparation-voie.toml",
        "[construction]\ncategorie = \"franchissement\"\nlongueur = 10.0\nlargeur = 10.0\nhauteur = 0.5\n\
         cout = { \"acier\" = 10.0 }\nbatisseurs = [\"ouvrier\", \"sapeur\"]\nregiments = [\"rg-5\"]\n\
         batisseurs_min = 2\nduree = 0.2\nfranchissable = true\nremise = \"voie\"\n\
         [construction.solidite]\npoints = 20000.0\nseuils = [30.0, 100.0]\n",
    ),
];

/// La garnison de la gare et son dépôt d'acier ; trois fusiliers ; quatre sapeurs du régiment de chemin de fer.
fn catalogue() -> Catalogue {
    let groupe = |y: f32, membres: &[&str], suite: &str| {
        format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146500.0\ny = {:.1}\nmembres = {membres:?}\n{suite}",
            6_837_500.0 + y
        )
    };
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837620.0
rayon = 30.0
stocks = {{ "acier" = 5000.0 }}
{}{}{}"#,
        groupe(130.0, &["sapeur"; 10], ""),
        groupe(200.0, &["fusilier"; 3], ""),
        groupe(260.0, &["sapeur"; 4], "regiment = \"rg-5\"\n"),
    );
    commun::avec_objets("essai-trains", &scenario, &OBJETS)
}

/// Une voie droite d'ouest en est, de 2 km avant la première gare à 1 km après la seconde.
fn rails() -> Rails {
    let en = |x: f32| point(Pos { tile: T, local: [0.0, 100.0] }.offset([x, 0.0])).unwrap();
    let voie = |de: u32| Voie {
        de,
        a: de + 1,
        nature: NatureVoie::Principale,
        voies: 1,
        niveau: Niveau::Sol,
        points: vec![],
        altitudes: vec![],
    };
    Rails::new([-2000.0, 1000.0, 3000.0, 6000.0].map(en).to_vec(), (0..3).map(voie).collect()).unwrap()
}

/// Le monde ; `centrale` : la seconde gare est dans une région dont la centrale est à l'arrêt.
pub fn monde(centrale: bool, threads: usize) -> App {
    let mut a = app::app(depart(centrale), threads, false);
    commun::sans_garnison(&mut a, "gare-libre");
    app::avancer_de(&mut a, secondes(5));
    a
}

/// Le même, avant son premier tick.
fn depart(centrale: bool) -> Monde {
    let publication = commun::ouvrir(&[&[T]]);
    commun::ecrire_les_lieux(&publication.racine, &[("gares", "Gare d'essai", GARE), ("gares", "Gare libre", LIBRE)]);
    let commune = |code: u32, mairie: Pos, centrale: Option<u32>| Commune {
        code,
        nom: format!("Commune {code}"),
        mairie: Some(mairie),
        centrale,
        usine: None,
        voisines: Vec::new(),
    };
    let communes = Communes::new(
        vec![Centrale { categorie: commun::indice("barrages"), pos: LIBRE, nom: "Barrage".into() }],
        vec![],
        vec![commune(EST, LIBRE, centrale.then_some(0)), commune(OUEST, GARE, None)],
    );
    commun::ecrire_communes(&publication.racine, &communes.unwrap());
    let b = rails().encode(|x| compress_to_vec(x, CompressionLevel::Fastest));
    std::fs::write(publication.racine.join("rails.bin"), b).unwrap();
    Monde::new(catalogue(), Some(publication), "officiel").unwrap()
}

/// Le train de la première gare : son numéro, ce qu'il fait et son ordre.
fn train(a: &mut App) -> (u32, Roulage, OrdreTrain) {
    let mut q = a.world_mut().query::<(&Train, &Roulage, &OrdreTrain)>();
    let (n, r, o) = q.iter(a.world()).min_by_key(|(n, ..)| n.numero).unwrap();
    (n.numero, r.clone(), *o)
}

/// Numéros des unités de ce type, croissants.
fn du_type(a: &mut App, id: &str) -> Vec<u32> {
    let genre = a.world().resource::<Catalogue>().id_unite(id).unwrap();
    let mut q = a.world_mut().query::<&Unite>();
    let mut v: Vec<u32> = q.iter(a.world()).filter(|u| u.genre == genre).map(|u| u.numero).collect();
    v.sort_unstable();
    v
}

/// Ce qui est à bord de `porteur`.
fn a_bord(a: &mut App, porteur: u32) -> usize {
    a.world_mut().query::<&ABord>().iter(a.world()).filter(|b| b.vehicule == porteur).count()
}

/// Où sont ces unités, au sol.
fn au_sol(a: &mut App, unites: &[u32]) -> Vec<Pos> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).filter(|(u, _)| unites.contains(&u.numero)).map(|(_, m)| m.pos).collect()
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Avance de seconde en seconde jusqu'à `f`, dix minutes au plus.
fn jusqu_a(a: &mut App, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..600 {
        if f(a) {
            return;
        }
        app::avancer_de(a, secondes(1));
    }
    panic!("{quoi} : jamais ; {:?}", train(a));
}

/// Les trois fusiliers montent dans le train ; rend son numéro.
fn embarquer(a: &mut App) -> u32 {
    let (n, fusiliers) = (train(a).0, du_type(a, "fusilier"));
    ordonner(a, fusiliers, Consigne::Embarquer { vehicule: n });
    jusqu_a(a, "à bord", |a| a_bord(a, n) == 3);
    n
}

/// Lâche une bombe à `x` m de la gare, sur la voie.
fn bombarder(a: &mut App, x: f32) -> Pos {
    let pos = Pos { tile: T, local: [x, 100.0] };
    let bombe = a.world().resource::<Catalogue>().id_bombe("aasm-hammer").unwrap();
    let tick = a.world().resource::<Tick>().0 + 1;
    a.world_mut().write_message(Tir { pos, bombe, tick, id: 7 });
    app::avancer_de(a, 3);
    pos
}

fn alerte(a: &mut App) -> bool {
    let n = train(a).0;
    app::avancer_de(a, secondes(1));
    commun::alertes(a).contains(&(n, GenreAlerte::TrainArrete))
}

/// Un train attend son conducteur, roule jusqu'à l'autre gare sans la dépasser, en revient dans l'autre sens, et
/// laisse son monde en gare.
#[test]
fn d_une_gare_a_l_autre() {
    let mut a = monde(false, 1);
    let (n, depart, _) = train(&mut a);
    assert!(depart.milieu.distance(Pos { tile: T, local: [0.0, 100.0] }) < 1.0, "{depart:?}");
    assert_eq!((depart.etat, a.world_mut().query::<&Train>().iter(a.world()).count()), (EtatTrain::Arrete, 2));
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    assert!(alerte(&mut a));
    let (_, r, ordre) = train(&mut a);
    assert_eq!((r.etat, r.gare), (EtatTrain::SansConducteur, depart.gare));
    assert!(matches!(ordre, OrdreTrain::Rejoindre { gare } if Some(gare) != depart.gare));
    ordonner(&mut a, vec![n], Consigne::Tenir);
    embarquer(&mut a);
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    app::avancer_de(&mut a, secondes(10));
    let (_, r, _) = train(&mut a);
    assert_eq!((r.etat, r.gare), (EtatTrain::EnRoute, None));
    assert!(r.vitesse > 20.0 && r.vitesse < 31.0, "{} m/s après dix secondes", r.vitesse);
    assert!(!alerte(&mut a));
    let mut plus_loin = 0.0f32;
    jusqu_a(&mut a, "arrivé", |a| {
        let (_, r, o) = train(a);
        plus_loin = plus_loin.max(depart.milieu.vector_to(r.milieu)[0]);
        o == OrdreTrain::Tenir && r.gare.is_some()
    });
    assert!((plus_loin - 5000.0).abs() < 1.0, "arrêté à {plus_loin} m, sans dépasser");
    // Retour, la locomotive derrière : elle n'a pas tourné.
    let reseau = |a: &App| a.world().resource::<beta1_server::rails::Reseau>().clone();
    let t = a.world().resource::<Catalogue>().trains()[0].clone();
    let loco = |a: &mut App| {
        let v = train(a).1.attaches(&reseau(a), &t);
        assert!(v.len() == 3 && v.iter().all(|x| x.assise == Assise::Sol));
        v[0].pos.vector_to(v[2].pos)[0]
    };
    let avant = loco(&mut a);
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: GARE });
    jusqu_a(&mut a, "revenu", |a| train(a).1.gare == depart.gare);
    assert!((loco(&mut a) - avant).abs() < 1.0 && avant.abs() > 39.0);
    assert!(train(&mut a).1.milieu.distance(depart.milieu) < 1.0);
    ordonner(&mut a, vec![n], Consigne::Debarquer);
    jusqu_a(&mut a, "tous en gare", |a| a_bord(a, n) == 0 && train(a).2 == OrdreTrain::Tenir);
    let fusiliers = du_type(&mut a, "fusilier");
    assert!(au_sol(&mut a, &fusiliers).iter().all(|p| p.distance(GARE) < 100.0));
}

/// Ce qu'un joueur voit d'un train : ses attelages, à quai puis en route, sa destination et ceux qu'il emporte.
#[test]
fn un_joueur_voit_les_trains() {
    let (mut a, mut j) = en_ligne(depart(false), GARE);
    commun::sans_garnison(&mut a, "gare-libre");
    let n = embarquer(&mut a);
    let vu = |j: &Joueur| j.trains.iter().find(|t| t.numero == n).cloned().unwrap();
    j.etat(&mut a);
    let quai = vu(&j);
    assert_eq!(
        (quai.etat, quai.attaches.len(), quai.unites, quai.vers, quai.perte),
        (EtatTrain::Arrete, 3, 3, None, 0)
    );
    assert!(quai.a_quai.is_some() && quai.pos().distance(train(&mut a).1.milieu) < 0.1);
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    app::avancer_de(&mut a, secondes(10));
    j.etat(&mut a);
    let (_, r, _) = train(&mut a);
    let route = vu(&j);
    assert_eq!((route.etat, route.vitesse, route.a_quai), (EtatTrain::EnRoute, r.vitesse.round() as u8, None));
    assert!(route.vers.is_some() && route.vers != quai.a_quai && route.pos().distance(r.milieu) < 0.1, "{route:?}");
}

/// En pleine voie, ceux qui sont à pied descendent à côté du train ; une gare hors de portée du point visé n'est pas
/// une destination.
#[test]
fn descendre_en_pleine_voie() {
    let mut a = monde(false, 1);
    let n = embarquer(&mut a);
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: GARE.offset([1000.0, 0.0]) });
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(train(&mut a).2, OrdreTrain::Tenir, "pas de gare par là");
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    app::avancer_de(&mut a, secondes(8));
    ordonner(&mut a, vec![n], Consigne::Debarquer);
    jusqu_a(&mut a, "descendus", |a| a_bord(a, n) == 0);
    let (_, r, ordre) = train(&mut a);
    let milieu = r.milieu;
    assert!(r.gare.is_none() && r.vitesse == 0.0 && milieu.distance(GARE) > 50.0, "{r:?}");
    let fusiliers = du_type(&mut a, "fusilier");
    assert!(au_sol(&mut a, &fusiliers).iter().all(|p| p.distance(milieu) < 60.0), "{ordre:?}");
}

/// Une bombe coupe la voie : le train attend, et le dit ; les sapeurs du régiment de chemin de fer la réparent, pas
/// les autres, et il part.
#[test]
fn une_voie_coupee_se_repare() {
    let mut a = monde(false, 1);
    let n = embarquer(&mut a);
    let ou = bombarder(&mut a, 200.0);
    let coupures: Vec<_> = a.world().resource::<VoiesCoupees>().iter().map(|c| c.pos).collect();
    assert!(coupures.len() == 1 && coupures[0].distance(ou) < 1.0, "{coupures:?}");
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    assert!(alerte(&mut a));
    assert_eq!(train(&mut a).1.etat, EtatTrain::VoieCoupee);
    let voies = |a: &App| -> usize { a.world().resource::<VueCoupures>().0.values().map(|(_, t)| t.voies.len()).sum() };
    app::avancer_de(&mut a, PERIODE_VUE);
    assert_eq!(voies(&a), 1, "les clients la voient");

    let construction = a.world().resource::<Catalogue>().id_construction("reparation-voie").unwrap().0;
    let elements = vec![ElementPose { construction, pos: ou, cap: 0, niveau: 0 }];
    let zone = ZonePose::de(&elements).unwrap();
    let sapeurs = du_type(&mut a, "sapeur");
    let (gardes, chemin_de_fer) = sapeurs.split_at(10);
    ordonner(&mut a, gardes[..2].to_vec(), Consigne::Construire { elements, zone, jeton: 4 });
    app::avancer_de(&mut a, secondes(60));
    assert_eq!(a.world_mut().query::<&Construction>().iter(a.world()).count(), 1, "posée");
    assert_eq!(a.world().resource::<VoiesCoupees>().iter().count(), 1, "les autres ne savent pas la bâtir");
    ordonner(&mut a, chemin_de_fer.to_vec(), Consigne::Batir { zone: ou });
    jusqu_a(&mut a, "réparée", |a| a.world().resource::<VoiesCoupees>().iter().count() == 0);
    assert!(a.world().resource::<Crateres>().is_empty(), "le cratère est comblé avec");
    jusqu_a(&mut a, "arrivé", |a| train(a).1.milieu.distance(LIBRE) < 50.0);
    app::avancer_de(&mut a, PERIODE_VUE);
    assert_eq!(voies(&a), 0);
}

/// La voie est coupée devant un train lancé : il freine, s'arrête avant, le dit, et repart quand elle est entière.
#[test]
fn une_voie_coupee_devant_lui_l_arrete() {
    let mut a = monde(false, 1);
    let n = embarquer(&mut a);
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    app::avancer_de(&mut a, secondes(8));
    let ou = bombarder(&mut a, 450.0);
    let (_, r, _) = train(&mut a);
    assert!(r.vitesse > 15.0 && r.milieu.distance(ou) > 300.0, "lancé, et la coupure est loin devant : {r:?}");
    jusqu_a(&mut a, "arrêté", |a| train(a).1.etat == EtatTrain::VoieCoupee);
    let (_, r, ordre) = train(&mut a);
    let reste = r.milieu.vector_to(ou)[0];
    assert!(r.vitesse == 0.0 && r.gare.is_none() && reste > 20.0, "à {reste} m de la coupure : {r:?}");
    assert!(matches!(ordre, OrdreTrain::Rejoindre { .. }), "il garde son ordre");
    assert!(alerte(&mut a) && a_bord(&mut a, n) == 3);

    a.insert_resource(VoiesCoupees::default());
    jusqu_a(&mut a, "arrivé", |a| train(a).1.milieu.distance(LIBRE) < 50.0);
}

/// Une région sans courant arrête le train avant d'y entrer.
#[test]
fn sans_courant_il_attend() {
    let mut a = monde(true, 1);
    let n = embarquer(&mut a);
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    assert!(alerte(&mut a));
    let (_, r, _) = train(&mut a);
    assert_eq!((r.etat, r.vitesse), (EtatTrain::SansCourant, 0.0));
}

/// Le train charge à la gare, la même part de tout au débit de ses quais, et laisse le fret à l'autre.
#[test]
fn les_stocks_vont_d_une_gare_a_l_autre() {
    let mut a = monde(false, 1);
    let n = embarquer(&mut a);
    let acier = a.world().resource::<Catalogue>().id_ressource("acier").unwrap();
    let port = |p: Pos| {
        let lieux = a.world().resource::<Lieux>();
        let (k, _) = lieux.de("gares").find(|x| x.1.distance(p) < 1.0).unwrap();
        lieux.rang(k).map(|(categorie, rang)| Port { categorie, rang })
    };
    let (de, vers) = (port(GARE), port(LIBRE));
    ordonner(&mut a, vec![n], Consigne::Fret(Liaison { de, vers, ressources: vec![], navette: false }));
    let vue = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Train, &Wagons)>();
        q.iter(a.world()).find(|(t, _)| t.numero == n).and_then(|(t, w)| wagons_vus(t, w))
    };
    jusqu_a(&mut a, "servi", |a| vue(a).is_some_and(|v| !v.lots.is_empty()));
    let v = vue(&mut a).unwrap();
    assert_eq!((v.numero, v.lots, v.carburant), (n, vec![(acier.0, 1000.0)], None), "dix secondes de manutention");
    jusqu_a(&mut a, "plein", |a| vue(a).is_some_and(|v| v.lots == [(acier.0, 2000.0)]));
    jusqu_a(&mut a, "en route", |a| train(a).1.etat == EtatTrain::EnRoute);
    let l = vue(&mut a).unwrap().liaison.unwrap();
    assert_eq!((l.decharge, l.etat), (true, EtatFret::EnRoute));
    jusqu_a(&mut a, "livré", |a| vue(a).is_none());
    app::avancer_de(&mut a, 2);
    let stock = |a: &mut App, p: Pos| -> f32 {
        let mut q = a.world_mut().query::<&Depot>();
        q.iter(a.world()).filter(|d| d.pos.distance(p) < 300.0).map(|d| d.quantite(acier)).sum()
    };
    assert_eq!((stock(&mut a, GARE), stock(&mut a, LIBRE)), (3000.0, 2000.0));
}

/// Une bombe sur le train l'immobilise pour toujours et n'épargne pas ceux qu'il porte.
#[test]
fn le_souffle_detruit_un_train() {
    let mut a = monde(false, 1);
    let n = embarquer(&mut a);
    bombarder(&mut a, 2.0);
    app::avancer_de(&mut a, 2);
    let mut q = a.world_mut().query::<(&Train, &Avarie)>();
    let perte = q.iter(a.world()).find(|(t, _)| t.numero == n).unwrap().1.0;
    assert!(perte >= IMMOBILISE, "{perte}/255");
    assert_eq!(a_bord(&mut a, n), 0, "personne n'y survit");
    ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
    assert!(alerte(&mut a));
    let (_, r, _) = train(&mut a);
    assert_eq!((r.etat, r.vitesse), (EtatTrain::Immobilise, 0.0));
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris en route.
#[test]
fn meme_hash_et_reprise() {
    let rouler = |threads| {
        let mut a = monde(false, threads);
        commun::hacher_a_chaque_tick(&mut a);
        let n = embarquer(&mut a);
        ordonner(&mut a, vec![n], Consigne::Rejoindre { but: LIBRE });
        app::avancer_de(&mut a, secondes(15));
        a
    };
    let (mut a, mut b) = (rouler(1), rouler(16));
    let donnees = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(catalogue(), donnees, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    commun::sans_garnison(&mut c, "gare-libre");
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(90));
    app::avancer_de(&mut b, secondes(90));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    let (r, s) = (train(&mut a).1, train(&mut c).1);
    assert_eq!(r, s);
    assert!(r.gare.is_some() && r.milieu.distance(LIBRE) < 50.0, "{r:?}");
}
