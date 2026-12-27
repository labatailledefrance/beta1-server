//! Navires (UNITS.md, naval), version minimale : mise à l'eau, échouage, débarquement.
//!
//! Un PHA au large, au sud d'une tile d'essai, porte une EDA-R, qui porte un groupe.
//! Débarquer : l'EDA-R est mise à l'eau derrière sa poupe. Envoyée à terre, elle avance
//! jusqu'à la côte et s'y échoue ; Débarquer : le groupe descend sur la terre, devant son
//! étrave. Une embarcation à flot ne débarque rien. Échouée, elle est à la portée des zombies (G-02).
//!
//! Navette (G-06) : un engin vide un PHA de sa compagnie d'infanterie, en plusieurs voyages et
//! par formations entières, puis de ses stocks ; les unités à terre suivent leur formation.
//!
//! Rembarquement (G-06) : la navette dans l'autre sens, d'une grève à un navire ; sur une plage en pente douce, on va à
//! gué ; un navire plein le dit, et celui qui ne vient pas n'est pas attendu sans fin. Les stocks laissés à terre reviennent
//! de même.
//!
//! Fleuve (G-01) : un navire y entre depuis la mer si le mod l'ouvre et si son tirant d'eau y passe.
//!
//! Haute mer (G-01) : un navire passe d'un bassin à l'autre hors des tiles, un ordre l'y déroute.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::geodesie::{Geo, dans_zone, geo_de};
use beta1_common::protocol::{Consigne, EtapeNavette, GenreAction, GenreAlerte, MeteoLocale, PhaseVol};
use beta1_server::aeronefs::{Aeronef, OrdreVol, Vol};
use beta1_server::alertes::Alertes;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::{Cible, OrdreRecu};
use beta1_server::logistique::{Conteneur, Depot, Parts};
use beta1_server::navires::traversee::{Traversee, traversee_vue};
use beta1_server::navires::{Cale, Embarquee, Embarques, Nage, Navire, OrdreNavire, etrave};
use beta1_server::tiles::Publication;
use beta1_server::unites::{ABord, Feu, Mobile, Mordue, Ordre, OrdreJoueur, Unite};
use beta1_server::zombies::{Etat, Zombies};

/// Tile d'essai (terre, mer sur sa rangée sud) et, au sud, une tile hors des données : la mer.
const T: TileId = TileId { ix: 146, iy: 6837 };

/// Mod `base` et un mod d'essai : un PHA à 700 m au sud de la tile, une EDA-R à son bord,
/// un groupe à bord de l'EDA-R ; sans zombie.
fn catalogue() -> Catalogue {
    scenario(
        r#"
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "pha-mistral"
nom = "pha"

[[scenario.navires]]
zone = "LAMB93"
x = 0.0
y = 0.0
type = "eda-r"
nom = "eda"
a_bord = "pha"

[[scenario.groupes]]
zone = "LAMB93"
x = 0.0
y = 0.0
rayon_degage = 0.0
membres = ["chef-de-groupe", "fusilier", "fusilier"]
a_bord = "eda"
"#,
    )
    .unwrap()
}

/// Mod `base` et un mod d'essai : un scénario sans zombie, et `objets`.
fn scenario(objets: &str) -> Result<Catalogue, String> {
    scenario_avec(objets, &[])
}

/// De même, avec d'autres fichiers du mod d'essai : (chemin, contenu).
fn scenario_avec(objets: &str, fichiers: &[(&str, &str)]) -> Result<Catalogue, String> {
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6836, 6837] }}]
{objets}"#
    );
    // Un engin de débarquement rapide à charger : l'essai dure moins longtemps.
    let engin = "[navire]\nvitesse = 60.0\nvirage = 20.0\ntirant_eau = 1.3\nlongueur = 28.5\nlargeur = 7.0\n\
         passagers = 80\nvehicules = 2\nembarcation = true\nchargement = 10.0\ncharge = 65000.0\nmer = 2.0\n\
         portee_bruit = 0.0\n\
         [navire.coque]\nseuils = [10.0, 30.0]\n\
         [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";
    let siens =
        [("locales/fr/essai.ftl", "navire-essai-navires-engin = Engin\n"), ("navires/essai-navires-engin.toml", engin)];
    let objets: Vec<(&str, &str)> = siens.iter().chain(fichiers).copied().collect();
    commun::essayer_objets("essai-navires", &scenario, &objets).map_err(|e| e.to_string())
}

fn monde() -> App {
    monde_de(catalogue())
}

