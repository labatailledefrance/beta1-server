//! Bâtiments retouchés par un scénario (B-02, G-06) : supprimés, ajoutés, endommagés d'avance ; le terrain, les
//! dégâts et les gravats les suivent, et le démarrage signale ce qui cloche.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::{BatimentAjoute, BatimentDesigne, Batiments};
use beta1_common::geo::{Pos, TileId};
use beta1_common::geodesie;
use beta1_common::protocol::{BATIMENT_EFFONDRE, BATIMENT_EVENTRE};
use beta1_common::surcharges::{AJOUTE, Retouches};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::batiments::Degats;
use beta1_server::determinisme::StateHash;
use beta1_server::tiles::terrain::{P_BATI, P_PIETON, P_ZOMBIE, case};
use beta1_server::tiles::{Gravats, Publication, TileActive, TilesActives};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Trois maisons en rang : on supprime la première, la deuxième est en ruine, la troisième éventrée.
const MAISONS: [commun::Maison; 3] = [
    (7, [[0.0, 40.0], [10.0, 50.0]], 65),
    (8, [[60.0, 40.0], [70.0, 50.0]], 65),
    (9, [[120.0, 40.0], [130.0, 50.0]], 65),
];
/// Centre du hangar ajouté (m, repère de la tile).
const HANGAR: [f32; 2] = [100.0, 150.0];

fn publication() -> Publication {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_batiments(t, &MAISONS));
    Publication::ouvrir(&d, 1).unwrap()
}

/// Le monde d'un scénario sans zombie, qui retouche les bâtiments de `T`.
fn monde(threads: usize) -> App {
    let g = geodesie::geo_de(Pos { tile: T, local: HANGAR }).unwrap();
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
[[scenario.batiments.supprimes]]
zone = "LAMB93"
x = 146505.0
y = 6837545.0
batiment = 7
[[scenario.batiments.endommages]]
zone = "LAMB93"
x = 146565.0
y = 6837545.0
batiment = 8
degats = 1.0
[[scenario.batiments.endommages]]
zone = "LAMB93"
x = 146625.0
y = 6837545.0
batiment = 9
degats = 0.6
[[scenario.batiments.ajoutes]]
latitude = {:?}
longitude = {:?}
cap = 30.0
longueur = 40.0
largeur = 20.0
hauteur = 8.0
nature = "Industriel, agricole ou commercial"
usage = "Industriel"
"#,
        g.lat, g.lon
    );
    let c = commun::avec_scenario("essai-batiments", &scenario);
    app::app(Monde::new(c, Some(Arc::new(publication())), "officiel").unwrap(), threads, false)
}

/// Passage de la case de `p`.
fn passage(a: &App, p: [f32; 2]) -> u8 {
    let e = a.world().resource::<TilesActives>().0[&T];
    a.world().get::<TileActive>(e).unwrap().terrain.passage[case(p).unwrap()]
}

#[test]
fn un_scenario_retouche_les_batiments() {
    let mut a = monde(2);
    app::avancer_de(&mut a, 40 + secondes(2));
    // La maison supprimée n'est plus qu'un terrain ; le hangar ajouté barre le passage, tourné de son cap.
    assert_eq!(passage(&a, [5.0, 45.0]), P_PIETON | P_ZOMBIE);
    assert_eq!(passage(&a, HANGAR), P_BATI);
    let [devant, a_cote] = [[108.0, 165.0], [92.0, 165.0]];
    assert_eq!((passage(&a, devant), passage(&a, a_cote)), (P_BATI, P_PIETON | P_ZOMBIE));
    // Les dégâts, au rang des bâtiments retouchés : la ruine, l'éventrée, le hangar intact.
    let degats = a.world().resource::<Degats>();
    let etats = &degats.tiles[&T];
    assert_eq!(etats.etats, [BATIMENT_EFFONDRE, BATIMENT_EVENTRE, 0]);
    assert_eq!(etats.pertes, [255, 153, 0]);
    // La ruine a ses gravats, comme sous un souffle.
    let gravats = &a.world().resource::<Gravats>().tiles[&T];
    assert!(gravats.cases.contient(case([65.0, 45.0]).unwrap() as u32));
    assert!(!gravats.cases.contient(case([125.0, 45.0]).unwrap() as u32));
}

#[test]
fn retouches_deterministes() {
    let [mut a, mut b] = [monde(1), monde(4)];
    commun::avancer_ensemble(&mut a, &mut b, 60);
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
}

/// Bâtiment ajouté sur `[x0, x1] × [y0, y1]` (m, repère de `tile`).
fn mur(tile: TileId, [x0, x1]: [i32; 2], [y0, y1]: [i32; 2]) -> BatimentAjoute {
    BatimentAjoute {
        tile,
        contour: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|p| p.map(|v| v * 16)).to_vec(),
        porte: 0,
        nature: 0,
        usage: 1,
        leger: false,
        hauteur_dm: 80,
        toit_dm: 0,
        etages: 1,
        logements: 0,
        perte: 0,
    }
}

#[test]
fn le_demarrage_signale_ce_qui_cloche() {
    let mut p = publication();
    let ailleurs = TileId { ix: 150, iy: 6837 };
    let designe = |batiment| BatimentDesigne { tile: T, batiment };
    let b = Batiments {
        supprimes: vec![designe(7), designe(70)],
        // Quatre murs autour d'une cour de 20 m sur 20.
        ajoutes: vec![
            mur(T, [200, 240], [0, 10]),
            mur(T, [200, 240], [30, 40]),
            mur(T, [200, 210], [10, 30]),
            mur(T, [230, 240], [10, 30]),
            mur(ailleurs, [0, 10], [0, 10]),
        ],
        endommages: vec![(designe(8), 200), (designe(80), 200)],
    };
    let remarques = p.retoucher(Retouches::new([&b]));
    for attendu in ["aucun bâtiment 70", "aucun bâtiment 80", "hors des données", "enferme 100 cases"] {
        assert!(remarques.iter().any(|r| r.contains(attendu)), "{attendu} : {remarques:?}");
    }
    assert_eq!(remarques.len(), 4, "{remarques:?}");
    let ids: Vec<u64> = p.batiments(T).iter().map(|b| b.id).collect();
    assert_eq!(ids, [8, 9, AJOUTE, AJOUTE + 1, AJOUTE + 2, AJOUTE + 3]);
    assert!(p.batiments(ailleurs).is_empty());
}
