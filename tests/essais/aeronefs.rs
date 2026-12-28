//! Aéronefs : poser au départ, vol, poser sur une case libre, embarquement,
//! débarquement, plein au dépôt, panne sèche, destruction (G-05), patrouille, points de passage, déterminisme.

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Parcours, PhaseVol};
use beta1_server::aeronefs::epaves::Epaves;
use beta1_server::aeronefs::passages::Passages;
use beta1_server::aeronefs::{Aeronef, Cellule, OrdreVol, Reservoir, Soute, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::parcours::Suites;
use beta1_server::logistique::Depot;
use beta1_server::tiles::TilesActives;
use beta1_server::unites::{ABord, Mobile, OrdreJoueur, Unite};

/// Tile du groupe et de l'aéronef, et sa voisine à l'est (tiles d'essai : bâti
/// pour i < 100, rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Numéro de l'aéronef : après les huit membres du groupe.
const NH90: u32 = 8;

/// Mod `base` et un mod d'essai : groupe en (-100, 100) de `T`, NH90 en (0, 50)
/// avec `carburant`, dépôt de F-34 autour de lui ; sans zombie.
fn catalogue(carburant: f64) -> Catalogue {
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }}]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur", "fusilier", "fusilier", "fusilier", "mitrailleur"]
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
type = "nh90-caiman-tth"
carburant = {carburant}
[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
rayon = 200.0
stocks = {{ "f-34" = 1000.0 }}
"#
    );
    commun::avec_scenario("essai-vol", &scenario)
}

fn monde(carburant: f64, threads: usize) -> App {
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = Monde::new(catalogue(carburant), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn aeronef(a: &mut App) -> Option<(Aeronef, Vol, Reservoir, Soute, OrdreVol)> {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Reservoir, &Soute, &OrdreVol)>();
    q.iter(a.world()).next().map(|(x, v, r, s, o)| (*x, *v, *r, s.clone(), *o))
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Avance jusqu'à ce que `f` soit vrai, `max` ticks au plus ; rend le nombre de ticks.
fn jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) -> u64 {
    for k in 0..max {
        if f(a) {
            return k;
        }
        app::avancer_de(a, 1);
    }
    panic!("condition jamais remplie en {max} ticks");
}

fn a_bord(a: &mut App) -> usize {
    a.world_mut().query::<(&Unite, &ABord)>().iter(a.world()).count()
}

fn au_sol(a: &mut App) -> Vec<Pos> {
    a.world_mut().query::<(&Unite, &Mobile)>().iter(a.world()).map(|(_, m)| m.pos).collect()
}

fn stock_f34(a: &mut App) -> f32 {
    a.world_mut().query::<&Depot>().iter(a.world()).map(|d| d.stock.lots[0].1).sum()
}

#[test]
fn pose_au_depart_plein_et_numerote_apres_le_groupe() {
    let mut a = monde(1.0, 1);
    let (x, v, r, s, o) = aeronef(&mut a).expect("aéronef posé");
    assert_eq!(x.numero, NH90);
    assert_eq!(v.phase, PhaseVol::Pose);
    assert_eq!(v.hauteur, 0.0);
    assert_eq!(r.0, 2500.0);
    assert_eq!(s.nombre(), 0);
    assert_eq!(o, OrdreVol::Tenir);
    // Sur une case libre près du point demandé, sur la terre de la tile.
    assert!(v.pos.distance(Pos { tile: T, local: [0.0, 50.0] }) < 20.0, "{v:?}");
    // Les tiles autour du groupe sont actives.
    let actives = &a.world().resource::<TilesActives>().0;
    assert!(actives.contains_key(&TileId { ix: 145, iy: 6838 }));
}

#[test]
fn vole_et_se_pose_sur_une_case_libre_puis_tient() {
    let mut a = monde(1.0, 1);
    let but = Pos { tile: EST, local: [0.0, 200.0] };
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but });
    let mut phases = Vec::new();
    let ticks = jusqu_a(&mut a, 3000, |a| {
        let (_, v, _, _, o) = aeronef(a).unwrap();
        if phases.last() != Some(&v.phase) {
            phases.push(v.phase);
        }
        v.phase == PhaseVol::Pose && o == OrdreVol::Tenir && phases.len() > 1
    });
    assert_eq!(phases, [PhaseVol::Pose, PhaseVol::Montee, PhaseVol::Croisiere, PhaseVol::Descente, PhaseVol::Pose]);
    let (_, v, r, _, _) = aeronef(&mut a).unwrap();
    assert!(v.pos.distance(but) < 2.0, "posé à {} m du but", v.pos.distance(but));
    // Un kilomètre : il prend de la vitesse en montant, freine et descend en approchant, une minute en tout.
    assert!((900..1300).contains(&ticks), "{ticks} ticks");
    let consomme = 2500.0 - r.0;
    assert!((6.0..13.0).contains(&consomme), "{consomme} L");
    // Hors de portée du dépôt : pas de plein.
    app::avancer_de(&mut a, 100);
    assert_eq!(aeronef(&mut a).unwrap().2, r);
}