fn monde_de(c: Catalogue) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let m = Monde::new(c, Some(p), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Navires : (numéro, position s'il est à flot, échoué, à bord de).
fn navires(a: &mut App) -> Vec<(u32, Option<Pos>, bool, Option<u32>)> {
    let mut q = a.world_mut().query::<(&Navire, Option<&Nage>, Option<&Embarquee>)>();
    let mut v: Vec<_> = q
        .iter(a.world())
        .map(|(n, x, e)| (n.numero, x.map(|x| x.pos), x.is_some_and(|x| x.echoue), e.map(|e| e.0)))
        .collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// Unités : (numéro, à bord de, position au sol).
fn unites(a: &mut App) -> Vec<(u32, Option<u32>, Option<Pos>)> {
    let mut q = a.world_mut().query::<(&Unite, Option<&ABord>, Option<&Mobile>)>();
    let mut v: Vec<_> =
        q.iter(a.world()).map(|(u, b, m)| (u.numero, b.map(|b| b.vehicule), m.map(|m| m.pos))).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn ordre(a: &mut App, n: u32, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![n], consigne });
}

/// Toute l'opération ; rend les positions des unités débarquées.
fn operation() -> Vec<Pos> {
    let mut a = monde();
    let v = navires(&mut a);
    assert_eq!(v.len(), 2, "{v:?}");
    let (pha, eda) = (v[0].0, v[1].0);
    assert_eq!(v[1].3, Some(pha), "l'EDA-R à bord du PHA");
    let u = unites(&mut a);
    assert_eq!(u.len(), 3);
    assert!(u.iter().all(|x| x.1 == Some(eda) && x.2.is_none()), "le groupe à bord de l'EDA-R : {u:?}");

    // Débarquer, à flot : rien ne descend de l'EDA-R, encore à bord.
    ordre(&mut a, eda, Consigne::Debarquer);
    // Débarquer, le PHA : l'EDA-R à l'eau, derrière sa poupe (au sud : il a le cap au nord).
    ordre(&mut a, pha, Consigne::Debarquer);
    app::avancer_de(&mut a, 5);
    let v = navires(&mut a);
    let p = v[1].1.expect("l'EDA-R à flot");
    assert_eq!(v[1].3, None);
    assert!(p.distance(v[0].1.unwrap()) > 100.0, "derrière le PHA : {:?}", p.vector_to(v[0].1.unwrap()));
    assert!(unites(&mut a).iter().all(|x| x.1 == Some(eda)), "l'EDA-R n'était pas échouée");

    // À terre : elle vire, avance jusqu'à la côte (bord sud de la tile) et s'y échoue.
    // Le point est à terre : sa route finit sur la côte la plus proche, au sud.
    ordre(&mut a, eda, Consigne::Rejoindre { but: Pos::new(146, 6837, 0.0, -300.0) });
    let mut echouee = false;
    for _ in 0..20 * 400 {
        app::avancer_de(&mut a, 20);
        if navires(&mut a)[1].2 {
            echouee = true;
            break;
        }
    }
    assert!(echouee, "échouée : {:?}", navires(&mut a));
    let n = a
        .world_mut()
        .query::<(&Navire, &Nage, &OrdreNavire)>()
        .iter(a.world())
        .find(|x| x.0.numero == eda)
        .map(|x| (*x.1, *x.2))
        .unwrap();
    assert_eq!(n.1, OrdreNavire::Tenir, "échouée, l'ordre est fait");
    // L'étrave contre la côte, au bord sud de la tile.
    let etrave = n.0.pos.offset([n.0.cap.cos() * 15.0, n.0.cap.sin() * 15.0]);
    assert_eq!(etrave.normalized().tile, T, "{etrave:?}");
    assert!(etrave.normalized().local[1] < -490.0, "{etrave:?}");

    // Débarquer : le groupe descend sur la terre, devant l'étrave.
    ordre(&mut a, eda, Consigne::Debarquer);
    app::avancer_de(&mut a, 5);
    let u = unites(&mut a);
    assert!(u.iter().all(|x| x.1.is_none()), "tous débarqués : {u:?}");
    let places: Vec<Pos> = u.iter().map(|x| x.2.unwrap()).collect();
    for p in &places {
        assert_eq!(p.tile, T, "sur la terre : {p:?}");
        assert!(p.distance(etrave) <= 80.0);
    }
    places
}

#[test]
fn mise_a_l_eau_echouage_et_debarquement() {
    let places = operation();
    // Même partie, mêmes places.
    assert_eq!(places, operation());
}

/// Deux engins échoués l'un contre l'autre débarquent au même tick : chaque homme a sa place à terre.
#[test]
fn deux_engins_cote_a_cote_ne_debarquent_pas_aux_memes_places() {
    let engin = |k: u8, x: f32| {
        format!(
            r#"
[[scenario.navires]]
zone = "LAMB93"
x = {x:.1}
y = 6836600.0
type = "eda-r"
nom = "eda-{k}"

[[scenario.groupes]]
zone = "LAMB93"
x = 0.0
y = 0.0
rayon_degage = 0.0
membres = ["chef-de-groupe", "fusilier", "fusilier"]
a_bord = "eda-{k}"
"#
        )
    };
    let mut a = monde_de(scenario(&(engin(1, 146480.0) + &engin(2, 146520.0))).unwrap());
    let edas: Vec<u32> = navires(&mut a).iter().map(|n| n.0).collect();
    // L'étrave contre la grève, à 4 m l'un de l'autre.
    let mut q = a.world_mut().query::<(&Navire, &mut Nage)>();
    for (n, mut nage) in q.iter_mut(a.world_mut()) {
        let x = if n.numero == edas[0] { -2.0 } else { 2.0 };
        (nage.pos, nage.cap, nage.echoue) = (Pos::new(146, 6837, x, -512.0), std::f32::consts::FRAC_PI_2, true);
    }
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: edas, consigne: Consigne::Debarquer });
    app::avancer_de(&mut a, 3);
    let a_terre: Vec<Pos> = unites(&mut a).iter().filter_map(|u| u.2).collect();
    assert_eq!(a_terre.len(), 6, "tous à terre : {:?}", unites(&mut a));
    for (k, p) in a_terre.iter().enumerate() {
        assert!(a_terre[..k].iter().all(|q| q.distance(*p) > 1.5), "deux à la même place : {a_terre:?}");
    }
}

/// Échouée, l'EDA-R se voit de loin ; contre sa coque, un zombie mord un passager par seconde, et le mordu descend se
/// changer sur la grève (G-02).
#[test]
fn echouee_ses_passagers_sont_mordus() {
    let mut a = monde();
    let v = navires(&mut a);
    let (pha, eda) = (v[0].0, v[1].0);
    ordre(&mut a, pha, Consigne::Debarquer);
    app::avancer_de(&mut a, 5);
    ordre(&mut a, eda, Consigne::Rejoindre { but: Pos::new(146, 6837, 0.0, -300.0) });
    attendre(&mut a, 8000, "échouée", |a| navires(a)[1].2);
    let a_terre = {
        let mut q = a.world_mut().query::<(&Navire, &Nage)>();
        let (n, nage) = q.iter(a.world()).find(|x| x.0.numero == eda).unwrap();
        etrave(nage, a.world().resource::<Catalogue>().navire(n.genre).unwrap()).normalized()
    };
    let mordus = |a: &mut App| {
        let mut q = a.world_mut().query_filtered::<&Unite, With<Mordue>>();
        let mut l: Vec<u32> = q.iter(a.world()).map(|u| u.numero).collect();
        l.sort_unstable();
        l
    };
    // À 60 m au nord, tourné vers la mer : il voit ceux qu'elle porte.
    commun::poser_zombie(&mut a, a_terre.offset([0.0, 60.0]), -std::f32::consts::FRAC_PI_2);
    attendre(&mut a, 5, "vue", |a| {
        a.world_mut().query::<&Zombies>().iter(a.world()).any(|z| z.liste.iter().any(|z| z.etat == Etat::Chasse))
    });
    assert_eq!((mordus(&mut a), unites(&mut a).len()), (vec![], 3));
    // Contre l'étrave, le premier passager ; les autres restent à bord. Ses mitrailleuses se taisent : elles abattraient
    // le zombie avant qu'il morde.
    let armes: Vec<Entity> =
        a.world_mut().query_filtered::<Entity, (With<Navire>, With<Feu>)>().iter(a.world()).collect();
    for e in armes {
        a.world_mut().entity_mut(e).remove::<Feu>();
    }
    let premier = unites(&mut a)[0].0;
    for _ in 0..60 {
        if !mordus(&mut a).is_empty() {
            break;
        }
        commun::sans_zombies(&mut a);
        commun::poser_zombie(&mut a, a_terre, 0.0);
        app::avancer_de(&mut a, 1);
    }
    commun::sans_zombies(&mut a);
    assert_eq!(mordus(&mut a), [premier]);
    attendre(&mut a, 2, "descendu", |a| unites(a)[0].1.is_none());
    let u = unites(&mut a);
    assert!(u[0].2.unwrap().distance(a_terre) <= 80.0, "devant l'étrave : {u:?}");
    assert!(u[1..].iter().all(|x| x.1 == Some(eda)), "les autres restent à bord : {u:?}");
    // Il se change sur la grève.
    attendre(&mut a, 15, "changé", |a| unites(a).len() == 2);
}

/// Un PHA porte une compagnie d'infanterie (95 hommes) et des stocks (80 t), un engin de 80
/// places et 65 t est à son radier.
const COMPAGNIE: &str = r#"
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "pha-mistral"
nom = "pha"
nom_affiche = "Tonnerre"
stocks = { "rations-de-combat" = 50000.0, "cartouche-5-56x45" = 1001.0 }

[[scenario.navires]]
zone = "LAMB93"
x = 0.0
y = 0.0
type = "essai-navires-engin"
a_bord = "pha"

[[scenario.formations]]
formation = "compagnie-infanterie"
zone = "LAMB93"
x = 0.0
y = 0.0
a_bord = "pha"
"#;

/// Ordre et cale d'un navire.
fn etat(a: &mut App, n: u32) -> (OrdreNavire, Cale) {
    let mut q = a.world_mut().query::<(&Navire, &OrdreNavire, &Cale)>();
    q.iter(a.world()).find(|x| x.0.numero == n).map(|x| (*x.1, x.2.clone())).unwrap()
}

