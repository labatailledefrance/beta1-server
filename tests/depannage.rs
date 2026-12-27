//! Dépannage et réparation (SYSTEMES, véhicules) : un dépanneur attelle un véhicule immobilisé, le
//! remorque et le laisse à l'atelier, ou à la base militaire tenue, qui le répare avec les pièces du dépôt voisin ; ce
//! qui ne se remorque pas, les épaves ; un porte-char prend un char en état ou non sur son plateau ; des mécaniciens
//! hâtent l'atelier ; déterminisme et reprise.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::catalogue::IMMOBILISE;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Attelage, Consigne, GenreAction};
use beta1_server::actions::ActionsEnCours;
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::constructions::Construction;
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::Depot;
use beta1_server::mecaniciens::Mecaniciens;
use beta1_server::tiles::Donnees;
use beta1_server::unites::{Attelages, EtapeDepannage, Mobile, Ordre, OrdreJoueur, Place, Unite};
use beta1_server::vehicules::atelier::Reparations;
use beta1_server::vehicules::{Avaries, Carburant};

/// Tile d'essai : bâti pour x < -300, mer et rivière au sud de y = 2.
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Rayon de l'atelier de `base` (m).
const RAYON: f32 = 45.0;
/// Une base militaire, à l'est de la tile : le char est hors du rayon de son atelier, qui est de 500 m.
const BASE: Pos = Pos { tile: TileId { ix: 147, iy: 6837 }, local: [-440.0, 100.0] };

/// Un Leclerc et un GBC 180 à l'ouest, les deux dépanneurs au nord : type, x et y.
const PARC: &[(&str, u32, u32)] = &[
    ("leclerc", 146_500, 6_837_600),
    ("gbc-180", 146_400, 6_837_600),
    ("dcl", 146_500, 6_837_700),
    ("depanneur-roues", 146_400, 6_837_700),
];
/// Un Leclerc à l'atelier, et le même avec cinq mécaniciens : une équipe, et un de trop.
const SEUL: &[(&str, u32, u32)] = &[("leclerc", 146_800, 6_837_630)];
const SERVI: &[(&str, u32, u32)] = &[
    ("leclerc", 146_800, 6_837_630),
    ("mecanicien", 146_790, 6_837_634),
    ("mecanicien", 146_790, 6_837_630),
    ("mecanicien", 146_790, 6_837_626),
    ("mecanicien", 146_810, 6_837_634),
    ("mecanicien", 146_810, 6_837_626),
];
/// Un Leclerc et un porte-char.
const CONVOI: &[(&str, u32, u32)] = &[("leclerc", 146_500, 6_837_600), ("porte-char", 146_500, 6_837_700)];

/// Le mod `base`, et un scénario à lui : ces véhicules, un atelier bâti à l'est, ou aucun, et un dépôt de pièces.
fn catalogue(atelier: bool, vehicules: &[(&str, u32, u32)]) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-depannage/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-depannage/mod.toml"),
        "id = \"essai-depannage\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.depots]]
zone = "LAMB93"
x = 146800.0
y = 6837700.0
rayon = 10.0
stocks = { "pieces-detachees" = 1000.0, "lubrifiants-et-liquides-techniques" = 100.0, "pneus" = 12.0, "chenilles" = 4.0 }
"#,
    );
    if atelier {
        s += r#"[[scenario.constructions]]
type = "atelier-maintenance"
zone = "LAMB93"
x = 146800.0
y = 6837600.0
"#;
    }
    for (genre, x, y) in vehicules {
        s += &format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x}.0\ny = {y}.0\nrayon_degage = 0.0\nmembres = [\"{genre}\"]\n"
        );
    }
    std::fs::write(d.join("essai-depannage/scenarios/officiel.toml"), s).unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-depannage".to_owned()]).unwrap()
}

