//! Relevé des domaines pour la télémétrie (H-08) : il compte ce que contient le monde, et ne le change pas.

use std::sync::Arc;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::TileId;
use beta1_server::app::{self, Monde, secondes};
use beta1_server::releve::mesurer;
use beta1_server::telemetrie::domaines::{Mesure, Releve};
use beta1_server::tiles::Publication;
use beta1_server::unites::Unite;
use beta1_server::zombies::Zombies;
use beta1_server::zombies::stocks::Stocks;

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Une tile à 40 km, inerte : les voisines d'un groupe s'activent avec lui.
const INERTE: TileId = TileId { ix: 186, iy: 6837 };

/// Un groupe, un camion, un dépôt et des zombies autour.
const SCENARIO: &str = r#"[scenario]
graine = 2030
densite_zombies = 1.0
type_zombie = "ordinaire"
zones_peuplees = ["LAMB93"]
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["chef-de-groupe", "fusilier", "fusilier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
membres = ["gbc-180"]
[[scenario.depots]]
zone = "LAMB93"
x = 146800.0
y = 6837500.0
rayon = 30.0
stocks = { "gazole-routier" = 5000.0 }
"#;

fn monde() -> App {
    let d = commun::dossier();
    commun::publication(&d, &[&[T], &[INERTE]]);
    let p = Arc::new(Publication::ouvrir(&d, 4).unwrap());
    let c = commun::avec_scenario("essai-releve", SCENARIO);
    let mut a = app::app(Monde::new(c, Some(p), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, secondes(2));
    a
}

fn releve(a: &mut App) -> Releve {
    a.world_mut().run_system_once(mesurer).unwrap()
}

#[test]
fn le_releve_compte_le_monde_sans_le_changer() {
    let mut a = monde();
    commun::hacher_a_chaque_tick(&mut a);
    let r = releve(&mut a);
    let compte = |genre| r.valeur(Mesure::Unites, genre).unwrap_or(0.0) as usize;
    assert_eq!((compte("fantassin"), compte("vehicule"), compte("civil")), (3, 1, 0));
    assert_eq!((compte("aeronef"), compte("navire"), compte("train")), (0, 0, 0));
    let unites = a.world_mut().query::<&Unite>().iter(a.world()).count();
    assert_eq!(unites, 4);
    assert_eq!(r.valeur(Mesure::Depots, ""), Some(1.0));
    assert!(r.valeur(Mesure::Stocks, "gazole-routier").is_some_and(|q| q > 0.0 && q <= 5000.0));
    // Ceux de la tile active, quel que soit leur état, et ceux de l'inerte.
    let (inertes, actifs): (Vec<_>, Vec<_>) = r.series(Mesure::Zombies).partition(|(etat, _)| *etat == "inerte");
    assert_eq!(inertes, [("inerte", a.world().resource::<Stocks>().total() as f64)]);
    let presents: u32 = a.world_mut().query::<&Zombies>().iter(a.world()).map(Zombies::total).sum();
    assert!(presents > 0, "la tile active est peuplée");
    assert!(inertes[0].1 > 0.0, "l'inerte aussi");
    assert_eq!(actifs.iter().map(|x| x.1).sum::<f64>(), f64::from(presents));
    // Pas de prévision : pas d'âge, plutôt qu'un faux.
    assert_eq!(r.valeur(Mesure::MeteoAge, ""), None);

    // Lu ou non, le monde suit le même cours.
    let mut temoin = monde();
    commun::hacher_a_chaque_tick(&mut temoin);
    for x in [&mut a, &mut temoin] {
        app::avancer_de(x, secondes(1));
    }
    assert_eq!(commun::hash(&a), commun::hash(&temoin));
}