/// Avance jusqu'à ce que `f` soit vrai, au plus `secondes`.
fn attendre(a: &mut App, secondes: u32, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..secondes {
        app::avancer_de(a, 20);
        if f(a) {
            return;
        }
    }
    panic!("jamais : {quoi} ({:?})", navires(a));
}

#[test]
fn navette_jusqu_a_vider_le_navire() {
    let mut a = monde_de(scenario(COMPAGNIE).unwrap());
    let v = navires(&mut a);
    let (pha, eda) = (v[0].0, v[1].0);
    assert!(unites(&mut a).iter().all(|u| u.1 == Some(pha)));
    ordre(&mut a, pha, Consigne::Debarquer);
    app::avancer_de(&mut a, 5);
    // La compagnie ira dans les terres : un ordre donné alors qu'elle est toute à bord.
    let but = Pos::new(146, 6837, 0.0, 200.0);
    let recu = OrdreRecu { origine: 0, cible: Cible::Formation(0), consigne: Consigne::Rejoindre { but } };
    a.world_mut().write_message(recu);
    // Un navire qui n'est pas un engin de débarquement ignore la navette.
    let plage = Pos::new(146, 6837, 0.0, -495.0);
    ordre(&mut a, pha, Consigne::Transborder { navire: eda, plage });
    ordre(&mut a, eda, Consigne::Transborder { navire: pha, plage });
    app::avancer_de(&mut a, 2);
    assert_eq!(etat(&mut a, pha).0, OrdreNavire::Tenir);
    assert!(matches!(etat(&mut a, eda).0, OrdreNavire::Navette(n) if n.etape == EtapeNavette::VersNavire));

    // Premier voyage : la compagnie sans les deux derniers groupes de sa 3e section (77 hommes), qui n'y tiennent plus.
    attendre(&mut a, 1200, "premier chargement", |a| unites(a).iter().any(|u| u.1 == Some(eda)));
    let u = unites(&mut a);
    assert_eq!(u.iter().filter(|u| u.1 == Some(eda)).count(), 77);
    // Le navire nourrit ceux qui attendent ; sur l'engin, la soif monte.
    app::avancer_de(&mut a, 40);
    let mut q = a.world_mut().query::<(&ABord, &beta1_server::sante::Sante)>();
    for (b, s) in q.iter(a.world()) {
        assert_eq!((s.faim == 0.0, s.soif == 0.0), (b.vehicule == pha, b.vehicule == pha), "à bord de {}", b.vehicule);
    }
    assert!(u[75..93].iter().all(|u| u.1 == Some(pha)), "les deux derniers groupes attendent");
    let bord = navires(&mut a);
    let d = bord[0].1.unwrap().distance(bord[1].1.unwrap());
    assert!(d < 120.0, "bord à bord : {d} m");

    attendre(&mut a, 1200, "premier débarquement", |a| unites(a).iter().filter(|u| u.1.is_none()).count() == 77);
    // À terre, sans se marcher dessus ; un instant plus tard, ils suivent leur compagnie.
    let places: Vec<Pos> = unites(&mut a).iter().filter_map(|u| u.2).collect();
    for (k, p) in places.iter().enumerate() {
        assert_eq!(p.tile, T, "sur la terre : {p:?}");
        assert!(places[..k].iter().all(|q| q.distance(*p) > 1.0), "{p:?} deux fois");
    }
    app::avancer_de(&mut a, 2);
    let mut q = a.world_mut().query::<(&Unite, &Ordre, &Mobile)>();
    for (u, o, _) in q.iter(a.world()) {
        assert!(matches!(o, Ordre::Rejoindre { but: b } if b.distance(but) < 250.0), "{} : {o:?}", u.numero);
    }

    // Les voyages suivants : les deux derniers groupes, puis les stocks, posés sur la terre ferme.
    attendre(&mut a, 3000, "compagnie à terre", |a| unites(a).iter().all(|u| u.1.is_none()));
    attendre(&mut a, 6000, "navire vide", |a| etat(a, eda).0 == OrdreNavire::Tenir);
    assert!(etat(&mut a, pha).1.stock.lots.is_empty() && etat(&mut a, eda).1.stock.lots.is_empty());
    let mut q = a.world_mut().query::<&Depot>();
    let au_sol: Vec<&Depot> = q.iter(a.world()).filter(|d| d.sol).collect();
    assert_eq!(au_sol.len(), 1, "un seul dépôt pour la grève");
    assert_eq!(au_sol[0].pos.tile, T);
    let mut q: Vec<f32> = au_sol[0].stock.lots.iter().map(|s| s.1).collect();
    q.sort_by(f32::total_cmp);
    assert_eq!(q, vec![1001.0, 50000.0], "rien de perdu en route");
}

/// Par mer trop forte, la navette attend bord à bord sans rien charger, et le dit ; un engin échoué garde son ordre de
/// débarquer (A-11).
#[test]
fn rien_ne_debarque_par_mer_forte() {
    let mut a = monde_de(scenario(COMPAGNIE).unwrap());
    let houle = MeteoLocale { vagues: 25, ..MeteoLocale::CALME };
    commun::meteo(&mut a, houle);
    let v = navires(&mut a);
    let (pha, eda) = (v[0].0, v[1].0);
    let plage = Pos::new(146, 6837, 0.0, -495.0);
    ordre(&mut a, pha, Consigne::Transborder { navire: pha, plage });
    let etape = |a: &mut App| match etat(a, eda).0 {
        OrdreNavire::Navette(n) => Some(n.etape),
        _ => None,
    };
    attendre(&mut a, 1200, "bord à bord", |a| etape(a) == Some(EtapeNavette::AuNavire));
    app::avancer_de(&mut a, 60 * 20);
    assert_eq!(etape(&mut a), Some(EtapeNavette::AuNavire));
    assert!(unites(&mut a).iter().all(|u| u.1 == Some(pha)), "personne n'est monté");
    assert!(commun::alertes(&a).contains(&(eda, GenreAlerte::MerForte)));
    // La mer se calme : il charge, et part ; en route, il va au bout.
    commun::meteo(&mut a, MeteoLocale { vagues: 15, ..MeteoLocale::CALME });
    attendre(&mut a, 120, "premier chargement", |a| unites(a).iter().any(|u| u.1 == Some(eda)));
    commun::meteo(&mut a, houle);
    attendre(&mut a, 1200, "à la grève", |a| navires(a)[1].2);
    // Échoué par mer forte, sur un ordre direct : il attend, sans le perdre.
    ordre(&mut a, eda, Consigne::Debarquer);
    app::avancer_de(&mut a, 60);
    assert_eq!(etat(&mut a, eda).0, OrdreNavire::Debarquer);
    commun::meteo(&mut a, MeteoLocale::CALME);
    app::avancer_de(&mut a, 3);
    assert_eq!(etat(&mut a, eda).0, OrdreNavire::Tenir);
    assert!(unites(&mut a).iter().any(|u| u.2.is_some()), "à terre");
}

