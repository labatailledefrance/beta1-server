//! Engins neufs (A-09) : une usine tenue monte un véhicule, un hélicoptère, un avion ou un navire ; fini, il prend son
//! équipage dans la garnison, au-delà de celle que l'usine exige, et sort là où il a sa place ; sans équipage ou sans
//! place, il attend dans l'usine et une alerte le dit ; déterminisme et reprise.

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, EtatProduction, GenreAlerte, GesteFile, ProductionVue};
use beta1_server::aeronefs::avion::Avion;
use beta1_server::aeronefs::{Aeronef, Reservoir, Vol};
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::Construction;
use beta1_server::lieux::Lieux;
use beta1_server::meteo::Horloge;
use beta1_server::navires::{Nage, Navire};
use beta1_server::production::{EnginAPlacer, Production};
use beta1_server::tiles::Donnees;
use beta1_server::unites::{Mobile, OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
const USINE: Pos = Pos { tile: T, local: [-300.0, 0.0] };
/// Une piste de 760 m sur 30 m, à 60 m au nord du centre de la tile.
const PISTE: ([f32; 2], [f32; 2]) = ([-280.0, 60.0], [480.0, 60.0]);

const LIEU: &str = r#"[lieu]
categorie = "armement"
rayon = 80.0
garnison = 10
recettes = ["ctm", "guepard-terre", "rafale-c", "vt4"]
[lieu.groupes]
ressource = "gazole-routier"
par_heure = 60.0
"#;

/// Une recette d'une minute, faite d'un peu d'acier, qui monte cet engin (TOML) avec deux personnes à bord.
fn recette(engin: &str) -> String {
    format!(
        "[recette]\nintrants = {{ \"acier\" = 6.0 }}\nduree = 1.0\n\
         [recette.engin]\n{engin}\nequipage = 2\nportee = 5000.0\n"
    )
}

/// Une usine, `gardes` sapeurs et de quoi faire deux engins ; `plus` ajouté au scénario.
fn catalogue(gardes: usize, plus: &str) -> Catalogue {
    let membres = vec!["sapeur"; gardes];
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [145, 147], y = [6836, 6838] }}]
[[scenario.groupes]]
zone = "LAMB93"
x = 146200.0
y = 6837500.0
membres = {membres:?}
[[scenario.depots]]
zone = "LAMB93"
x = 146200.0
y = 6837500.0
rayon = 30.0
stocks = {{ "acier" = 12.0, "gazole-routier" = 20.0 }}
{plus}"#
    );
    let recettes = [
        ("recettes/vt4.toml", recette("unite = \"vt4\"")),
        ("recettes/guepard-terre.toml", recette("aeronef = \"guepard-terre\"")),
        ("recettes/rafale-c.toml", recette("aeronef = \"rafale-c\"")),
        ("recettes/ctm.toml", recette("navire = \"ctm\"")),
    ];
    let mut objets: Vec<(&str, &str)> = recettes.iter().map(|(f, r)| (*f, r.as_str())).collect();
    objets.push(("lieux/usine-pieces.toml", LIEU));
    commun::avec_objets("essai-engins", &scenario, &objets)
}

/// Le monde de ce catalogue, à qui un joueur demande de monter cet engin.
fn monde(gardes: usize, plus: &str, engin: &str, threads: usize) -> App {
    let d = commun::dossier();
    let tiles: Vec<TileId> = (145..=147).flat_map(|ix| (6836..=6838).map(move |iy| TileId { ix, iy })).collect();
    commun::publication_de(&d, &[&tiles], |t| {
        if t == T { commun::tile_pistes(t, &[PISTE]) } else { commun::tile_essai(t) }
    });
    commun::ecrire_lieux(&d, "armement", &[("Usine d'essai", USINE)]);
    let p = std::sync::Arc::new(beta1_server::tiles::Publication::ouvrir(&d, 4).unwrap());
    let mut a = app::app(Monde::new(catalogue(gardes, plus), Some(p), "officiel").unwrap(), threads, false);
    let recette = a.world().resource::<Catalogue>().recettes().iter().position(|r| r.id == engin).unwrap() as u16;
    let consigne = Consigne::Produire {
        categorie: commun::indice("armement"),
        rang: 0,
        geste: GesteFile::Ajouter { recette, lots: 0 },
    };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![], consigne });
    a
}

/// L'usine, telle que la voit le client.
fn usine(a: &App) -> ProductionVue {
    a.world().resource::<Production>().vue(a.world().resource::<Lieux>()).into_iter().next().unwrap()
}

