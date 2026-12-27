//! La partie officielle là où elle commence (G-06), sur ses vraies tiles : la base d'Ouessant, la flotte au mouillage en mer
//! d'Iroise, la batterie de Roscanvel. Rien n'est posé dans l'eau, dans un mur ni à sec, et rien ne se plaint.

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_server::aeronefs::avion::Avion;
use beta1_server::aeronefs::{Aeronef, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::Construction;
use beta1_server::controle::{Controle, PERIODE};
use beta1_server::navires::{Nage, Navire, profondeur};
use beta1_server::tiles::terrain::{P_EAU, P_PIETON, Terrain, case};
use beta1_server::tiles::{TileActive, TilesActives};
use beta1_server::unites::{Dedans, Mobile, Unite};

/// Lampaul, à Ouessant : la commune entière est tenue au départ.
const LAMPAUL: TileId = TileId { ix: 102, iy: 6848 };
const OUESSANT: u32 = 29_155;
/// Basse mer de vive-eau en mer d'Iroise (cm, système du relief).
const BASSE_MER: i32 = -400;

/// Le scénario officiel sans l'outre-mer, dont le jeu d'essai n'a pas les tiles : le serveur y refuserait des
/// constructions.
fn metropole() -> Catalogue {
    let mut t: toml::Table = commun::fichier_de_base("scenarios/officiel.toml", &[]).parse().unwrap();
    let ici = |x: &toml::Value| x.get("zone").and_then(toml::Value::as_str).is_none_or(|z| z == "LAMB93");
    for (_, v) in t["scenario"].as_table_mut().unwrap() {
        if let Some(liste) = v.as_array_mut() {
            liste.retain(ici);
        }
    }
    commun::avec_scenario("metropole", &toml::to_string(&t).unwrap())
}

/// La partie, au premier calcul de la vue contrôle ; `None` sans le jeu d'essai.
pub(crate) fn partie() -> Option<App> {
    let p = commun::publication_de_brest()?;
    assert!(p.contient(LAMPAUL), "le jeu d'essai n'a pas Ouessant");
    let mut a = app::app(Monde::new(metropole(), Some(p), "officiel").unwrap(), 4, false);
    for _ in 0..=PERIODE {
        app::avancer_de(&mut a, 1);
        assert!(
            a.should_exit().is_none(),
            "le serveur refuse le scénario au tick {}",
            a.world().resource::<app::Tick>().0
        );
    }
    Some(a)
}

/// Le terrain de la tile de `p`, si elle est active.
fn terrain(a: &App, p: Pos) -> Option<&Terrain> {
    let e = a.world().resource::<TilesActives>().0.get(&p.normalized().tile)?;
    Some(&*a.world().get::<TileActive>(*e)?.terrain)
}

#[test]
fn la_partie_officielle_commence_sans_accroc() {
    let Some(mut a) = partie() else { return };
    let c = a.world().resource::<Catalogue>().clone();
    let mut ecarts = Vec::new();

    let scenario = c.scenario("officiel").unwrap();
    let mut q = a.world_mut().query::<&Construction>();
    let baties: Vec<&Construction> = q.iter(a.world()).collect();
    if baties.len() != scenario.constructions.len() {
        ecarts.push(format!("{} constructions sur {}", baties.len(), scenario.constructions.len()));
    }
    ecarts
        .extend(baties.iter().filter(|x| x.travail < x.duree).map(|x| format!("construction {} pas bâtie", x.numero)));

    let mut q = a.world_mut().query_filtered::<(&Unite, &Mobile), Without<Dedans>>();
    let unites: Vec<(u32, u16, Pos)> = q.iter(a.world()).map(|(u, m)| (u.numero, u.genre.0, m.pos)).collect();
    assert!(unites.len() > 100, "{} unités à terre", unites.len());
    for (numero, genre, pos) in unites {
        let p = pos.normalized();
        let passage = terrain(&a, p).and_then(|t| t.passage.get(case(p.local)?).copied());
        if passage.is_none_or(|x| x & P_PIETON == 0 || x & P_EAU != 0) {
            let nom = &c.unites()[usize::from(genre)].id;
            ecarts.push(format!("{nom} {numero} en {p:?} : passage {passage:?}"));
        }
    }

    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Avion)>();
    for (x, v, avion) in q.iter(a.world()) {
        if avion.bloque || (avion.emplacement.is_none() && avion.porte_avions.is_none()) {
            ecarts.push(format!("avion {} sans place en {:?}", x.numero, v.pos));
        }
    }

    let mut q = a.world_mut().query::<(&Navire, &Nage)>();
    let navires: Vec<(Navire, Nage)> = q.iter(a.world()).map(|(n, x)| (*n, *x)).collect();
    assert!(navires.len() > 50, "{} navires à flot", navires.len());
    for (n, nage) in navires {
        let t = c.navire(n.genre).unwrap();
        let p = nage.pos.normalized();
        let eau = terrain(&a, p).and_then(|x| profondeur(x, p.local, BASSE_MER, None));
        if nage.echoue || eau.is_none_or(|e| (e as f32) < 100.0 * t.tirant_eau) {
            ecarts.push(format!("{} {} en {p:?} : {eau:?} cm d'eau à basse mer", t.id, n.numero));
        }
    }

    ecarts.extend(commun::alertes(&a).into_iter().map(|(u, g)| format!("alerte {g:?} de {u}")));

    // Reprise dès le départ : verte en vue contrôle.
    let e = a.world().resource::<Controle>().etat.clone().expect("la vue contrôle");
    let ouessant = &e.communes.iter().find(|(x, _)| x.code == OUESSANT).expect("Ouessant").0;
    if (ouessant.zombies, ouessant.corps, ouessant.mairie) != (0, 0, true) {
        ecarts.push(format!("Ouessant n'est pas verte : {ouessant:?}"));
    }
    assert!(ecarts.is_empty(), "{} écarts\n{}", ecarts.len(), ecarts.join("\n"));
}