fn monde(threads: usize, vehicules: &[(&str, u32, u32)]) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let mut a = app::app(Monde::new(catalogue(true, vehicules), Some(p), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Le même monde, repris de son instantané.
fn reprendre(a: &mut App, vehicules: &[(&str, u32, u32)]) -> App {
    let donnees = a.world().resource::<Donnees>().0.clone();
    let mut m = Monde::new(catalogue(true, vehicules), donnees, "officiel").unwrap();
    m.reprise = Some(commun::instantane(a));
    let mut c = app::app(m, 2, false);
    app::verifier(&mut c).unwrap();
    c
}

/// Sans atelier bâti, une base militaire, tenue ou non.
fn monde_a_la_base(tenue: bool) -> App {
    let p = commun::ouvrir(&[&[T]]);
    commun::ecrire_lieux(&p.racine, "militaire", &[("Quartier d'essai", BASE)]);
    let mut a = app::app(Monde::new(catalogue(false, PARC), Some(p), "officiel").unwrap(), 2, false);
    if tenue {
        commun::sans_garnison(&mut a, "base-militaire");
    }
    app::avancer_de(&mut a, 40);
    a
}

fn unite(a: &mut App, genre: &str) -> (u32, Mobile, Ordre) {
    let g = a.world().resource::<Catalogue>().id_unite(genre).unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Ordre)>();
    q.iter(a.world()).find(|x| x.0.genre == g).map(|(u, m, o)| (u.numero, *m, *o)).unwrap()
}

fn ordonner(a: &mut App, unite: u32, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![unite], consigne });
    app::avancer_de(a, 2);
}

/// Avance jusqu'à ce que `f` soit vrai, `max` secondes au plus.
fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) {
    for _ in 0..max * 4 {
        if f(a) {
            return;
        }
        app::avancer_de(a, secondes(1) / 4);
    }
    panic!("{quoi} : jamais en {max} s");
}

fn avarier(a: &mut App, numero: u32, perte: u8) {
    a.world_mut().resource_mut::<Avaries>().0.insert(numero, perte);
}

fn remorque(a: &App, numero: u32) -> Option<u32> {
    a.world().resource::<Attelages>().remorque(numero)
}

fn action(a: &App, numero: u32) -> Option<GenreAction> {
    a.world().resource::<ActionsEnCours>().0.unites.iter().find(|(_, x)| x.numero == numero).map(|(_, x)| x.genre)
}

fn stock(a: &mut App, id: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(id).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).map(|d| d.quantite(r)).sum()
}

fn atelier(a: &mut App) -> Pos {
    let mut q = a.world_mut().query::<&Construction>();
    q.single(a.world()).unwrap().pos
}

fn allure(m: &Mobile) -> f32 {
    m.vitesse[0].hypot(m.vitesse[1])
}

#[test]
fn le_dcl_ramene_le_char_a_l_atelier_qui_le_repare() {
    let mut a = monde(2, PARC);
    let (char, avant, _) = unite(&mut a, "leclerc");
    let (dcl, ..) = unite(&mut a, "dcl");
    // Un char en état ne se remorque pas.
    ordonner(&mut a, dcl, Consigne::Depanner { vehicule: char });
    assert_eq!(unite(&mut a, "dcl").2, Ordre::Tenir);

    avarier(&mut a, char, IMMOBILISE);
    ordonner(&mut a, dcl, Consigne::Depanner { vehicule: char });
    let attelle = |a: &mut App| matches!(unite(a, "dcl").2, Ordre::Depanner { etape: EtapeDepannage::Attelage, .. });
    jusqu_a(&mut a, 60, "le DCL rejoint le char", attelle);
    app::avancer_de(&mut a, secondes(2));
    assert_eq!(action(&a, dcl), Some(GenreAction::Attelage));
    assert_eq!(remorque(&a, dcl), None);
    jusqu_a(&mut a, 61, "le char est attelé", |a| remorque(a, dcl) == Some(char));
    let etat = |a: &App, n| a.world().resource::<Attelages>().etat(n);
    assert_eq!((etat(&a, dcl), etat(&a, char)), (Attelage::Tracteur, Attelage::Remorque));
    assert!(unite(&mut a, "leclerc").1.pos.distance(avant.pos) < 0.5);

    // En route, le char suit au bout de sa barre, à l'allure du DCL : 25 km/h au plus.
    app::avancer_de(&mut a, secondes(20));
    let (tracteur, tire) = (unite(&mut a, "dcl").1, unite(&mut a, "leclerc").1);
    assert!(allure(&tracteur) > 5.0 && allure(&tracteur) < 7.0, "{} m/s", allure(&tracteur));
    assert_eq!(tracteur.vitesse, tire.vitesse);
    let ecart = tracteur.pos.distance(tire.pos);
    assert!((9.0..11.5).contains(&ecart), "à {ecart} m");
    assert!(tire.pos.distance(avant.pos) > 50.0);

    jusqu_a(&mut a, 90, "le char est à l'atelier", |a| remorque(a, dcl).is_none());
    let place = unite(&mut a, "leclerc").1.pos;
    assert!(place.distance(atelier(&mut a)) <= RAYON, "à {} m", place.distance(atelier(&mut a)));
    assert_eq!(unite(&mut a, "dcl").2, Ordre::Tenir);

    // Trois mille kilos de pièces et quatre-vingts minutes pour une barre de vie entière.
    let (pieces, liquides) = (stock(&mut a, "pieces-detachees"), stock(&mut a, "lubrifiants-et-liquides-techniques"));
    app::avancer_de(&mut a, secondes(60));
    assert_eq!(action(&a, char), Some(GenreAction::Reparation));
    let perte = a.world().resource::<Avaries>().perte(char);
    assert!((IMMOBILISE - 4..=IMMOBILISE - 3).contains(&perte), "{perte}");
    let monte = pieces - stock(&mut a, "pieces-detachees");
    assert!((36.0..40.0).contains(&monte), "{monte} kg");
    let verse = liquides - stock(&mut a, "lubrifiants-et-liquides-techniques");
    assert!((verse - monte / 15.0).abs() < 0.01, "{verse} L");
    assert_eq!(stock(&mut a, "chenilles"), 3.0, "une chenille ne se coupe pas : elle sert jusqu'au bout");

    // Le dernier point rendu, il repart.
    avarier(&mut a, char, 1);
    jusqu_a(&mut a, 25, "le char est réparé", |a| a.world().resource::<Avaries>().perte(char) == 0);
    assert!(a.world().resource::<Reparations>().0.is_empty());
    ordonner(&mut a, char, Consigne::Rejoindre { but: place.offset([0.0, 60.0]) });
    app::avancer_de(&mut a, secondes(8));
    assert!(unite(&mut a, "leclerc").1.pos.distance(place) > 20.0);
}

