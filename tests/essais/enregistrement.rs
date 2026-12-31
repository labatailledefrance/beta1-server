//! Parties enregistrées et rejouées (A-12) : le même monde, quel que soit le nombre de threads.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Demande, MeteoLocale};
use beta1_server::app::{self, Monde};
use beta1_server::commandement::{Cible, OrdreRecu};
use beta1_server::dissuasion::{Connectes, Requete, RequeteRecue};
use beta1_server::enregistrement::format::{Bloc, Entree, Lecteur, debut};
use beta1_server::enregistrement::rejeu::{self, Bilan, Ecart, Partie};
use beta1_server::enregistrement::{self, DEPART, EnregistrementPlugin, FICHIER};
use beta1_server::horaire;
use beta1_server::meteo::{self, HEURE_FIXE, Horloge, Meteo};
use beta1_server::sauvegarde::{self, SauvegardePlugin};
use beta1_server::tiles::Publication;
use beta1_server::unites::{Mobile, Unite};

const T: TileId = TileId { ix: 145, iy: 6838 };
/// Le soir : le rejeu doit reprendre l'heure de la partie, pas la sienne.
const SOIR: i64 = HEURE_FIXE + 8 * 3_600_000;
/// Adresse d'un joueur (RFC 5737).
const ADRESSE: &str = "203.0.113.7";

fn monde(p: &Arc<Publication>) -> Monde {
    Monde::new(commun::brest(), Some(p.clone()), "officiel").unwrap()
}

fn ordre(a: &mut App, cible: Cible, consigne: Consigne) {
    a.world_mut().write_message(OrdreRecu { origine: 5, cible, consigne });
}

/// Unités du scénario, et où est la première.
fn unites(a: &mut App) -> (Vec<u32>, Pos) {
    let mut v: Vec<_> =
        a.world_mut().query::<(&Unite, &Mobile)>().iter(a.world()).map(|(u, m)| (u.numero, m.pos)).collect();
    v.sort_unstable_by_key(|x| x.0);
    (v.iter().map(|x| x.0).collect(), v[0].1)
}

/// Joue 300 ticks avec de la pluie, un joueur, deux ordres et une demande refusée ; rend le dossier de la partie et le
/// dernier hash d'état.
fn jouer(p: &Arc<Publication>, sauvegardes: &Path) -> (PathBuf, u64) {
    let mut a = app::app(monde(p), 2, false);
    commun::hacher_a_chaque_tick(&mut a);
    a.add_plugins(EnregistrementPlugin).insert_resource(Horloge { depart: SOIR });
    let ciel = meteo::alimenter(&mut a);
    app::verifier(&mut a).unwrap();
    let partie = enregistrement::commencer(a.world_mut(), sauvegardes).unwrap();
    let pluie = MeteoLocale { pluie: 40, ..MeteoLocale::CALME };
    ciel.send(Arc::new(commun::prevision(SOIR, pluie))).unwrap();
    app::avancer_de(&mut a, 40);
    assert!(a.world().resource::<Meteo>().prevision.is_some(), "ingérée");
    let (tous, pos) = unites(&mut a);
    a.world_mut().write_message(Connectes(BTreeSet::from([ADRESSE.to_owned()])));
    ordre(&mut a, Cible::Unites(tous[..4].to_vec()), Consigne::Rejoindre { but: pos.offset([40.0, 0.0]) });
    app::avancer_de(&mut a, 60);
    ordre(&mut a, Cible::Unites(tous[4..].to_vec()), Consigne::Rejoindre { but: pos.offset([0.0, 30.0]) });
    let requete = Requete::Demander(Demande::FrappeNucleaire { avion: 1, cible: pos });
    a.world_mut().write_message(RequeteRecue { origine: 5, ip: ADRESSE.into(), requete });
    app::avancer_de(&mut a, 200);
    // Libérée, l'application finit d'écrire l'enregistrement.
    (partie, commun::hash(&a))
}

fn rejouer(p: &Arc<Publication>, partie: &Path, threads: usize) -> (Bilan, u64) {
    let mut partie = Partie::lire(partie).unwrap();
    let mut m = monde(p);
    m.reprise = partie.depart.take().map(Arc::new);
    let mut a = app::app(m, threads, false);
    rejeu::brancher(&mut a, partie).unwrap();
    app::verifier(&mut a).unwrap();
    let b = rejeu::derouler(&mut a);
    (b, commun::hash(&a))
}

