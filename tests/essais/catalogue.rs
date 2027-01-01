//! Catalogue : le mod `base`, le JSON Schema, et chaque refus de la validation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use beta1_common::catalogue::{DepotInitial, IdRessource, TypeFormation};
use beta1_server::catalogue::{self, Catalogue, Erreurs};

const ZOMBIE: &str = "[zombie]
vitesse_errance = 0.5
vitesse_course = 3.0
ecart_vitesse = 0.18
ecart_direction = 0.35
facteur_eau = 0.4
periode_cap = 4.0
cone_vision = 120.0
portee_vue = 800.0
portee_vue_ville = 400.0
bati_ville = 0.2
vue_nuit_noire = 50.0
vue_pleine_lune = 150.0
rayon_odorat = 10.0
perception_errance = 1.0
perception_chasse = 0.25
memoire_proie = 60.0
rayon_relais = 2.5
fraicheur_alerte = 3.0
rayon_fumee = 2500.0
vent_fumee = 12.0
migration = 0.02
duree_attirance = 30.0
rayon_contact = 1.0
delai_zombification = 10.0
duree_brulure = 120.0
souffle_letal = 50.0
morsure_interieur = 0.2
coups = 1.0
entassement = 16.0
escalade = 0.25
";

/// Style par défaut, toutes teintes grises ; `{deps}` : ligne des départements.
const STYLE: &str = "[style]
{deps}
[style.murs]
inconnu = [\"#808080\"]
pierre = [\"#808080\"]
meuliere = [\"#808080\"]
beton = [\"#808080\"]
briques = [\"#808080\"]
agglomere = [\"#808080\"]
bois = [\"#808080\"]

[style.toits]
inconnu = [\"#808080\"]
tuiles = [\"#808080\"]
ardoises = [\"#808080\"]
zinc = [\"#808080\"]
beton = [\"#808080\"]
";

fn style(deps: &str) -> String {
    STYLE.replace("{deps}", deps)
}

fn mods_du_depot() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("mods")
}

/// Dossier de mods neuf, sous `target/`.
fn dossier() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "catalogue-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ecrire(racine: &Path, chemin: &str, contenu: &str) {
    let p = racine.join(chemin);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, contenu).unwrap();
}

/// Un mod `m` minimal et valide : un zombie `ordinaire` et son texte.
fn mod_valide(racine: &Path, m: &str, deps: &[&str]) {
    let deps: Vec<String> = deps.iter().map(|d| format!("\"{d}\"")).collect();
    ecrire(
        racine,
        &format!("{m}/mod.toml"),
        &format!("id = \"{m}\"\nversion = \"1.0.0\"\ndependances = [{}]\n", deps.join(", ")),
    );
    ecrire(racine, &format!("{m}/zombies/ordinaire.toml"), ZOMBIE);
    ecrire(racine, &format!("{m}/locales/fr/{m}.ftl"), "zombie-ordinaire = Zombie\n");
    ecrire(racine, &format!("{m}/styles/defaut.toml"), &style(""));
    // Les assets que ses objets citent : ceux que produit l'image de beta1-assets.
    if m == "base" {
        std::fs::copy(mods_du_depot().join("base/assets.toml"), racine.join("base/assets.toml")).unwrap();
    }
}

fn liste(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn charger(racine: &Path, ids: &[&str]) -> Result<Catalogue, Erreurs> {
    catalogue::charger(racine, &liste(ids))
}

/// La validation refuse, avec un message qui contient `attendu`.
fn refuse(racine: &Path, ids: &[&str], attendu: &str) {
    match charger(racine, ids) {
        Ok(_) => panic!("accepté, alors qu'on attendait : {attendu}"),
        Err(e) => assert!(e.to_string().contains(attendu), "attendu « {attendu} », obtenu :\n{e}"),
    }
}

#[test]
fn mod_base_valide() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    assert_eq!(c.mods()[0].0, "base");
    let z = c.zombie(c.id_zombie("ordinaire").unwrap()).unwrap();
    assert_eq!(z.perception_chasse, 5);
    assert_eq!(z.memoire_proie, 1200);
    assert!((z.cos_demi_cone - 0.5).abs() < 1e-6);
}

/// Une formation qui a des véhicules a une place pour chacun de ses hommes : sinon ils la suivent à pied. Seul le régiment
/// d'infanterie à pied n'en a que pour sa logistique.
#[test]
fn chacun_a_sa_place_dans_les_vehicules_de_sa_formation() {
    /// Hommes, véhicules et places d'une formation, subordonnées comprises.
    fn compte(c: &Catalogue, f: &TypeFormation) -> [u32; 3] {
        let mut total = [0; 3];
        for vehicule in f.membres.iter().map(|&m| c.unite(m).unwrap().vehicule.as_ref()) {
            match vehicule {
                None => total[0] += 1,
                Some(v) => (total[1], total[2]) = (total[1] + 1, total[2] + u32::from(v.places)),
            }
        }
        for e in &f.elements {
            let siens = compte(c, c.formation(e.modele).unwrap());
            (0..3).for_each(|k| total[k] += siens[k] * u32::from(e.nombre));
        }
        total
    }
    let c = crate::commun::base();
    for f in c.formations().iter().filter(|f| f.id != "regiment-infanterie") {
        let [hommes, vehicules, places] = compte(&c, f);
        assert!(vehicules == 0 || places >= hommes, "{} : {hommes} hommes, {places} places", f.id);
    }
}

#[test]
fn hash_stable_et_sensible() {
    let a = charger(&mods_du_depot(), &["base"]).unwrap();
    let b = charger(&mods_du_depot(), &["base"]).unwrap();
    assert_eq!(a.hash(), b.hash());
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let c = charger(&d, &["base"]).unwrap();
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Mort-vivant\n");
    let texte_change = charger(&d, &["base"]).unwrap();
    assert_ne!(c.hash(), texte_change.hash(), "un texte change le hash");
}

#[test]
fn styles_hors_du_hash_d_etat() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    assert_eq!(base.affichage.style("D029").id, "bretagne");
    assert_eq!(base.affichage.style("D02A").id, "mediterranee");
    assert_eq!(base.affichage.style("D050").id, "defaut");
    assert_eq!(base.affichage.style("D075").facade.balcons, 60);
    assert_eq!(base.affichage.style("D029").facade.travee_dm, 32);
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let avant = charger(&d, &["base"]).unwrap();
    ecrire(&d, "base/styles/bretagne.toml", &style("departements = [\"D029\"]").replace("#808080", "#a0a0a0"));
    let apres = charger(&d, &["base"]).unwrap();
    assert_eq!(avant.hash(), apres.hash(), "un style ne change pas le hash du catalogue");
    assert_ne!(avant.affichage.hash(), apres.affichage.hash(), "il change le hash d'affichage");
    assert_eq!(apres.affichage.style("D029").murs[1], vec![[160, 160, 160]]);
    // Sans table [style.facade] : valeurs de départ.
    assert_eq!(apres.affichage.style("D029").facade, beta1_common::affichage::Facade::default());
}

/// Le mobilier et la signalisation des rues (G-06, C-09) sont de l'affichage : hors du hash d'état ; un
/// signal n'a qu'un élément.
#[test]
fn mobilier_des_rues() {
    use beta1_common::affichage::mobilier::{Place, SIGNAUX};
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let mobilier = base.affichage.mobilier();
    let signaux = mobilier.iter().filter(|e| matches!(e.place, Place::Signal { .. })).count();
    assert_eq!((signaux, mobilier.len() > signaux), (SIGNAUX.len(), true), "tous les signaux, et des rues meublées");
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let avant = charger(&d, &["base"]).unwrap();
    let stop = "[mobilier]\nmodele = \"panneau-stop\"\nrecul = 1.0\n[mobilier.signal]\nsorte = \"stop\"\n";
    ecrire(&d, "base/mobilier/stop.toml", stop);
    let apres = charger(&d, &["base"]).unwrap();
    assert_eq!((avant.affichage.mobilier().len(), apres.affichage.mobilier().len()), (0, 1));
    assert_eq!(avant.hash(), apres.hash(), "le mobilier ne change pas le hash du catalogue");
    assert_ne!(avant.affichage.hash(), apres.affichage.hash(), "il change le hash d'affichage");
    ecrire(&d, "base/mobilier/stop-bis.toml", stop);
    refuse(&d, &["base"], "signal déjà donné par « stop »");
}

#[test]
fn styles_refuses() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    std::fs::remove_file(d.join("base/styles/defaut.toml")).unwrap();
    refuse(&d, &["base"], "style « defaut » absent");
    for (fichier, contenu, attendu) in [
        ("defaut", style("departements = [\"D029\"]"), "seul ne cite aucun département"),
        ("bretagne", style(""), "seul ne cite aucun département"),
        ("bretagne", style("departements = [\"29\"]"), "département « 29 » invalide"),
        ("bretagne", style("departements = [\"D029\"]").replacen("#808080", "rouge", 1), "teinte « rouge » invalide"),
        ("bretagne", style("departements = [\"D029\"]").replacen("[\"#808080\"]", "[]", 1), "de 1 à 16 teintes"),
        (
            "bretagne",
            style("departements = [\"D029\"]")
                + "\n[style.facade]\ntravee = 3.0\nfenetre_largeur = 0.4\nfenetre_hauteur = 0.5\nvolets = [\"#808080\"]\nvolets_fermes = 0.6\nvitres_brisees = 0.3\nfenetres_murees = 0.2\nbalcons = 0.0\n",
            "dépasse 1",
        ),
    ] {
        let d = dossier();
        mod_valide(&d, "base", &[]);
        ecrire(&d, &format!("base/styles/{fichier}.toml"), &contenu);
        refuse(&d, &["base"], attendu);
    }
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/styles/bretagne.toml", &style("departements = [\"D029\"]"));
    ecrire(&d, "base/styles/finistere.toml", &style("departements = [\"D029\"]"));
    refuse(&d, &["base"], "département D029 déjà dans le style « bretagne »");
}

/// Pont suspendu de 300 m, sur un pont de la BD TOPO ; `{plus}` : lignes de l'ouvrage.
const GRAND_OUVRAGE: &str = "[grand_ouvrage]
ponts = [7]
zone = \"LAMB93\"
axe = [[500000.0, 6800000.0, 50.0], [500300.0, 6800000.0, 52.0]]
travees = [50.0, 200.0, 50.0]
{plus}

[[grand_ouvrage.poutres]]
appuis = [0, 3]
largeur = 12.0
hauteur = 2.5
teinte = \"#a9a498\"

[[grand_ouvrage.pylones]]
appuis = [1, 2]

[[grand_ouvrage.pylones.barres]]
de = [0.0, 7.0, -60.0]
a = [0.0, 6.0, 40.0]
sections = [[4.0, 3.0], [3.0, 2.0]]
miroir = [true, false]
teinte = \"#a9a498\"

[grand_ouvrage.suspension]
pylones = [1, 2]
ancrages = [0, 3]
tete = 90.0
milieu = 3.0
ecart = 6.0
pas = 10.0
diametres = [0.5, 0.1]
teinte = \"#d8d8d4\"
";

/// Les ouvrages de `base` sont lus, en centimètres, et hors du hash d'état ; une charge limite
/// écrite à la main y entre (B-03).
#[test]
fn grands_ouvrages() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let millau = base.affichage.grands_ouvrages().iter().find(|o| o.id == "viaduc-de-millau").unwrap();
    assert_eq!((millau.ponts.as_slice(), millau.piles.len()), ([240107924].as_slice(), 1));
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let avant = charger(&d, &["base"]).unwrap();
    ecrire(&d, "base/grands-ouvrages/pont.toml", &GRAND_OUVRAGE.replace("{plus}", ""));
    let sans = charger(&d, &["base"]).unwrap();
    assert_eq!(avant.hash(), sans.hash(), "un ouvrage ne change pas le hash du catalogue");
    let o = &sans.affichage.grands_ouvrages()[0];
    assert_eq!((o.axe[1], o.travees[1]), ([50_030_000, 680_000_000, 5_200], 20_000));
    assert_eq!((o.pylones[0].barres[0].de, o.suspension.unwrap().tete), ([0, 700, -6_000], 9_000));
    assert!(sans.charges_ponts().is_empty());
    ecrire(&d, "base/grands-ouvrages/pont.toml", &GRAND_OUVRAGE.replace("{plus}", "charge = 40"));
    let avec = charger(&d, &["base"]).unwrap();
    assert_eq!((avec.charge_pont(7), avec.charge_pont(8)), (Some(40), None));
    assert_ne!(sans.hash(), avec.hash(), "une charge change le hash du catalogue");
}

const MONUMENT: &str = "[monument]
modele = \"tour-eiffel\"
batiments = [9, 3, 1]
zone = \"LAMB93\"
position = [648238.0, 6862255.8, 33.5]
cap = 315.5
";

/// Les monuments de `base` sont lus, leur bâtiment principal d'abord, et hors du hash d'état (B-02).
#[test]
fn monuments() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let eiffel = base.affichage.monuments().iter().find(|m| m.id == "tour-eiffel").unwrap();
    assert_eq!((eiffel.principal(), eiffel.batiments.len(), eiffel.loin), (Some(162_699), 4, true));
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let avant = charger(&d, &["base"]).unwrap();
    ecrire(&d, "base/monuments/tour.toml", MONUMENT);
    let avec = charger(&d, &["base"]).unwrap();
    assert_eq!(avant.hash(), avec.hash(), "un monument ne change pas le hash du catalogue");
    let m = &avec.affichage.monuments()[0];
    assert_eq!((m.batiments.as_slice(), m.cap, m.loin), ([9, 1, 3].as_slice(), 3_155, false));
    assert_eq!(m.position, [64_823_800, 686_225_580, 3_350]);
}

#[test]
fn monuments_refuses() {
    for (de, a, attendu) in [
        ("[9, 3, 1]", "[]", "batiments (nombre) = 0 hors des bornes"),
        ("[9, 3, 1]", "[9, 3, 9]", "batiments : 9 en double"),
        ("cap = 315.5", "cap = 360.0", "cap = 360 hors des bornes"),
        ("33.5]", "10001.0]", "position (altitude) = 10001 hors des bornes"),
        ("tour-eiffel", "../tour", "modele « ../tour » invalide"),
        ("tour-eiffel", "tour-effeil", "« tour-effeil » : aucun asset de ce nom"),
    ] {
        let d = dossier();
        mod_valide(&d, "base", &[]);
        assert_eq!(MONUMENT.matches(de).count(), 1, "{de}");
        ecrire(&d, "base/monuments/tour.toml", &MONUMENT.replace(de, a));
        refuse(&d, &["base"], attendu);
    }
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/monuments/a.toml", MONUMENT);
    ecrire(&d, "base/monuments/b.toml", MONUMENT);
    refuse(&d, &["base"], "bâtiment 9 déjà dans « a »");
}

/// Les tutoriels du scénario officiel : ce que le serveur accepte, le client le lit, et les textes restent courts et
/// simples.
#[test]
fn tutoriels_officiels() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let tutoriels = base.affichage.tutoriels();
    assert!(tutoriels.len() >= 20, "{} tutoriels", tutoriels.len());
    let mut chapitres: Vec<&str> = Vec::new();
    let mut ranges: Vec<_> = tutoriels.iter().collect();
    ranges.sort_by_key(|t| t.ordre);
    for t in ranges {
        assert!(t.valide(), "{}", t.id);
        assert_eq!(t.scenario, "officiel", "{}", t.id);
        assert!((3..=6).contains(&t.etapes.len()), "{} : {} étapes", t.id, t.etapes.len());
        if chapitres.last() != Some(&t.chapitre.as_str()) {
            assert!(!chapitres.contains(&t.chapitre.as_str()), "{} : le chapitre « {} » est coupé", t.id, t.chapitre);
            chapitres.push(&t.chapitre);
        }
        let etapes = t.etapes.iter();
        let bulles = etapes.clone().flat_map(|e| e.bulles.iter().map(|b| &b.texte));
        let etiquettes = etapes.clone().flat_map(|e| e.acteurs.iter().map(|a| &a.etiquette));
        for texte in etapes.map(|e| &e.texte).chain(bulles).chain(etiquettes).chain([&t.titre, &t.chapitre]) {
            assert!(!texte.contains(['—', '–', ';', '(']), "{} : « {texte} »", t.id);
        }
    }
}

const TUTORIEL: &str = "[tutoriel]
scenario = \"essai\"
chapitre = \"Premiers pas\"
ordre = 1
titre = \"Regarder\"

[[tutoriel.etapes]]
texte = \"Regardez.\"
fond = \"herbe\"
duree = 4
acteurs = [{ image = \"dessin/soldat\", taille = 5, x = 50, y = 50 }]
";

/// Un tutoriel est de l'affichage : il ne change pas le hash d'état, donc pas la partie.
#[test]
fn tutoriels_hors_du_hash_et_refuses() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/scenarios/essai.toml", SCENARIO);
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
    let sans = charger(&d, &["base"]).unwrap();
    ecrire(&d, "base/tutoriels/a.toml", TUTORIEL);
    let avec = charger(&d, &["base"]).unwrap();
    assert_eq!(avec.hash(), sans.hash());
    assert_eq!((sans.affichage.tutoriels().len(), avec.affichage.tutoriels().len()), (0, 1));
    for (de, a, attendu) in [
        ("\"essai\"", "\"autre\"", "scenario : aucun scénario « autre »"),
        ("dessin/soldat", "unite/licorne", "etapes[1] : aucun objet « unite/licorne »"),
        ("Regardez.", "Pressez {touche:licorne}.", "etapes[1].texte « Pressez {touche:licorne}. »"),
    ] {
        assert_eq!(TUTORIEL.matches(de).count(), 1, "{de}");
        ecrire(&d, "base/tutoriels/a.toml", &TUTORIEL.replace(de, a));
        refuse(&d, &["base"], attendu);
    }
    ecrire(&d, "base/tutoriels/a.toml", TUTORIEL);
    ecrire(&d, "base/tutoriels/b.toml", TUTORIEL);
    refuse(&d, &["base"], "ordre 1 déjà pris par « a »");
}

/// Règles des bâtiments (B-02, A-06) : un mod sans elles n'en a pas ; un seul objet, aux seuils croissants.
#[test]
fn regles_des_batiments() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let r = base.batiments().unwrap();
    // Une maison en maçonnerie, puis un blockhaus, que rien ne brûle.
    assert_eq!((r.classes[2].souffle, r.classes[2].feu), ([0.9, 3.5, 6.5], 75.0));
    assert_eq!((r.classes[6].eclair, r.classes[6].feu, r.classes[6].effondre), (0.0, 0.0, false));
    let regles = std::fs::read_to_string(mods_du_depot().join("base/batiments/batiments.toml")).unwrap();
    let d = dossier();
    mod_valide(&d, "base", &[]);
    assert!(charger(&d, &["base"]).unwrap().batiments().is_none());
    ecrire(&d, "base/batiments/a.toml", &regles);
    assert_eq!(charger(&d, &["base"]).unwrap().batiments(), Some(r));
    for (de, a, attendu) in [
        ("souffle = [0.9, 3.5, 6.5]", "souffle = [0.9, 6.5, 3.5]", "maconnerie.souffle : seuils croissants"),
        ("portee_contagion = 40.0", "portee_contagion = 80.0", "portee_contagion = 80 hors des bornes"),
        ("[batiments.hangar]", "[batiments.grange]", "grange"),
    ] {
        assert!(regles.contains(de), "{de}");
        ecrire(&d, "base/batiments/a.toml", &regles.replace(de, a));
        refuse(&d, &["base"], attendu);
    }
    ecrire(&d, "base/batiments/a.toml", &regles);
    ecrire(&d, "base/batiments/b.toml", &regles);
    refuse(&d, &["base"], "2 objets « batiments »");
}

/// Une tile surchargée deux fois est refusée (A-11) : les refus des marées comptent comme les autres.
#[test]
fn surcharges_de_maree_refusees() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let maree = "[surcharge_maree]\nsource = { zone = \"LAMB93\", x = 124, y = 6834 }\n\
                 tiles = [{ zone = \"LAMB93\", x = [141, 142], y = [6820, 6820] }]\n";
    ecrire(&d, "base/marees/a.toml", maree);
    ecrire(&d, "base/marees/b.toml", maree);
    refuse(&d, &["base"], "déjà surchargée par « a »");
}

#[test]
fn grands_ouvrages_refuses() {
    let ouvrage = GRAND_OUVRAGE.replace("{plus}", "");
    for (de, a, attendu) in [
        ("travees = [50.0, 200.0, 50.0]", "travees = [50.0, 250.0, 50.0]", "350 m en tout, pour un axe de 300 m"),
        ("appuis = [0, 3]", "appuis = [0, 4]", "appuis hors de l'ouvrage"),
        ("ponts = [7]", "ponts = [7, 7]", "pont en double"),
        ("largeur = 12.0", "largeur = 0.0", "poutres = 0 hors des bornes"),
        ("#d8d8d4", "blanc", "suspension.teinte : « blanc » n'est pas une couleur"),
        ("hauteur = 2.5", "epaisseur = 2.5", "epaisseur"),
    ] {
        let d = dossier();
        mod_valide(&d, "base", &[]);
        assert_eq!(ouvrage.matches(de).count(), 1, "{de}");
        ecrire(&d, "base/grands-ouvrages/pont.toml", &ouvrage.replace(de, a));
        refuse(&d, &["base"], attendu);
    }
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/grands-ouvrages/a.toml", &ouvrage);
    ecrire(&d, "base/grands-ouvrages/b.toml", &ouvrage);
    refuse(&d, &["base"], "pont 7 déjà dans « a »");
}

/// Les plans du mod `base` se compilent entiers ; un plan dont un élément en recouvre un autre, ou
/// s'empile sur rien, est refusé (CONSTRUCTIONS.md, Plans).
#[test]
fn plans_de_pose() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let taille = |id: &str| base.plans().iter().find(|p| p.id == id).unwrap().elements.len();
    assert_eq!((taille("poste-de-combat"), taille("fob")), (72, 463));

    let d = dossier();
    std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
    ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"1.0.0\"\ndependances = [\"base\"]\n");
    ecrire(&d, "essai/locales/fr/essai.ftl", "plan-essai = Essai\n");
    let plan =
        |elements: &str| ecrire(&d, "essai/plans/essai.toml", &format!("[plan]\nconstructions = [{elements}]\n"));
    let hesco = "{ type = \"hesco\", x = 0.0, y = 0.0 }";
    // Accolés, empilés, et un filet par-dessus : rien ne se gêne.
    plan(&format!(
        "{hesco}, {{ type = \"hesco\", x = 1.18, y = 0.0 }}, {{ type = \"hesco\", x = 0.0, y = 0.0, niveau = 1 }}, \
         {{ type = \"filet-de-camouflage\", x = 0.0, y = 0.0 }}"
    ));
    let c = charger(&d, &["base", "essai"]).unwrap();
    assert_eq!(c.plans().iter().find(|p| p.id == "essai").unwrap().elements.len(), 4);
    for (de_plus, attendu) in [
        ("{ type = \"hesco\", x = 1.0, y = 0.0 }", "recouvre l'élément 0 du plan"),
        ("{ type = \"hesco\", x = 1.18, y = 0.0, niveau = 1 }", "sans l'élément du dessous"),
        ("{ type = \"donjon\", x = 5.0, y = 0.0 }", "aucune construction « donjon »"),
    ] {
        plan(&format!("{hesco}, {de_plus}"));
        refuse(&d, &["base", "essai"], attendu);
    }
}

