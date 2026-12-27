//! Armes de bord des navires (D-02) : elles tirent sans ordre, chacune dans son secteur ; à l'arrêt ou en patrouille, le
//! navire réveille la côte qu'elles battent, pas en route ; un ravitailleur refait leurs munitions ; déterminisme et
//! reprise.

mod commun;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Forme, GenreAlerte, Patrouille};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::{Cible, OrdreRecu};
use beta1_server::determinisme::StateHash;
use beta1_server::meteo::Horloge;
use beta1_server::navires::{Cale, Nage, Navire};
use beta1_server::tiles::{Donnees, TilesActives};
use beta1_server::unites::Feu;
use beta1_server::zombies::{Zombie, Zombies};

/// Tile d'essai (terre, une crique sur sa rangée sud) ; au sud, la mer.
const T: TileId = TileId { ix: 146, iy: 6837 };

/// Cap au nord, une mitrailleuse lourde par bord, tribord puis bâbord.
const PATROUILLEUR: &str = "[navire]\nvitesse = 40.0\nvirage = 10.0\ntirant_eau = 3.0\nlongueur = 60.0\n\
                            largeur = 10.0\nportee_bruit = 0.0\nhauteur_tir = 9.0\n[[navire.armes]]\n\
                            arme = \"mitrailleuse-12-7\"\ndotation = 400\naxe = 90.0\nouverture = 160.0\n\
                            [[navire.armes]]\narme = \"mitrailleuse-12-7\"\ndotation = 400\naxe = 270.0\n\
                            ouverture = 160.0\n[navire.coque]\nseuils = [10.0, 30.0]\n[navire.coque.reparation]\nduree = 2.0\n";
const RAVITAILLEUR: &str = "[navire]\nvitesse = 40.0\nvirage = 10.0\ntirant_eau = 6.0\nlongueur = 100.0\n\
                            largeur = 20.0\nportee_bruit = 0.0\ncharge = 10000.0\n[navire.ravitailleur]\n\
                            portee = 1500.0\ndebit = 360.0\n[navire.coque]\nseuils = [10.0, 30.0]\n[navire.coque.reparation]\nduree = 2.0\n";

/// Le patrouilleur à 60 m de la crique ; `suite` : la fin du scénario.
fn catalogue(suite: &str) -> Catalogue {
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = []
[[scenario.navires]]
zone = "LAMB93"
x = 146700.0
y = 6836940.0
type = "essai-bord-patrouilleur"
cap = 0.0
{suite}"#
    );
    let objets = [
        ("navires/essai-bord-patrouilleur.toml", PATROUILLEUR),
        ("navires/essai-bord-ravitailleur.toml", RAVITAILLEUR),
        (
            "locales/fr/bord.ftl",
            "navire-essai-bord-patrouilleur = Patrouilleur\nnavire-essai-bord-ravitailleur = Ravitailleur\n",
        ),
    ];
    commun::avec_objets("essai-bord", &scenario, &objets)
}

fn monde(suite: &str, threads: usize) -> App {
    let m = Monde::new(catalogue(suite), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, secondes(3));
    a
}

/// Le patrouilleur : son numéro, où il est, ses armes.
fn patrouilleur(a: &mut App) -> (u32, Nage, Feu) {
    let mut q = a.world_mut().query::<(&Navire, &Nage, &Feu)>();
    q.iter(a.world()).next().map(|(n, x, f)| (n.numero, *x, f.clone())).unwrap()
}

fn ordre(a: &mut App, consigne: Consigne) {
    let n = patrouilleur(a).0;
    a.world_mut().write_message(OrdreRecu { origine: 0, cible: Cible::Unites(vec![n]), consigne });
}

fn active(a: &App) -> bool {
    a.world().resource::<TilesActives>().0.contains_key(&T)
}

/// Dix zombies sur la grève, à 160 m du patrouilleur, à tribord.
fn poser_zombies(a: &mut App) {
    let p = patrouilleur(a).1.pos;
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for k in 0..10u32 {
        let q = p.offset([110.0 + 2.0 * k as f32, 115.0]).normalized();
        assert_eq!(q.tile, T);
        z.occupation[beta1_server::tiles::terrain::case(q.local).unwrap()] += 1;
        z.liste.push(Zombie::new(1000 + k, genre, q.local, 0.0));
    }
}

fn vivants(a: &mut App) -> usize {
    a.world_mut().query::<&Zombies>().iter(a.world()).map(|z| z.liste.len()).sum()
}

