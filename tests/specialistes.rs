//! Spécialistes de l'infanterie : grenadier antichar qui ne tire que sur un groupe,
//! lance-flammes qui enflamme sans abattre, JTAC et véhicule d'observation qui rendent les frappes précises,
//! mitrailleuse servie à deux et son pourvoyeur, expérience au départ d'un type d'unité (aucune dans le mod `base`, A-18).

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Obus};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::frappes::BombesEnVol;
use beta1_server::sante::Sante;
use beta1_server::tiles::TilesActives;
use beta1_server::unites::{Binomes, Feu, Mobile, OrdreJoueur, Unite};
use beta1_server::zombies::{Zombie, Zombies};

/// Tiles d'essai : de 146 à 152 en x, 6837 et 6838 en y (bâti pour i < 100, rivière en
/// j = 250, mer en j = 0).
fn tiles() -> Vec<TileId> {
    (146..=152).flat_map(|ix| [6837, 6838].map(|iy| TileId { ix, iy })).collect()
}

/// Mod `base` et un mod d'essai : les groupes donnés (x, y en Lambert-93, membres), sans zombie.
fn catalogue(groupes: &[(f64, f64, &[&str])]) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    std::fs::create_dir_all(d.join("essai-specialistes/scenarios")).unwrap();
    std::fs::write(
        d.join("essai-specialistes/mod.toml"),
        "id = \"essai-specialistes\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    let mut s = String::from(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 152], y = [6837, 6838] }]
"#,
    );
    for (x, y, membres) in groupes {
        let m: Vec<String> = membres.iter().map(|m| format!("\"{m}\"")).collect();
        s.push_str(&format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nrayon_degage = 0.0\nmembres = [{}]\n",
            m.join(", ")
        ));
    }
    std::fs::write(d.join("essai-specialistes/scenarios/officiel.toml"), s).unwrap();
    // Un type d'essai qui part avec de l'expérience (le mod `base` n'en donne à personne, A-18).
    std::fs::create_dir_all(d.join("essai-specialistes/unites")).unwrap();
    std::fs::write(
        d.join("essai-specialistes/unites/veteran.toml"),
        "[unite]\nitineraire = \"pieton\"\nvitesse_marche = 1.4\nvitesse_course = 3.5\nexperience = 0.8\n",
    )
    .unwrap();
    std::fs::create_dir_all(d.join("essai-specialistes/locales/fr")).unwrap();
    std::fs::write(d.join("essai-specialistes/locales/fr/essai.ftl"), "unite-veteran = Vétéran\n").unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-specialistes".to_owned()]).unwrap()
}

fn monde(groupes: &[(f64, f64, &[&str])]) -> App {
    let t = tiles();
    let p = commun::ouvrir(&[&t]);
    let m = Monde::new(catalogue(groupes), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::avancer_de(&mut a, 40);
    a
}

/// Pose un zombie à `p` (tile active), tourné vers `cap`.
fn poser_zombie(a: &mut App, id: u32, p: Pos, cap: f32) {
    let Pos { tile, local } = p.normalized();
    let e = a.world().resource::<TilesActives>().0[&tile];
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    let k = beta1_server::tiles::terrain::case(local).unwrap();
    z.occupation[k] += 1;
    z.liste.push(Zombie::new(id, genre, local, cap));
}

/// Zombies vivants parmi `ids`, et ceux d'entre eux qui brûlent.
fn zombies(a: &mut App, ids: std::ops::Range<u32>) -> (usize, usize) {
    let mut q = a.world_mut().query::<&Zombies>();
    let l: Vec<Zombie> =
        q.iter(a.world()).flat_map(|z| z.liste.iter()).filter(|z| ids.contains(&z.id)).cloned().collect();
    (l.len(), l.iter().filter(|z| z.brule > 0).count())
}

/// Unité d'un type : numéro, position et état du tir.
fn unite(a: &mut App, genre: &str) -> (u32, Pos, Feu) {
    let g = commun::base().id_unite(genre).unwrap();
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Feu)>();
    q.iter(a.world()).find(|(u, ..)| u.genre == g).map(|(u, m, f)| (u.numero, m.pos, f.clone())).expect("unité")
}

/// Vide les munitions d'une arme de toutes les unités d'un type.
fn vider(a: &mut App, genre: &str, arme: usize) {
    let g = commun::base().id_unite(genre).unwrap();
    let mut q = a.world_mut().query::<(&Unite, &mut Feu)>();
    for (u, mut f) in q.iter_mut(a.world_mut()) {
        if u.genre == g {
            f.armes[arme].munitions = [0; 4];
        }
    }
}