/// L'ordre donné au navire à vider : il met son engin à l'eau, qui fait la navette.
#[test]
fn navette_commandee_depuis_le_navire() {
    let mut a = monde_de(scenario(COMPAGNIE).unwrap());
    let v = navires(&mut a);
    let (pha, eda) = (v[0].0, v[1].0);
    assert_eq!(v[1].3, Some(pha), "l'engin à bord");
    let plage = Pos::new(146, 6837, 0.0, -495.0);
    ordre(&mut a, pha, Consigne::Transborder { navire: pha, plage });
    app::avancer_de(&mut a, 5);
    assert_eq!(navires(&mut a)[1].3, None, "l'engin à l'eau");
    assert_eq!(etat(&mut a, pha).0, OrdreNavire::Tenir);
    assert!(matches!(etat(&mut a, eda).0, OrdreNavire::Navette(n) if n.navire == pha && n.plage == plage));
    let mut charge = Vec::new();
    attendre(&mut a, 1200, "premier chargement", |a| {
        let actions = a.world().resource::<beta1_server::actions::ActionsEnCours>().0.clone();
        charge.extend(actions.unites.iter().filter(|(_, x)| x.numero == eda).map(|(_, x)| (x.genre, x.part)));
        unites(a).iter().any(|u| u.1 == Some(eda))
    });
    // Sa barre de chargement avance jusqu'au bout.
    assert!(charge.iter().all(|x| x.0 == GenreAction::Chargement) && charge.is_sorted(), "{charge:?}");
    assert!(charge[0].1 <= 20 && charge[charge.len() - 1].1 >= 80, "{charge:?}");
    attendre(&mut a, 1200, "premier débarquement", |a| unites(a).iter().any(|u| u.1.is_none()));
    // Plus d'engin à bord : l'ordre ne change rien à ce que fait le navire.
    ordre(&mut a, pha, Consigne::Transborder { navire: pha, plage });
    app::avancer_de(&mut a, 2);
    assert_eq!(etat(&mut a, pha).0, OrdreNavire::Tenir);
    assert!(matches!(etat(&mut a, eda).0, OrdreNavire::Navette(_)));
}

/// Une navette reprise d'un instantané continue comme si de rien n'était : même hash d'état,
/// tick après tick. L'instantané est pris au tick même d'une mise à terre.
#[test]
fn navette_reprise_exacte() {
    let c = || scenario(COMPAGNIE).unwrap();
    let p = commun::ouvrir(&[&[T]]);
    let mut a = app::app(Monde::new(c(), Some(p.clone()), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 40);
    let v = navires(&mut a);
    let (pha, eda) = (v[0].0, v[1].0);
    ordre(&mut a, pha, Consigne::Debarquer);
    let but = Pos::new(146, 6837, 0.0, 200.0);
    let recu = OrdreRecu { origine: 0, cible: Cible::Formation(0), consigne: Consigne::Rejoindre { but } };
    a.world_mut().write_message(recu);
    app::avancer_de(&mut a, 5);
    ordre(&mut a, eda, Consigne::Transborder { navire: pha, plage: Pos::new(146, 6837, 0.0, -495.0) });
    let a_terre = |a: &mut App| unites(a).iter().any(|u| u.2.is_some());
    while !a_terre(&mut a) {
        app::avancer_de(&mut a, 1);
        assert!(a.world().resource::<app::Tick>().0 < 40_000, "jamais à terre");
    }
    let mut m = Monde::new(c(), Some(p), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 2, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 600);
    let mut q = b.world_mut().query::<(&Unite, &Ordre, &Mobile)>();
    assert!(q.iter(b.world()).all(|(_, o, _)| matches!(o, Ordre::Rejoindre { .. } | Ordre::Tenir)));
}

/// Un PHA et son engin au large d'une plage en pente douce ; à son bord, un groupe et son Griffon.
fn plage() -> App {
    let objets = r#"
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "pha-mistral"
nom = "pha"

[[scenario.navires]]
zone = "LAMB93"
x = 0.0
y = 0.0
type = "essai-navires-engin"
a_bord = "pha"

[[scenario.groupes]]
zone = "LAMB93"
x = 0.0
y = 0.0
membres = ["griffon-vtt", "chef-de-groupe", "fusilier", "fusilier"]
a_bord = "pha"
"#;
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T]], commun::tile_plage);
    // Une mer presque étale, au niveau moyen : le bord de l'eau est en y = -180, le fond à 1,30 m en y = -310.
    commun::marees_cote(&d, &[(T, 1)]);
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let mut a = app::app(Monde::new(scenario(objets).unwrap(), Some(p), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 40);
    a
}

fn donner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Un groupe débarque sur une plage où le sable sec est à plus de cent mètres de l'engin, puis en repart.
#[test]
fn aller_et_retour_sur_une_plage_en_pente_douce() {
    let mut a = plage();
    let v = navires(&mut a);
    let (pha, engin) = (v[0].0, v[1].0);
    let greve = Pos::new(146, 6837, 0.0, -170.0);
    ordre(&mut a, pha, Consigne::Transborder { navire: pha, plage: greve });
    attendre(&mut a, 1200, "échoué", |a| navires(a)[1].2);
    let echoue = navires(&mut a)[1].1.unwrap();
    app::avancer_de(&mut a, 60 * 20);
    assert!(unites(&mut a).iter().all(|u| u.1 == Some(engin)), "ils sont encore dans l'eau");
    attendre(&mut a, 400, "à terre", |a| unites(a).iter().all(|u| u.1.is_none()));
    for (n, _, p) in unites(&mut a) {
        let p = p.unwrap();
        assert!(p.tile == T && p.local[1] > -181.0, "{n} au sec : {p:?}");
        assert!(p.distance(echoue) > 100.0, "{n} loin de l'engin : {p:?}");
    }

    // Le navire vidé, l'engin tient ; le même ordre va aux unités et au navire.
    ordre(&mut a, engin, Consigne::Tenir);
    let au_sol: Vec<u32> = unites(&mut a).iter().map(|u| u.0).collect();
    let tous: Vec<u32> = au_sol.iter().copied().chain([engin]).collect();
    donner(&mut a, tous, Consigne::Rembarquer { navire: pha, plage: greve });
    app::avancer_de(&mut a, 2);
    assert!(matches!(etat(&mut a, engin).0, OrdreNavire::Navette(n) if n.retour && n.navire == pha));
    let mut q = a.world_mut().query::<(&Unite, &Ordre)>();
    assert!(q.iter(a.world()).all(|(_, o)| matches!(o, Ordre::Rembarquer { navire, .. } if *navire == pha)));
    attendre(&mut a, 1200, "à bord de l'engin", |a| unites(a).iter().all(|u| u.1 == Some(engin)));
    attendre(&mut a, 1200, "à bord du navire", |a| unites(a).iter().all(|u| u.1 == Some(pha)));
    // Plus personne n'attend : il rentre au radier.
    attendre(&mut a, 120, "au radier", |a| navires(a)[1].3 == Some(pha));
    assert_eq!(etat(&mut a, engin).0, OrdreNavire::Tenir);
}