#[test]
fn le_depanneur_a_roues_et_les_epaves() {
    let mut a = monde(1, PARC);
    let (char, ..) = unite(&mut a, "leclerc");
    let (gbc, ..) = unite(&mut a, "gbc-180");
    let (roues, ..) = unite(&mut a, "depanneur-roues");
    // Un engin chenillé est trop lourd pour lui ; un autre véhicule ne dépanne personne.
    avarier(&mut a, char, IMMOBILISE);
    ordonner(&mut a, roues, Consigne::Depanner { vehicule: char });
    assert_eq!(unite(&mut a, "depanneur-roues").2, Ordre::Tenir);
    ordonner(&mut a, gbc, Consigne::Depanner { vehicule: char });
    assert_eq!(unite(&mut a, "gbc-180").2, Ordre::Tenir);

    // Une épave : il l'attelle et la garde, puisqu'elle ne se répare plus.
    avarier(&mut a, gbc, u8::MAX);
    ordonner(&mut a, roues, Consigne::Depanner { vehicule: gbc });
    jusqu_a(&mut a, 120, "l'épave est attelée", |a| remorque(a, roues) == Some(gbc));
    app::avancer_de(&mut a, 2);
    assert_eq!(unite(&mut a, "depanneur-roues").2, Ordre::Tenir);
    // Un ordre l'emmène où l'on veut ; `Deteler` l'y laisse.
    let but = Pos { tile: T, local: [100.0, 300.0] };
    ordonner(&mut a, roues, Consigne::Rejoindre { but });
    jusqu_a(&mut a, 90, "l'épave est dégagée", |a| unite(a, "depanneur-roues").1.pos.distance(but) < 1.0);
    ordonner(&mut a, roues, Consigne::Deteler);
    assert_eq!(remorque(&a, roues), None);
    let place = unite(&mut a, "gbc-180").1.pos;
    assert!(place.distance(but) < 12.0, "à {} m", place.distance(but));
    ordonner(&mut a, roues, Consigne::Rejoindre { but: but.offset([100.0, 0.0]) });
    app::avancer_de(&mut a, secondes(10));
    assert!(unite(&mut a, "gbc-180").1.pos.distance(place) < 0.5);
    assert_eq!(a.world().resource::<Avaries>().perte(gbc), u8::MAX);
}