/// Les unités de ce type : leur numéro, leur formation, où elles sont.
fn unites(a: &mut App, id: &str) -> Vec<(u32, u32, Pos)> {
    let c = a.world().resource::<Catalogue>();
    let genre = c.unites().iter().position(|t| t.id == id).unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    let miennes = q.iter(a.world()).filter(|(u, _)| usize::from(u.genre.0) == genre);
    let mut v: Vec<_> = miennes.map(|(u, m)| (u.numero, u.formation, m.pos)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn genres(a: &App) -> Vec<GenreAlerte> {
    commun::alertes(a).into_iter().map(|x| x.1).collect()
}

/// Un véhicule sort avec deux des douze sapeurs, et forme son propre groupe ; le suivant attend un équipage : les dix qui
/// restent tiennent l'usine.
#[test]
fn un_vehicule_part_avec_son_equipage() {
    let mut a = monde(12, "", "vt4", 1);
    app::avancer_de(&mut a, secondes(35));
    assert_eq!((unites(&mut a, "vt4").len(), unites(&mut a, "sapeur").len()), (0, 12), "rien avant la fin du lot");
    app::avancer_de(&mut a, secondes(30));
    let (vehicules, sapeurs) = (unites(&mut a, "vt4"), unites(&mut a, "sapeur"));
    assert_eq!((vehicules.len(), sapeurs.len(), usine(&a).lots), (1, 10, 1));
    let (_, groupe, pos) = vehicules[0];
    assert!(sapeurs.iter().all(|s| s.1 != groupe), "son propre groupe");
    assert!(pos.distance(USINE) < 200.0, "devant l'usine : {pos:?}");
    assert!(genres(&a).contains(&GenreAlerte::EnginNeuf));
    app::avancer_de(&mut a, secondes(80));
    let s = usine(&a);
    assert_eq!((s.lots, s.etat, s.file[0].avancement), (1, EtatProduction::SansEquipage, 255));
    assert_eq!((unites(&mut a, "vt4").len(), unites(&mut a, "sapeur").len()), (1, 10));
    assert!(genres(&a).contains(&GenreAlerte::EnginEnAttente));
}

/// Un hélicoptère sort devant l'usine, le plein fait.
#[test]
fn un_helicoptere_sort_devant_l_usine() {
    let mut a = monde(12, "", "guepard-terre", 1);
    app::avancer_de(&mut a, secondes(65));
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Reservoir)>();
    let v: Vec<_> = q.iter(a.world()).map(|(x, v, r)| (x.genre, v.pos, v.hauteur, r.0)).collect();
    let [(genre, pos, hauteur, plein)] = v[..] else { panic!("un seul hélicoptère : {v:?}") };
    let t = a.world().resource::<Catalogue>().aeronef(genre).unwrap();
    assert_eq!((t.id.as_str(), hauteur, plein), ("guepard-terre", 0.0, t.reservoir));
    assert!(pos.distance(USINE) < 200.0, "{pos:?}");
    assert_eq!(unites(&mut a, "sapeur").len(), 10);
}

/// Un avion attend dans l'usine que l'emplacement se libère, sans prendre d'équipage d'avance.
#[test]
fn un_avion_attend_un_emplacement() {
    let place = "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837610.0\n\
                 type = \"emplacement-avion\"\ncap = 180.0\n\
                 [[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837612.0\ntype = \"rafale-c\"\n";
    let mut a = monde(12, place, "rafale-c", 1);
    app::avancer_de(&mut a, secondes(85));
    assert_eq!((usine(&a).lots, usine(&a).etat), (0, EtatProduction::SansPlace));
    assert!(genres(&a).contains(&GenreAlerte::EnginEnAttente));
    assert_eq!(unites(&mut a, "sapeur").len(), 12);
    let mut q = a.world_mut().query_filtered::<Entity, With<Avion>>();
    let premier = q.single(a.world()).unwrap();
    a.world_mut().despawn(premier);
    app::avancer_de(&mut a, secondes(12));
    let mut q = a.world_mut().query::<&Construction>();
    let emplacement = q.single(a.world()).map(|c| (c.numero, c.pos)).unwrap();
    let mut q = a.world_mut().query::<(&Avion, &Vol)>();
    let (avion, vol) = q.single(a.world()).unwrap();
    assert_eq!((avion.emplacement, vol.pos), (Some(emplacement.0), emplacement.1));
    assert_eq!((usine(&a).lots, unites(&mut a, "sapeur").len()), (1, 10));
}

/// Un navire est mis à flot au mouillage le plus proche.
#[test]
fn un_navire_est_mis_a_flot() {
    let mut a = monde(12, "", "ctm", 1);
    app::avancer_de(&mut a, secondes(65));
    let mut q = a.world_mut().query::<(&Navire, &Nage)>();
    let v: Vec<_> = q.iter(a.world()).map(|(n, x)| (n.genre, x.pos)).collect();
    let [(genre, pos)] = v[..] else { panic!("un seul navire : {v:?}") };
    assert_eq!(a.world().resource::<Catalogue>().navire(genre).unwrap().id, "ctm");
    assert!(pos.distance(USINE) < 5000.0, "{pos:?}");
    assert_eq!((usine(&a).lots, unites(&mut a, "sapeur").len()), (1, 10));
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris au tick où l'usine propose son engin.
#[test]
fn meme_hash_et_reprise() {
    for engin in ["vt4", "ctm"] {
        let (mut a, mut b) = (monde(14, "", engin, 1), monde(14, "", engin, 16));
        commun::hacher_a_chaque_tick(&mut a);
        commun::hacher_a_chaque_tick(&mut b);
        let propose = |a: &App| !a.world().resource::<Messages<EnginAPlacer>>().is_empty();
        while !propose(&a) {
            assert!(a.world().resource::<app::Tick>().0 < secondes(90), "{engin} : jamais fini");
            app::avancer_de(&mut a, 1);
            app::avancer_de(&mut b, 1);
        }
        let donnees = a.world().resource::<Donnees>().0.clone();
        let mut m = Monde::new(catalogue(14, ""), donnees, "officiel").unwrap();
        m.reprise = Some(commun::instantane(&mut a));
        let mut c = app::app(m, 4, false);
        app::verifier(&mut c).unwrap();
        // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
        *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
        commun::avancer_ensemble(&mut a, &mut c, secondes(75));
        app::avancer_de(&mut b, secondes(75));
        assert_eq!(commun::hash(&a), commun::hash(&b));
        assert_eq!((usine(&a).lots, usine(&c).lots), (2, 2), "{engin}");
    }
}
