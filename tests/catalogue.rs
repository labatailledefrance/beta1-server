//! Catalogue : le mod `base`, le JSON Schema, et chaque refus de la validation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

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
rayon_odorat = 10.0
perception_errance = 1.0
perception_chasse = 0.25
memoire_proie = 60.0
rayon_relais = 2.5
fraicheur_alerte = 3.0
rayon_fumee = 2500.0
duree_attirance = 30.0
rayon_contact = 1.0
delai_zombification = 10.0
duree_brulure = 120.0
souffle_letal = 50.0
morsure_interieur = 0.2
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

#[test]
fn schema_a_jour() {
    let dossier = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema");
    for (nom, contenu) in catalogue::schemas() {
        let versionne = std::fs::read_to_string(dossier.join(nom)).unwrap_or_default();
        assert!(versionne == contenu, "schema/{nom} n'est pas à jour : cargo run -- --schema schema");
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
    assert!(c.scenario("officiel").unwrap().depots.iter().all(|d| d.stocks.iter().any(|(r, _)| *r == f34)));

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

#[test]
fn hors_bornes() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    ecrire(&d, "base/zombies/ordinaire.toml", &ZOMBIE.replace("vitesse_course = 3.0", "vitesse_course = 300.0"));
    refuse(&d, &["base"], "vitesse_course = 300 hors des bornes");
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

#[test]
fn sante_regiments_et_reaffectation() {
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let base = mods_du_depot().join("base");
    let sante = std::fs::read_to_string(base.join("sante/sante.toml")).unwrap();
    for r in ["rations-de-combat", "eau-potable", "medicaments", "materiel-medical", "vetements-chauds", "couvertures"]
    {
        let t = std::fs::read_to_string(base.join(format!("ressources/{r}.toml"))).unwrap();
        ecrire(&d, &format!("base/ressources/{r}.toml"), &t);
    }
    let mut textes = "zombie-ordinaire = Zombie\nregiment-a = A\n".to_owned();
    for r in ["rations-de-combat", "eau-potable", "medicaments", "materiel-medical", "vetements-chauds", "couvertures"]
    {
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
    let plein = u.charge(base.ressources(), base.armes(), base.sante(), &i.provisions);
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
    // Mod base : bases militaires, dépôts pétroliers et hôpitaux, catégories croissantes.
    let c = charger(&mods_du_depot(), &["base"]).unwrap();
    let s = c.scenario("officiel").unwrap();
    let noms: Vec<_> =
        s.stocks_lieux.iter().map(|x| beta1_common::lieux::CATEGORIES[usize::from(x.categorie)]).collect();
    assert_eq!(noms, ["militaire", "raffineries", "hopitaux"]);
    // Catégorie inconnue : refusée.
    let d = dossier();
    mod_valide(&d, "base", &[]);
    let lieux = "\n[[scenario.stocks_lieux]]\ncategorie = \"casernes\"\nrayon = 100.0\nstocks = {}\n";
    ecrire(&d, "base/scenarios/essai.toml", &format!("{SCENARIO}{lieux}"));
    ecrire(&d, "base/locales/fr/base.ftl", "zombie-ordinaire = Zombie\nscenario-essai = Essai\n");
    refuse(&d, &["base"], "stocks_lieux[0].categorie « casernes »");
}