#[test]
fn embarque_le_groupe_le_transporte_et_le_debarque() {
    let mut a = monde(1.0, 1);
    ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: NH90 });
    jusqu_a(&mut a, 4000, |a| a_bord(a) == 8);
    assert!(au_sol(&mut a).is_empty());
    assert_eq!(aeronef(&mut a).unwrap().3.a_pied.len(), 8);
    // Un ordre à une unité à bord est ignoré.
    ordonner(&mut a, vec![0], Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, 0.0] } });
    app::avancer_de(&mut a, 2);
    assert_eq!(a_bord(&mut a), 8);
    // Débarquer en vol : ignoré.
    let but = Pos { tile: EST, local: [0.0, 200.0] };
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 600, |a| aeronef(a).unwrap().1.phase == PhaseVol::Montee);
    ordonner(&mut a, vec![NH90], Consigne::Debarquer);
    app::avancer_de(&mut a, 2);
    assert_eq!(aeronef(&mut a).unwrap().4, OrdreVol::Poser { but });
    jusqu_a(&mut a, 3000, |a| aeronef(a).unwrap().1.phase == PhaseVol::Pose);
    ordonner(&mut a, vec![NH90], Consigne::Debarquer);
    jusqu_a(&mut a, 10, |a| a_bord(a) == 0);
    let (_, v, _, s, o) = aeronef(&mut a).unwrap();
    assert_eq!(s.nombre(), 0);
    assert_eq!(o, OrdreVol::Tenir);
    let sol = au_sol(&mut a);
    assert_eq!(sol.len(), 8);
    for p in sol {
        assert!(p.distance(v.pos) < 30.0, "débarqué à {} m", p.distance(v.pos));
    }
}

#[test]
fn un_passager_debarque_seul_de_l_aeronef_pose() {
    let mut a = monde(1.0, 1);
    ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: NH90 });
    jusqu_a(&mut a, 4000, |a| a_bord(a) == 8);
    // Posé : lui seul descend, à son flanc ; l'aéronef garde les autres et son ordre.
    ordonner(&mut a, vec![2], Consigne::Debarquer);
    app::avancer_de(&mut a, 2);
    assert_eq!(a_bord(&mut a), 7);
    let (_, v, _, s, o) = aeronef(&mut a).unwrap();
    assert!(!s.a_pied.contains(&2) && s.a_pied.len() == 7);
    assert_eq!(o, OrdreVol::Tenir);
    let sol = au_sol(&mut a);
    assert_eq!(sol.len(), 1);
    assert!(sol[0].distance(v.pos) < 30.0, "débarqué à {} m", sol[0].distance(v.pos));
    // En vol : ignoré.
    let but = Pos { tile: EST, local: [0.0, 200.0] };
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but });
    jusqu_a(&mut a, 600, |a| aeronef(a).unwrap().1.phase == PhaseVol::Montee);
    ordonner(&mut a, vec![5], Consigne::Debarquer);
    app::avancer_de(&mut a, 2);
    assert_eq!(a_bord(&mut a), 7);
}