#[test]
fn schema_a_jour() {
    let dossier = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema");
    for (nom, contenu) in catalogue::schemas() {
        let versionne = std::fs::read_to_string(dossier.join(nom)).unwrap_or_default();
        // Ce qui manque, de la première à la dernière différence : la CI est seule à le régénérer.
        let (a, b): (Vec<&str>, Vec<&str>) = (versionne.lines().collect(), contenu.lines().collect());
        let debut = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        let fin = a[debut..].iter().rev().zip(b[debut..].iter().rev()).take_while(|(x, y)| x == y).count();
        assert!(
            versionne == contenu,
            "schema/{nom} n'est pas à jour (cargo run -- --schema schema) ; ligne {}, versionné :\n{}\nattendu :\n{}",
            debut + 1,
            a[debut..a.len() - fin].join("\n"),
            b[debut..b.len() - fin].join("\n")
        );
    }
}

#[test]
fn surcharge_par_un_mod_suivant() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "lent/mod.toml", "id = \"lent\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n");
    ecrire(&d, "lent/zombies/ordinaire.toml", &ZOMBIE.replace("vitesse_course = 3.0", "vitesse_course = 1.0"));
    // Déclaré avant base, chargé après : la dépendance l'emporte sur l'ordre déclaré.
    let c = charger(&d, &["lent", "base"]).unwrap();
    assert_eq!(c.mods().iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["base", "lent"]);
    assert_eq!(c.zombies().len(), 1);
    assert_eq!(c.zombies()[0].vitesse_course, 1.0);
}