/// Un homme ne vient pas : l'engin emmène les autres et revient pour lui ; seul à se faire attendre, il tient sa position, et
/// l'engin rentre au radier.
#[test]
fn celui_qui_ne_vient_pas_n_est_pas_attendu_sans_fin() {
    let objets = r#"
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "pha-mistral"
nom = "pha"

[[scenario.navires]]
zone = "LAMB93"
x = 0.0
y = 0.0
type = "essai-navires-engin"
a_bord = "pha"

[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837060.0
membres = ["chef-de-groupe", "fusilier", "fusilier"]
"#;
    let mut a = monde_de(scenario(objets).unwrap());
    let v = navires(&mut a);
    let (pha, engin) = (v[0].0, v[1].0);
    let u: Vec<u32> = unites(&mut a).iter().map(|u| u.0).collect();
    assert_eq!(u.len(), 3);
    // Ramené sans cesse à 220 m de là : il n'arrivera jamais.
    let retenir = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
        let mut m = q.iter_mut(a.world_mut()).find(|x| x.0.numero == u[2]).expect("à terre").1;
        m.pos = Pos::new(146, 6837, 200.0, -400.0);
    };
    let greve = Pos::new(146, 6837, 0.0, -495.0);
    donner(&mut a, u.iter().copied().chain([pha]).collect(), Consigne::Rembarquer { navire: pha, plage: greve });
    attendre(&mut a, 1600, "les autres à bord du navire", |a| {
        retenir(a);
        unites(a)[..2].iter().all(|u| u.1 == Some(pha))
    });
    assert!(matches!(etat(&mut a, engin).0, OrdreNavire::Navette(_)), "il reste quelqu'un à prendre");
    attendre(&mut a, 1600, "au radier", |a| {
        retenir(a);
        navires(a)[1].3 == Some(pha)
    });
    let mut q = a.world_mut().query::<(&Unite, &Ordre)>();
    let ordre = q.iter(a.world()).find(|x| x.0.numero == u[2]).map(|x| *x.1);
    assert_eq!(ordre, Some(Ordre::Tenir));
}

/// Un rembarquement repris d'un instantané continue comme si de rien n'était.
#[test]
fn rembarquement_repris_exact() {
    let mut a = plage();
    let v = navires(&mut a);
    let (pha, engin) = (v[0].0, v[1].0);
    let greve = Pos::new(146, 6837, 0.0, -170.0);
    ordre(&mut a, pha, Consigne::Transborder { navire: pha, plage: greve });
    attendre(&mut a, 1600, "à terre", |a| unites(a).iter().all(|u| u.1.is_none()));
    let tous: Vec<u32> = unites(&mut a).iter().map(|u| u.0).chain([engin]).collect();
    donner(&mut a, tous, Consigne::Rembarquer { navire: pha, plage: greve });
    // L'engin est à la grève, et n'a encore appelé personne.
    let a_terre = |o: OrdreNavire| matches!(o, OrdreNavire::Navette(n) if n.retour && n.etape == EtapeNavette::ATerre);
    attendre(&mut a, 1200, "à la grève", |a| a_terre(etat(a, engin).0));
    assert!(unites(&mut a).iter().all(|u| u.1.is_none()), "ils attendent");
    let publication = a.world().resource::<beta1_server::tiles::Donnees>().0.clone();
    let mut m = Monde::new(a.world().resource::<Catalogue>().clone(), publication, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 2, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 1200);
    assert!(unites(&mut b).iter().all(|u| u.1 == Some(engin)), "montés à bord");
}

/// Un navire de trois places : le premier groupe y monte, le second attend à la grève, et une alerte le dit.
#[test]
fn un_navire_plein_le_dit() {
    let vedette = "[navire]\nvitesse = 35.0\nvirage = 2.0\ntirant_eau = 3.0\nlongueur = 60.0\nlargeur = 10.0\n\
                   passagers = 3\nembarcations = 1\nportee_bruit = 0.0\n\
                   [navire.coque]\nseuils = [10.0, 30.0]\n\
                   [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";
    let groupe = |y: f32| {
        format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146500.0\ny = {y}\n\
             membres = [\"chef-de-groupe\", \"fusilier\", \"fusilier\"]\n"
        )
    };
    let objets = format!(
        r#"
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "essai-navires-petit"
nom = "petit"

[[scenario.navires]]
zone = "LAMB93"
x = 0.0
y = 0.0
type = "essai-navires-engin"
a_bord = "petit"

{}{}"#,
        groupe(6837060.0),
        groupe(6837090.0)
    );
    let textes = "navire-essai-navires-engin = Engin\nnavire-essai-navires-petit = Petit\n";
    let fichiers = [("navires/essai-navires-petit.toml", vedette), ("locales/fr/essai.ftl", textes)];
    let mut a = monde_de(scenario_avec(&objets, &fichiers).unwrap());
    let v = navires(&mut a);
    let (petit, engin) = (v[0].0, v[1].0);
    let u: Vec<u32> = unites(&mut a).iter().map(|u| u.0).collect();
    assert_eq!(u.len(), 6);
    let greve = Pos::new(146, 6837, 0.0, -495.0);
    donner(&mut a, u.iter().copied().chain([petit]).collect(), Consigne::Rembarquer { navire: petit, plage: greve });
    attendre(&mut a, 1600, "le premier groupe à bord", |a| {
        unites(a).iter().filter(|u| u.1 == Some(petit)).count() == 3
    });
    app::avancer_de(&mut a, 60);
    let bord = unites(&mut a);
    assert!(bord[..3].iter().all(|u| u.1 == Some(petit)) && bord[3..].iter().all(|u| u.1.is_none()), "{bord:?}");
    assert!(commun::alertes(&a).contains(&(petit, GenreAlerte::NavirePlein)));
    assert!(matches!(etat(&mut a, engin).0, OrdreNavire::Navette(n) if n.etape == EtapeNavette::AuNavire));
    // Le second renonce : l'engin rentre.
    donner(&mut a, u[3..].to_vec(), Consigne::Tenir);
    attendre(&mut a, 120, "au radier", |a| navires(a)[1].3 == Some(petit));
    assert!(!commun::alertes(&a).contains(&(petit, GenreAlerte::NavirePlein)));
}