#[test]
fn plein_au_depot_puise_dans_son_stock() {
    let mut a = monde(0.5, 1);
    // Posé à moitié plein, il a déjà commencé son plein.
    let avant = aeronef(&mut a).unwrap().2.0;
    assert!((1250.0..1300.0).contains(&avant), "{avant} L");
    let stock = stock_f34(&mut a);
    assert!((stock - (1000.0 - (avant - 1250.0))).abs() < 1e-3);
    app::avancer_de(&mut a, 200);
    let apres = aeronef(&mut a).unwrap().2.0;
    // 400 L/min : 6,7 L/s pendant 10 s.
    assert!((60.0..75.0).contains(&(apres - avant)), "{} L", apres - avant);
    assert!((stock - stock_f34(&mut a) - (apres - avant)).abs() < 1e-3);
    // Le stock s'épuise : le réservoir n'en reçoit pas plus.
    app::avancer_de(&mut a, 4000);
    assert!((stock_f34(&mut a)).abs() < 1e-3);
    assert!((aeronef(&mut a).unwrap().2.0 - 2250.0).abs() < 1e-2);
}

/// Groupe à bord, puis l'aéronef est mis en croisière en `pos`, réservoir vide.
fn en_panne_au_dessus(pos: Pos) -> App {
    let mut a = monde(1.0, 1);
    ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: NH90 });
    jusqu_a(&mut a, 4000, |a| a_bord(a) == 8);
    let mut q = a.world_mut().query::<(&mut Vol, &mut Reservoir)>();
    for (mut v, mut r) in q.iter_mut(a.world_mut()) {
        v.pos = pos;
        v.hauteur = 150.0;
        v.phase = PhaseVol::Croisiere;
        r.0 = 0.0;
    }
    a
}

#[test]
fn panne_seche_sur_terre_il_se_pose_vide() {
    let mut a = en_panne_au_dessus(Pos { tile: EST, local: [0.0, 100.0] });
    jusqu_a(&mut a, 2000, |a| aeronef(a).unwrap().1.phase == PhaseVol::Pose);
    let (_, v, r, s, _) = aeronef(&mut a).unwrap();
    assert_eq!(r.0, 0.0);
    assert_eq!(s.a_pied.len(), 8);
    assert!(v.pos.distance(Pos { tile: EST, local: [0.0, 100.0] }) < 1e-3);
    // À sec, il ne redécolle pas.
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, 0.0] } });
    app::avancer_de(&mut a, 40);
    assert_eq!(aeronef(&mut a).unwrap().1.phase, PhaseVol::Pose);
}

#[test]
fn panne_seche_en_mer_perdu_avec_ses_passagers() {
    // Tile hors des données : de la mer.
    let mut a = en_panne_au_dessus(Pos { tile: TileId { ix: 146, iy: 6835 }, local: [0.0, 0.0] });
    jusqu_a(&mut a, 2000, |a| aeronef(a).is_none());
    assert_eq!(a_bord(&mut a), 0);
    assert!(au_sol(&mut a).is_empty());
}

/// Toute sa barre de vie perdue.
fn detruire(a: &mut App) {
    let mut q = a.world_mut().query::<&mut Cellule>();
    assert!(q.single_mut(a.world_mut()).unwrap().0.entamer(u8::MAX));
}

fn epaves(a: &App) -> Vec<(u32, Pos)> {
    a.world().resource::<Epaves>().0.iter().map(|e| (e.numero, e.pos)).collect()
}

