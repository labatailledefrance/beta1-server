//! Sécurité d'une commune reprise (G-06) : les groupes d'une formation vont à ses zombies, chacun aux siens, sans toucher à
//! ceux de la commune voisine ; la commune sans zombie est dite sûre, et ils se tiennent près de sa mairie. Une horde
//! trop nombreuse est laissée, et une alerte le dit. Une tile inerte qui a des zombies est allée voir. Même hash à 1 et 4
//! threads, et après une reprise.

mod commun;

use std::collections::BTreeSet;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::communes::{Commune, Communes};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::commandement::{Cible, OrdreRecu, Organigramme};
use beta1_server::determinisme::StateHash;
use beta1_server::meteo::Horloge;
use beta1_server::securite::PAR_COMBATTANT;
use beta1_server::tiles::{Donnees, Publication, TilesActives};
use beta1_server::unites::{Mobile, Ordre, Unite};
use beta1_server::zombies::{Stocks, Zombie, Zombies};

/// Partagée entre deux communes : [`ICI`] à l'ouest (x < 0), [`VOISINE`] à l'est. Bâtie pour x < -300, une rivière
/// en y = 0.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Seule [`ICI`] y a des habitants ; endormie au départ, à 2 km : personne n'y est.
const LOIN: TileId = TileId { ix: 146, iy: 6839 };
const ICI: u32 = 29_240;
const VOISINE: u32 = 29_042;
/// Mairie de [`ICI`].
const MAIRIE: Pos = Pos { tile: T, local: [-200.0, 60.0] };
/// Une section : son commandement (0) et ses trois groupes de combat (1 à 3), de neuf soldats.
const GROUPES: [u32; 3] = [1, 2, 3];
const SOLDATS: usize = 9;

fn en(x: f32, y: f32) -> Pos {
    Pos { tile: T, local: [x, y] }
}