#[test]
fn champ_inconnu() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/ordinaire.toml", &format!("{ZOMBIE}vitesse_vol = 2.0\n"));
    refuse(&d, &["base"], "vitesse_vol");
}

#[test]
fn champ_manquant() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/ordinaire.toml", &ZOMBIE.replace("rayon_contact = 1.0\n", ""));
    refuse(&d, &["base"], "rayon_contact");
}

#[test]
fn genre_inconnu() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/ordinaire.toml", "[vampire]\nvitesse = 1.0\n");
    refuse(&d, &["base"], "vampire");
}

#[test]
fn ressources() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let f34 = c.id_ressource("f-34").unwrap();
    assert_eq!(c.ressource(f34).map(|r| r.unite), Some(catalogue::UniteCompte::Litre));
    // Tout ce qui renvoie à une ressource y renvoie par son indice.
    let hk = c.armes().iter().find(|a| a.id == "hk416f").unwrap();
    assert_eq!(hk.munitions[0].ressource, c.id_ressource("cartouche-5-56x45").unwrap());
    // Le canon de 25 : explosif, puis perforant ; la dotation du VBCI, munition par munition.
    let canon = c.armes().iter().position(|a| a.id == "canon-25").unwrap();
    let ids: Vec<_> =
        c.armes()[canon].munitions.iter().map(|m| c.ressources()[m.ressource.0 as usize].id.as_str()).collect();
    assert_eq!(ids, ["obus-25x137-explosif", "obus-25x137-perforant"]);
    let vbci = c.unite(c.id_unite("vbci").unwrap()).unwrap();
    assert_eq!(vbci.armes[0].coups, [160, 240, 0, 0]);
    // Chaque avion du scénario officiel est garé à portée d'un dépôt qui a son carburant.
    let s = c.scenario("officiel").unwrap();
    let avions = s.aeronefs.iter().filter(|a| a.pont.is_none() && c.aeronef(a.genre).unwrap().voilure_fixe.is_some());
    for a in avions {
        let plein = |d: &&DepotInitial| d.stocks.iter().any(|(r, _)| *r == f34);
        let a_portee = |d: &DepotInitial| d.position.distance(a.position) <= d.rayon;
        assert!(s.depots.iter().filter(plein).any(a_portee), "{a:?}");
    }

    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/ressources/f-34.toml", "[ressource]\nunite = \"litre\"\nmasse = 0.8\nvolume = 1.0\n");
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nressource-f-34 = F-34\n");
    assert!(charger(&d, &["base"]).is_ok());
    ecrire(&d, "base/ressources/f-34.toml", "[ressource]\nunite = \"baril\"\nmasse = 0.8\nvolume = 1.0\n");
    refuse(&d, &["base"], "baril");
    ecrire(&d, "base/ressources/f-34.toml", "[ressource]\nunite = \"litre\"\nmasse = -1.0\nvolume = 1.0\n");
    refuse(&d, &["base"], "masse = -1 hors des bornes");
    // Une arme dont la munition n'est pas une ressource.
    ecrire(&d, "base/ressources/f-34.toml", "[ressource]\nunite = \"litre\"\nmasse = 0.8\nvolume = 1.0\n");
    let arme = std::fs::read_to_string(mods_du_depot().join("base/armes/hk416f.toml")).unwrap();
    ecrire(&d, "base/armes/hk416f.toml", &arme.replace("\"cartouche-5-56x45\"", "\"f-35\""));
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nressource-f-34 = F-34\narme-hk416f = HK416F\n");
    refuse(&d, &["base"], "munition « f-35 » : aucune ressource de ce nom");
}