#[test]
fn le_grenadier_ne_tire_que_sur_un_groupe() {
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["grenadier-antichar"])]);
    // Le fusil vide : seuls le lance-roquettes et le missile pourraient tirer.
    vider(&mut a, "grenadier-antichar", 2);
    let (_, p, _) = unite(&mut a, "grenadier-antichar");
    // Un zombie seul à 100 m au nord, dos au grenadier : ni roquette ni missile.
    poser_zombie(&mut a, 1000, p.offset([0.0, 100.0]), std::f32::consts::FRAC_PI_2);
    app::avancer_de(&mut a, 400);
    let (_, _, f) = unite(&mut a, "grenadier-antichar");
    assert_eq!((f.armes[0].total, f.armes[1].total), (0, 0), "tir sur un zombie seul");
    // Six zombies serrés à 120 m à l'est : un groupe pour la roquette (3 dans 4 m), et le missile (5 dans 6 m).
    for k in 0..6u32 {
        let (x, y) = ((k % 3) as f32 * 1.2, (k / 3) as f32 * 1.2);
        poser_zombie(&mut a, 2000 + k, p.offset([120.0 + x, y]), 0.0);
    }
    let mut ticks = 0;
    while unite(&mut a, "grenadier-antichar").2.armes[0].total == 0 {
        app::avancer_de(&mut a, 1);
        ticks += 1;
        assert!(ticks < 600, "pas de roquette en 30 s sur un groupe");
    }
    // La roquette vole 120 m à la vitesse de sa munition, puis le tick qui retire les morts.
    let vitesse = {
        let c = a.world().resource::<Catalogue>();
        c.armes().iter().find(|x| x.id == "at4-cs").map(|x| x.munitions[0].vitesse).unwrap()
    };
    app::avancer_de(&mut a, beta1_server::unites::combat::ticks_de_vol(120.0, vitesse) + 1);
    let (vivants, _) = zombies(&mut a, 2000..2006);
    assert!(vivants < 6, "la roquette n'a rien tué");
}

#[test]
fn le_lance_flammes_enflamme_sans_abattre() {
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["specialiste-incendiaire"])]);
    // Grenades et fusil vides : seul le lance-flammes tire.
    vider(&mut a, "specialiste-incendiaire", 1);
    vider(&mut a, "specialiste-incendiaire", 2);
    let (_, p, _) = unite(&mut a, "specialiste-incendiaire");
    poser_zombie(&mut a, 1000, p.offset([0.0, 15.0]), std::f32::consts::FRAC_PI_2);
    let mut ticks = 0;
    while zombies(&mut a, 1000..1001).1 == 0 {
        app::avancer_de(&mut a, 1);
        ticks += 1;
        assert!(ticks < 400, "pas enflammé en 20 s");
    }
    // En feu mais debout : il ne meurt que quand le feu a détruit sa tête.
    assert_eq!(zombies(&mut a, 1000..1001), (1, 1));
    let (_, _, f) = unite(&mut a, "specialiste-incendiaire");
    assert!(f.armes[0].total > 0 && f.armes[0].restant() < 20);
    // Il ne vise plus un zombie déjà en feu.
    let tires = f.armes[0].total;
    app::avancer_de(&mut a, 100);
    assert_eq!(unite(&mut a, "specialiste-incendiaire").2.armes[0].total, tires, "encore sur un zombie en feu");
    let duree = commun::base().zombies()[0].duree_brulure;
    app::avancer_de(&mut a, u64::from(duree) + 20);
    assert_eq!(zombies(&mut a, 1000..1001).0, 0, "toujours vivant après sa brûlure");
}

/// Mission de feu de six coups d'un CAESAR sur un point à 6 km à l'est, en (152 500, 6 837 600), avec ou sans
/// observateur : son type, et où il est ; rend la distance des impacts au point visé.
fn impacts(observateur: Option<(&str, f64, f64)>) -> Vec<f32> {
    let mut groupes: Vec<(f64, f64, &[&str])> = vec![(146_500.0, 6_837_600.0, &["caesar"])];
    let genre = observateur.map(|(genre, ..)| [genre]);
    if let (Some((_, x, y)), Some(genre)) = (observateur, &genre) {
        groupes.push((x, y, genre.as_slice()));
    }
    let mut a = monde(&groupes);
    let (n, p, _) = unite(&mut a, "caesar");
    let centre = p.offset([6000.0, 0.0]);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![n],
        consigne: Consigne::MissionDeFeu { centre, rayon: 1, coups: 6, obus: Obus::Explosif },
    });
    let mut vus: Vec<(u32, Pos)> = Vec::new();
    for _ in 0..3000 {
        app::avancer_de(&mut a, 1);
        for b in &a.world().resource::<BombesEnVol>().0 {
            if !vus.iter().any(|(k, _)| *k == b.numero) {
                vus.push((b.numero, b.pos));
            }
        }
    }
    vus.iter().map(|(_, q)| q.distance(centre)).collect()
}