#[test]
fn le_porte_char_prend_un_char_en_etat_et_le_pose_ou_l_on_veut() {
    let mut a = monde(2, CONVOI);
    let (char, ..) = unite(&mut a, "leclerc");
    let (porteur, ..) = unite(&mut a, "porte-char");
    let place = |a: &App| a.world().resource::<Attelages>().0.get(&porteur).map(|r| r.place);
    let plein = |a: &mut App| {
        let mut q = a.world_mut().query::<(&Unite, &Carburant)>();
        q.iter(a.world()).find(|(u, _)| u.numero == char).map(|(_, c)| c.litres).unwrap()
    };
    // Le char avait roulé jusqu'ici : posé ailleurs, il n'y reviendra pas.
    let ici = unite(&mut a, "leclerc").1.pos;
    ordonner(&mut a, char, Consigne::Rejoindre { but: ici });
    app::avancer_de(&mut a, secondes(2));
    ordonner(&mut a, porteur, Consigne::Depanner { vehicule: char });
    jusqu_a(&mut a, 240, "le char monte", |a| place(a) == Some(Place::Monte));
    app::avancer_de(&mut a, 1);
    assert_eq!((unite(&mut a, "porte-char").2, unite(&mut a, "leclerc").2), (Ordre::Tenir, Ordre::Tenir));

    // L'ordre reçu pendant la manœuvre attend que le char soit sur le plateau ; une reprise ne change rien.
    let (depart, litres) = (unite(&mut a, "porte-char").1.pos, plein(&mut a));
    let but = depart.offset([80.0, 0.0]);
    ordonner(&mut a, porteur, Consigne::Rejoindre { but });
    let mut c = reprendre(&mut a, CONVOI);
    commun::avancer_ensemble(&mut a, &mut c, secondes(2));
    jusqu_a(&mut a, 60, "le char est sur le plateau", |a| place(a) == Some(Place::Porte));
    assert!(unite(&mut a, "porte-char").1.pos.distance(depart) < 1.0);

    // En route, il est sur le plateau, le moteur coupé.
    app::avancer_de(&mut a, secondes(10));
    let (m, porte) = (unite(&mut a, "porte-char").1, unite(&mut a, "leclerc").1);
    assert!(m.pos.distance(depart) > 5.0);
    assert!((m.pos.distance(porte.pos) - 3.6).abs() < 0.01, "à {} m", m.pos.distance(porte.pos));
    assert_eq!((m.cap, m.vitesse), (porte.cap, porte.vitesse));
    assert_eq!(plein(&mut a), litres);

    // Posé derrière les rampes, il y tient.
    jusqu_a(&mut a, 90, "le porte-char est arrivé", |a| unite(a, "porte-char").1.pos.distance(but) < 1.0);
    ordonner(&mut a, porteur, Consigne::Deteler);
    assert_eq!(place(&a), Some(Place::Descend));
    jusqu_a(&mut a, 30, "le char est descendu", |a| place(a).is_none());
    let (m, pose) = (unite(&mut a, "porte-char").1.pos, unite(&mut a, "leclerc").1.pos);
    assert!((14.0..17.0).contains(&m.distance(pose)), "à {} m", m.distance(pose));
    app::avancer_de(&mut a, secondes(5));
    assert!(unite(&mut a, "leclerc").1.pos.distance(pose) < 1.0);
}

#[test]
fn le_porte_char_emmene_un_char_en_panne_a_l_atelier() {
    let mut a = monde(1, CONVOI);
    let (char, ..) = unite(&mut a, "leclerc");
    let (porteur, ..) = unite(&mut a, "porte-char");
    avarier(&mut a, char, IMMOBILISE);
    ordonner(&mut a, porteur, Consigne::Depanner { vehicule: char });
    jusqu_a(&mut a, 240, "le char est attelé", |a| remorque(a, porteur) == Some(char));
    jusqu_a(&mut a, 300, "le char est à l'atelier", |a| remorque(a, porteur).is_none());
    let d = unite(&mut a, "leclerc").1.pos.distance(atelier(&mut a));
    assert!(d <= RAYON, "à {d} m");
    assert_eq!(unite(&mut a, "porte-char").2, Ordre::Tenir);
}

#[test]
fn sans_pieces_l_atelier_attend() {
    let mut a = monde(1, PARC);
    let (char, ..) = unite(&mut a, "leclerc");
    let place = atelier(&mut a).offset([0.0, 25.0]);
    let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
    q.iter_mut(a.world_mut()).filter(|(u, _)| u.numero == char).for_each(|(_, mut m)| m.pos = place);
    let mut q = a.world_mut().query::<&mut Depot>();
    q.iter_mut(a.world_mut()).for_each(|mut d| d.stock.lots.clear());
    avarier(&mut a, char, 40);
    app::avancer_de(&mut a, secondes(30));
    assert!(a.world().resource::<Reparations>().0.contains_key(&char));
    assert_eq!(a.world().resource::<Avaries>().perte(char), 40);
}