/// La famille de modèles d'une ressource (D-05) part dans l'affichage, hors du hash d'état.
#[test]
fn familles_de_modeles_des_ressources() {
    use beta1_common::affichage::GenreModele::Ressource;
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    assert_eq!(base.affichage.modele(Ressource, "obus-155-explosif"), Some("obus"));
    assert_eq!(base.affichage.modele(Ressource, "conteneurs-maritimes-20-pieds"), Some("conteneur-20"));
    assert_eq!(base.affichage.modele(Ressource, "gazole-routier"), Some("futs"));
    assert_eq!(base.affichage.modele(Ressource, "eau-non-potable"), Some("cuve-eau"));
    // Une arme nucléaire ne se montre pas.
    assert_eq!(base.affichage.modele(Ressource, "asmp-a"), None);
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let bois = "[ressource]\nunite = \"kilogramme\"\nmasse = 1.0\nvolume = 2.0\n";
    ecrire(&d, "base/ressources/bois.toml", bois);
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nressource-bois = Bois\n");
    let sans = charger(&d, &["base"]).unwrap();
    ecrire(&d, "base/ressources/bois.toml", &format!("{bois}modele = \"bois\"\n"));
    let avec = charger(&d, &["base"]).unwrap();
    assert_eq!(sans.hash(), avec.hash(), "une famille ne change pas le hash du catalogue");
    assert_ne!(sans.affichage.hash(), avec.affichage.hash(), "elle change le hash d'affichage");
    ecrire(&d, "base/ressources/bois.toml", &format!("{bois}modele = \"Bois\"\n"));
    refuse(&d, &["base"], "modele « Bois » invalide");
}

/// Les assets d'un mod (F-03) : ce que les données citent existe, et rien n'y est sans licence.
#[test]
fn assets_des_mods() {
    use beta1_common::affichage::GenreModele::Ressource;
    let d = dossier();
    mod_valide(&d, "base", &[]);
    mod_valide(&d, "m", &["base"]);
    std::fs::remove_file(d.join("m/styles/defaut.toml")).unwrap();
    std::fs::remove_file(d.join("m/zombies/ordinaire.toml")).unwrap();
    ecrire(&d, "m/locales/fr/m.ftl", "ressource-bois = Bois\n");
    let citer = |modele: &str| {
        let bois = "[ressource]\nunite = \"kilogramme\"\nmasse = 1.0\nvolume = 2.0\n";
        ecrire(&d, "m/ressources/bois.toml", &format!("{bois}modele = \"{modele}\"\n"));
    };
    citer("m:rondins");
    refuse(&d, &["base", "m"], "« m:rondins » : aucun asset de ce nom");

    let asset = |id: &str, plus: &str| {
        format!(
            "[[asset]]\nid = \"{id}\"\ngenre = \"construction\"\nfichier = \"assets/{id}.glb\"\n\
             titre = \"Rondins\"\nauteur = \"Quelqu'un\"\nlicence = \"CC0-1.0\"\n{plus}"
        )
    };
    ecrire(&d, "m/assets/tas-rondins.glb", "glTF\u{2}\0\0\0");
    refuse(&d, &["base", "m"], "fichier qu'assets.toml ne déclare pas");
    ecrire(&d, "m/assets.toml", &asset("tas-rondins", ""));
    let avec = charger(&d, &["base", "m"]).unwrap();
    assert_eq!(avec.affichage.modele(Ressource, "bois"), Some("m:rondins"));

    // Prendre la place d'un modèle de `base` ne change rien aux données : c'est l'affaire de la publication.
    ecrire(&d, "m/assets.toml", &asset("tas-rondins", "remplace = \"base:tas-bois\"\n"));
    assert_eq!(charger(&d, &["base", "m"]).unwrap().hash(), avec.hash());
    ecrire(&d, "m/assets.toml", &asset("tas-rondins", "remplace = \"base:donjon\"\n"));
    refuse(&d, &["base", "m"], "remplace « base:donjon » : aucun asset de cette nature");
    ecrire(&d, "m/assets/tas-rondins.glb", "<html>");
    ecrire(&d, "m/assets.toml", &asset("tas-rondins", ""));
    refuse(&d, &["base", "m"], "pas un fichier .glb lisible");
}

/// Le modèle d'une arme part dans l'affichage ; une arme de bord sans modèle montre son porteur.
#[test]
fn modeles_des_armes() {
    use beta1_common::affichage::GenreModele::Arme;
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    assert_eq!(base.affichage.modele(Arme, "hk416f"), Some("hk416f"));
    assert_eq!(base.affichage.modele(Arme, "mitrailleuse-7-62"), Some("mag-58"));
    assert_eq!(base.affichage.modele(Arme, "akeron-mp"), Some("poste-akeron-mp"));
    assert_eq!(base.affichage.modele(Arme, "canon-155"), None);
}

/// Ce qu'on entend d'un objet, son signe sur la carte et les saisons des arbres viennent des données (E-02), hors du hash
/// d'état ; un son que personne ne fournit est refusé.
#[test]
fn bruits_signes_et_saisons() {
    use beta1_common::affichage::GenreModele::{Aeronef, Unite};
    use beta1_common::affichage::bruits::Occasion;
    use beta1_common::affichage::signes::Signe;
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let a = &base.affichage;
    let attendus = [
        (Occasion::Tir, "hk416f", Some("tir-hk416f")),
        (Occasion::TirLointain, "hk416f", Some("tir-hk416f-lointain")),
        (Occasion::Arrivee, "obus-76", Some("sifflement-obus")),
        (Occasion::Route, "hk416f", None),
    ];
    for (occasion, id, son) in attendus {
        assert_eq!(a.bruit(occasion, id), son, "{occasion:?} {id}");
    }
    assert!(a.bruit(Occasion::Vol, "a400m").is_some() && a.bruit(Occasion::Montee, "rafale-c").is_some());
    assert_eq!(a.signe(Unite, "chef-de-groupe"), Some(Signe::Chef));
    assert_eq!(a.signe(Aeronef, "drone-patroller"), Some(Signe::Drone));
    assert_eq!((a.signe(Unite, "fusilier"), a.signe(Aeronef, "a400m")), (None, None));
    assert_eq!(a.saisons().len(), 11);

    let d = dossier();
    std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
    let hk = std::fs::read_to_string(mods_du_depot().join("base/armes/hk416f.toml")).unwrap();
    ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n");
    ecrire(&d, "essai/armes/hk416f.toml", &hk.replace("\"tir-hk416f\"", "\"tir-inconnu\""));
    refuse(&d, &["base", "essai"], "« tir-inconnu » : aucun asset de ce nom (son)");
}