/// Deux dépôts sur la grève, un navire qui prend 100 t : l'engin vide le premier, palettes comprises, sauf son conteneur,
/// que rien n'y lève, et rentre au radier ; du second, il ne rapporte que ce qui tient, puis le navire plein le dit.
#[test]
fn les_stocks_d_une_greve_reviennent_a_bord() {
    let caboteur = "[navire]\nvitesse = 35.0\nvirage = 2.0\ntirant_eau = 3.0\nlongueur = 60.0\nlargeur = 10.0\n\
                    passagers = 3\nembarcations = 1\ncharge = 100000.0\nportee_bruit = 0.0\n\
                    [navire.coque]\nseuils = [10.0, 30.0]\n\
                    [navire.coque.reparation]\ncout = { \"pieces-detachees\" = 100.0 }\nduree = 2.0\n";
    let objets = r#"
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6836300.0
type = "essai-navires-caboteur"
nom = "caboteur"

[[scenario.navires]]
zone = "LAMB93"
x = 0.0
y = 0.0
type = "essai-navires-engin"
a_bord = "caboteur"

[[scenario.depots]]
zone = "LAMB93"
x = 146480.0
y = 6837040.0
rayon = 10.0
stocks = { "eau-potable" = 10000.0 }

[[scenario.depots]]
zone = "LAMB93"
x = 146540.0
y = 6837040.0
rayon = 10.0
stocks = { "acier" = 30000.0, "eau-potable" = 90000.0 }
"#;
    let textes = "navire-essai-navires-engin = Engin\nnavire-essai-navires-caboteur = Caboteur\n";
    let fichiers = [("navires/essai-navires-caboteur.toml", caboteur), ("locales/fr/essai.ftl", textes)];
    let mut a = monde_de(scenario_avec(objets, &fichiers).unwrap());
    let v = navires(&mut a);
    let (caboteur, engin) = (v[0].0, v[1].0);
    // Ce qu'il y a dans le dépôt le plus à l'est, ou à l'ouest.
    let depot = |a: &mut App, est: bool| {
        let mut q = a.world_mut().query::<&Depot>();
        let d = q.iter(a.world()).find(|d| (d.pos.local[0] > 0.0) == est).unwrap();
        (d.numero, d.stock.lots.iter().map(|s| s.1).sum::<f32>())
    };
    let cale = |a: &mut App, n| etat(a, n).1.stock.lots.iter().map(|s| s.1).collect::<Vec<f32>>();

    let n = depot(&mut a, false).0;
    let acier = a.world().resource::<Catalogue>().id_ressource("acier").unwrap();
    let mut q = a.world_mut().query::<&mut Depot>();
    let mut d = q.iter_mut(a.world_mut()).find(|d| d.numero == n).unwrap();
    d.stock.ajouter_parts(acier, Parts { palettes: 3000.0, ..Parts::default() });
    d.stock.conteneurs.push(Conteneur { contenu: vec![(acier, 2000.0)] });
    ordre(&mut a, caboteur, Consigne::Reprendre { navire: caboteur, depot: n });
    app::avancer_de(&mut a, 5);
    assert_eq!(navires(&mut a)[1].3, None, "l'engin à l'eau");
    assert!(matches!(etat(&mut a, engin).0, OrdreNavire::Navette(x) if x.depot == Some(n)));
    attendre(&mut a, 1200, "le premier dépôt à bord", |a| cale(a, caboteur).iter().sum::<f32>() == 13_000.0);
    assert_eq!(etat(&mut a, caboteur).1.stock.parts(acier).palettes, 3000.0);
    assert_eq!(depot(&mut a, false).1, 0.0);
    let mut q = a.world_mut().query::<&Depot>();
    assert_eq!(q.iter(a.world()).find(|d| d.numero == n).unwrap().stock.conteneurs.len(), 1);
    attendre(&mut a, 120, "au radier", |a| navires(a)[1].3 == Some(caboteur));

    let n = depot(&mut a, true).0;
    ordre(&mut a, caboteur, Consigne::Reprendre { navire: caboteur, depot: n });
    let a_terre = |o| matches!(o, OrdreNavire::Navette(x) if x.depot == Some(n) && x.etape == EtapeNavette::ATerre);
    attendre(&mut a, 1200, "échoué", |a| a_terre(etat(a, engin).0));
    // Repris d'un instantané, sur plus de threads : le même chargement, au même tick.
    let publication = a.world().resource::<beta1_server::tiles::Donnees>().0.clone();
    let mut m = Monde::new(a.world().resource::<Catalogue>().clone(), publication, "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 16, false);
    app::verifier(&mut b).unwrap();
    for _ in 0..120 {
        commun::avancer_ensemble(&mut a, &mut b, 20);
        if !cale(&mut a, engin).is_empty() {
            break;
        }
    }
    drop(b);
    // Un peu de tout au premier voyage, à pleine charge.
    let pris = cale(&mut a, engin);
    let masse: f32 = pris.iter().sum();
    assert!(pris.len() == 2 && (64_998.0..=65_000.0).contains(&masse), "{pris:?}");
    attendre(&mut a, 2400, "plein", |a| commun::alertes(a).contains(&(caboteur, GenreAlerte::NavirePlein)));
    attendre(&mut a, 1200, "l'engin vide", |a| cale(a, engin).is_empty());
    let (a_bord, reste): (f32, f32) = (cale(&mut a, caboteur).iter().sum(), depot(&mut a, true).1);
    assert!((99_998.0..=100_000.0).contains(&a_bord), "{a_bord} kg à bord");
    assert!((a_bord + reste - 133_000.0).abs() < 1.0, "rien de perdu : {a_bord} + {reste}");
    ordre(&mut a, engin, Consigne::Tenir);
    app::avancer_de(&mut a, 60);
    assert!(!commun::alertes(&a).contains(&(caboteur, GenreAlerte::NavirePlein)));
}

#[test]
fn navire_surcharge_refuse() {
    // Un engin au radier d'un navire qui n'en a pas ; deux régiments sur un PHA.
    let e = scenario(&COMPAGNIE.replace("type = \"pha-mistral\"", "type = \"ctm\"")).unwrap_err();
    assert!(e.contains("n'a pas de radier"), "{e}");
    let deux = format!("{COMPAGNIE}{}", &COMPAGNIE[COMPAGNIE.find("[[scenario.formations]]").unwrap()..]);
    let e = scenario(&deux.replace("\"compagnie-infanterie\"", "\"regiment-infanterie\"")).unwrap_err();
    assert!(e.contains("à pied à bord, 450 places"), "{e}");
}

/// Un PHA et deux ferries à l'ouest de la tile d'essai, une île : ensemble, ils la contournent,
/// mouillent de l'autre côté en rangs espacés, et ne touchent jamais terre.
#[test]
fn une_flotte_contourne_une_ile() {
    let navire = |x: f64, genre: &str| {
        format!("[[scenario.navires]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837500.0\ntype = \"{genre}\"\n\n")
    };
    let flotte = navire(143_000.0, "pha-mistral") + &navire(142_000.0, "ferry") + &navire(141_000.0, "ferry");
    let mut a = monde_de(scenario(&flotte).unwrap());
    let v = navires(&mut a);
    let numeros: Vec<u32> = v.iter().map(|n| n.0).collect();
    let but = Pos::new(150, 6837, 0.0, 0.0);
    let message = OrdreJoueur { origine: 0, unites: numeros, consigne: Consigne::Rejoindre { but } };
    a.world_mut().write_message(message);
    let arrives = |a: &mut App| {
        let mut q = a.world_mut().query::<&OrdreNavire>();
        q.iter(a.world()).all(|o| *o == OrdreNavire::Tenir)
    };
    app::avancer_de(&mut a, 2);
    assert!(!arrives(&mut a));
    let mut tours = 0;
    while !arrives(&mut a) {
        app::avancer_de(&mut a, 40);
        for (n, p, ..) in navires(&mut a) {
            assert_ne!(p.unwrap().normalized().tile, T, "le navire {n} est passé sur l'île");
        }
        tours += 1;
        assert!(tours < 1500, "jamais arrivés : {:?}", navires(&mut a));
    }
    let fin: Vec<Pos> = navires(&mut a).iter().map(|n| n.1.unwrap()).collect();
    for (k, p) in fin.iter().enumerate() {
        assert!(p.distance(but) < 1_500.0, "{p:?}");
        assert!(fin[..k].iter().all(|q| q.distance(*p) > 450.0), "la place d'éviter : {fin:?}");
    }
}

/// Un cours d'eau de 100 m de large traverse la tile d'essai jusqu'à la mer, au sud. Ouvert aux navires avec 3 m
/// d'eau, une barge le remonte ; un caboteur, qui en demande quatre, et toute la flotte sans ce fleuve restent en mer.
#[test]
fn un_fleuve_s_ouvre_selon_le_tirant_d_eau() {
    let navire = |tirant: f32| {
        format!(
            "[navire]\nvitesse = 80.0\nvirage = 20.0\ntirant_eau = {tirant:.1}\nlongueur = 20.0\nlargeur = 5.0\n\
             portee_bruit = 0.0\n[navire.coque]\nseuils = [10.0, 30.0]\n[navire.coque.reparation]\nduree = 2.0\n"
        )
    };
    let a_flot = |x: f64, genre: &str| {
        format!("[[scenario.navires]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6836300.0\ntype = \"{genre}\"\n\n")
    };
    let objets = a_flot(146_550.0, "essai-navires-barge") + &a_flot(146_950.0, "essai-navires-caboteur");
    let (barge, caboteur) = (navire(2.0), navire(3.5));
    let fleuve = "[fleuve]\nprofondeur = 3.0\ntiles = [{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }]\n";
    let fichiers = [
        ("navires/essai-navires-barge.toml", barge.as_str()),
        ("navires/essai-navires-caboteur.toml", caboteur.as_str()),
        ("locales/fr/fleuve.ftl", "navire-essai-navires-barge = Barge\nnavire-essai-navires-caboteur = Caboteur\n"),
        ("fleuves/essai-navires-fleuve.toml", fleuve),
    ];
    let quai = Pos::new(146, 6837, 50.0, 200.0);
    let fin = |fichiers: &[(&str, &str)]| -> Vec<Pos> {
        let d = commun::dossier();
        commun::publication_de(&d, &[&[T]], |t| commun::tile_fleuve(t, 50));
        let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
        let c = scenario_avec(&objets, fichiers).unwrap();
        let mut a = app::app(Monde::new(c, Some(p), "officiel").unwrap(), 1, false);
        app::avancer_de(&mut a, 40);
        for n in navires(&mut a) {
            ordre(&mut a, n.0, Consigne::Rejoindre { but: quai });
        }
        app::avancer_de(&mut a, 2);
        attendre(&mut a, 900, "les navires au mouillage", |a| {
            let mut q = a.world_mut().query::<&OrdreNavire>();
            q.iter(a.world()).all(|o| *o == OrdreNavire::Tenir)
        });
        navires(&mut a).iter().map(|n| n.1.unwrap().normalized()).collect()
    };
    let ouvert = fin(&fichiers);
    assert!(ouvert[0].distance(quai) < 100.0, "la barge est en ville : {ouvert:?}");
    assert_ne!(ouvert[1].tile, T, "le caboteur attend en mer : {ouvert:?}");
    let ferme = fin(&fichiers[..3]);
    assert!(ferme.iter().all(|p| p.tile != T), "sans ce fleuve, personne n'y entre : {ferme:?}");
}

/// Un navire en patrouille passe d'un point à l'autre ; un autre ordre l'arrête (D-02).
#[test]
fn un_navire_patrouille() {
    use beta1_common::protocol::Parcours;
    use beta1_server::commandement::parcours::ParcoursSuivis;
    let navire = "[[scenario.navires]]\nzone = \"LAMB93\"\nx = 143000.0\ny = 6835500.0\ntype = \"ferry\"\n";
    let mut a = monde_de(scenario(navire).unwrap());
    let n = navires(&mut a)[0].0;
    let points = vec![Pos::new(143, 6834, 0.0, 0.0), Pos::new(142, 6834, 0.0, 0.0)];
    let ordonner = |a: &mut App, consigne: Consigne| {
        a.world_mut().write_message(OrdreRecu { origine: 0, cible: Cible::Unites(vec![n]), consigne });
        app::avancer_de(a, 2);
    };
    let etape = |a: &App| a.world().resource::<ParcoursSuivis>().0.first().map(|s| s.etapes.etape);
    ordonner(&mut a, Consigne::Parcourir(Parcours { points, boucle: true }));
    for attendue in [1, 0, 1] {
        attendre(&mut a, 1_200, "le point suivant", |a| etape(a) == Some(attendue));
    }
    ordonner(&mut a, Consigne::Tenir);
    assert_eq!(etape(&a), None);
}

/// Chaque navire a sa route à son tour, même quand les autres changent sans cesse de but (H-02).
#[test]
fn un_navire_a_sa_route_malgre_les_ordres_des_autres() {
    use beta1_server::navigation::{DELAI_ROUTE, RouteMer};
    let flotte: String = (0..10)
        .map(|k| {
            let x = 143_000 - 1_000 * k;
            format!("[[scenario.navires]]\nzone = \"LAMB93\"\nx = {x}.0\ny = 6837500.0\ntype = \"ferry\"\n\n")
        })
        .collect();
    let mut a = monde_de(scenario(&flotte).unwrap());
    let numeros: Vec<u32> = navires(&mut a).iter().map(|n| n.0).collect();
    let (dernier, autres) = numeros.split_last().unwrap();
    let ordonner = |a: &mut App, unites: Vec<u32>, but: Pos| {
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne: Consigne::Rejoindre { but } });
    };
    let route = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Navire, &RouteMer)>();
        q.iter(a.world()).any(|(n, r)| n.numero == *dernier && !r.pas.is_empty())
    };
    let mut delai = 0;
    while !route(&mut a) {
        // De l'autre côté de l'île : une route à calculer.
        ordonner(&mut a, autres.to_vec(), Pos::new(152, 6837, delai as f32, 0.0));
        if delai == 0 {
            ordonner(&mut a, vec![*dernier], Pos::new(150, 6837, 0.0, 0.0));
        }
        app::avancer_de(&mut a, 1);
        delai += 1;
        assert!(delai <= DELAI_ROUTE + 3, "toujours pas de route");
    }
    assert!(delai > DELAI_ROUTE, "la route a été calculée");
}

