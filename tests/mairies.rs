//! Mairies (B-02, A-14) : la perte de son bâtiment ferme le dépôt d'une mairie ; le génie civil le rebâtit,
//! ses murs se relèvent et ses gravats partent ; déterminisme et reprise.

mod commun;

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, ElementPose, RefusChantier, ZonePose};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::batiments::{BatimentPerdu, BatimentsTile, Degats, FeuxBatiments};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::{Construction, PoseJugee};
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::{Depot, Ferme};
use beta1_server::mairies::Ruines;
use beta1_server::tiles::terrain::{P_BATI, a_pied, case};
use beta1_server::tiles::{Gravats, Publication, TileActive, TilesActives};
use beta1_server::unites::{OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// La mairie, et la maison d'en face.
const MAISONS: [commun::Maison; 2] = [(7, [[0.0, 40.0], [10.0, 48.0]], 65), (9, [[40.0, 40.0], [50.0, 48.0]], 65)];
/// Numéro du dépôt de la mairie : loin de ceux des unités.
const DEPOT: u32 = 90_001;
/// Délai entre la perte du bâtiment et la ruine (ticks) ; ses gravats tombent dans le même temps.
const RUINE: u64 = secondes(2);

fn en(x: f32, y: f32) -> Pos {
    Pos { tile: T, local: [x, y] }
}

/// Huit ouvriers au sud de la mairie, sans zombie.
fn catalogue() -> Catalogue {
    let ouvriers = ["\"ouvrier\""; 8].join(", ");
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
[[scenario.groupes]]
zone = "LAMB93"
x = 146505.0
y = 6837510.0
membres = [{ouvriers}]
"#
    );
    commun::avec_scenario("essai-mairies", &scenario)
}

fn publication() -> Arc<Publication> {
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], |t| commun::tile_batiments(t, &MAISONS));
    Arc::new(Publication::ouvrir(&d, 1).unwrap())
}