#[test]
fn hors_bornes() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/ordinaire.toml", &ZOMBIE.replace("vitesse_course = 3.0", "vitesse_course = 300.0"));
    refuse(&d, &["base"], "vitesse_course = 300 hors des bornes");
}

/// Seuils du réflexe d'abri (D-02) : sans bloc, ceux par défaut ; un seuil donné change seul.
#[test]
fn seuils_du_reflexe_d_abri() {
    let d = dossier();
    std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
    let fusilier = std::fs::read_to_string(mods_du_depot().join("base/unites/fusilier.toml")).unwrap();
    let abri = |c: &Catalogue, id: &str| c.unite(c.id_unite(id).unwrap()).unwrap().abri;
    ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n");
    ecrire(&d, "essai/unites/fusilier.toml", &format!("{fusilier}\n[unite.abri]\nmenace = 3.0\n"));
    let c = charger(&d, &["base", "essai"]).unwrap();
    let defaut = abri(&c, "sapeur");
    assert_eq!((defaut.menace, defaut.rayon_menace, defaut.pertes, defaut.portee), (1.0, 60.0, 0.5, 150.0));
    assert_eq!(abri(&c, "fusilier"), beta1_common::catalogue::Abri { menace: 3.0, ..defaut });
    ecrire(&d, "essai/unites/fusilier.toml", &format!("{fusilier}\n[unite.abri]\npertes = 1.5\n"));
    refuse(&d, &["base", "essai"], "abri.pertes = 1.5 hors des bornes");
}

#[test]
fn duree_hors_tick() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/ordinaire.toml", &ZOMBIE.replace("periode_cap = 4.0", "periode_cap = 4.01"));
    refuse(&d, &["base"], "ne tombe pas sur un tick");
}

#[test]
fn texte_absent() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/locales/fr/base.ftl", "autre-cle = Autre\n");
    refuse(&d, &["base"], "texte « zombie-ordinaire » absent");
}

#[test]
fn fluent_invalide() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = { $\n");
    refuse(&d, &["base"], "Fluent");
}

#[test]
fn identifiant_invalide() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/Coureur_Rapide.toml", ZOMBIE);
    refuse(&d, &["base"], "identifiant « Coureur_Rapide » invalide");
}

#[test]
fn doublon_dans_un_mod() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/autres/ordinaire.toml", ZOMBIE);
    refuse(&d, &["base"], "déjà défini");
}

#[test]
fn fichier_inattendu() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/notes.txt", "");
    refuse(&d, &["base"], "fichier inattendu");
}

#[test]
fn dependance_absente() {
    let d = dossier();
    mod_valide(&d, "extra", &["base"]);
    refuse(&d, &["extra"], "dépendance « base » absente");
}

#[test]
fn cycle() {
    let d = dossier();
    mod_valide(&d, "a", &["b"]);
    mod_valide(&d, "b", &["a"]);
    refuse(&d, &["a", "b"], "cycle de dépendances entre : a, b");
}

#[test]
fn id_du_mod_different_du_dossier() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/mod.toml", "id = \"autre\"\nversion = \"1.0.0\"\n");
    refuse(&d, &["base"], "différent du dossier");
}

#[test]
fn mod_introuvable() {
    let d = dossier();
    refuse(&d, &["base"], "lecture impossible");
}

/// Cours d'eau et ponts du génie (A-08) : les règles de `base`, et le chargement avec lequel leurs véhicules partent.
#[test]
fn eaux_et_ponts_du_genie() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    assert!(c.eaux().is_some_and(|e| e.gue > 0.0 && e.allure > 0.0 && e.allure < 1.0));
    for (vehicule, pont) in [("sprat", "pont-assaut"), ("pfm", "pont-flottant")] {
        let u = c.id_unite(vehicule).unwrap();
        let v = c.unite(u).unwrap().vehicule.as_ref().unwrap();
        let p = c.construction(c.id_construction(pont).unwrap()).unwrap();
        assert!(p.pont.is_some() && p.batie_par(u, None) && p.solidite.recuperation == 1.0, "{pont}");
        assert_eq!(v.dotation, p.cout, "un {vehicule} part avec un {pont}");
        // Il l'emporte, et en vient seul à bout.
        let masse: f32 = v.dotation.iter().map(|&(r, q)| c.ressource(r).unwrap().masse * q).sum();
        assert!(masse <= v.fret.unwrap().masse && c.unite(u).unwrap().bras() >= p.batisseurs_min, "{vehicule}");
    }
}

/// La marche motorisée de `base` : on ne monte pas plus loin que là où l'on irait à pied, et le véhicule attend moins
/// longtemps qu'on ne renonce à en trouver un autre (D-01). Une arme incendiaire allume plus d'un bâtiment sur deux (A-06).
#[test]
fn marche_motorisee_et_incendiaires() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let m = c.marche().unwrap();
    assert!(m.rayon < m.a_pied && m.attente < m.renoncement, "{m:?}");
    assert!(c.batiments().is_some_and(|b| b.incendiaire > 0.5 && b.incendiaire < 1.0));
    assert!(c.bombes().iter().any(|b| b.charge.incendiaire.is_some()));
}

#[test]
fn sante_regiments_et_reaffectation() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let base = mods_du_depot().join("base");
    let ressources = [
        "rations-de-combat",
        "eau-potable",
        "eau-non-potable",
        "medicaments",
        "materiel-medical",
        "sang-et-produits-sanguins",
        "vetements-chauds",
        "couvertures",
        "bois",
        "batteries-et-piles",
        "sacs-mortuaires",
    ];
    let sante = std::fs::read_to_string(base.join("sante/sante.toml")).unwrap();
    for r in ressources {
        let t = std::fs::read_to_string(base.join(format!("ressources/{r}.toml"))).unwrap();
        ecrire(&d, &format!("base/ressources/{r}.toml"), &t);
    }
    let mut textes = "zombie-ordinaire = Zombie\nregiment-a = A\n".to_owned();
    for r in ressources {
        textes.push_str(&format!("ressource-{r} = {r}\n"));
    }
    ecrire(&d, "base/locales/fr/base.ftl", &textes);
    ecrire(&d, "base/regiments/a.toml", "[regiment]\nmoral = 0.5\n");
    ecrire(&d, "base/sante/sante.toml", &sante);
    // Il manque la ressource des corps.
    refuse(&d, &["base"], "ressources.corps « corps » : aucune ressource de ce nom");
    ecrire(&d, "base/ressources/corps.toml", "[ressource]\nunite = \"piece\"\nmasse = 80.0\nvolume = 200.0\n");
    textes.push_str("ressource-corps = Corps\n");
    ecrire(&d, "base/locales/fr/base.ftl", &textes);
    let c = charger(&d, &["base"]).unwrap();
    assert_eq!(c.sante().unwrap().eau_par_prise, 2.0);
    assert_eq!(c.regiment(c.id_regiment("a").unwrap()).unwrap().debandade, 1.0);
    // Deux objets « sante », un paramètre hors bornes, un régiment inconnu.
    ecrire(&d, "base/sante/autre.toml", &sante);
    refuse(&d, &["base"], "2 objets « sante »");
    std::fs::remove_file(d.join("base/sante/autre.toml")).unwrap();
    ecrire(&d, "base/sante/sante.toml", &sante.replace("flou = 0.1", "flou = 0.5"));
    refuse(&d, &["base"], "flou = 0.5 hors des bornes");
    ecrire(&d, "base/sante/sante.toml", &sante);
    ecrire(&d, "base/regiments/a.toml", "[regiment]\ndebandade = 2.0\n");
    refuse(&d, &["base"], "debandade = 2 hors des bornes");
}

/// D-05 : le camion à bras porte un conteneur aussi plein que le permettent les règles ; les
/// autres camions n'en portent pas.
#[test]
fn le_pplog_porte_un_conteneur_au_plus_lourd() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let fret = |id: &str| base.unite(base.id_unite(id).unwrap()).unwrap().vehicule.as_ref().unwrap().fret.unwrap();
    let x = base.emballages().unwrap().conteneur.unwrap();
    let vide = base.ressource(x.vide).unwrap();
    let f = fret("pplog");
    assert!(f.levage > 0.0 && vide.masse + x.masse <= f.masse && vide.volume <= f.volume, "{x:?} sur {f:?}");
    assert!(x.volume < vide.volume, "l'intérieur est plus petit que l'extérieur");
    assert_eq!(fret("gbc-180").levage, 0.0);
}