/// Le char de ce parc, avarié, après une minute à l'atelier : son numéro et les points rendus.
fn une_minute_a_l_atelier(parc: &[(&str, u32, u32)]) -> (App, u32, f32) {
    let mut a = monde(2, parc);
    let (char, ..) = unite(&mut a, "leclerc");
    avarier(&mut a, char, 40);
    app::avancer_de(&mut a, secondes(60));
    let poste = &a.world().resource::<Reparations>().0[&char];
    let faits = f32::from(poste.rendus) + poste.fraction;
    (a, char, faits)
}

#[test]
fn une_equipe_de_mecaniciens_double_la_vitesse_de_l_atelier() {
    let (_, _, seul) = une_minute_a_l_atelier(SEUL);
    let (mut a, char, servi) = une_minute_a_l_atelier(SERVI);
    assert!(seul > 0.0 && (servi / seul - 2.0).abs() < 0.1, "{seul} seul, {servi} servi");
    let au_travail = |a: &App| a.world().resource::<Mecaniciens>().au_travail.clone();
    assert_eq!(au_travail(&a).len(), 4, "une équipe au plus");
    assert!(au_travail(&a).values().all(|&engin| engin == char));
    // En pleine réparation, l'instantané se reprend.
    let mut c = reprendre(&mut a, SERVI);
    commun::avancer_ensemble(&mut a, &mut c, secondes(5));
    // Le char réparé, ils n'ont plus rien à faire.
    a.world_mut().resource_mut::<Avaries>().0.remove(&char);
    app::avancer_de(&mut a, secondes(3));
    assert!(au_travail(&a).is_empty());
}

#[test]
fn une_base_militaire_tenue_repare_les_vehicules() {
    let mut a = monde_a_la_base(true);
    let (char, ..) = unite(&mut a, "leclerc");
    let (dcl, ..) = unite(&mut a, "dcl");
    avarier(&mut a, char, IMMOBILISE);
    assert!(unite(&mut a, "leclerc").1.pos.distance(BASE) > 500.0);
    ordonner(&mut a, dcl, Consigne::Depanner { vehicule: char });
    jusqu_a(&mut a, 120, "le char est attelé", |a| remorque(a, dcl) == Some(char));
    jusqu_a(&mut a, 120, "le char est à la base", |a| remorque(a, dcl).is_none());
    assert!(unite(&mut a, "leclerc").1.pos.distance(BASE) <= 500.0);
    app::avancer_de(&mut a, secondes(60));
    assert!(a.world().resource::<Reparations>().0[&char].atelier.base);
    assert!(a.world().resource::<Avaries>().perte(char) < IMMOBILISE);
    assert!(stock(&mut a, "pieces-detachees") < 1000.0);
}

#[test]
fn une_base_sans_garnison_ne_repare_rien() {
    let mut a = monde_a_la_base(false);
    let (char, ..) = unite(&mut a, "leclerc");
    let place = BASE.offset([-250.0, 0.0]);
    let mut q = a.world_mut().query::<(&Unite, &mut Mobile)>();
    q.iter_mut(a.world_mut()).filter(|(u, _)| u.numero == char).for_each(|(_, mut m)| m.pos = place);
    avarier(&mut a, char, 40);
    app::avancer_de(&mut a, secondes(10));
    assert!(a.world().resource::<Reparations>().0.is_empty());
    assert_eq!(a.world().resource::<Avaries>().perte(char), 40);
}

#[test]
fn meme_hash_et_reprise() {
    // En plein remorquage, puis en pleine réparation.
    let scene = |threads| {
        let mut a = monde(threads, PARC);
        let (char, ..) = unite(&mut a, "leclerc");
        let (dcl, ..) = unite(&mut a, "dcl");
        avarier(&mut a, char, IMMOBILISE);
        ordonner(&mut a, dcl, Consigne::Depanner { vehicule: char });
        jusqu_a(&mut a, 120, "le char est attelé", |a| remorque(a, dcl) == Some(char));
        app::avancer_de(&mut a, secondes(5));
        (a, dcl)
    };
    let ((mut a, dcl), (mut b, _)) = (scene(1), scene(8));
    let hash = |a: &App| a.world().resource::<StateHash>().0;
    assert_eq!(hash(&a), hash(&b));
    let mut c = reprendre(&mut a, PARC);
    commun::avancer_ensemble(&mut a, &mut c, secondes(10));
    for x in [&mut a, &mut b] {
        jusqu_a(x, 120, "le char est à l'atelier", |a| remorque(a, dcl).is_none());
        app::avancer_de(x, secondes(12));
    }
    let mut c = reprendre(&mut a, PARC);
    commun::avancer_ensemble(&mut a, &mut c, secondes(10));
    app::avancer_de(&mut b, secondes(10));
    assert_eq!(hash(&a), hash(&b));
}