/// Une mairie reprise, au centre de sa zone d'activité, un peu à côté de son bâtiment ; le feu connaît les
/// bâtiments de la tile, comme après une explosion.
fn monde(p: &Arc<Publication>, threads: usize) -> App {
    let mut a = app::app(Monde::new(catalogue(), Some(p.clone()), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    let centres = MAISONS.iter().map(|(_, [[x, y], _], _)| [x + 5.0, y + 4.0]).collect();
    let b = BatimentsTile::new(MAISONS.iter().map(|m| m.0).collect(), centres, vec![6.0; 2], vec![2; 2]);
    a.world_mut().resource_mut::<FeuxBatiments>().tiles.insert(T, b);
    a.world_mut().spawn((Depot { mairie: true, ..Depot::fixe(DEPOT, en(5.0, 60.0), 100.0, vec![]) }, Ferme));
    app::avancer_de(&mut a, secondes(1));
    assert!(libre(&mut a), "aucun zombie : la mairie est reprise");
    a
}

/// Le dépôt de la mairie sert.
fn libre(a: &mut App) -> bool {
    a.world_mut().query_filtered::<&Depot, Without<Ferme>>().iter(a.world()).any(|d| d.numero == DEPOT)
}

/// Un bâtiment s'effondre au tick suivant.
fn effondrer(a: &mut App, rang: usize) {
    let (batiment, [[x, y], _], _) = MAISONS[rang];
    let mut d = a.world_mut().resource_mut::<Degats>();
    let e = d.tile(T, MAISONS.len());
    (e.pertes[rang], e.etats[rang]) = (u8::MAX, beta1_common::protocol::BATIMENT_EFFONDRE);
    let centre = en(x + 5.0, y + 4.0);
    a.world_mut().write_message(BatimentPerdu { tile: T, batiment, centre, rayon: 6.0, effondre: true });
}

/// Passage de la case de (x, y).
fn passage(a: &App, x: f32, y: f32) -> u8 {
    let e = a.world().resource::<TilesActives>().0[&T];
    a.world().get::<TileActive>(e).unwrap().terrain.passage[case([x, y]).unwrap()]
}

/// Cases sous des gravats.
fn gravats(a: &App) -> u32 {
    a.world().resource::<Gravats>().tiles.get(&T).map_or(0, |g| g.cases.len())
}

/// Ordonne à `unites` de rebâtir la mairie en ces points ; rend les refus.
fn rebatir(a: &mut App, unites: Vec<u32>, points: &[Pos]) -> Vec<(u16, RefusChantier)> {
    let construction = a.world().resource::<Catalogue>().id_construction("reconstruction-mairie").unwrap().0;
    let elements: Vec<ElementPose> =
        points.iter().map(|&pos| ElementPose { construction, pos, cap: 0, niveau: 0 }).collect();
    let zone = ZonePose::de(&elements).unwrap();
    let consigne = Consigne::Construire { elements, zone, jeton: 1 };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
    app::avancer_de(a, 1);
    let messages = a.world().resource::<bevy::ecs::message::Messages<PoseJugee>>();
    messages.get_cursor().read(messages).last().unwrap().refus.clone()
}

/// La maison d'en face tombe : la mairie sert encore. Son propre bâtiment tombe : elle ne sert plus, et
/// seul un chantier devant sa porte la rebâtit.
#[test]
fn une_mairie_effondree_se_rebatit() {
    let mut a = monde(&publication(), 2);
    assert_eq!(rebatir(&mut a, vec![], &[en(5.0, 39.0)]), [(0, RefusChantier::Rien)], "debout");
    effondrer(&mut a, 1);
    app::avancer_de(&mut a, RUINE + secondes(2));
    assert!(libre(&mut a) && a.world().resource::<Ruines>().mairies.is_empty());
    let voisine = gravats(&a);
    assert!(voisine > 0);

    effondrer(&mut a, 0);
    app::avancer_de(&mut a, RUINE + secondes(2));
    assert!(!libre(&mut a), "son stock est sous les gravats");
    assert!(gravats(&a) > voisine);
    assert_eq!(passage(&a, 5.0, 45.0) & P_BATI, 0);
    let porte = a.world().resource::<Ruines>().mairies[&DEPOT].porte;
    assert!(porte.distance(en(5.0, 44.0)) < 10.0, "{porte:?}");

    let ouvriers: Vec<u32> = a.world_mut().query::<&Unite>().iter(a.world()).map(|u| u.numero).collect();
    assert_eq!(rebatir(&mut a, ouvriers.clone(), &[en(45.0, 38.0), porte]), [(0, RefusChantier::Rien)]);
    // Les ouvriers arrivent à pied d'œuvre : les livraisons et le travail sont abrégés, ils ont leurs essais.
    let arrives = (0..secondes(120)).any(|_| {
        app::avancer_de(&mut a, 1);
        let mut q = a.world_mut().query::<&mut Construction>();
        let mut c = q.single_mut(a.world_mut()).unwrap();
        c.manque.clear();
        let la = usize::from(c.presents) == ouvriers.len();
        if la {
            c.travail = c.duree - 1;
        }
        la
    });
    assert!(arrives, "les ouvriers ne viennent pas au chantier");
    app::avancer_de(&mut a, secondes(2));
    assert!(a.world().resource::<Ruines>().mairies.is_empty());
    assert!(a.world_mut().query::<&Construction>().iter(a.world()).next().is_none(), "fait, le chantier disparaît");
    assert!(libre(&mut a), "elle se reprend comme une autre");
    assert_eq!(gravats(&a), voisine, "les siens seuls sont partis");
    assert_ne!(passage(&a, 5.0, 45.0) & P_BATI, 0, "ses murs coupent de nouveau la vue");
    assert!(a_pied(passage(&a, 11.0, 45.0)), "contre son mur, on passe");
    assert_eq!(a.world().resource::<Degats>().tiles[&T].etats[0], 0, "intacte");
}

/// Même hash à 1 et 8 threads, et après la reprise d'un instantané pris pendant la lecture de la ruine,
/// puis d'un autre une fois la mairie en ruine.
#[test]
fn la_ruine_se_reprend() {
    let p = publication();
    let jusqu_ici = |threads| {
        let mut a = monde(&p, threads);
        effondrer(&mut a, 0);
        app::avancer_de(&mut a, 10);
        a
    };
    let hash = |x: &App| x.world().resource::<StateHash>().0;
    let (a, mut b) = (jusqu_ici(1), jusqu_ici(8));
    assert_eq!(hash(&a), hash(&b));
    let reprendre = |de: &mut App| {
        let mut m = Monde::new(catalogue(), Some(p.clone()), "officiel").unwrap();
        m.reprise = Some(commun::instantane(de));
        let mut c = app::app(m, 4, false);
        app::verifier(&mut c).unwrap();
        c
    };
    let mut c = reprendre(&mut b);
    commun::avancer_ensemble(&mut b, &mut c, RUINE + secondes(1));
    let ruine = |a: &App| a.world().resource::<Ruines>().mairies.contains_key(&DEPOT);
    assert!(ruine(&b) && ruine(&c));
    let mut d = reprendre(&mut c);
    commun::avancer_ensemble(&mut c, &mut d, secondes(2));
}