#[test]
fn le_plein_d_un_soldat_tient_dans_son_inventaire() {
    let base = charger(&mods_du_depot(), &["base"]).unwrap();
    let u = base.unite(base.id_unite("fusilier").unwrap()).unwrap();
    let i = u.inventaire.unwrap();
    let plein = u.charge(base.ressources(), base.armes(), (base.sante(), base.colons()), &i.provisions);
    // Sans son sac à dos, il n'emporterait pas tout.
    assert!(plein.tient_dans(i.place()) && !plein.tient_dans(i.porte), "{plein:?} dans {i:?}");
    let d = dossier();
    std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
    ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n");
    let fusilier = std::fs::read_to_string(d.join("base/unites/fusilier.toml")).unwrap();
    for (de, a, attendu) in [
        ("eau = 4.0", "eau = 40.0", "inventaire : le plein fait"),
        ("rations = 2.0", "rations = 1.5", "inventaire.rations = 1.5 : un nombre entier"),
    ] {
        assert!(fusilier.contains(de), "{de}");
        ecrire(&d, "essai/unites/fusilier.toml", &fusilier.replace(de, a));
        refuse(&d, &["base", "essai"], attendu);
    }
}

#[test]
fn toutes_les_erreurs_d_un_coup() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/a.toml", &ZOMBIE.replace("vitesse_course = 3.0", "vitesse_course = 300.0"));
    ecrire(&d, "base/zombies/b.toml", &format!("{ZOMBIE}inconnu = 1\n"));
    let e = charger(&d, &["base"]).unwrap_err();
    // a : borne + texte absent ; b : champ inconnu.
    assert_eq!(e.len(), 3, "{e}");
}

const SCENARIO: &str = "[scenario]
graine = 1
densite_zombies = 1.0
type_zombie = \"ordinaire\"
zones_peuplees = [\"LAMB93\"]
tiles_actives = [{ zone = \"LAMB93\", x = [1, 2], y = [3, 4] }]
";

#[test]
fn scenario_compile() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/scenarios/essai.toml", SCENARIO);
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
    let c = charger(&d, &["base"]).unwrap();
    let s = c.scenario("essai").unwrap();
    assert_eq!(s.tiles_actives.len(), 4);
    assert_eq!(s.type_zombie, c.id_zombie("ordinaire").unwrap());
    assert_eq!(s.zones_peuplees, [0]);
}

#[test]
fn scenario_type_de_zombie_inconnu() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/scenarios/essai.toml", &SCENARIO.replace("\"ordinaire\"", "\"coureur\""));
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
    refuse(&d, &["base"], "type_zombie « coureur » : aucun zombie de ce nom");
}

#[test]
fn scenario_zone_inconnue() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/scenarios/essai.toml", &SCENARIO.replace("[\"LAMB93\"]", "[\"MARS\"]"));
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
    refuse(&d, &["base"], "MARS");
}

#[test]
fn stocks_des_lieux() {
    // Mod base : aéroports et bases aériennes, mairies, bases militaires, dépôts pétroliers et raffineries, usines et
    // hôpitaux, catégories croissantes.
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let s = c.scenario("officiel").unwrap();
    let noms: Vec<_> =
        s.stocks_lieux.iter().map(|x| beta1_common::lieux::CATEGORIES[usize::from(x.categorie)]).collect();
    assert_eq!(
        noms,
        ["aerien", "aerien", "mairies", "militaire", "raffineries", "raffineries", "armement", "hopitaux"]
    );
    // Les raffineries en activité ont leurs propres cuves, les dépôts pétroliers le stock de la catégorie.
    let genre = |k: usize| s.stocks_lieux[k].genre.map(|g| c.lieux()[usize::from(g)].id.as_str());
    assert_eq!([genre(4), genre(5)], [None, Some("raffinage")]);
    // Du Jet A-1 aux aéroports civils, du F-34 aux bases aériennes.
    let carburants = s.stocks_lieux[..2].iter().map(|x| {
        let genre = x.genre.map_or("", |g| c.lieux()[usize::from(g)].id.as_str());
        let a = |nom: &str| x.stocks.iter().any(|&(r, _)| Some(r) == c.id_ressource(nom));
        (genre, a("jet-a1"), a("f-34"))
    });
    assert_eq!(carburants.collect::<Vec<_>>(), [("aeroport", true, false), ("base-aerienne", false, true)]);
    // Catégorie inconnue : refusée.
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let lieux = "\n[[scenario.stocks_lieux]]\ncategorie = \"casernes\"\nrayon = 100.0\nstocks = {}\n";
    ecrire(&d, "base/scenarios/essai.toml", &format!("{SCENARIO}{lieux}"));
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
    refuse(&d, &["base"], "stocks_lieux[0].categorie « casernes »");
    // Un type de lieu qui n'est pas de cette catégorie.
    let lieux = "\n[[scenario.stocks_lieux]]\ncategorie = \"aerien\"\nlieu = \"port\"\nrayon = 1.0\nstocks = {}\n";
    ecrire(&d, "base/scenarios/essai.toml", &format!("{SCENARIO}{lieux}"));
    refuse(&d, &["base"], "stocks_lieux[0].lieu « port »");
}

/// La partie officielle ne s'ouvre pas sur une frappe nucléaire (G-05, G-06) : aucun navire, aucun dépôt et aucun lieu
/// n'a d'ASMP-A au départ, et aucun avion n'en porte.
#[test]
fn aucun_asmp_a_au_depart() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let s = c.scenario("officiel").unwrap();
    let asmp = c.id_ressource("asmp-a").unwrap();
    let soutes = s.navires.iter().flat_map(|n| n.stocks.iter().chain(&n.aviation));
    let lieux = s.stocks_lieux.iter().flat_map(|x| &x.stocks);
    assert!(!soutes.chain(lieux).any(|&(r, _)| r == asmp));
    let toml = std::fs::read_to_string(mods_du_depot().join("base/scenarios/officiel.toml")).unwrap();
    let ecrit = |l: &&str| !l.trim_start().starts_with('#') && l.contains("asmp-a");
    assert_eq!(toml.lines().find(ecrit), None, "ni dépôt, ni chargement d'avion");
}

/// Le mod `base` montre la FOB et ses quinze poches, qui ont de quoi boire et manger ; une poche mal écrite est refusée.
#[test]
fn poches_de_survivants() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let s = c.scenario("officiel").unwrap();
    let noms: Vec<String> = s.lieux().into_iter().map(|l| l.nom).collect();
    assert_eq!(noms[..3], ["FOB Ouessant", "Mont-Saint-Michel", "Château de Chambord"]);
    assert_eq!((noms.len(), s.poches.len()), (16, 15));
    assert!(s.poches.iter().all(|p| p.stocks.len() >= 2), "des vivres et de l'eau");
    for (de, vers, attendu) in [
        ("survivants = 80", "survivants = 1000", "poches[0].survivants = 1000"),
        ("nom = \"Fort\"", "nom = \" \"", "poches[0] : nom vide"),
        ("x = 588596.0", "x = -1.0", "poches[0] : position hors de la zone"),
        ("stocks = {}", "stocks = { vin = 3.0 }", "poches[0].stocks « vin »"),
        ("batiment = 7", "batiment = 7", "« colons »"),
    ] {
        let d = dossier();
        mod_valide(&d, "base", &[]);
        let poche = "\n[[scenario.poches]]\nzone = \"LAMB93\"\nx = 588596.0\ny = 6725035.0\nnom = \"Fort\"\n\
                     batiment = 7\nsurvivants = 80\nstocks = {}\n"
            .replace(de, vers);
        ecrire(&d, "base/scenarios/essai.toml", &format!("{SCENARIO}{poche}"));
        ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
        refuse(&d, &["base"], attendu);
    }
}

