//! Suivi d'une entité au journal (H-08) : chaque genre d'entité y dit ce qu'il est, puis seulement ce qui en change.

use std::collections::BTreeSet;
use std::io::Write;
use std::sync::{Arc, Mutex};

use bevy::ecs::query::QueryFilter;
use bevy::log::{tracing, tracing_subscriber::fmt};
use bevy::prelude::*;

use crate::{commun, trains};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, ElementPose, ZonePose};
use beta1_server::aeronefs::Aeronef;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::Construction;
use beta1_server::navires::Navire;
use beta1_server::telemetrie::filtre::poser_suivis;
use beta1_server::trains::Train;
use beta1_server::unites::{ABord, OrdreJoueur, Unite};
use beta1_server::vehicules::Passagers;

const T: TileId = TileId { ix: 146, iy: 6837 };

/// Un groupe et un véhicule à terre, un autre groupe à bord d'un PHA au large, avec un hélicoptère sur son pont, et une protection déjà bâtie.
const SCENARIO: &str = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6836, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837540.0
membres = ["chef-de-groupe", "fusilier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837700.0
membres = ["vt4"]
[[scenario.groupes]]
zone = "LAMB93"
x = 0.0
y = 0.0
membres = ["chef-de-groupe", "fusilier"]
a_bord = "pha"
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "pha-mistral"
nom = "pha"
aviation = { "f-34" = 50000.0 }
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "nh90-caiman-tth"
pont = "pha"
[[scenario.constructions]]
type = "sacs-de-sable"
zone = "LAMB93"
x = 146600.0
y = 6837600.0
"#;

/// Le journal, gardé en mémoire.
#[derive(Clone, Default)]
struct Journal(Arc<Mutex<Vec<u8>>>);

impl Write for Journal {
    fn write(&mut self, o: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(o);
        Ok(o.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Journal {
    /// Garde le journal de tout l'essai.
    fn ouvrir() -> Journal {
        let journal = Journal::default();
        let copie = journal.clone();
        let ecrivain = fmt().with_ansi(false).with_writer(move || copie.clone()).finish();
        tracing::subscriber::set_global_default(ecrivain).unwrap();
        journal
    }

    /// Ce que le suivi a écrit de l'entité `numero` depuis le dernier appel.
    fn de(&self, numero: u32) -> Vec<String> {
        let octets = std::mem::take(&mut *self.0.lock().unwrap());
        let champ = format!("numero={numero}");
        let texte = String::from_utf8(octets).unwrap();
        let sien = |l: &&str| l.contains("suivi : ") && l.split_whitespace().any(|m| m == champ);
        texte.lines().filter(sien).map(str::to_owned).collect()
    }

    /// Suit la seule entité `numero` : elle dit au premier tick tout ce qu'elle est, dont `attendus`.
    fn suivre(&self, a: &mut App, numero: u32, attendus: &[&str]) {
        poser_suivis(BTreeSet::from([numero]));
        self.de(numero);
        app::avancer_de(a, 1);
        let vu = self.de(numero);
        let [fiche] = &vu[..] else { panic!("{numero}, {attendus:?} : {vu:?}") };
        for x in attendus {
            assert!(fiche.contains(x), "{numero}, {x} : {fiche}");
        }
    }
}

/// Le plus petit numéro des entités qui ont `F`.
fn premier<F: Component>(a: &mut App, numero: impl Fn(&F) -> u32) -> u32 {
    let w = a.world_mut();
    w.query::<&F>().iter(w).map(numero).min().unwrap()
}

/// Celui des unités que `F` retient.
fn premiere<F: QueryFilter>(a: &mut App) -> u32 {
    let w = a.world_mut();
    w.query_filtered::<&Unite, F>().iter(w).map(|u| u.numero).min().unwrap()
}

#[test]
fn chaque_genre_d_entite_se_suit() {
    let journal = Journal::ouvrir();
    let m = Monde::new(commun::avec_scenario("essai-suivi", SCENARIO), Some(commun::ouvrir(&[&[T]])), "officiel");
    let mut a = app::app(m.unwrap(), 1, false);
    app::avancer_de(&mut a, 40);
    let homme = premiere::<(Without<ABord>, Without<Passagers>)>(&mut a);
    let (vehicule, a_bord) = (premiere::<With<Passagers>>(&mut a), premiere::<With<ABord>>(&mut a));
    let (navire, vol) = (premier(&mut a, |n: &Navire| n.numero), premier(&mut a, |x: &Aeronef| x.numero));
    let sacs = premier(&mut a, |c: &Construction| c.numero);
    journal.suivre(&mut a, vehicule, &["carburant : ", "passagers : ["]);
    journal.suivre(&mut a, a_bord, &["à bord : Some("]);
    journal.suivre(&mut a, navire, &["ordre : ", "échoué : "]);
    journal.suivre(&mut a, vol, &["phase : ", "où se poser : ", "carburant : ", "avarie : "]);
    journal.suivre(&mut a, sacs, &["bâtie : true", "barre de vie : 100 %"]);
    journal.suivre(&mut a, homme, &["ordre : Tenir", "munitions de chaque arme : [", "moral : ", "en marche : false"]);

    // Ensuite, seulement ce qui change : rien tant qu'il tient sa position, puis l'ordre reçu et la marche.
    app::avancer_de(&mut a, 5);
    assert_eq!(journal.de(homme), Vec::<String>::new());
    let consigne = Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, 140.0] } };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![homme], consigne });
    app::avancer_de(&mut a, app::secondes(5));
    let lignes = journal.de(homme);
    for x in ["ordre : Tenir → Rejoindre", "en marche : false → true"] {
        assert!(lignes.iter().any(|l| l.contains(x)), "{x} : {lignes:#?}");
    }

    // Un chantier : ce qui en est fait, pas une barre de vie.
    let c = a.world().resource::<Catalogue>().id_construction("sacs-de-sable").unwrap().0;
    let pos = Pos { tile: T, local: [30.0, 60.0] };
    let elements = vec![ElementPose { construction: c, pos, cap: 0, niveau: 0 }];
    let zone = ZonePose::de(&elements).unwrap();
    let consigne = Consigne::Construire { elements, zone, jeton: 1 };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: Vec::new(), consigne });
    app::avancer_de(&mut a, 2);
    let w = a.world_mut();
    let chantier = w.query::<&Construction>().iter(w).map(|c| c.numero).max().unwrap();
    assert_ne!(chantier, sacs, "le chantier n'est pas posé");
    journal.suivre(&mut a, chantier, &["avancement : ", "bâtisseurs : ", "bloquée : ", "matériaux qui manquent : "]);

    // Un numéro que personne ne porte se dit une fois ; plus rien à suivre, plus rien au journal.
    journal.suivre(&mut a, u32::MAX, &["aucune entité de ce numéro"]);
    app::avancer_de(&mut a, 3);
    assert_eq!(journal.de(u32::MAX), Vec::<String>::new());
    poser_suivis(BTreeSet::new());
    app::avancer_de(&mut a, 3);
    assert_eq!(journal.de(u32::MAX), Vec::<String>::new());
}

#[test]
fn un_train_se_suit() {
    let journal = Journal::ouvrir();
    let mut a = trains::monde(false, 1);
    let train = premier(&mut a, |t: &Train| t.numero);
    journal.suivre(&mut a, train, &["état : ", "gare : Some(", "en marche : false", "avarie : Some(0)"]);
}