/// Détruit au sol, ceux qu'il porte en descendent, puis il n'est plus qu'une épave (G-05).
#[test]
fn detruit_au_sol_il_se_vide_et_laisse_une_epave() {
    let mut a = monde(1.0, 1);
    ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: NH90 });
    jusqu_a(&mut a, 4000, |a| a_bord(a) == 8);
    let pos = aeronef(&mut a).unwrap().1.pos;
    detruire(&mut a);
    // Il ne repart plus, quoi qu'on lui dise.
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but: Pos { tile: EST, local: [0.0, 100.0] } });
    jusqu_a(&mut a, 2000, |a| aeronef(a).is_none());
    app::avancer_de(&mut a, 2);
    assert_eq!((a_bord(&mut a), au_sol(&mut a).len()), (0, 8));
    assert_eq!(epaves(&a), [(NH90, pos)]);
}

/// Détruit en vol, il s'écrase avec eux : une épave à terre, rien en mer (G-05).
#[test]
fn detruit_en_vol_il_s_ecrase() {
    let terre = Pos { tile: EST, local: [0.0, 100.0] };
    let mer = Pos { tile: TileId { ix: 146, iy: 6835 }, local: [0.0, 0.0] };
    for (ou, reste) in [(terre, 1), (mer, 0)] {
        let mut a = en_panne_au_dessus(ou);
        detruire(&mut a);
        jusqu_a(&mut a, 2000, |a| aeronef(a).is_none());
        app::avancer_de(&mut a, 2);
        assert_eq!((a_bord(&mut a), au_sol(&mut a).len(), epaves(&a).len()), (0, 0, reste));
    }
}

#[test]
fn hash_d_etat_independant_des_threads_en_vol() {
    let hash = |threads| {
        let mut a = monde(1.0, threads);
        commun::hacher_a_chaque_tick(&mut a);
        ordonner(&mut a, (0..8).collect(), Consigne::Embarquer { vehicule: NH90 });
        app::avancer_de(&mut a, 1500);
        ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but: Pos { tile: EST, local: [0.0, 200.0] } });
        app::avancer_de(&mut a, 700);
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(8));
}

#[test]
fn patrouille_en_cercle_puis_reserve_et_retour_au_depot() {
    use beta1_common::protocol::{Forme, Patrouille};
    // 0,27 du réservoir : 50 L au-dessus de la réserve, de quoi patrouiller quelques minutes.
    let mut a = monde(0.27, 1);
    let centre = Pos { tile: EST, local: [0.0, 200.0] };
    let circuit = Patrouille { centre, rayon: 300, axe: 0, forme: Forme::Cercle };
    ordonner(&mut a, vec![NH90], Consigne::Patrouiller(circuit));
    app::avancer_de(&mut a, 2);
    assert_eq!(aeronef(&mut a).unwrap().4, OrdreVol::Patrouiller { circuit, depart: 0.0 });
    // Sur le circuit : à 300 m du centre, à sa hauteur de croisière, et il en fait le tour.
    jusqu_a(&mut a, 3000, |a| {
        let v = aeronef(a).unwrap().1;
        // Entré sur le circuit à son point de départ, et déjà avancé.
        v.phase == PhaseVol::Croisiere && v.pos.distance(circuit.point(v.avance)) < 10.0 && v.avance > 0.3
    });
    let debut = aeronef(&mut a).unwrap().1.avance;
    for _ in 0..30 {
        app::avancer_de(&mut a, 20);
        let v = aeronef(&mut a).unwrap().1;
        assert!((v.pos.distance(centre) - 300.0).abs() < 10.0, "à {} m du centre", v.pos.distance(centre));
        assert_eq!(v.phase, PhaseVol::Croisiere);
    }
    // En 30 s, près d'un demi-tour des 1 885 m : dans un cercle si serré, il ralentit pour virer.
    let tours = aeronef(&mut a).unwrap().1.avance - debut;
    assert!((0.35..0.6).contains(&tours), "{tours} tour");
    // À la réserve, il quitte le circuit pour le dépôt de F-34 et s'y pose.
    jusqu_a(&mut a, 20_000, |a| matches!(aeronef(a).unwrap().4, OrdreVol::Poser { .. }));
    jusqu_a(&mut a, 4000, |a| aeronef(a).unwrap().1.phase == PhaseVol::Pose);
    let (_, v, r, _, o) = aeronef(&mut a).unwrap();
    let depot = Pos { tile: T, local: [0.0, 50.0] };
    assert!(v.pos.distance(depot) < 120.0, "posé à {} m du dépôt", v.pos.distance(depot));
    assert_eq!(o, OrdreVol::Tenir);
    assert!(r.0 <= 2500.0 * 0.25 + 30.0, "{} L", r.0);
}