/// À l'ancre devant une côte endormie, il la réveille ; seule la pièce du bon bord tire.
#[test]
fn chaque_piece_tire_de_son_bord() {
    let mut a = monde("", 2);
    assert!(active(&a), "la côte est réveillée");
    poser_zombies(&mut a);
    app::avancer_de(&mut a, secondes(30));
    let (_, nage, f) = patrouilleur(&mut a);
    assert_eq!(nage.vitesse, 0.0);
    assert!(f.armes[0].total > 10, "tribord : {:?}", f.armes[0]);
    assert_eq!(f.armes[1].total, 0, "bâbord n'a rien à viser");
    assert_eq!(u64::from(f.armes[0].munitions[0]), 400 - f.armes[0].total);
    assert!(vivants(&mut a) < 10, "aucun touché");
}

/// En route, il passe sans réveiller la côte ; en patrouille devant elle, il la réveille.
#[test]
fn en_route_il_ne_reveille_pas_la_cote() {
    let mut a = monde("", 2);
    ordre(&mut a, Consigne::Rejoindre { but: Pos::new(126, 6835, 0.0, 0.0) });
    app::avancer_de(&mut a, secondes(100));
    let ici = patrouilleur(&mut a).1;
    assert!(ici.vitesse > 0.0 && ici.pos.distance(Pos { tile: T, local: [0.0; 2] }) < 1500.0, "{ici:?}");
    assert!(!active(&a), "la côte s'est rendormie");
    let circuit = Patrouille { centre: Pos::new(146, 6836, 0.0, 0.0), rayon: 400, axe: 0, forme: Forme::Cercle };
    ordre(&mut a, Consigne::Patrouiller(circuit));
    app::avancer_de(&mut a, secondes(60));
    assert!(patrouilleur(&mut a).1.vitesse > 0.0, "il patrouille");
    assert!(active(&a), "la patrouille la réveille");
}

/// À court, il le dit ; un ravitailleur à portée refait ses munitions, dans l'ordre de ses armes.
#[test]
fn un_ravitailleur_refait_les_munitions() {
    let ravitailleur = "[[scenario.navires]]\nzone = \"LAMB93\"\nx = 146700.0\ny = 6836200.0\n\
                        type = \"essai-bord-ravitailleur\"\nstocks = { \"cartouche-12-7x99\" = 500.0 }\n";
    let mut a = monde(ravitailleur, 2);
    let n = patrouilleur(&mut a).0;
    let vider = |a: &mut App| {
        let mut q = a.world_mut().query::<&mut Feu>();
        q.iter_mut(a.world_mut()).for_each(|mut f| f.armes.iter_mut().for_each(|x| x.munitions = default()));
    };
    let munitions = |a: &mut App| patrouilleur(a).2.armes.iter().map(|x| x.munitions[0]).collect::<Vec<_>>();
    let reste = |a: &mut App| {
        let r = a.world().resource::<Catalogue>().id_ressource("cartouche-12-7x99").unwrap();
        let mut q = a.world_mut().query::<&Cale>();
        q.iter(a.world()).flat_map(|c| &c.stock.lots).filter(|x| x.0 == r).map(|x| x.1).sum::<f32>()
    };
    assert_eq!((munitions(&mut a), reste(&mut a)), (vec![400, 400], 500.0));
    vider(&mut a);
    app::avancer_de(&mut a, secondes(30));
    assert_eq!((munitions(&mut a), reste(&mut a)), (vec![400, 100], 0.0));
    assert!(!commun::alertes(&a).contains(&(n, GenreAlerte::MunitionsBasses)));
    vider(&mut a);
    app::avancer_de(&mut a, secondes(30));
    assert_eq!(munitions(&mut a), [0, 0]);
    assert!(commun::alertes(&a).contains(&(n, GenreAlerte::MunitionsBasses)));
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris pendant le tir.
#[test]
fn meme_hash_et_reprise() {
    let vivre = |threads| {
        let mut a = monde("", threads);
        poser_zombies(&mut a);
        app::avancer_de(&mut a, secondes(5));
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let mut m = Monde::new(catalogue(""), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(30));
    app::avancer_de(&mut b, secondes(30));
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    assert!(patrouilleur(&mut a).2.total() > 10);
    assert_eq!(patrouilleur(&mut a).2, patrouilleur(&mut c).2);
}
