//! Dissuasion (G-05, H-04) : un Rafale M change de chargement sur le pont du Charles de Gaulle,
//! frappe sur un vote acquis, rentre apponter ; un vote refusé ; un tir de M51 par le CTM ;
//! refus sans garnison.

mod commun;

use std::collections::BTreeSet;
use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::lieux::{CATEGORIES, Lieu, Lieux};
use beta1_common::protocol::{Consigne, Demande, EtatVote, GenreAlerte, PhaseVol};
use beta1_server::aeronefs::pont::SurPont;
use beta1_server::aeronefs::{Aeronef, Emport, OrdreVol, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::determinisme::StateHash;
use beta1_server::dissuasion::{Connectes, Dissuasion, Requete, RequeteRecue, Votants, Votes};
use beta1_server::explosions::Nucleaires;
use beta1_server::logistique::Depot;
use beta1_server::unites::OrdreJoueur;

/// Tile d'essai, à terre ; au sud, la mer.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le porte-avions au large, à 3 km au sud.
const CDG: (f64, f64) = (146_500.0, 6_834_500.0);

/// Le porte-avions, sa soute et un Rafale M en AASM sur le pont ; un SNLE à deux M51 ; avec
/// `garnison`, dix sapeurs et du gazole au CTM, au milieu de la tile d'essai.
fn catalogue(garnison: bool) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-dissuasion/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-dissuasion/mod.toml"),
        "id = \"essai-dissuasion\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let mut s = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]

[[scenario.navires]]
zone = "LAMB93"
x = {x:.1}
y = {y:.1}
type = "charles-de-gaulle"
nom = "cdg"
aviation = {{ "f-44" = 50000.0, "aasm-hammer" = 12.0, "asmp-a" = 2.0 }}

[[scenario.aeronefs]]
zone = "LAMB93"
x = {x:.1}
y = {y:.1}
type = "rafale-m"
pont = "cdg"

[[scenario.snle]]
nom = "Le Triomphant"
missile = "m51"
nombre = 2
"#,
        x = CDG.0,
        y = CDG.1
    );
    if garnison {
        s += r#"
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837500.0
membres = ["sapeur", "sapeur", "sapeur", "sapeur", "sapeur", "sapeur", "sapeur", "sapeur", "sapeur", "sapeur"]

[[scenario.depots]]
zone = "LAMB93"
x = 146520.0
y = 6837520.0
rayon = 30.0
stocks = { "gazole-routier" = 500.0 }
"#;
    }
    std::fs::write(d.join("essai-dissuasion/scenarios/officiel.toml"), s).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-dissuasion".to_owned()]).unwrap()
}

/// Le CTM, au milieu de la tile d'essai.
fn ctm() -> Pos {
    Pos { tile: T, local: [0.0, 0.0] }
}

fn monde(garnison: bool) -> App {
    monde_a(garnison, 2)
}

fn monde_a(garnison: bool, threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T]]);
    let categorie = CATEGORIES.iter().position(|c| *c == "ctm").unwrap() as u8;
    let lieux = Lieux::new(vec![Lieu { categorie, pos: ctm(), nom: "CTM de Rosnay".into() }]).unwrap();
    let octets = lieux.encode(|b| ruzstd::encoding::compress_to_vec(b, ruzstd::encoding::CompressionLevel::Fastest));
    std::fs::write(publication.racine.join("lieux.bin"), octets).unwrap();
    let m = Monde::new(catalogue(garnison), Some(publication), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 60);
    a
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn demander(a: &mut App, ip: &str, requete: Requete) {
    a.world_mut().write_message(RequeteRecue { origine: 1, ip: ip.into(), requete });
}

fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max {
        if f(a) {
            return;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais en {max} ticks ; {:?}", rafale(a));
}

/// Le Rafale M : numéro, vol, armement, ordre, pont.
fn rafale(a: &mut App) -> (u32, Vol, Emport, OrdreVol, SurPont) {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Emport, &OrdreVol, &SurPont)>();
    q.iter(a.world()).map(|(x, v, e, o, p)| (x.numero, *v, *e, *o, *p)).next().unwrap()
}

fn soute(a: &mut App, ressource: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(ressource).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).filter(|d| d.navire.is_some()).map(|d| d.quantite(r)).sum()
}