/// Le cargo d'essai et son hélicoptère, au nord de deux bassins : de l'un à l'autre, il faut doubler un cap.
fn haute_mer() -> App {
    let passage = |id: &str, (ix, iy): (i32, i32), suite: &str| {
        let g = geo_de(Pos::new(ix, iy, 0.0, 0.0)).unwrap();
        format!("[[ocean.passages]]\nid = \"{id}\"\nlatitude = {:.5}\nlongitude = {:.5}\n{suite}\n", g.lat, g.lon)
    };
    let porte =
        |bassin: &str| format!("porte = {{ zone = \"LAMB93\", bassin = \"{bassin}\" }}\nvers = [\"cap-d-essai\"]\n");
    let ocean = passage("essai-nord", (141, 6835), &porte("essai-nord"))
        + &passage("essai-sud", (141, 6831), &porte("essai-sud"))
        + &passage("cap-d-essai", (138, 6833), "vers = [\"iroise\"]\n");
    let cargo = "[navire]\nvitesse = 100.0\nvirage = 20.0\ntirant_eau = 6.0\nlongueur = 100.0\nlargeur = 20.0\n\
                 portee_bruit = 0.0\n\n[navire.pont]\nhauteur = 12.0\nspots = [[0.0, 0.0]]\n\
                 [navire.coque]\nseuils = [10.0, 30.0]\n[navire.coque.reparation]\nduree = 2.0\n";
    let objets = "[[scenario.navires]]\nzone = \"LAMB93\"\nx = 143500.0\ny = 6835500.0\n\
                  type = \"essai-navires-cargo\"\nnom = \"cargo\"\n\n[[scenario.aeronefs]]\nzone = \"LAMB93\"\n\
                  x = 143500.0\ny = 6835500.0\ntype = \"nh90-caiman-tth\"\npont = \"cargo\"\n";
    let fichiers = [
        ("oceans/essai-navires-large.toml", ocean.as_str()),
        ("navires/essai-navires-cargo.toml", cargo),
        ("locales/fr/cargo.ftl", "navire-essai-navires-cargo = Cargo\n"),
    ];
    monde_de(scenario_avec(objets, &fichiers).unwrap())
}