fn monde(threads: usize) -> App {
    let racine = commun::dossier();
    commun::publication_de(&racine, &[&[T, LOIN]], |t| commun::tile_communes(t, ICI, VOISINE));
    let commune = |code, mairie| Commune {
        code,
        nom: format!("Commune {code}"),
        mairie: Some(mairie),
        centrale: None,
        usine: None,
        voisines: Vec::new(),
    };
    let communes = vec![commune(VOISINE, en(200.0, 60.0)), commune(ICI, MAIRIE)];
    commun::ecrire_communes(&racine, &Communes::new(vec![], vec![], communes).unwrap());
    commun::ecrire_fragments(&racine, &[(T, &[(VOISINE, 50), (ICI, 50)]), (LOIN, &[(ICI, 100)])]);
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.formations]]
formation = "section-infanterie"
zone = "LAMB93"
x = 146300.0
y = 6837600.0
"#;
    let catalogue = commun::avec_scenario("securite", scenario);
    let m = Monde::new(catalogue, Some(Arc::new(Publication::ouvrir(&racine, 2).unwrap())), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn poser(a: &mut App, id: u32, p: Pos) {
    let e = a.world().resource::<TilesActives>().0[&p.tile];
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    z.occupation[beta1_server::tiles::terrain::case(p.local).unwrap()] += 1;
    z.liste.push(Zombie::new(id, genre, p.local, 0.0));
}

/// Vivants, par identifiant.
fn vivants(a: &mut App) -> BTreeSet<u32> {
    let mut q = a.world_mut().query::<&Zombies>();
    q.iter(a.world()).flat_map(|z| z.liste.iter().map(|x| x.id)).collect()
}

fn ordonner(a: &mut App, cible: Cible, consigne: Consigne) {
    a.world_mut().write_message(OrdreRecu { origine: 0, cible, consigne });
}

/// La section entière sécurise [`ICI`].
fn securiser(a: &mut App) {
    ordonner(a, Cible::Formation(0), Consigne::Securiser { zone: en(-150.0, 100.0) });
}

/// Unités de la formation `n` : numéro, position, but de leur ordre.
fn soldats(a: &mut App, n: u32) -> Vec<(u32, Pos, Option<Pos>)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    let mut v: Vec<_> =
        q.iter(a.world()).filter(|(u, ..)| u.formation == n).map(|(u, m, o)| (u.numero, m.pos, o.but())).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

/// But du premier de chaque groupe.
fn buts(a: &mut App) -> Vec<Option<Pos>> {
    GROUPES.iter().map(|&n| soldats(a, n)[0].2).collect()
}

/// Alertes de la commune, en cours.
fn alertes(a: &App) -> Vec<(u32, GenreAlerte)> {
    let siennes = [GenreAlerte::CommuneSure, GenreAlerte::HordeTropForte];
    commun::alertes(a).into_iter().filter(|x| siennes.contains(&x.1)).collect()
}

#[test]
fn chaque_groupe_a_sa_cible_puis_la_commune_est_sure() {
    let mut a = monde(2);
    let trois = [en(-280.0, 330.0), en(-200.0, 400.0), en(-60.0, 330.0)];
    for (k, &p) in trois.iter().enumerate() {
        poser(&mut a, 1000 + k as u32, p);
    }
    // Hors de la commune, et hors de portée du bruit des tirs.
    poser(&mut a, 2000, Pos { tile: T, local: [480.0, 20.0] });
    securiser(&mut a);
    app::avancer_de(&mut a, secondes(1) + 1);
    // Deux groupes ne vont pas au même.
    let vises: BTreeSet<usize> = buts(&mut a)
        .into_iter()
        .map(|b| trois.iter().position(|p| p.distance(b.unwrap()) < 60.0).expect("un des trois"))
        .collect();
    assert_eq!(vises.len(), 3);
    assert!(alertes(&a).is_empty());
    for _ in 0..240 {
        app::avancer_de(&mut a, secondes(1));
        if alertes(&a).contains(&(ICI, GenreAlerte::CommuneSure)) {
            break;
        }
    }
    assert_eq!(alertes(&a), [(ICI, GenreAlerte::CommuneSure)]);
    assert!(vivants(&mut a).is_subset(&[2000].into()), "ceux de la commune sont abattus");
    // Plus rien à faire : près de la mairie.
    app::avancer_de(&mut a, secondes(6));
    for b in buts(&mut a) {
        assert!(b.is_some_and(|b| b.distance(MAIRIE) < 80.0), "{b:?}");
    }
}

#[test]
fn une_horde_trop_nombreuse_est_laissee() {
    let mut a = monde(2);
    let n = SOLDATS * PAR_COMBATTANT + 10;
    let place = |k: usize| en(-100.0 + 3.0 * (k % 8) as f32, 440.0 + 3.0 * (k / 8) as f32);
    for k in 0..n {
        poser(&mut a, 1000 + k as u32, place(k));
    }
    securiser(&mut a);
    app::avancer_de(&mut a, secondes(2) + 1);
    assert_eq!(alertes(&a), [(ICI, GenreAlerte::HordeTropForte)]);
    for b in buts(&mut a) {
        assert!(b.is_some_and(|b| b.distance(MAIRIE) < 80.0), "ils n'y vont pas : {b:?}");
    }
    assert_eq!(vivants(&mut a).len(), n);
}

#[test]
fn une_tile_endormie_est_allee_voir() {
    let mut a = monde(2);
    let k = a.world().resource::<Donnees>().0.as_ref().unwrap().national.rank(LOIN).unwrap();
    a.world_mut().resource_mut::<Stocks>().poser(k, 4);
    securiser(&mut a);
    app::avancer_de(&mut a, secondes(1) + 1);
    // Un seul endroit où aller : tous y vont.
    for b in buts(&mut a) {
        assert!(b.is_some_and(|b| b.tile == LOIN), "{b:?}");
    }
    assert!(alertes(&a).is_empty());
}

#[test]
fn des_unites_isolees_font_un_groupe() {
    let mut a = monde(2);
    let premiers: Vec<u32> = soldats(&mut a, 1).iter().take(3).map(|x| x.0).collect();
    let entier: Vec<u32> = soldats(&mut a, 2).iter().map(|x| x.0).collect();
    let zone = en(-150.0, 100.0);
    ordonner(&mut a, Cible::Unites(premiers.clone()), Consigne::Securiser { zone });
    ordonner(&mut a, Cible::Unites(entier.clone()), Consigne::Securiser { zone });
    app::avancer_de(&mut a, 2);
    let o = a.world().resource::<Organigramme>().clone();
    let qui: Vec<u32> =
        o.formations.iter().filter(|(_, f)| f.consigne == Consigne::Securiser { zone }).map(|(&n, _)| n).collect();
    let neuf = o.prochaine - 1;
    assert_eq!(qui, [2, neuf], "un groupe entier le reste");
    assert_eq!(soldats(&mut a, neuf).iter().map(|x| x.0).collect::<Vec<_>>(), premiers);
    assert_eq!(soldats(&mut a, 2).iter().map(|x| x.0).collect::<Vec<_>>(), entier);
    // Un autre ordre y met fin.
    let but = en(-100.0, 200.0);
    ordonner(&mut a, Cible::Formation(2), Consigne::Rejoindre { but });
    app::avancer_de(&mut a, secondes(3));
    assert!(soldats(&mut a, 2).iter().all(|x| x.2.is_some_and(|b| b.distance(but) < 40.0)));
}

#[test]
fn meme_hash_et_reprise() {
    let (mut a, mut b) = (monde(1), monde(4));
    for x in [&mut a, &mut b] {
        poser(x, 1000, en(-280.0, 330.0));
        poser(x, 1001, en(-60.0, 330.0));
        securiser(x);
    }
    commun::avancer_ensemble(&mut a, &mut b, secondes(20));
    let publication = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(a.world().resource::<beta1_server::catalogue::Catalogue>().clone(), publication, "officiel")
        .unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(40));
    assert_ne!(a.world().resource::<StateHash>().0, 0);
}
