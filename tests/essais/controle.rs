//! Vue contrôle (C-02) : chaque zombie, chaque corps, à terre ou en dépôt, chaque colon compte dans sa commune ; la mairie
//! reprise aussi.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::communes::{Commune, Communes};
use beta1_common::geo::{Pos, TileId};
use beta1_server::app::{self, Monde, Tick};
use beta1_server::catalogue::Catalogue;
use beta1_server::colons::{Installes, Logement};
use beta1_server::controle::{Controle, PERIODE};
use beta1_server::corps::Tombe;
use beta1_server::logistique::Depot;
use beta1_server::tiles::Publication;

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Deux communes, de part et d'autre du milieu de la tile.
const OUEST: u32 = 29_019;
const EST: u32 = 29_155;
/// La mairie de la seconde.
const MAIRIE: Pos = Pos { tile: T, local: [400.0, 300.0] };

fn en(x: f32, y: f32) -> Pos {
    Pos { tile: T, local: [x, y] }
}

fn monde() -> App {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_communes(t, OUEST, EST));
    let commune = |code, mairie, voisine| Commune {
        code,
        nom: String::new(),
        mairie: Some(mairie),
        centrale: None,
        usine: None,
        voisines: vec![voisine],
    };
    let communes = vec![commune(OUEST, en(-250.0, 300.0), EST), commune(EST, MAIRIE, OUEST)];
    commun::ecrire_communes(&d, &Communes::new(vec![], vec![], communes).unwrap());
    commun::ecrire_fragments(&d, &[(T, &[(OUEST, 100), (EST, 100)])]);
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
"#;
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let c = commun::avec_scenario("essai-controle", scenario);
    let mut a = app::app(Monde::new(c, Some(p), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Zombies, corps, colons et mairie reprise de chaque commune, au prochain calcul ; et tous les zombies qui restent.
fn etat(a: &mut App) -> ([(u32, u32, u32, bool); 2], u64) {
    app::avancer_de(a, PERIODE + 1);
    let e = a.world().resource::<Controle>().etat.clone().unwrap();
    let de = |code| {
        let c = &e.communes.iter().find(|(c, _)| c.code == code).unwrap().0;
        (c.zombies, c.corps, c.colons, c.mairie)
    };
    ([OUEST, EST].map(de), e.bilan.restants)
}

#[test]
fn chacun_compte_dans_sa_commune() {
    let mut a = monde();
    assert_eq!(etat(&mut a), ([(0, 0, 0, false); 2], 0));
    for (x, n) in [(-100.0, 3), (150.0, 2)] {
        for k in 0..n {
            commun::poser_zombie(&mut a, en(x + 4.0 * k as f32, -100.0), 0.0);
        }
    }
    let corps = a.world().resource::<Catalogue>().sante().unwrap().corps;
    let depuis = a.world().resource::<Tick>().0;
    let w = a.world_mut();
    w.write_message(Tombe { pos: en(200.0, 100.0), nombre: 4 });
    w.spawn(Depot::fixe(90_001, en(-200.0, 100.0), 30.0, vec![(corps, 10.0)]));
    w.spawn(Depot { mairie: true, ..Depot::fixe(90_002, MAIRIE, 30.0, vec![]) });
    let logement = Logement { cle: (T, 1), porte: [400.0, 250.0], commune: EST, places: 5 };
    w.write_message(Installes { logement, nombre: 5, depuis, arrivee: depuis + 1 });
    assert_eq!(etat(&mut a), ([(3, 10, 0, false), (2, 4, 5, true)], 5));
}