/// Catégories de lieux (C-02) : `base` décrit toutes celles de la chaîne ; un mod en ajoute une, avec un type de lieu et
/// un lieu dans son scénario ; ce qui est mal écrit est refusé.
#[test]
fn categories_de_lieux() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let decrites = c.categories_lieux().filter(|x| c.affichage.categorie_lieux(x).is_some());
    assert_eq!(decrites.count(), beta1_common::lieux::CATEGORIES.len());
    assert!(c.categories_lieux().eq(beta1_common::lieux::CATEGORIES), "les catégories de la chaîne ont déjà leur code");
    let monde = |de: &str, vers: &str| {
        let d = dossier();
        std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
        ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"1.0.0\"\ndependances = [\"base\"]\n");
        ecrire(&d, "essai/locales/fr/essai.ftl", "categorie_lieux-musees = Musées\nlieu-musee = Musée\n");
        let categorie = "[categorie_lieux]\nicone = \"mairie\"\ncouleur = \"#a05020\"\necart = 24\n\
                         daltonisme = { couleur = \"orange\", forme = \"carre\" }\n";
        let lieu = "[lieu]\ncategorie = \"musees\"\nrayon = 80.0\ngarnison = 10\n";
        let pose = "\n[[scenario.lieux]]\ncategorie = \"musees\"\nzone = \"LAMB93\"\nx = 588596.0\ny = 6725035.0\n\
                    nom = \"Musée du Donjon\"\n";
        assert!([categorie, lieu, pose].iter().any(|x| x.contains(de)), "{de}");
        ecrire(&d, "essai/categories-lieux/musees.toml", &categorie.replace(de, vers));
        ecrire(&d, "essai/lieux/musee.toml", &lieu.replace(de, vers));
        ecrire(&d, "essai/scenarios/officiel.toml", &format!("{SCENARIO}{}", pose.replace(de, vers)));
        d
    };
    let c = charger(&monde("musees", "musees"), &["base", "essai"]).unwrap();
    let vue = c.affichage.categorie_lieux("musees").unwrap();
    assert_eq!((vue.couleur, vue.daltonisme, vue.visible, vue.nommee), ([0xa0, 0x50, 0x20], (1, 1), true, false));
    let poses = c.scenario("officiel").unwrap().lieux();
    assert_eq!((poses.len(), poses[0].categorie, c.code_categorie("musees")), (1, 14, Some(14)));
    assert_eq!(c.type_lieu(&poses[0]).map(|t| t.id.as_str()), Some("musee"));
    for (de, vers, attendu) in [
        ("\"musees\"", "\"palais\"", "lieux[0].categorie « palais » inconnue"),
        ("\"musees\"", "\"fob\"", "lieux[0].categorie « fob » : elle a sa propre liste"),
        ("x = 588596.0", "x = -1.0", "lieux[0] : position hors de la zone"),
        ("\"Musée du Donjon\"", "\" \"", "lieux[0] : nom vide"),
        ("\"#a05020\"", "\"brun\"", "couleur « brun »"),
        ("\"carre\"", "\"etoile\"", "daltonisme : une couleur parmi"),
        // Le symbole des raffineries.
        ("\"carre\"", "\"triangle\"", "daltonisme : le symbole de « raffineries »"),
        ("\"mairie\"", "\"../mairie\"", "icone « ../mairie »"),
    ] {
        refuse(&monde(de, vers), &["base", "essai"], attendu);
    }
}

/// Bâtiments retouchés (B-02) : par un objet, pour tous les scénarios, ou par un scénario ; un bâtiment mal décrit
/// est refusé.
#[test]
fn batiments_retouches() {
    let designe = |liste: &str| format!("[[{liste}]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837500.0\nbatiment = 7\n");
    let retouches = |ou: &str| {
        let ajoute = "latitude = 48.4632\nlongitude = -5.0844\nlongueur = 20.0\nlargeur = 10.0\nhauteur = 6.0\n";
        let (supprimes, endommages) = (designe(&format!("{ou}.supprimes")), designe(&format!("{ou}.endommages")));
        let endommages = endommages.replace("batiment = 7", "batiment = 8\ndegats = 1.0");
        format!("{supprimes}{endommages}[[{ou}.ajoutes]]\n{ajoute}")
    };
    let monde = |objet: &str, scenario: &str| {
        let d = dossier();
        mod_valide(&d, "base", &[]);
        ecrire(&d, "base/batiments/monuments.toml", objet);
        ecrire(&d, "base/scenarios/essai.toml", &format!("{SCENARIO}\n{scenario}"));
        ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
        d
    };
    let (objet, scenario) = (retouches("surcharge_batiments"), retouches("scenario.batiments"));
    let c = charger(&monde(&objet, &scenario), &["base"]).unwrap();
    let changes: Vec<_> = c.batiments_changes(c.scenario("essai")).collect();
    assert_eq!(changes.len(), 2);
    for b in changes {
        assert_eq!((b.supprimes[0].batiment, b.endommages[0].1), (7, 255));
        let a = &b.ajoutes[0];
        assert_eq!((a.contour.len(), a.hauteur_dm, a.etages, a.perte), (4, 60, 1, 0));
        // La façade, le premier côté, fait la largeur.
        let cote = [0, 1].map(|k| f64::from(a.contour[1][k] - a.contour[0][k]) / 16.0);
        assert!((cote[0].hypot(cote[1]) - 10.0).abs() < 0.2, "{cote:?}");
    }
    let sans = charger(&monde("[surcharge_batiments]\n", ""), &["base"]).unwrap();
    assert_ne!(sans.hash(), c.hash());
    for (de, vers, attendu) in [
        ("batiment = 8", "batiment = 7", "bâtiment 7 aussi supprimé"),
        ("degats = 1.0", "degats = 0.0", "endommages[0].degats = 0 hors des bornes"),
        ("x = 146500.0", "x = -1.0", "supprimes[0] : position hors de la zone"),
        ("longueur = 20.0\n", "", "« longueur » et « largeur », ou « contour »"),
        ("hauteur = 6.0", "hauteur = 0.0", "ajoutes[0].hauteur = 0 hors des bornes"),
        ("hauteur = 6.0", "hauteur = 6.0\nporte = 4", "ajoutes[0].porte = 4"),
        ("hauteur = 6.0", "hauteur = 6.0\nusage = \"Bunker\"", "ajoutes[0].usage « Bunker »"),
        ("longitude = -5.0844", "longitude = -35.0", "position hors des territoires"),
        (
            "longueur = 20.0\nlargeur = 10.0",
            "contour = [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]]",
            "contour croisé",
        ),
    ] {
        assert!(objet.contains(de), "{de}");
        refuse(&monde(&objet.replacen(de, vers, 1), ""), &["base"], attendu);
        refuse(&monde("[surcharge_batiments]\n", &scenario.replacen(de, vers, 1)), &["base"], attendu);
    }
    let deux_fois = objet.clone() + &designe("surcharge_batiments.supprimes");
    refuse(&monde(&deux_fois, ""), &["base"], "supprimes : bâtiment 7 deux fois");
}

/// On instruit des hommes, dans des camps décrits une seule fois (G-06).
#[test]
fn instruction_dans_un_camp() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let camps: Vec<_> = c.lieux().iter().filter(|t| t.instruction).collect();
    assert!(camps.len() == 1 && camps[0].noms.len() >= 5 && camps[0].garnison == 10 && camps[0].unites.len() == 2);
    // Tout soldat à pied peut être formé pendant la partie.
    let formes: Vec<_> = c.formations().iter().filter(|f| f.instruction.is_some()).flat_map(|f| &f.membres).collect();
    // Un équipage éjecté est venu avec son avion : on ne le forme pas à terre.
    let ejectes: Vec<_> = c.aeronefs().iter().filter_map(|a| a.ejection.as_ref()).flat_map(|e| &e.equipage).collect();
    let ejecte = |k: usize| ejectes.iter().any(|x| usize::from(x.0) == k);
    // Un poste à l'arrière se prend après une amputation (A-18), pas à l'instruction.
    let arriere = |k: usize| c.unites().iter().any(|u| u.reaffectation.is_some_and(|r| usize::from(r.0) == k));
    let mut soldats =
        c.unites().iter().enumerate().filter(|(k, u)| u.a_pied() && !u.civil && !ejecte(*k) && !arriere(*k));
    let oublie = soldats.find(|(k, _)| !formes.iter().any(|x| usize::from(x.0) == *k)).map(|(_, u)| &u.id);
    assert_eq!(oublie, None, "ce métier ne s'apprend nulle part");
    let formation = |instruction: &str| {
        format!("[formation]\nechelon = \"groupe\"\nmembres = [\"fusilier\"]\n[formation.instruction]\n{instruction}\n")
    };
    for (contenu, attendu) in [
        (formation("duree = 1.0\ndepuis = [\"vbci\"]"), "instruction.depuis : des unités à pied seulement"),
        (formation("duree = 1.0\ndepuis = [\"ninja\"]"), "instruction.depuis « ninja »"),
        (formation("duree = 0.0\ndepuis = [\"milicien\"]"), "instruction.duree = 0"),
        (formation("duree = 1.0\ndepuis = []"), "instruction.depuis vide"),
        (
            formation("duree = 1.0\ndepuis = [\"milicien\"]")
                .replace("\"groupe\"\n", "\"compagnie\"\nsubordonnees = [{ formation = \"section-vbci\" }]\n"),
            "instruction : « groupe-vbci » a des véhicules",
        ),
    ] {
        let d = dossier();
        std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
        ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"1.0.0\"\ndependances = [\"base\"]\n");
        ecrire(&d, "essai/formations/essai.toml", &contenu);
        ecrire(&d, "essai/locales/fr/essai.ftl", "formation-essai = Essai\n");
        refuse(&d, &["base", "essai"], attendu);
    }
}

