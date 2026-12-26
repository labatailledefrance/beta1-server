//! Abris, froid et chaleur (A-17, A-11) : une tente loge un groupe, chauffée au bois du dépôt ; un
//! isolé a froid, sauf dans une base tenue ; la chaleur donne soif, moins à l'abri ; qui loge mange chaud ;
//! déterminisme et reprise.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::MeteoLocale;
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::constructions::Construction;
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::{Depot, Ferme};
use beta1_server::meteo::{Horloge, Meteo};
use beta1_server::ressenti::{COUVERTURE, VETEMENTS};
use beta1_server::sante::Sante;
use beta1_server::sante::abris::Loges;
use beta1_server::tiles::Donnees;
use beta1_server::unites::{Mobile, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
/// Numéros (à partir de 1) : trois fantassins à côté d'une tente et d'un dépôt, puis un isolé, loin de
/// tout.
const ISOLE: u32 = 4;
/// Rayon de la tente (m), celui de `base`.
const RAYON: f32 = 12.0;

const GEL: MeteoLocale = MeteoLocale { temperature: -5, ..MeteoLocale::CALME };
const CANICULE: MeteoLocale = MeteoLocale { temperature: 38, humidite: 50, ..MeteoLocale::CALME };

/// Le mod `base`, et un scénario à lui : la tente et le dépôt sont là au départ.
fn catalogue() -> Catalogue {
    let d = commun::dossier();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base");
    std::os::unix::fs::symlink(&base, d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-abris/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-abris/mod.toml"),
        "id = \"essai-abris\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.join("essai-abris/scenarios/officiel.toml"),
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["chef-de-groupe", "fusilier", "fusilier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146800.0
y = 6837800.0
membres = ["fusilier"]
[[scenario.depots]]
zone = "LAMB93"
x = 146420.0
y = 6837600.0
rayon = 60.0
stocks = { "eau-potable" = 1000.0, "vetements-chauds" = 20.0, "couvertures" = 20.0, "bois" = 100.0 }
[[scenario.constructions]]
type = "tente"
zone = "LAMB93"
x = 146400.0
y = 6837609.0
"#,
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-abris".to_owned()]).unwrap()
}

fn monde(m: MeteoLocale, threads: usize) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let mut a = app::app(Monde::new(catalogue(), Some(p), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 2);
    commun::meteo(&mut a, m);
    app::avancer_de(&mut a, secondes(15));
    a
}

fn personnes(a: &mut App) -> Vec<(u32, Pos, Sante)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Sante)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, m, s)| (u.numero, m.pos, *s)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn stock(a: &mut App, id: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(id).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).map(|d| d.quantite(r)).sum()
}

#[test]
fn une_tente_loge_et_se_chauffe_au_bois() {
    let mut a = monde(GEL, 2);
    let tente = {
        let mut q = a.world_mut().query::<&Construction>();
        let c = q.single(a.world()).unwrap();
        (c.numero, c.pos)
    };
    let gens = personnes(&mut a);
    assert_eq!(gens.len(), 4);
    // Ceux qui se tiennent autour d'elle, et eux seuls.
    let voulus: Vec<(u32, u32)> =
        gens.iter().filter(|g| g.1.distance(tente.1) <= RAYON).map(|g| (g.0, tente.0)).collect();
    assert!(!voulus.is_empty() && voulus.iter().all(|x| x.0 != ISOLE), "{voulus:?}");
    let loges: Vec<_> = a.world().resource::<Loges>().0.iter().map(|(n, c)| (*n, *c)).collect();
    assert_eq!(loges, voulus);
    // Chacun prend au dépôt de quoi se couvrir, et sa part de bois pour une heure.
    let t = a.world().resource::<Tick>().0;
    for (n, _, s) in &gens {
        let (loge, servi) = (voulus.iter().any(|x| x.0 == *n), *n != ISOLE);
        assert_eq!(s.equipement, if servi { VETEMENTS | COUVERTURE } else { 0 }, "unité {n}");
        assert_eq!(s.chauffe > t, loge, "unité {n}");
        assert!(s.chauffe <= t + secondes(3600));
    }
    assert_eq!(stock(&mut a, "bois"), 100.0 - voulus.len() as f32);
    assert_eq!(stock(&mut a, "couvertures"), 17.0);
}

#[test]
fn la_chaleur_donne_soif_moins_a_l_abri() {
    let soifs = |m| {
        let mut a = monde(m, 1);
        let avant = personnes(&mut a);
        app::avancer_de(&mut a, secondes(60));
        let loges = a.world().resource::<Loges>().0.clone();
        let apres = personnes(&mut a);
        let de = |v: &[(u32, Pos, Sante)], n: u32| v.iter().find(|x| x.0 == n).unwrap().2.soif;
        let soif = |n: u32| de(&apres, n) - de(&avant, n);
        (soif(*loges.keys().next().unwrap()), soif(ISOLE))
    };
    let (_, calme) = soifs(MeteoLocale::CALME);
    let (loge, isole) = soifs(CANICULE);
    assert!(isole > 2.0 * calme, "{isole} contre {calme}");
    assert!(calme < loge && loge < isole, "{calme}, {loge}, {isole}");
    // Aucun bois ne brûle quand il fait chaud.
    let mut a = monde(CANICULE, 1);
    assert_eq!(stock(&mut a, "bois"), 100.0);
}