#[test]
fn une_partie_rejouee_redonne_le_meme_monde() {
    let (p, d) = (commun::ouvrir(&[&[T]]), commun::dossier());
    let (partie, hash) = jouer(&p, &d);
    for threads in [1, 8] {
        let (b, h) = rejouer(&p, &partie, threads);
        assert_eq!((b.ecart, b.illisible.as_deref()), (None, None), "{threads} threads");
        // Le hash d'état y est calculé à chaque tick : autant de repères.
        assert_eq!((b.reperes, b.ticks.len(), b.ordres), (300, 300, 3));
        assert_eq!(h, hash);
        assert!(b.centile(0.5) <= b.centile(0.99) && b.centile(0.99) <= b.centile(1.0));
    }
    // Un votant n'est qu'un numéro : aucune adresse sur le disque.
    let octets = std::fs::read(partie.join(FICHIER)).unwrap();
    assert!(!octets.windows(ADRESSE.len()).any(|x| x == ADRESSE.as_bytes()));
}

/// Un ordre de moins : le premier tick qui n'est plus le même est celui de l'ordre.
#[test]
fn un_ecart_se_voit_a_son_tick() {
    let (p, d) = (commun::ouvrir(&[&[T]]), commun::dossier());
    let (partie, _) = jouer(&p, &d);
    let f = partie.join(FICHIER);
    let (entete, mut l) = Lecteur::ouvrir(std::fs::File::open(&f).unwrap()).unwrap();
    let (mut octets, mut otes) = (debut(&entete), 0);
    while let Some(mut b) = l.suivant().unwrap() {
        if let Bloc::Entrees { tick: 101, liste } = &mut b {
            let avant = liste.len();
            liste.retain(|e| !matches!(e, Entree::Ordre(_)));
            otes += avant - liste.len();
        }
        octets.extend(b.encoder());
    }
    assert_eq!(otes, 1);
    std::fs::write(&f, octets).unwrap();
    let (b, _) = rejouer(&p, &partie, 2);
    let Some(Ecart { tick, dernier_bon, attendu, trouve }) = b.ecart else { panic!("aucun écart") };
    assert_eq!((tick, dernier_bon, b.reperes), (101, Some(100), 100));
    assert_ne!(attendu, trouve);
}

/// Une partie reprise se rejoue de son instantané, gardé avec elle malgré le ménage des siens.
#[test]
fn une_partie_reprise_se_rejoue_de_son_instantane() {
    let (p, d) = (commun::ouvrir(&[&[T]]), commun::dossier());
    let mut a = app::app(monde(&p), 2, false);
    a.add_plugins(SauvegardePlugin { dossier: Some(d.clone()), periode: 100, gardes: 1 });
    app::verifier(&mut a).unwrap();
    let depart = 100 + horaire::INSTANTANE;
    app::avancer_de(&mut a, depart);
    let debut = std::time::Instant::now();
    while sauvegarde::instantanes(&d).is_empty() {
        assert!(debut.elapsed().as_secs() < 20, "instantané pas écrit");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(a);

    let mut m = monde(&p);
    let attendu = sauvegarde::entete_de(&m);
    m.reprise = sauvegarde::le_plus_recent(&d, &attendu).0.map(Arc::new);
    let mut b = app::app(m, 2, false);
    commun::hacher_a_chaque_tick(&mut b);
    b.add_plugins(EnregistrementPlugin).insert_resource(Horloge::reprise(depart));
    app::verifier(&mut b).unwrap();
    let partie = enregistrement::commencer(b.world_mut(), &d).unwrap();
    let (tous, pos) = unites(&mut b);
    ordre(&mut b, Cible::Unites(tous), Consigne::Rejoindre { but: pos.offset([40.0, 0.0]) });
    app::avancer_de(&mut b, 100);
    let hash = commun::hash(&b);
    drop(b);

    std::fs::remove_file(d.join(sauvegarde::nom(depart))).unwrap();
    assert!(partie.join(DEPART).is_file());
    let (bilan, h) = rejouer(&p, &partie, 4);
    assert_eq!((bilan.ecart, bilan.reperes, bilan.ordres, h), (None, 100, 1, hash));
}