#[test]
fn un_observateur_qui_voit_le_point_vise_rend_les_obus_precis() {
    // Obus de 155 : 50 m guidé, 150 m sans observateur ; le disque visé fait 1 m.
    for genre in ["operateur-radio-jtac", "griffon-voa"] {
        let guides = impacts(Some((genre, 152_500.0, 6_838_500.0)));
        assert_eq!(guides.len(), 6);
        assert!(guides.iter().all(|&d| d <= 51.0), "{genre} : {guides:?}");
    }
    // À portée aussi, mais le bâti de l'ouest de la tile lui cache le point visé.
    for jtac in [None, Some(("operateur-radio-jtac", 151_500.0, 6_837_600.0))] {
        let seuls = impacts(jtac);
        assert_eq!(seuls.len(), 6);
        assert!(seuls.iter().all(|&d| d <= 151.0), "{seuls:?}");
        assert!(seuls.iter().any(|&d| d > 51.0), "{jtac:?}, aussi précis : {seuls:?}");
    }
}

/// Secondes que met la MAG 58 à tirer deux bandes (la seconde après un rechargement) sur une foule à 100 m, avec son
/// pourvoyeur ou seule, et ce qu'il reste de munitions au tireur, puis au pourvoyeur.
fn deux_bandes(membres: &'static [&'static str]) -> (u64, u32, u32) {
    let mut a = monde(&[(146_500.0, 6_837_600.0, membres)]);
    let (tireur, p, _) = unite(&mut a, "mitrailleur-mag-58");
    let second = a.world().resource::<Binomes>().0.get(&tireur).copied();
    let pourvoyeur = membres.contains(&"pourvoyeur").then(|| unite(&mut a, "pourvoyeur").0);
    assert_eq!(second, pourvoyeur, "le pourvoyeur, et personne d'autre");
    if pourvoyeur.is_some() {
        vider(&mut a, "pourvoyeur", 0);
    }
    // Une petite foule qui ne finit pas : les abattus sont remplacés à chaque seconde.
    let mut ticks = 0;
    let mut id = 10_000;
    while unite(&mut a, "mitrailleur-mag-58").2.armes[0].total <= 200 {
        for k in 0..10 - zombies(&mut a, 10_000..id).0.min(10) {
            poser_zombie(&mut a, id, p.offset([100.0 + (k % 5) as f32, (k / 5) as f32]), 0.0);
            id += 1;
        }
        app::avancer_de(&mut a, 20);
        ticks += 20;
        assert!(ticks < 4000, "pas deux bandes en 200 s");
    }
    let reste = |a: &mut App, genre, arme: usize| unite(a, genre).2.armes[arme].restant();
    let tireur = reste(&mut a, "mitrailleur-mag-58", 0);
    let bandes = pourvoyeur.map_or(0, |_| {
        assert_eq!(unite(&mut a, "pourvoyeur").2.armes[1].total, 0, "il tire avec les bandes d'un autre");
        reste(&mut a, "pourvoyeur", 1)
    });
    (ticks / 20, tireur, bandes)
}

#[test]
fn la_mitrailleuse_servie_a_deux_recharge_plus_vite_et_le_pourvoyeur_se_vide_le_premier() {
    let (a_deux, tireur, bandes) = deux_bandes(&["mitrailleur-mag-58", "pourvoyeur"]);
    // 300 coups au tireur, 600 au pourvoyeur, un peu plus de 200 de tirés.
    assert!(tireur >= 280, "sa dotation est refaite à mesure : {tireur}");
    assert!((380..=415).contains(&bandes), "le pourvoyeur a donné ce qui a été tiré : {bandes}");
    let (seul, tireur, _) = deux_bandes(&["mitrailleur-mag-58"]);
    assert!(tireur < 100, "personne ne lui passe de bande : {tireur}");
    // Rechargement de 6 s à deux, de 18 s seul, à 15 % ou 25 % près.
    assert!(seul >= a_deux + 6, "seul {seul} s, à deux {a_deux} s");
}

#[test]
fn le_second_perdu_de_vue_ne_sert_plus() {
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["tireur-elite", "fusilier"])]);
    let (n, p, _) = unite(&mut a, "tireur-elite");
    let (second, ..) = unite(&mut a, "fusilier");
    let binomes = |a: &App| a.world().resource::<Binomes>().0.clone();
    assert_eq!(binomes(&a).into_iter().collect::<Vec<_>>(), [(n, second)], "un camarade observe pour lui");
    let vers = Consigne::Rejoindre { but: p.offset([0.0, 60.0]) };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![second], consigne: vers });
    app::avancer_de(&mut a, 1200);
    assert!(binomes(&a).is_empty(), "à 60 m, il n'observe plus");
}

#[test]
fn l_experience_au_depart_vient_du_type() {
    let mut a = monde(&[(146_500.0, 6_837_600.0, &["veteran", "forces-speciales"])]);
    let c = a.world().resource::<Catalogue>().clone();
    let mut q = a.world_mut().query::<(&Unite, &Sante)>();
    let mut xp = |id: &str| {
        let g = c.id_unite(id).unwrap();
        q.iter(a.world()).find(|(u, _)| u.genre == g).map(|(_, s)| s.experience).unwrap()
    };
    assert!((xp("veteran") - 0.8).abs() < 1e-6);
    // Mod `base` : personne, forces spéciales comprises (A-18).
    assert_eq!(xp("forces-speciales"), 0.0);
}