#[test]
fn qui_loge_mange_chaud() {
    let mut a = monde(MeteoLocale::CALME, 2);
    let chaud = a.world().resource::<Catalogue>().repas_chaud().unwrap();
    let tente = a.world_mut().query::<&Construction>().single(a.world()).unwrap().pos;
    let loges = a.world().resource::<Loges>().0.clone();
    assert!(!loges.is_empty());
    let affamer = |a: &mut App| {
        a.world_mut().query::<&mut Sante>().iter_mut(a.world_mut()).for_each(|mut s| (s.faim, s.moral) = (0.45, 0.5));
    };
    // Sans vivres frais, ils attendent d'avoir assez faim pour leur ration.
    affamer(&mut a);
    app::avancer_de(&mut a, secondes(3));
    assert!(personnes(&mut a).iter().all(|x| x.2.faim >= 0.45));
    // Un dépôt en reçoit : ils mangent, et gardent leurs rations.
    a.world_mut().spawn(Depot::fixe(9_000, tente, 60.0, vec![(chaud.ressource, 100.0)]));
    affamer(&mut a);
    let rations = |a: &mut App| personnes(a).iter().map(|x| x.2.provisions.rations).sum::<f32>();
    let avant = rations(&mut a);
    app::avancer_de(&mut a, secondes(3));
    for (n, _, s) in personnes(&mut a) {
        if loges.contains_key(&n) {
            assert!(s.faim < 0.01 && s.moral > 0.55, "{n} : {s:?}");
        } else {
            assert!(s.faim >= 0.45 && s.moral < 0.55, "{n} : {s:?}");
        }
    }
    assert_eq!(rations(&mut a), avant);
    let d = a.world_mut().query::<&Depot>().iter(a.world()).find(|d| d.numero == 9_000).unwrap().clone();
    assert!((d.quantite(chaud.ressource) - (100.0 - chaud.quantite * loges.len() as f32)).abs() < 0.01);
}

/// Les bâtiments d'une base logent ceux qui se tiennent dans son emprise, une fois tenue.
#[test]
fn une_base_tenue_loge_ses_soldats() {
    let p = commun::ouvrir(&[&[T]]);
    let base = Pos { tile: T, local: [300.0, 300.0] };
    commun::ecrire_lieux(&p.racine, "militaire", &[("Quartier d'essai", base)]);
    let mut a = app::app(Monde::new(catalogue(), Some(p), "officiel").unwrap(), 2, false);
    app::avancer_de(&mut a, secondes(15));
    assert!(personnes(&mut a).iter().all(|x| x.1.distance(base) < 500.0));
    let loges = |a: &App| a.world().resource::<Loges>().0.clone();
    let sous_la_tente = loges(&a);
    assert!(!sous_la_tente.is_empty() && !sous_la_tente.contains_key(&ISOLE), "sans garnison : {sous_la_tente:?}");
    commun::sans_garnison(&mut a, "base-militaire");
    app::avancer_de(&mut a, secondes(12));
    let tous = loges(&a);
    assert_eq!((tous.len(), tous.get(&ISOLE)), (personnes(&mut a).len(), Some(&0)), "{tous:?}");
    assert!(sous_la_tente.iter().all(|(n, c)| tous.get(n) == Some(c)), "la tente d'abord");
}

/// Près d'une mairie reprise, l'habitant loge les blessés de guerre, et eux seuls : ils y mangent chaud.
#[test]
fn un_blesse_de_guerre_loge_chez_l_habitant() {
    let mut a = monde(MeteoLocale::CALME, 2);
    let chaud = a.world().resource::<Catalogue>().repas_chaud().unwrap();
    let ou = personnes(&mut a).iter().find(|x| x.0 == ISOLE).unwrap().1;
    let mairie = Depot::fixe(9_001, ou, 60.0, vec![(chaud.ressource, 100.0)]);
    a.world_mut().spawn((Depot { mairie: true, ..mairie }, Ferme));
    app::avancer_de(&mut a, secondes(12));
    assert!(!a.world().resource::<Loges>().0.contains_key(&ISOLE), "un soldat valide campe dehors");
    for (u, mut s) in a.world_mut().query::<(&Unite, &mut Sante)>().iter_mut(a.world_mut()) {
        (s.blesse_guerre, s.faim) = (u.numero == ISOLE, 0.45);
    }
    app::avancer_de(&mut a, secondes(12));
    assert_eq!(a.world().resource::<Loges>().0.get(&ISOLE), Some(&9_001));
    let faim = personnes(&mut a).iter().find(|x| x.0 == ISOLE).unwrap().2.faim;
    assert!(faim < 0.01, "{faim}");
}

#[test]
fn meme_hash_et_reprise() {
    let mut a = monde(GEL, 1);
    let b = monde(GEL, 8);
    assert_eq!(a.world().resource::<StateHash>().0, b.world().resource::<StateHash>().0);
    let mut m = Monde::new(catalogue(), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 2, false);
    app::verifier(&mut c).unwrap();
    // La météo et l'heure ne sont pas de l'état : les mêmes, comme le serveur les relit au démarrage.
    c.world_mut().resource_mut::<Meteo>().prevision = a.world().resource::<Meteo>().prevision.clone();
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(20));
}