/// Le seul navire du monde : son numéro, sa traversée.
fn traversee(a: &mut App) -> (u32, Traversee) {
    let mut q = a.world_mut().query::<(&Navire, &Traversee)>();
    q.iter(a.world()).map(|(n, x)| (n.numero, x.clone())).next().unwrap()
}

/// Le seul aéronef du monde.
fn helico(a: &mut App) -> (u32, Vol, OrdreVol) {
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &OrdreVol)>();
    q.iter(a.world()).map(|(x, v, o)| (x.numero, *v, *o)).next().unwrap()
}

/// Envoyé dans l'autre bassin, il va à sa porte, quitte les tiles, y revient à l'heure dite par l'autre porte et
/// finit sa route. L'hélicoptère posé sur son pont traverse avec lui : en haute mer, il ne décolle pas.
#[test]
fn un_navire_traverse_la_haute_mer() {
    let mut a = haute_mer();
    let (n, but) = (navires(&mut a)[0].0, Pos::new(143, 6830, 0.0, 0.0));
    let (h, depart, _) = helico(&mut a);
    ordre(&mut a, n, Consigne::Rejoindre { but });
    app::avancer_de(&mut a, 2);
    let (_, t) = traversee(&mut a);
    assert!(!t.au_large() && t.porte.is_some() && t.route.len() == 3, "{t:?}");
    attendre(&mut a, 600, "prendre le large", |a| navires(a)[0].1.is_none());
    let (_, t) = traversee(&mut a);
    assert!(t.au_large() && t.but == Some(but), "{t:?}");
    ordre(&mut a, h, Consigne::Rejoindre { but: depart.pos });
    app::avancer_de(&mut a, 40);
    let (_, v, o) = helico(&mut a);
    assert_eq!((v.phase, o), (PhaseVol::Pose, OrdreVol::Tenir));
    attendre(&mut a, 600, "revenir dans les tiles", |a| navires(a)[0].1.is_some());
    let tick = a.world().resource::<app::Tick>().0;
    assert!((t.arrivee..=t.arrivee + 20).contains(&tick), "attendu à {}, au tick {tick}", t.arrivee);
    app::avancer_de(&mut a, 20);
    let alertes = &a.world().resource::<Alertes>().liste;
    assert!(alertes.iter().any(|x| x.genre == GenreAlerte::FinDeTraversee && x.unite == n), "{alertes:?}");
    attendre(&mut a, 600, "arriver", |a| etat(a, n).0 == OrdreNavire::Tenir);
    let p = navires(&mut a)[0].1.unwrap();
    assert!(p.distance(but) < 10.0, "{p:?}");
    assert!(helico(&mut a).1.pos.distance(p) < 1.0, "l'hélicoptère est resté sur le pont");
}

/// En haute mer, `Tenir` l'arrête sur place ; envoyé d'où il vient, il fait demi-tour et rentre par la même porte.
#[test]
fn un_ordre_deroute_un_navire_en_haute_mer() {
    let mut a = haute_mer();
    let n = navires(&mut a)[0].0;
    ordre(&mut a, n, Consigne::Rejoindre { but: Pos::new(143, 6830, 0.0, 0.0) });
    attendre(&mut a, 600, "prendre le large", |a| navires(a)[0].1.is_none());
    app::avancer_de(&mut a, 400);
    ordre(&mut a, n, Consigne::Tenir);
    app::avancer_de(&mut a, 2);
    let (_, arrete) = traversee(&mut a);
    assert!(arrete.au_large() && arrete.but.is_none() && arrete.route.len() == 2, "{arrete:?}");
    assert!(arrete.fait > 400.0, "{arrete:?}");
    app::avancer_de(&mut a, 200);
    assert_eq!(traversee(&mut a).1, arrete, "il n'a pas bougé");
    let mut q = a.world_mut().query::<(&Navire, &Traversee, &Cale)>();
    let x = q.iter(a.world()).next().unwrap();
    let a_bord = Embarques { unites: 3, embarcations: 1, colons: 7, convoi: None };
    let vue = traversee_vue(a.world().resource::<Catalogue>(), x, a_bord, 0).unwrap();
    assert!(vue.au_large && vue.but.is_none() && vue.etapes.len() == 2, "{vue:?}");
    assert_eq!((vue.unites, vue.embarcations, vue.colons), (3, 1, 7));

    ordre(&mut a, n, Consigne::Rejoindre { but: Pos::new(143, 6835, 0.0, 0.0) });
    app::avancer_de(&mut a, 2);
    let (_, retour) = traversee(&mut a);
    assert_eq!(retour.route.first(), arrete.route.last(), "il tourne le dos au cap : {retour:?}");
    attendre(&mut a, 600, "rentrer", |a| navires(a)[0].1.is_some());
    let p = navires(&mut a)[0].1.unwrap();
    assert!(p.distance(Pos::new(141, 6835, 0.0, 0.0)) < 100.0, "par la porte du nord : {p:?}");
}

/// Les océans du mod `base` : chaque territoire a sa porte, et les routes ont les durées qu'on attend d'un navire
/// de 19 nœuds.
#[test]
fn les_routes_du_monde() {
    let c = scenario("").unwrap();
    let o = c.oceans().unwrap();
    for (zone, nom) in (0u8..).zip(beta1_common::geo::ZONES) {
        assert!(o.passages().iter().any(|p| p.porte.is_some_and(|x| x.zone == zone)), "{nom} : pas de porte");
    }
    let ici = |zone, lat, lon| dans_zone(zone, Geo { lat, lon }).unwrap();
    let (brest, marseille) = (ici(0, 48.3, -4.6), ici(0, 43.25, 5.3));
    assert!(!o.separes(brest, ici(0, 51.05, 2.3)) && !o.separes(brest, ici(0, 43.5, -1.6)), "l'Atlantique");
    assert!(!o.separes(marseille, ici(0, 41.9, 8.7)) && !o.separes(marseille, ici(0, 42.7, 9.5)), "la Méditerranée");
    let vitesse = 9.8;
    let jours = |de: Pos, a: Pos| {
        assert!(o.separes(de, a));
        let sorties: Vec<(u16, f64)> = o.sorties(de).into_iter().map(|(k, d)| (k, f64::from(d / vitesse))).collect();
        o.duree(&o.route(&sorties, o.entree(a).unwrap(), vitesse).unwrap(), 0.0, vitesse) / 86_400.0
    };
    let (martinique, reunion) = (ici(1, 14.6, -61.1), ici(3, -20.9, 55.3));
    for (de, a, attendu) in [
        (brest, marseille, 3.0..5.0),
        (brest, martinique, 6.0..9.0),
        (brest, ici(2, 4.9, -52.2), 6.0..9.5),
        (brest, ici(5, 46.8, -56.2), 3.5..5.5),
        (brest, reunion, 13.0..17.0),
        (reunion, ici(4, -12.8, 45.2), 1.0..3.0),
    ] {
        let j = jours(de, a);
        assert!(attendu.contains(&j), "{de:?} à {a:?} : {j:.1} jours, attendu {attendu:?}");
        assert!((jours(a, de) - j).abs() < 1.0, "le retour");
    }
}