#[test]
fn armer_frapper_sur_un_vote_et_rentrer_apponter() {
    let mut a = monde(false);
    let (n, v, e, ..) = rafale(&mut a);
    assert_eq!((v.phase, e.nombre, e.chargement), (PhaseVol::Pose, 6, 0), "six AASM au départ, sur le pont");
    assert_eq!(soute(&mut a, "aasm-hammer"), 12.0);
    // Il prend l'ASMP-A : ses AASM retournent à la soute.
    ordonner(&mut a, vec![n], Consigne::Armer { chargement: 2 });
    jusqu_a(&mut a, 400, "armé de l'ASMP-A", |a| {
        let e = rafale(a).2;
        e.chargement == 2 && e.nombre == 1
    });
    assert_eq!((soute(&mut a, "aasm-hammer"), soute(&mut a, "asmp-a")), (18.0, 1.0));
    // Un ordre de frappe ordinaire ne fait pas partir une arme nucléaire.
    let cible = Pos { tile: T, local: [200.0, 300.0] };
    ordonner(&mut a, vec![n], Consigne::Frapper { de: cible, a: cible });
    app::avancer_de(&mut a, 20);
    assert_eq!(rafale(&mut a).3, OrdreVol::Tenir);
    // La demande ouvre un vote ; le seul joueur connecté l'a voté (il l'a demandé) : acquis.
    a.world_mut().resource_mut::<Votants>().0 = BTreeSet::from(["10.0.0.1".to_owned()]);
    demander(&mut a, "10.0.0.1", Requete::Demander(Demande::FrappeNucleaire { avion: n, cible }));
    app::avancer_de(&mut a, 2);
    let votes = a.world().resource::<Votes>().clone();
    assert_eq!(votes.liste.len(), 1);
    assert_eq!(votes.liste[0].etat, EtatVote::Acquis);
    // Catapulté, il tire à portée : l'explosion est fixée dès le tir.
    jusqu_a(&mut a, 400, "catapulté", |a| rafale(a).1.phase != PhaseVol::Pose);
    assert!(rafale(&mut a).4.0.is_none(), "le spot est rendu");
    jusqu_a(&mut a, 2000, "missile tiré", |a| !a.world().resource::<Nucleaires>().0.is_empty());
    let x = a.world().resource::<Nucleaires>().0[0];
    assert_eq!((x.kt, x.hauteur), (300.0, 1500.0));
    assert!(x.pos.distance(cible) <= 50.0, "à la précision du missile");
    // Puis il rentre au porte-avions et s'y pose.
    jusqu_a(&mut a, 400, "retour", |a| matches!(rafale(a).3, OrdreVol::Apponter { .. }));
    let mut annoncee = false;
    jusqu_a(&mut a, 12_000, "appontage", |a| {
        let (_, v, _, _, p) = rafale(a);
        annoncee |= commun::alertes(a).contains(&(0, GenreAlerte::ExplosionNucleaire));
        v.phase == PhaseVol::Pose && p.0.is_some()
    });
    assert!(annoncee, "l'explosion est une alerte (D-04)");
}

#[test]
fn vote_a_egalite_refuse() {
    let mut a = monde(false);
    let (n, ..) = rafale(&mut a);
    ordonner(&mut a, vec![n], Consigne::Armer { chargement: 2 });
    jusqu_a(&mut a, 400, "armé", |a| rafale(a).2.nombre == 1 && rafale(a).2.chargement == 2);
    a.world_mut().resource_mut::<Votants>().0 = BTreeSet::from(["10.0.0.1".to_owned(), "10.0.0.2".to_owned()]);
    let cible = Pos { tile: T, local: [0.0, 0.0] };
    demander(&mut a, "10.0.0.1", Requete::Demander(Demande::FrappeNucleaire { avion: n, cible }));
    app::avancer_de(&mut a, 20);
    // Tant qu'il est ouvert, une alerte y mène (D-04).
    assert!(commun::alertes(&a).contains(&(0, GenreAlerte::Vote)));
    // Une seconde demande pour le même avion : refusée tant que le vote est ouvert.
    demander(&mut a, "10.0.0.2", Requete::Demander(Demande::FrappeNucleaire { avion: n, cible }));
    demander(&mut a, "10.0.0.2", Requete::Voter { vote: 0, pour: false });
    app::avancer_de(&mut a, 2);
    let votes = a.world().resource::<Votes>().clone();
    assert_eq!(votes.liste.len(), 1);
    assert_eq!(votes.liste[0].etat, EtatVote::Refuse, "un pour, un contre");
    app::avancer_de(&mut a, 200);
    assert!(!commun::alertes(&a).contains(&(0, GenreAlerte::Vote)), "clos");
    assert_eq!(rafale(&mut a).3, OrdreVol::Tenir);
    assert!(a.world().resource::<Nucleaires>().0.is_empty());
}