/// Points de passage au nord-est, dans l'ordre où on les survole.
fn points() -> Vec<Pos> {
    vec![
        Pos { tile: EST, local: [0.0, 200.0] },
        Pos { tile: EST, local: [200.0, 300.0] },
        Pos { tile: T, local: [200.0, 250.0] },
    ]
}

/// Rang du point où il va, tant qu'il suit un parcours.
fn etape(a: &mut App) -> Option<usize> {
    let mut q = a.world_mut().query::<&Passages>();
    q.iter(a.world()).next().unwrap().0.as_ref().map(|e| e.etape)
}

/// Il survole ses points sans s'y poser, se pose au dernier ; en chemin, un instantané le reprend où il en est (D-02).
#[test]
fn survole_ses_points_et_se_pose_au_dernier() {
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = Monde::new(catalogue(1.0), Some(p), "officiel").unwrap();
    let (publication, scenario) = (m.publication.clone(), m.scenario.clone());
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    let p = points();
    ordonner(&mut a, vec![NH90], Consigne::Parcourir(Parcours { points: p.clone(), boucle: false }));
    app::avancer_de(&mut a, 2);
    let survole = |k: usize| OrdreVol::Passer { but: p[k], boucle: false };
    assert_eq!(aeronef(&mut a).unwrap().4, survole(0));
    assert_eq!(a.world().resource::<Suites>().0[&NH90].points, p[1..]);
    jusqu_a(&mut a, 3000, |a| aeronef(a).unwrap().4 == survole(1));
    let v = aeronef(&mut a).unwrap().1;
    assert!(v.pos.distance(p[0]) < 35.0 && v.phase == PhaseVol::Croisiere, "{v:?}");
    let reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(
        Monde { catalogue: catalogue(1.0), publication, scenario, saison: Default::default(), reprise },
        1,
        false,
    );
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 20);
    assert_eq!((etape(&mut a), etape(&mut b)), (Some(1), Some(1)));
    // Au dernier, il se pose, et n'a plus rien à suivre.
    jusqu_a(&mut a, 3000, |a| aeronef(a).unwrap().4 == OrdreVol::Poser { but: p[2] });
    assert!(aeronef(&mut a).unwrap().1.pos.distance(p[1]) < 35.0);
    assert_eq!(etape(&mut a), Some(2));
    app::avancer_de(&mut a, 1);
    assert!(a.world().resource::<Suites>().0.is_empty());
    jusqu_a(&mut a, 3000, |a| aeronef(a).unwrap().1.phase == PhaseVol::Pose);
    app::avancer_de(&mut a, 2);
    assert_eq!(etape(&mut a), None);
    assert!(aeronef(&mut a).unwrap().1.pos.distance(p[2]) < 30.0);
}