/// Le type d'un lieu vient de sa catégorie et de son nom ; un type mal écrit est refusé.
#[test]
fn types_de_lieux() {
    use beta1_common::lieux::{CATEGORIES, Lieu};
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    for (categorie, nom, attendu) in [
        ("ports", "Port de Commerce de Brest", Some("grand-port")),
        ("ports", "Port Navalo", Some("port")),
        ("ports", "", Some("port")),
        ("ports", "Grand Port Maritime de Guyane", Some("port-de-guyane")),
        ("ports", "Port de Jarry", Some("port-d-importation")),
        ("ports", "Port de Commerce de Rochefort", Some("port-a-maree")),
        ("ports", "Terminal Transmanche de Caen-Ouistreham", Some("port-a-maree")),
        ("ports", "Port de Commerce de Kergroise", Some("grand-port")),
        ("raffineries", "Raffinerie de Donges", Some("raffinage")),
        ("raffineries", "Raffinerie des Antilles", Some("raffinage-d-outre-mer")),
        ("raffineries", "Dépôt pétrolier de Brest", Some("raffinerie")),
        ("armement", "Eurenco Sorgues", Some("usine-explosifs")),
        ("armement", "Naval Group Cherbourg", Some("chantier-naval")),
        ("armement", "Naval Group Ruelle", Some("usine-pieces")),
        ("armement", "Dassault Aviation Mérignac", Some("usine-avions")),
        ("armement", "Dassault Aviation Martignas-sur-Jalle", Some("usine-pieces")),
        ("armement", "Airbus Helicopters Marignane", Some("usine-helicopteres")),
        ("armement", "Arquus Limoges", Some("usine-vehicules")),
        ("armement", "KNDS France Roanne", Some("usine-blindes")),
        ("militaire", "Base navale de Toulon", Some("base-navale")),
        ("militaire", "5e RD, camp de Mailly", Some("camp-d-entrainement")),
        ("militaire", "3e RIMa", Some("base-militaire")),
        ("militaire", "4e RHFS, 5e RHC", Some("base-alat")),
        ("aerien", "Aéroport de Brest-Bretagne", Some("aeroport")),
        ("aerien", "Aérodrome d'Ouessant", Some("aerodrome")),
        ("aerien", "Base aérienne 118 Mont-de-Marsan", Some("base-aerienne")),
        ("mairies", "Mairie de Brest", None),
    ] {
        let categorie = CATEGORIES.iter().position(|c| *c == categorie).unwrap() as u8;
        let pos = beta1_common::geo::Pos { tile: beta1_common::geo::TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };
        let lieu = Lieu { categorie, pos, nom: nom.into() };
        assert_eq!(c.type_lieu(&lieu).map(|t| t.id.as_str()), attendu, "{nom}");
    }
    let lieu = |categorie: &str, suite: &str| {
        format!("[lieu]\ncategorie = \"{categorie}\"\nrayon = 100.0\ngarnison = 10\n{suite}\n")
    };
    for (contenu, attendu) in [
        (lieu("casernes", ""), "categorie « casernes » inconnue"),
        (lieu("gares", "unites = [\"vbci\"]"), "unites : des unités à pied seulement"),
        (lieu("gares", "regiments = [\"ninja\"]"), "« ninja »"),
        (lieu("gares", "noms = [\"Gare\"]"), "noms : « Gare » vide ou pas en minuscules"),
        (lieu("ports", ""), "noms : un autre type prend déjà tous les lieux de cette catégorie"),
        (lieu("gares", "recettes = [\"locomotive\"]"), "recettes : aucune recette « locomotive »"),
        (
            lieu("gares", "[lieu.arrivages]\nperiode = 14.0\nstocks = { \"acier\" = 1.0 }"),
            "arrivages : pour un port ou une raffinerie seulement",
        ),
        (lieu("gares", "[lieu.escale]\nportee = 3000.0\ndebit = 0.0\npassages = 60.0"), "escale.debit"),
        (lieu("gares", "[lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 0.0"), "escale.passages"),
        (
            lieu(
                "gares",
                "[lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 60.0\n\
                 quais = { longueur = 90.0, tirant_eau = 3.0, chalands = 2.0 }",
            ),
            "escale.quais.chalands",
        ),
        (
            lieu(
                "gares",
                "[lieu.escale]\nportee = 3000.0\ndebit = 360.0\npassages = 60.0\n\
                 quais = { longueur = 90.0, tirant_eau = 3.0, chalands = 0.5 }",
            ),
            "escale.quais : pour un port",
        ),
    ] {
        let d = dossier();
        std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
        ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"1.0.0\"\ndependances = [\"base\"]\n");
        ecrire(&d, "essai/lieux/essai.toml", &contenu);
        ecrire(&d, "essai/locales/fr/essai.ftl", "lieu-essai = Essai\n");
        refuse(&d, &["base", "essai"], attendu);
    }
}

/// Les ressources qui arrivent encore une fois la partie commencée : un site les fait, un port d'outre-mer les
/// reçoit.
fn trouvees(c: &Catalogue) -> Vec<IdRessource> {
    let arrivages = c.lieux().iter().filter_map(|t| t.arrivages.as_ref()).flat_map(|a| &a.stocks);
    let produits = c.recettes().iter().flat_map(|r| &r.produits);
    arrivages.chain(produits).map(|x| x.0).collect()
}

/// Rien de ce qu'on mange, porte, bâtit ou tire ne tient aux seuls stocks du départ (G-03, RESOURCES), hors ce qui se
/// prend sur place et les deux armes nucléaires.
#[test]
fn ce_qui_se_consomme_a_une_source() {
    const SUR_PLACE: [&str; 3] = ["eau-potable", "eau-non-potable", "vehicules-epaves"];
    const COMPTEES: [&str; 2] = ["asmp-a", "m51"];
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let trouvees = trouvees(&c);
    let s = c.sante().unwrap();
    let soldats = [s.ration, s.medicaments, s.materiel, s.vetements, s.couvertures, s.bois, s.sang, s.piles, s.sacs];
    let colons = c.colons().map(|x| x.vivres);
    let chantiers = c.constructions().iter().flat_map(|k| &k.cout).map(|x| x.0);
    let armes = c.armes().iter().flat_map(|a| &a.munitions).map(|m| m.ressource);
    let bombes = c.bombes().iter().map(|b| b.munition);
    for r in soldats.into_iter().chain(colons).chain(chantiers).chain(armes).chain(bombes) {
        let id = c.ressource(r).unwrap().id.as_str();
        assert!(trouvees.contains(&r) || SUR_PLACE.contains(&id) || COMPTEES.contains(&id), "{id} : aucune source");
    }
}

/// Les recettes du mod `base` (A-09) : chacune est faite quelque part, et tout ce qu'elles demandent se trouve :
/// un autre site le fait, un port d'outre-mer le reçoit. Une recette qui ne prend ou ne rend rien est refusée.
#[test]
fn recettes_de_la_production() {
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let faites: Vec<_> = c.lieux().iter().flat_map(|t| t.recettes.iter().copied()).collect();
    let trouvees = trouvees(&c);
    for (k, r) in c.recettes().iter().enumerate() {
        assert!(faites.iter().any(|f| usize::from(f.0) == k), "{} : aucun site", r.id);
        assert!(r.intrants.iter().all(|x| trouvees.contains(&x.0)), "{} : une matière introuvable", r.id);
    }
    for (contenu, attendu) in [
        ("intrants = {}\nproduits = { \"acier\" = 1.0 }\nduree = 1.0", "intrants : aucune ressource"),
        ("intrants = { \"acier\" = 1.0 }\nproduits = { \"or\" = 1.0 }\nduree = 1.0", "produits « or »"),
        ("intrants = { \"acier\" = 1.0 }\nproduits = { \"cuivre\" = 1.0 }\nduree = 0.0", "duree = 0"),
    ] {
        let d = dossier();
        std::os::unix::fs::symlink(mods_du_depot().join("base"), d.join("base")).unwrap();
        ecrire(&d, "essai/mod.toml", "id = \"essai\"\nversion = \"1.0.0\"\ndependances = [\"base\"]\n");
        ecrire(&d, "essai/recettes/essai.toml", &format!("[recette]\n{contenu}\n"));
        ecrire(&d, "essai/locales/fr/essai.ftl", "recette-essai = Essai\n");
        refuse(&d, &["base", "essai"], attendu);
    }
}