#[test]
fn tir_de_m51_par_le_ctm() {
    let mut a = monde(true);
    jusqu_a(&mut a, 100, "garnison", |a| a.world().resource::<Dissuasion>().garnison == 10);
    assert_eq!(a.world().resource::<Dissuasion>().ctm, Some(ctm()));
    a.world_mut().resource_mut::<Votants>().0 = BTreeSet::from(["10.0.0.1".to_owned()]);
    // Pas autant de cibles que de têtes : refusé sans vote.
    let cibles: Vec<Pos> = (0..10).map(|k| Pos { tile: T, local: [-450.0 + 100.0 * k as f32, 0.0] }).collect();
    demander(&mut a, "10.0.0.1", Requete::Demander(Demande::TirBalistique { snle: 0, cibles: cibles[..9].to_vec() }));
    app::avancer_de(&mut a, 2);
    assert!(a.world().resource::<Votes>().liste.is_empty());
    let tick = a.world().resource::<app::Tick>().0;
    demander(&mut a, "10.0.0.1", Requete::Demander(Demande::TirBalistique { snle: 0, cibles: cibles.clone() }));
    app::avancer_de(&mut a, 2);
    let d = a.world().resource::<Dissuasion>().clone();
    assert_eq!(d.missiles, vec![1]);
    assert_eq!(d.tirs.len(), 1);
    // 5 min de transmission, 20 min de vol, 2 s entre les têtes.
    let x = a.world().resource::<Nucleaires>().0.clone();
    assert_eq!(x.len(), 10);
    let premiere = tick + 1 + (25 * 60 * 20) as u64;
    assert!((premiere..premiere + 3).contains(&x[0].tick), "{} au lieu de {premiere}", x[0].tick);
    assert!(x.windows(2).all(|w| w[1].tick == w[0].tick + 40));
    assert!(x.iter().zip(&cibles).all(|(e, c)| e.pos == c.normalized() && e.kt == 100.0 && e.hauteur == 1000.0));
    // La transmission a pris son gazole au dépôt du CTM.
    let gazole = a.world().resource::<Catalogue>().id_ressource("gazole-routier").unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    assert_eq!(q.iter(a.world()).map(|d| d.quantite(gazole)).sum::<f32>(), 400.0);
}

#[test]
fn pas_de_m51_sans_garnison_au_ctm() {
    let mut a = monde(false);
    a.world_mut().resource_mut::<Votants>().0 = BTreeSet::from(["10.0.0.1".to_owned()]);
    let cibles = vec![Pos { tile: T, local: [0.0, 0.0] }; 10];
    demander(&mut a, "10.0.0.1", Requete::Demander(Demande::TirBalistique { snle: 0, cibles }));
    app::avancer_de(&mut a, 2);
    assert!(a.world().resource::<Votes>().liste.is_empty());
    assert_eq!(a.world().resource::<Dissuasion>().missiles, vec![2]);
}

#[test]
fn hash_d_etat_independant_des_threads_jusqu_apres_l_explosion() {
    let derouler = |threads: usize| {
        let mut a = monde_a(false, threads);
        let (n, ..) = rafale(&mut a);
        ordonner(&mut a, vec![n], Consigne::Armer { chargement: 2 });
        app::avancer_de(&mut a, 200);
        a.world_mut().resource_mut::<Votants>().0 = BTreeSet::from(["10.0.0.1".to_owned()]);
        let cible = Pos { tile: T, local: [200.0, 300.0] };
        demander(&mut a, "10.0.0.1", Requete::Demander(Demande::FrappeNucleaire { avion: n, cible }));
        jusqu_a(&mut a, 3000, "missile tiré", |a| !a.world().resource::<Nucleaires>().0.is_empty());
        let x = a.world().resource::<Nucleaires>().0[0];
        let reste = x.tick + 400 - a.world().resource::<app::Tick>().0;
        app::avancer_de(&mut a, reste);
        a.world().resource::<StateHash>().0
    };
    assert_eq!(derouler(1), derouler(4));
}

#[test]
fn votants_annonces_par_le_reseau() {
    let mut a = monde(true);
    let adresses = BTreeSet::from(["10.0.0.1".to_owned(), "10.0.0.2".to_owned()]);
    a.world_mut().write_message(Connectes(adresses.clone()));
    app::avancer_de(&mut a, 1);
    assert_eq!(a.world().resource::<Votants>().0, adresses);
    // Sans nouvelle annonce, ils restent.
    app::avancer_de(&mut a, 5);
    assert_eq!(a.world().resource::<Votants>().0, adresses);
}