/// En boucle, il patrouille d'un point à l'autre jusqu'à sa réserve, puis va au dépôt ; un autre ordre l'en fait sortir.
#[test]
fn en_boucle_sur_ses_points_jusqu_a_sa_reserve() {
    let mut a = monde(0.27, 1);
    let boucle = || Consigne::Parcourir(Parcours { points: points(), boucle: true });
    ordonner(&mut a, vec![NH90], boucle());
    jusqu_a(&mut a, 4000, |a| etape(a) == Some(2));
    jusqu_a(&mut a, 2000, |a| etape(a) == Some(0));
    assert!(aeronef(&mut a).unwrap().4.patrouille());
    ordonner(&mut a, vec![NH90], Consigne::Tenir);
    app::avancer_de(&mut a, 2);
    assert_eq!((etape(&mut a), aeronef(&mut a).unwrap().4), (None, OrdreVol::Tenir));
    ordonner(&mut a, vec![NH90], boucle());
    jusqu_a(&mut a, 20_000, |a| matches!(aeronef(a).unwrap().4, OrdreVol::Poser { .. }));
    app::avancer_de(&mut a, 1);
    assert_eq!(etape(&mut a), None);
    jusqu_a(&mut a, 4000, |a| aeronef(a).unwrap().1.phase == PhaseVol::Pose);
    let v = aeronef(&mut a).unwrap().1;
    assert!(v.pos.distance(Pos { tile: T, local: [0.0, 50.0] }) < 120.0, "{v:?}");
}

/// En vol stationnaire, à sa réserve, il va au dépôt plutôt que d'attendre la panne sèche.
#[test]
fn en_vol_stationnaire_il_rentre_a_sa_reserve() {
    let mut a = monde(0.26, 1);
    ordonner(&mut a, vec![NH90], Consigne::Rejoindre { but: points()[0] });
    jusqu_a(&mut a, 2000, |a| aeronef(a).unwrap().1.phase == PhaseVol::Croisiere);
    ordonner(&mut a, vec![NH90], Consigne::Tenir);
    app::avancer_de(&mut a, 2);
    assert_eq!(aeronef(&mut a).unwrap().4, OrdreVol::Tenir);
    jusqu_a(&mut a, 20_000, |a| matches!(aeronef(a).unwrap().4, OrdreVol::Poser { .. }));
    let r = aeronef(&mut a).unwrap().2;
    assert!((610.0..=625.0).contains(&r.0), "{} L", r.0);
    jusqu_a(&mut a, 4000, |a| aeronef(a).unwrap().1.phase == PhaseVol::Pose);
}

#[test]
fn le_spyranger_en_vol_active_les_tiles_de_sa_reconnaissance() {
    use beta1_common::protocol::{Forme, Patrouille};
    // Tiles d'essai de 146 à 150 ; seules 146 et 147 sont actives au départ.
    let tiles: Vec<TileId> = (146..=150).map(|ix| TileId { ix, iy: 6837 }).collect();
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }]
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
type = "spyranger"
carburant = 1.0
"#;
    let c = commun::avec_scenario("essai-drone", scenario);
    let rayon = c.aeronefs().iter().find(|a| a.id == "spyranger").unwrap().reconnaissance;
    assert!(rayon >= 2500.0, "reconnaissance du Spy'Ranger : {rayon} m");
    let p = commun::ouvrir(&[&tiles]);
    let m = Monde::new(c, Some(p), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    // À 2,5 km à l'est : ni la tile du drone ni ses voisines.
    let loin = TileId { ix: 149, iy: 6837 };
    let active = |a: &App| a.world().resource::<TilesActives>().0.contains_key(&loin);
    app::avancer_de(&mut a, 100);
    assert!(!active(&a), "active avant le vol");
    let centre = Pos { tile: T, local: [0.0, 200.0] };
    let circuit = Patrouille { centre, rayon: 300, axe: 0, forme: Forme::Cercle };
    let depart = aeronef(&mut a).unwrap().1.pos;
    ordonner(&mut a, vec![0], Consigne::Patrouiller(circuit));
    // Lancé par catapulte, il monte en avançant.
    app::avancer_de(&mut a, 60);
    let v = aeronef(&mut a).unwrap().1;
    assert!(v.phase == PhaseVol::Montee && v.hauteur > 0.0 && v.pos.distance(depart) > 20.0, "{v:?}");
    let t = jusqu_a(&mut a, 3000, |a| active(a));
    eprintln!("tile à 2,5 km active {:.0} s après l'ordre", t as f32 / 20.0);
    assert_ne!(aeronef(&mut a).unwrap().1.phase, PhaseVol::Pose);
}
