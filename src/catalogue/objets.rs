//! Fichiers d'objets du catalogue, tels qu'on les écrit (E-02).
//!
//! Un fichier TOML par objet ; son nom (sans `.toml`) est l'identifiant de
//! l'objet. Le fichier contient une seule table, dont le nom est le genre de
//! l'objet :
//!
//! ```toml
//! [zombie]
//! vitesse_errance = 0.5
//! ```
//!
//! Les unités sont humaines (mètres, secondes, degrés) ; la compilation les
//! convertit en unités de simulation (ticks, cosinus). Chaque paramètre est
//! déclaré une fois, avec ses bornes : la validation et le JSON Schema en
//! sortent tous deux, ils ne peuvent pas diverger.

use schemars::JsonSchema;
use serde::Deserialize;

/// Un objet du catalogue : une table, nommée par son genre.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Objet {
    /// Ressource : ce qui se stocke, se transporte et se consomme (RESOURCES.md).
    Ressource(Ressource),
    /// Type de zombie : déplacement, perception, alerte, contagion (ZOMBIES.md).
    Zombie(Zombie),
    /// Scénario : état initial du monde (G-06).
    Scenario(Scenario),
    /// Classe d'itinéraire : ce qu'un véhicule peut emprunter, et à quelle vitesse (A-07, B-03).
    Itineraire(Itineraire),
    /// Type d'unité : un soldat, un véhicule, un navire (UNITS.md).
    Unite(Unite),
    /// Arme : cadence, rafales, chargeur, précision (UNITS.md, Armement).
    Arme(Arme),
    /// Aéronef : vol, emport, carburant (UNITS.md, aérien).
    Aeronef(Aeronef),
    /// Navire : navigation, tirant d'eau, unités et embarcations à bord (UNITS.md, naval).
    Navire(Navire),
    /// Bombe guidée : largage, vol, souffle, feu (UNITS.md, aérien ; SYSTEMES, appuis-feux).
    Bombe(Bombe),
    /// Combustible : comment brûle une classe de végétation (SYSTEMES, feu ; A-06).
    Combustible(Combustible),
    /// Construction : un élément posé en chantier, bâti par des bâtisseurs (CONSTRUCTIONS.md).
    Construction(Construction),
    /// Style régional des bâtiments : teintes par matériau, par département (B-02).
    /// De l'affichage : hors du hash d'état.
    Style(Box<Style>),
    /// Surcharge des constantes de marée là où FES2022 se trompe (A-11).
    SurchargeMaree(SurchargeMaree),
    /// Règles de santé, de moral et d'usure (A-16 à A-18) : un objet de ce genre au plus ;
    /// sans lui, la santé n'est pas simulée.
    Sante(Box<Sante>),
    /// Régiment et ses traits (SYSTEMES, traits de régiment).
    Regiment(Regiment),
    /// Plan : un groupe de constructions que le joueur pose d'un coup (CONSTRUCTIONS.md),
    /// enregistré depuis l'éditeur de scénario.
    Plan(Plan),
    /// Modèle de formation (D-01) : une organisation réelle (groupe de combat, section,
    /// compagnie, régiment), que le scénario pose d'un coup.
    Formation(Formation),
}

impl Objet {
    /// Genre de l'objet, préfixe de ses clés de traduction.
    pub fn genre(&self) -> &'static str {
        match self {
            Objet::Ressource(_) => "ressource",
            Objet::Zombie(_) => "zombie",
            Objet::Scenario(_) => "scenario",
            Objet::Itineraire(_) => "itineraire",
            Objet::Unite(_) => "unite",
            Objet::Arme(_) => "arme",
            Objet::Aeronef(_) => "aeronef",
            Objet::Navire(_) => "navire",
            Objet::Bombe(_) => "bombe",
            Objet::Combustible(_) => "combustible",
            Objet::Construction(_) => "construction",
            Objet::Style(_) => "style",
            Objet::SurchargeMaree(_) => "surcharge_maree",
            Objet::Sante(_) => "sante",
            Objet::Regiment(_) => "regiment",
            Objet::Plan(_) => "plan",
            Objet::Formation(_) => "formation",
        }
    }

    /// Vérifie les bornes de chaque paramètre.
    pub fn verifier(&self, erreurs: &mut Vec<String>) {
        match self {
            Objet::Ressource(r) => r.verifier(erreurs),
            Objet::Zombie(z) => z.verifier(erreurs),
            Objet::Scenario(s) => s.verifier(erreurs),
            Objet::Itineraire(i) => i.verifier(erreurs),
            Objet::Unite(u) => u.verifier(erreurs),
            Objet::Arme(a) => a.verifier(erreurs),
            Objet::Aeronef(a) => a.verifier(erreurs),
            Objet::Navire(n) => n.verifier(erreurs),
            Objet::Bombe(b) => b.verifier(erreurs),
            Objet::Combustible(c) => c.verifier(erreurs),
            Objet::Construction(c) => c.verifier(erreurs),
            Objet::Style(s) => s.verifier(erreurs),
            Objet::SurchargeMaree(s) => s.verifier(erreurs),
            Objet::Sante(s) => s.parametres.verifier(erreurs),
            Objet::Regiment(r) => r.verifier(erreurs),
            Objet::Plan(p) => p.verifier(erreurs),
            Objet::Formation(f) => f.verifier(erreurs),
        }
    }
}

/// Déclare une table de paramètres réels bornés : struct, JSON Schema et vérification.
macro_rules! parametres {
    (
        $(#[$meta:meta])*
        pub struct $nom:ident {
            $( #[doc = $doc:literal] $champ:ident : [$min:literal, $max:literal], )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
        #[serde(deny_unknown_fields)]
        pub struct $nom {
            $(
                #[doc = $doc]
                #[schemars(range(min = $min, max = $max))]
                pub $champ: f64,
            )*
        }

        impl $nom {
            fn verifier(&self, erreurs: &mut Vec<String>) {
                $( borne(stringify!($champ), self.$champ, $min, $max, erreurs); )*
            }
        }
    };
}

fn borne(champ: &str, v: f64, min: f64, max: f64, erreurs: &mut Vec<String>) {
    if !(min..=max).contains(&v) {
        erreurs.push(format!("{champ} = {v} hors des bornes [{min}, {max}]"));
    }
}

parametres! {
    /// Paramètres d'un type de zombie. Valeurs de départ : celles de P-26.
    pub struct Zombie {
        /// Vitesse en errance (m/s).
        vitesse_errance: [0.05, 5.0],
        /// Vitesse de course, en chasse (m/s).
        vitesse_course: [0.05, 15.0],
        /// Écart de vitesse d'un zombie à l'autre, en fraction (0,18 : de -18 % à +18 %).
        ecart_vitesse: [0.0, 0.5],
        /// Poids de l'écart individuel mêlé à la pente du champ (0 : la pente seule ; 0,35 : une vingtaine de degrés).
        ecart_direction: [0.0, 0.9],
        /// Facteur de vitesse dans l'eau peu profonde.
        facteur_eau: [0.05, 1.0],
        /// Période de changement de cap en errance (s).
        periode_cap: [0.05, 600.0],
        /// Cône de vision en errance (degrés) ; en chasse, il voit tout autour.
        cone_vision: [0.0, 360.0],
        /// Portée de la vue (m) ; le bâti coupe la ligne de vue.
        portee_vue: [0.0, 5000.0],
        /// Distance sous laquelle il sent une proie hors de son cône (m).
        rayon_odorat: [0.0, 100.0],
        /// Période de perception en errance (s).
        perception_errance: [0.05, 60.0],
        /// Période de perception en chasse (s).
        perception_chasse: [0.05, 60.0],
        /// Durée pendant laquelle il poursuit une proie perdue de vue (s).
        memoire_proie: [0.05, 3600.0],
        /// Rayon de relais de l'alerte, de zombie à zombie (m).
        rayon_relais: [0.0, 50.0],
        /// Âge maximal d'une alerte encore relayée (s).
        fraicheur_alerte: [0.05, 600.0],
        /// Distance sous laquelle une fumée l'attire (m).
        rayon_fumee: [0.0, 20000.0],
        /// Durée d'attirance par un bruit ou une fumée (s).
        duree_attirance: [0.05, 3600.0],
        /// Distance de contact, de morsure (m).
        rayon_contact: [0.1, 5.0],
        /// Délai de zombification d'un humain mordu (s).
        delai_zombification: [0.05, 3600.0],
        /// Durée pendant laquelle un zombie en feu avance encore, avant que le feu détruise sa tête (s).
        duree_brulure: [0.05, 3600.0],
        /// Chance, par seconde, qu'un zombie entré dans un bâtiment occupé y expose un humain (B-02).
        morsure_interieur: [0.0, 1.0],
    }
}

/// Unité de compte d'une ressource.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UniteCompte {
    /// Litres : carburants, eau, liquides.
    Litre,
    /// Kilogrammes : vrac.
    Kilogramme,
    /// Pièces : une cartouche, un obus, un missile, une ration, un sac…
    Piece,
}

/// Ressource (RESOURCES.md). Son nom affiché, nom exact de RESOURCES.md, est le texte
/// `ressource-<identifiant>`. Masse et volume d'une unité de compte, emballage compris :
/// ordres de grandeur, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Ressource {
    /// Unité de compte des stocks, des cargaisons et des consommations.
    pub unite: UniteCompte,
    /// Masse d'une unité de compte (kg).
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub masse: f64,
    /// Volume d'une unité de compte (L).
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub volume: f64,
}

impl Ressource {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("masse", self.masse, 0.0, 100000.0, erreurs);
        borne("volume", self.volume, 0.0, 100000.0, erreurs);
    }
}

/// Bombe guidée. Valeurs publiques approchées, à vérifier ; rayons et bruit :
/// hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bombe {
    /// Munition (identifiant d'un objet `ressource`).
    pub munition: String,
    /// Distance au point visé sous laquelle l'aéronef la largue (km) ; sans objet pour un
    /// missile balistique.
    #[serde(default)]
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub portee_largage: Option<f64>,
    /// Vitesse moyenne de son vol, du largage à l'impact (m/s) ; sans objet pour un missile
    /// balistique.
    #[serde(default)]
    #[schemars(range(min = 10.0, max = 3000.0))]
    pub vitesse: Option<f64>,
    /// Écart de l'impact au point visé, au plus (m), quand un JTAC guide la frappe.
    #[schemars(range(min = 0.0, max = 500.0))]
    pub precision: f64,
    /// Écart de l'impact au point visé, au plus (m), sans JTAC à portée du point visé : au
    /// moins la précision ; la précision par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub ecart_sans_guidage: Option<f64>,
    /// Rayon où le souffle tue à coup sûr (m) ; 0 par défaut (une charge nucléaire a ses lois).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_letal: f64,
    /// Rayon où le souffle peut encore tuer, de moins en moins (m), au moins le rayon létal.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 2000.0))]
    pub rayon_souffle: f64,
    /// Rayon où elle allume la végétation (m) ; 0 : elle n'allume rien.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_feu: f64,
    /// Portée du bruit de l'explosion (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub portee_bruit: f64,
    /// Charge nucléaire (G-05) : une explosion aérienne au-dessus de chaque point visé.
    #[serde(default)]
    pub nucleaire: Option<ChargeNucleaire>,
}

/// Charge nucléaire d'une bombe ou d'un missile (G-05). Valeurs publiques, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChargeNucleaire {
    /// Rendement d'une tête (kt).
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub kt: f64,
    /// Hauteur de l'explosion au-dessus du sol (m).
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub hauteur: f64,
    /// Têtes (MIRV), une cible chacune ; 1 par défaut.
    #[serde(default = "une_tete")]
    #[schemars(range(min = 1, max = 16))]
    pub tetes: u8,
    /// Missile balistique tiré d'un SNLE, sur ordre transmis par le CTM ; absent : tiré d'un avion.
    #[serde(default)]
    pub balistique: Option<Balistique>,
}

fn une_tete() -> u8 {
    1
}

/// Missile balistique d'un SNLE : délais et ce qu'il faut au CTM pour transmettre l'ordre.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Balistique {
    /// Transmission de l'ordre par le CTM, une fois le vote acquis (min).
    #[schemars(range(min = 0.0, max = 120.0))]
    pub transmission: f64,
    /// Vol du missile, quelle que soit la cible (min).
    #[schemars(range(min = 0.1, max = 120.0))]
    pub vol: f64,
    /// Écart entre l'arrivée de deux têtes (s).
    #[schemars(range(min = 0.0, max = 600.0))]
    pub ecart_tetes: f64,
    /// Rayon de l'emprise du CTM autour du lieu (m).
    #[schemars(range(min = 10.0, max = 5000.0))]
    pub rayon_ctm: f64,
    /// Garnison du génie : au moins ce nombre d'unités de `unites_garnison` dans l'emprise.
    #[schemars(range(min = 0, max = 1000))]
    pub garnison: u16,
    /// Types d'unités qui comptent pour la garnison (identifiants d'objets `unite`).
    pub unites_garnison: Vec<String>,
    /// Carburant des groupes électrogènes du CTM (identifiant d'un objet `ressource`), pris
    /// aux dépôts de l'emprise.
    pub carburant: String,
    /// Carburant consommé par une transmission (unité de la ressource).
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub consommation: f64,
}

impl Bombe {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        let balistique = self.nucleaire.as_ref().is_some_and(|n| n.balistique.is_some());
        match (self.portee_largage, self.vitesse) {
            (Some(p), Some(v)) => {
                borne("portee_largage", p, 0.1, 1000.0, erreurs);
                borne("vitesse", v, 10.0, 3000.0, erreurs);
            }
            _ if balistique => {}
            _ => erreurs.push("portee_largage et vitesse : obligatoires, sauf pour un missile balistique".into()),
        }
        if let Some(n) = &self.nucleaire {
            borne("nucleaire.kt", n.kt, 0.1, 1000.0, erreurs);
            borne("nucleaire.hauteur", n.hauteur, 0.0, 5000.0, erreurs);
            if !(1..=beta1_common::catalogue::MAX_TETES).contains(&usize::from(n.tetes)) {
                erreurs.push(format!("nucleaire.tetes = {} hors des bornes [1, 16]", n.tetes));
            }
            if n.tetes > 1 && n.balistique.is_none() {
                erreurs.push("nucleaire.tetes : plusieurs têtes pour un missile balistique seulement".into());
            }
            if let Some(b) = &n.balistique {
                borne("nucleaire.balistique.transmission", b.transmission, 0.0, 120.0, erreurs);
                borne("nucleaire.balistique.vol", b.vol, 0.1, 120.0, erreurs);
                borne("nucleaire.balistique.ecart_tetes", b.ecart_tetes, 0.0, 600.0, erreurs);
                borne("nucleaire.balistique.rayon_ctm", b.rayon_ctm, 10.0, 5000.0, erreurs);
                borne("nucleaire.balistique.consommation", b.consommation, 0.0, 100000.0, erreurs);
                if b.garnison > 0 && b.unites_garnison.is_empty() {
                    erreurs.push("nucleaire.balistique.unites_garnison vide avec une garnison".into());
                }
            }
        }
        borne("precision", self.precision, 0.0, 500.0, erreurs);
        if let Some(e) = self.ecart_sans_guidage {
            borne("ecart_sans_guidage", e, 0.0, 1000.0, erreurs);
            if e < self.precision {
                erreurs.push("ecart_sans_guidage inférieur à precision".to_owned());
            }
        }
        borne("rayon_letal", self.rayon_letal, 0.0, 1000.0, erreurs);
        borne("rayon_souffle", self.rayon_souffle, 0.0, 2000.0, erreurs);
        borne("rayon_feu", self.rayon_feu, 0.0, 1000.0, erreurs);
        borne("portee_bruit", self.portee_bruit, 0.0, 100000.0, erreurs);
        if self.rayon_souffle < self.rayon_letal {
            erreurs.push("rayon_souffle inférieur à rayon_letal".to_owned());
        }
        if self.munition.trim().is_empty() {
            erreurs.push("munition vide".to_owned());
        }
    }
}

/// Combustible : une classe de végétation de l'occupation du sol et comment elle brûle.
/// Ordres de grandeur des feux de forêt réels, à vérifier ; à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Combustible {
    /// Classe de végétation (libellé exact de l'occupation, `beta1_common::tile::codes::VEGETATION`).
    pub vegetation: String,
    /// Vitesse de propagation sans vent, végétation sèche (m/min).
    #[schemars(range(min = 0.01, max = 1000.0))]
    pub vitesse: f64,
    /// Durée de combustion d'une case de 2 m (min).
    #[schemars(range(min = 0.05, max = 600.0))]
    pub duree: f64,
    /// Effet du vent (par m/s) : vitesse × exp(facteur × vent dans le sens du feu).
    #[schemars(range(min = 0.0, max = 2.0))]
    pub facteur_vent: f64,
    /// Humidité de l'air (%) à partir de laquelle le feu ne se propage plus.
    #[schemars(range(min = 0.0, max = 100.0))]
    pub humidite_extinction: f64,
    /// Seuil médian d'allumage par l'éclair d'une explosion nucléaire, air sec (cal/cm²) : à
    /// 100 kt et à 300 kt (Glasstone et Dolan, table 7.40), interpolé entre les deux (G-05).
    pub seuils_allumage: [f64; 2],
}

impl Combustible {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("seuils_allumage[0]", self.seuils_allumage[0], 0.1, 100.0, erreurs);
        borne("seuils_allumage[1]", self.seuils_allumage[1], 0.1, 100.0, erreurs);
        borne("vitesse", self.vitesse, 0.01, 1000.0, erreurs);
        borne("duree", self.duree, 0.05, 600.0, erreurs);
        borne("facteur_vent", self.facteur_vent, 0.0, 2.0, erreurs);
        borne("humidite_extinction", self.humidite_extinction, 0.0, 100.0, erreurs);
        if !beta1_common::tile::codes::VEGETATION.iter().skip(1).any(|v| *v == self.vegetation) {
            erreurs.push(format!("vegetation « {} » : aucune classe de végétation de ce nom", self.vegetation));
        }
    }
}

/// Catégorie d'une construction (CONSTRUCTIONS.md).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CategorieConstruction {
    /// Obstacles et défenses.
    Defenses,
    /// Franchissement et circulation.
    Franchissement,
    /// Logistique et soutien.
    Soutien,
}

fn un() -> u8 {
    1
}

fn portee_materiaux() -> f64 {
    300.0
}

/// Construction (CONSTRUCTIONS.md) : un élément en forme de pavé, posé en chantier, que des
/// bâtisseurs bâtissent avec des matériaux pris au dépôt. Dimensions des éléments réels,
/// à vérifier ; coût et durée : hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Construction {
    /// Catégorie : où le joueur la trouve.
    pub categorie: CategorieConstruction,
    /// Longueur (m), le long de son axe.
    #[schemars(range(min = 0.1, max = 100.0))]
    pub longueur: f64,
    /// Largeur (m), en travers.
    #[schemars(range(min = 0.1, max = 100.0))]
    pub largeur: f64,
    /// Hauteur (m).
    #[schemars(range(min = 0.1, max = 30.0))]
    pub hauteur: f64,
    /// Niveaux au plus : 1, on n'empile rien dessus ; 2, un élément du même type peut s'y poser.
    #[serde(default = "un")]
    #[schemars(range(min = 1, max = 4))]
    pub niveaux: u8,
    /// Matériaux pris au dépôt : quantité par ressource (identifiant d'un objet `ressource`). La terre,
    /// prise sur place, n'en fait pas partie.
    #[serde(default)]
    pub cout: std::collections::BTreeMap<String, f64>,
    /// Types d'unités qui la bâtissent (identifiants d'objets `unite`).
    pub batisseurs: Vec<String>,
    /// Bâtisseurs présents au moins pour que le travail avance ; au-delà, chacun l'accélère, en
    /// proportion, jusqu'au double de ce minimum.
    #[schemars(range(min = 1))]
    pub batisseurs_min: u16,
    /// Durée du travail (min) avec `batisseurs_min` bâtisseurs ; la moitié avec le double.
    #[schemars(range(min = 0.1, max = 10080.0))]
    pub duree: f64,
    /// Distance (m) sous laquelle le chantier prend ses matériaux à un dépôt, ou à un véhicule
    /// logistique à l'arrêt, même hors de son rayon : les bâtisseurs les portent. 300 m par défaut.
    #[serde(default = "portee_materiaux")]
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub portee_materiaux: f64,
    /// Modèle 3D (nom dans `modeles/constructions.p24v` de beta1-assets, ou dans
    /// `modeles/constructions-provisoires.p24v` pour un modèle provisoire) : de l'affichage,
    /// hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
    /// Bâtie, elle ne ferme pas le passage et ne coupe pas la vue (filet de camouflage,
    /// emplacement d'avion).
    #[serde(default)]
    pub franchissable: bool,
    /// Emplacement d'avion : où stationne un avion, rattaché à une piste (bases aériennes).
    #[serde(default)]
    pub emplacement: Option<EmplacementAvion>,
    /// Hôpital de campagne : on y opère les blessés graves (A-18).
    #[serde(default)]
    pub hopital: Option<HopitalCampagne>,
    /// Incinérateur : on y brûle les corps (A-16) ; un par commune au plus.
    #[serde(default)]
    pub incinerateur: Option<Incinerateur>,
}

/// Ce qu'un incinérateur a de plus qu'une autre construction (A-16) : bâti, il est aussi un
/// dépôt, où les équipes sanitaires qui lui sont affectées portent les corps de sa commune.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Incinerateur {
    /// Corps brûlés par heure, au plus.
    #[schemars(range(min = 0.1, max = 10000.0))]
    pub debit: f64,
    /// Distance où ses équipes cherchent les corps, dans sa commune (m).
    #[schemars(range(min = 10.0, max = 50000.0))]
    pub portee: f64,
    /// Combustible brûlé par corps : quantité d'une ressource (identifiant d'un objet
    /// `ressource`), prise à son dépôt ; sans elle, il s'arrête. Vide : il brûle sans.
    #[serde(default)]
    pub combustible: std::collections::BTreeMap<String, f64>,
}

/// Ce qu'un hôpital de campagne a de plus qu'une autre construction (A-18).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HopitalCampagne {
    /// Blessés opérés à la fois, au plus.
    #[schemars(range(min = 1, max = 1000))]
    pub lits: u16,
    /// Rayon où il prend les blessés (m).
    #[schemars(range(min = 1.0, max = 1000.0))]
    pub rayon: f64,
}

/// Ce qu'un emplacement d'avion a de plus qu'une autre construction.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EmplacementAvion {
    /// Distance à l'axe d'une piste en dur sous laquelle il s'y rattache, à la pose (m) ;
    /// au-delà de toute piste, la pose est refusée.
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub portee: f64,
    /// Gabarit : il accueille les avions de ce gabarit et des plus petits (B-07).
    pub gabarit: GabaritAvion,
}

/// Gabarit d'un avion et d'un emplacement d'avion (B-07), du plus petit au plus grand : un
/// petit avion prend un grand emplacement, pas l'inverse.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GabaritAvion {
    /// Chasseur (Rafale).
    Chasseur,
    /// Gros porteur (A400M).
    GrosPorteur,
}

impl Construction {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("longueur", self.longueur, 0.1, 100.0, erreurs);
        borne("largeur", self.largeur, 0.1, 100.0, erreurs);
        borne("hauteur", self.hauteur, 0.1, 30.0, erreurs);
        borne("duree", self.duree, 0.1, 10080.0, erreurs);
        borne("portee_materiaux", self.portee_materiaux, 0.0, 5000.0, erreurs);
        if let Some(h) = &self.hopital {
            if !(1..=1000).contains(&h.lits) {
                erreurs.push(format!("hopital.lits = {} : de 1 à 1000", h.lits));
            }
            borne("hopital.rayon", h.rayon, 1.0, 1000.0, erreurs);
        }
        if !(1..=beta1_common::catalogue::MAX_NIVEAUX).contains(&self.niveaux) {
            erreurs.push(format!("niveaux = {} : de 1 à {}", self.niveaux, beta1_common::catalogue::MAX_NIVEAUX));
        }
        for (r, &q) in &self.cout {
            if r.trim().is_empty() {
                erreurs.push("cout : ressource vide".to_owned());
            }
            if !(q > 0.0 && q.is_finite()) {
                erreurs.push(format!("cout « {r} » = {q} : plus de 0"));
            }
        }
        if self.batisseurs.is_empty() {
            erreurs.push("batisseurs vide : au moins un type d'unité".to_owned());
        }
        for (k, b) in self.batisseurs.iter().enumerate() {
            if self.batisseurs[..k].contains(b) {
                erreurs.push(format!("batisseurs : « {b} » deux fois"));
            }
        }
        if self.batisseurs_min == 0 {
            erreurs.push("batisseurs_min = 0 : au moins 1".to_owned());
        }
        if let Some(e) = &self.emplacement {
            borne("emplacement.portee", e.portee, 1.0, 5000.0, erreurs);
        }
        if let Some(i) = &self.incinerateur {
            borne("incinerateur.debit", i.debit, 0.1, 10000.0, erreurs);
            borne("incinerateur.portee", i.portee, 10.0, 50000.0, erreurs);
            if i.combustible.len() > 1 {
                erreurs.push("incinerateur.combustible : une ressource au plus".to_owned());
            }
            for (r, &q) in &i.combustible {
                if !(q > 0.0 && q.is_finite()) {
                    erreurs.push(format!("incinerateur.combustible « {r} » = {q} : plus de 0"));
                }
            }
        }
        verifier_modele(&self.modele, erreurs);
    }
}

/// Zone de projection d'une tile (C-01), dans l'ordre de `beta1_common::geo::ZONES`.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneProjection {
    /// Lambert-93 : métropole.
    #[serde(rename = "LAMB93")]
    Lamb93,
    /// UTM 20N : Guadeloupe, Martinique.
    #[serde(rename = "UTM20")]
    Utm20,
    /// UTM 22N : Guyane.
    #[serde(rename = "UTM22")]
    Utm22,
    /// UTM 40S : La Réunion.
    #[serde(rename = "UTM40S")]
    Utm40s,
    /// UTM 38S : Mayotte.
    #[serde(rename = "UTM38S")]
    Utm38s,
    /// UTM 21N : Saint-Pierre-et-Miquelon.
    #[serde(rename = "UTM21")]
    Utm21,
}

impl ZoneProjection {
    /// Indice de la zone dans `beta1_common::geo::ZONES`.
    pub fn indice(self) -> u8 {
        self as u8
    }
}

/// Rectangle de tiles, bornes comprises, en kilomètres dans la projection de sa zone.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rectangle {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Colonnes [min, max] (km vers l'est).
    pub x: [i32; 2],
    /// Lignes [min, max] (km vers le nord).
    pub y: [i32; 2],
}

/// Une tile, en kilomètres dans la projection de sa zone.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TileDuMod {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Colonne (km vers l'est).
    pub x: i32,
    /// Ligne (km vers le nord).
    pub y: i32,
}

/// Vérifie des rectangles de tiles (`nom` : le champ) ; rend leur nombre de tiles.
fn verifier_rectangles(nom: &str, liste: &[Rectangle], erreurs: &mut Vec<String>) -> i64 {
    let mut total = 0i64;
    for (k, r) in liste.iter().enumerate() {
        let cote = beta1_common::geo::ZONE_STRIDE;
        if r.x[0] > r.x[1] || r.y[0] > r.y[1] {
            erreurs.push(format!("{nom}[{k}] : bornes inversées"));
            continue;
        }
        if r.x[0] < 0 || r.x[1] >= cote {
            erreurs.push(format!("{nom}[{k}] : x hors de [0, {}]", cote - 1));
        }
        if r.y[0] < -20_000 || r.y[1] > 20_000 {
            erreurs.push(format!("{nom}[{k}] : y hors de [-20000, 20000]"));
        }
        total += (r.x[1] - r.x[0] + 1) as i64 * (r.y[1] - r.y[0] + 1) as i64;
    }
    total
}

/// Surcharge des constantes de marée (A-11) : là où FES2022 se trompe, les tiles côtières des
/// rectangles prennent les constantes de la tile `source`, un point voisin juste du modèle.
/// La chaîne ignore les mods : le serveur l'applique en lisant `marees.bin`.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SurchargeMaree {
    /// Tile dont on reprend les constantes.
    pub source: TileDuMod,
    /// Tiles surchargées ; la source n'en fait pas partie.
    pub tiles: Vec<Rectangle>,
}

impl SurchargeMaree {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        let s = &self.source;
        if s.x < 0 || s.x >= beta1_common::geo::ZONE_STRIDE || !(-20_000..=20_000).contains(&s.y) {
            erreurs.push("source : tile hors de la zone".to_owned());
        }
        if self.tiles.is_empty() {
            erreurs.push("tiles : aucune".to_owned());
        }
        let total = verifier_rectangles("tiles", &self.tiles, erreurs);
        if total > MAX_TILES_ACTIVES {
            erreurs.push(format!("tiles : {total} tiles, plus de {MAX_TILES_ACTIVES}"));
        }
    }
}

/// Plus de tiles actives au démarrage que cela : sans doute une faute de frappe.
pub const MAX_TILES_ACTIVES: i64 = 10_000;

/// Scénario : ce qui existe au démarrage du monde.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// Graine du monde : placement des zombies, hasard de la simulation.
    #[schemars(range(min = 0))]
    pub graine: i64,
    /// Zombies par habitant de 2030 dans les zones peuplées (A-10 : métropole zombifiée).
    #[schemars(range(min = 0.0, max = 10.0))]
    pub densite_zombies: f64,
    /// Type de zombie placé au départ (identifiant d'un objet `zombie`).
    pub type_zombie: String,
    /// Zones de projection où l'on place des zombies (l'outre-mer est humain, A-10).
    pub zones_peuplees: Vec<ZoneProjection>,
    /// Tiles actives au démarrage, en attendant que les unités les activent.
    pub tiles_actives: Vec<Rectangle>,
    /// Tiles sans zombie au départ (FOB Ouessant, G-06), quelle que soit leur population.
    #[serde(default)]
    pub sans_zombie: Vec<Rectangle>,
    /// Groupes ad hoc placés au départ.
    #[serde(default)]
    pub groupes: Vec<Groupe>,
    /// Formations placées au départ (D-01) : un modèle, avec toutes ses subordonnées.
    #[serde(default)]
    pub formations: Vec<FormationPosee>,
    /// Aéronefs posés au départ.
    #[serde(default)]
    pub aeronefs: Vec<AeronefPose>,
    /// Navires au départ, à flot ou à bord d'un autre ; un porteur avant ce qu'il porte.
    #[serde(default)]
    pub navires: Vec<NavirePose>,
    /// Dépôts au départ (sans modèle : un point, un rayon, des stocks).
    #[serde(default)]
    pub depots: Vec<Depot>,
    /// Constructions déjà bâties au départ (G-06), sans coût ni chantier, dans l'ordre :
    /// un élément empilé vient après celui du dessous.
    #[serde(default)]
    pub constructions: Vec<ConstructionPosee>,
    /// Stocks partiels des lieux d'une catégorie de `lieux.bin` (G-06) : un dépôt par lieu.
    #[serde(default)]
    pub stocks_lieux: Vec<StocksLieux>,
    /// SNLE en patrouille (G-05) : invisibles, ils ne font que tirer leurs missiles.
    #[serde(default)]
    pub snle: Vec<SnlePose>,
}

/// SNLE en patrouille au départ : invisible, sans besoins logistiques.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SnlePose {
    /// Nom affiché : un nom propre (« Le Triomphant »).
    #[schemars(length(min = 1, max = 64))]
    pub nom: String,
    /// Missile (identifiant d'un objet `bombe` balistique).
    pub missile: String,
    /// Missiles à bord.
    #[schemars(range(min = 0, max = 64))]
    pub nombre: u16,
}

/// Stocks partiels des lieux d'une catégorie (bases et dépôts militaires, dépôts pétroliers,
/// hôpitaux…) : le serveur pose un dépôt sur chaque lieu de la catégorie au démarrage.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StocksLieux {
    /// Catégorie de lieux (nom de `beta1_common::lieux::CATEGORIES` : `militaire`, `raffineries`,
    /// `hopitaux`…), une fois par scénario.
    pub categorie: String,
    /// Rayon où l'on y puise (m).
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub rayon: f64,
    /// Stock de chaque lieu, par ressource (identifiant d'un objet `ressource`).
    pub stocks: std::collections::BTreeMap<String, f64>,
}

/// Navire au départ : à flot au point, ou à bord d'un autre navire (`a_bord`), position
/// du porteur alors.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NavirePose {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Type (identifiant d'un objet `navire`).
    #[serde(rename = "type")]
    pub genre: String,
    /// Cap (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Nom dans le scénario, unique : les groupes et les embarcations à bord y renvoient.
    #[serde(default)]
    pub nom: Option<String>,
    /// À bord de ce navire (son `nom`), qui le précède : une embarcation sur son radier.
    #[serde(default)]
    pub a_bord: Option<String>,
    /// Nom affiché : un nom propre, sans traduction (« Tonnerre ») ; par défaut, celui du type.
    #[serde(default)]
    #[schemars(length(max = 64))]
    pub nom_affiche: Option<String>,
    /// Stocks en cale (G-06), par ressource : une navette de débarquement les met à terre une
    /// fois les unités du navire débarquées.
    #[serde(default)]
    pub stocks: std::collections::BTreeMap<String, f64>,
    /// Soute d'aviation, par ressource : le carburant et les munitions des hélicoptères posés
    /// sur son pont d'envol ; les navettes ne la débarquent pas.
    #[serde(default)]
    pub aviation: std::collections::BTreeMap<String, f64>,
}

/// Aéronef posé au départ, sur la case libre la plus proche du point.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AeronefPose {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Type (identifiant d'un objet `aeronef`).
    #[serde(rename = "type")]
    pub genre: String,
    /// Cap (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Remplissage du réservoir, de 0 à 1 ; plein par défaut.
    #[serde(default = "plein")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub carburant: f64,
    /// Fret à bord au départ, par ressource (identifiant d'un objet `ressource`), dans la
    /// limite de son fret ; aucun par défaut.
    #[serde(default)]
    pub cargaison: std::collections::BTreeMap<String, f64>,
    /// Chargement d'armement au départ (identifiant d'un de ses `chargements`), armé ; le
    /// premier par défaut.
    #[serde(default)]
    pub chargement: Option<String>,
    /// Posé sur le pont d'envol de ce navire (son `nom`), qui le précède, au premier spot libre ;
    /// sa position est alors celle du navire.
    #[serde(default)]
    pub pont: Option<String>,
}

fn plein() -> f64 {
    1.0
}

/// Construction déjà bâtie au départ (G-06) : le serveur la refuse au démarrage si son
/// emprise tombe sur une case occupée (bâtiment, eau, autre construction) ou, empilée,
/// sans l'élément du dessous ; il ne la décale jamais.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConstructionPosee {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse du centre de l'emprise dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée du centre de l'emprise (m vers le nord).
    pub y: f64,
    /// Type (identifiant d'un objet `construction`).
    #[serde(rename = "type")]
    pub genre: String,
    /// Cap de son axe (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Niveau : 0 au sol (par défaut), 1 sur un élément du même type, au même centre et au même cap.
    #[serde(default)]
    pub niveau: u8,
}

/// Plan (CONSTRUCTIONS.md, 2026-12-13) : un groupe de constructions (poste de combat, FOB)
/// que le joueur pose d'un coup, tourné à sa guise ; chaque élément devient un chantier.
/// Enregistré depuis l'éditeur de scénario, au format des constructions du scénario, autour
/// d'un pivot.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Éléments, dans l'ordre de pose (un élément empilé après celui du dessous) ; au moins un.
    pub constructions: Vec<ElementPlan>,
}

/// Un élément d'un [`Plan`].
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ElementPlan {
    /// Centre de l'emprise depuis le pivot (m vers l'est).
    #[schemars(range(min = -1000.0, max = 1000.0))]
    pub x: f64,
    /// Centre de l'emprise depuis le pivot (m vers le nord).
    #[schemars(range(min = -1000.0, max = 1000.0))]
    pub y: f64,
    /// Type (identifiant d'un objet `construction`).
    #[serde(rename = "type")]
    pub genre: String,
    /// Cap de son axe (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Niveau : 0 au sol (par défaut), 1 sur un élément du même type, au même centre et au même cap.
    #[serde(default)]
    pub niveau: u8,
}

impl Plan {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        if self.constructions.is_empty() || self.constructions.len() > beta1_common::catalogue::MAX_ELEMENTS_PLAN {
            erreurs.push(format!(
                "constructions : de 1 à {} éléments ({})",
                beta1_common::catalogue::MAX_ELEMENTS_PLAN,
                self.constructions.len()
            ));
        }
        for (k, c) in self.constructions.iter().enumerate() {
            borne(&format!("constructions[{k}].x"), c.x, -1000.0, 1000.0, erreurs);
            borne(&format!("constructions[{k}].y"), c.y, -1000.0, 1000.0, erreurs);
            borne(&format!("constructions[{k}].cap"), c.cap, 0.0, 360.0, erreurs);
        }
    }
}

/// Dépôt sans modèle au départ (SYSTEMES, logistique) : un point, un rayon où l'on y puise,
/// des stocks ; un dépôt avec modèle est une construction bâtie au départ (D-05).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Depot {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Rayon où l'on y puise (m).
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub rayon: f64,
    /// Stock par ressource (identifiant d'un objet `ressource`), dans son unité de compte.
    pub stocks: std::collections::BTreeMap<String, f64>,
}

/// Formation placée au départ (D-01) : un modèle, déployé avec toutes ses subordonnées en
/// dispositif autour de sa position, ou à bord d'un navire.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FormationPosee {
    /// Modèle (identifiant d'un objet `formation`).
    pub formation: String,
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est) : le centre du dispositif.
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Cap (degrés, 0 = nord, sens horaire) : le dispositif tourne avec lui, ses membres le
    /// prennent ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Aucun zombie placé à moins de cette distance au départ (m) ; 50 par défaut.
    #[serde(default = "rayon_degage")]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_degage: f64,
    /// Régiment (identifiant d'un objet `regiment`), dont les traits s'appliquent à tous ses
    /// membres.
    #[serde(default)]
    pub regiment: Option<String>,
    /// À bord de ce navire au départ (son `nom` dans `navires`).
    #[serde(default)]
    pub a_bord: Option<String>,
}

/// Échelon d'une formation (D-01).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Echelon {
    /// Équipe.
    Equipe,
    /// Groupe.
    Groupe,
    /// Section (ou peloton).
    Section,
    /// Compagnie (ou escadron, batterie).
    Compagnie,
    /// Régiment.
    Regiment,
}

/// Modèle de formation (D-01) : une organisation réelle (groupe de combat, section, compagnie,
/// régiment). Son ordre de commandement : ses membres directs dans l'ordre, puis celui de
/// chacune de ses subordonnées, dans l'ordre ; le premier vivant la commande.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Formation {
    /// Échelon.
    pub echelon: Echelon,
    /// Membres directs (identifiants d'objets `unite`), son commandement, dans l'ordre de
    /// commandement ; vide : le chef de sa première subordonnée la commande.
    #[serde(default)]
    pub membres: Vec<String>,
    /// Subordonnées, dans l'ordre, chacune d'un échelon plus petit.
    #[serde(default)]
    pub subordonnees: Vec<Subordonnee>,
    /// Écart entre ses subordonnées en dispositif (m) ; 30 par défaut.
    #[serde(default = "ecart_formation")]
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub ecart: f64,
    /// Numérotée parmi ses sœurs du même échelon (« 2e section ») ; sinon nommée par son
    /// modèle (« Section de commandement ») ; oui par défaut.
    #[serde(default = "vrai")]
    pub numerotee: bool,
}

/// Subordonnées d'un modèle de formation : `nombre` formations du modèle `formation`.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Subordonnee {
    /// Modèle (identifiant d'un objet `formation`).
    pub formation: String,
    /// Nombre ; 1 par défaut.
    #[serde(default = "un")]
    #[schemars(range(min = 1, max = 255))]
    pub nombre: u8,
}

fn vrai() -> bool {
    true
}

fn ecart_formation() -> f64 {
    30.0
}

impl Formation {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("ecart", self.ecart, 1.0, 5000.0, erreurs);
        if self.membres.is_empty() && self.subordonnees.is_empty() {
            erreurs.push("ni membres ni subordonnées".into());
        }
        if self.subordonnees.len() > beta1_common::catalogue::MAX_ELEMENTS_FORMATION {
            erreurs.push(format!(
                "{} entrées de subordonnées, plus de {}",
                self.subordonnees.len(),
                beta1_common::catalogue::MAX_ELEMENTS_FORMATION
            ));
        }
        for (k, x) in self.subordonnees.iter().enumerate() {
            if x.nombre == 0 {
                erreurs.push(format!("subordonnees[{k}].nombre nul"));
            }
        }
    }
}

/// Groupe ad hoc placé au départ (D-01) : le premier membre commande ; une organisation réelle
/// se pose plutôt en formation.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Groupe {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Types des membres (identifiants d'objets `unite`), dans l'ordre de commandement.
    pub membres: Vec<String>,
    /// Cap du groupe (degrés, 0 = nord, sens horaire) : sa formation tourne avec lui, ses
    /// membres le prennent ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Aucun zombie placé à moins de cette distance au départ (m) ; 50 par défaut.
    #[serde(default = "rayon_degage")]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_degage: f64,
    /// Régiment (identifiant d'un objet `regiment`), dont les traits s'appliquent à ses membres.
    #[serde(default)]
    pub regiment: Option<String>,
    /// À bord de ce navire au départ (son `nom` dans `navires`) : sa position est alors
    /// celle du navire.
    #[serde(default)]
    pub a_bord: Option<String>,
}

fn rayon_degage() -> f64 {
    50.0
}

impl Scenario {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        if self.graine < 0 {
            erreurs.push(format!("graine = {} négative", self.graine));
        }
        borne("densite_zombies", self.densite_zombies, 0.0, 10.0, erreurs);
        for (nom, liste) in [("tiles_actives", &self.tiles_actives), ("sans_zombie", &self.sans_zombie)] {
            let total = verifier_rectangles(nom, liste, erreurs);
            if total > MAX_TILES_ACTIVES {
                erreurs.push(format!("{nom} : {total} tiles, plus de {MAX_TILES_ACTIVES}"));
            }
        }
        let cote = f64::from(beta1_common::geo::ZONE_STRIDE) * 1000.0;
        for (k, g) in self.groupes.iter().enumerate() {
            if !(0.0..cote).contains(&g.x) || !(-2.0e7..=2.0e7).contains(&g.y) {
                erreurs.push(format!("groupes[{k}] : position hors de la zone"));
            }
            if g.membres.is_empty() {
                erreurs.push(format!("groupes[{k}] : aucun membre"));
            }
            borne(&format!("groupes[{k}].rayon_degage"), g.rayon_degage, 0.0, 1000.0, erreurs);
            borne(&format!("groupes[{k}].cap"), g.cap, 0.0, 360.0, erreurs);
        }
        for (k, f) in self.formations.iter().enumerate() {
            if !(0.0..cote).contains(&f.x) || !(-2.0e7..=2.0e7).contains(&f.y) {
                erreurs.push(format!("formations[{k}] : position hors de la zone"));
            }
            borne(&format!("formations[{k}].rayon_degage"), f.rayon_degage, 0.0, 1000.0, erreurs);
            borne(&format!("formations[{k}].cap"), f.cap, 0.0, 360.0, erreurs);
        }
        for (k, a) in self.aeronefs.iter().enumerate() {
            if !(0.0..cote).contains(&a.x) || !(-2.0e7..=2.0e7).contains(&a.y) {
                erreurs.push(format!("aeronefs[{k}] : position hors de la zone"));
            }
            borne(&format!("aeronefs[{k}].carburant"), a.carburant, 0.0, 1.0, erreurs);
            borne(&format!("aeronefs[{k}].cap"), a.cap, 0.0, 360.0, erreurs);
        }
        for (k, c) in self.constructions.iter().enumerate() {
            if !(0.0..cote).contains(&c.x) || !(-2.0e7..=2.0e7).contains(&c.y) {
                erreurs.push(format!("constructions[{k}] : position hors de la zone"));
            }
            borne(&format!("constructions[{k}].cap"), c.cap, 0.0, 360.0, erreurs);
        }
        for (k, d) in self.depots.iter().enumerate() {
            if !(0.0..cote).contains(&d.x) || !(-2.0e7..=2.0e7).contains(&d.y) {
                erreurs.push(format!("depots[{k}] : position hors de la zone"));
            }
            borne(&format!("depots[{k}].rayon"), d.rayon, 0.0, 5000.0, erreurs);
            verifier_stocks(&format!("depots[{k}]"), &d.stocks, erreurs);
        }
        for (k, x) in self.stocks_lieux.iter().enumerate() {
            if !beta1_common::lieux::CATEGORIES.contains(&x.categorie.as_str()) {
                erreurs.push(format!(
                    "stocks_lieux[{k}].categorie « {} » : aucune de {:?}",
                    x.categorie,
                    beta1_common::lieux::CATEGORIES
                ));
            }
            if self.stocks_lieux[..k].iter().any(|y| y.categorie == x.categorie) {
                erreurs.push(format!("stocks_lieux[{k}] : catégorie « {} » deux fois", x.categorie));
            }
            borne(&format!("stocks_lieux[{k}].rayon"), x.rayon, 0.0, 5000.0, erreurs);
            verifier_stocks(&format!("stocks_lieux[{k}]"), &x.stocks, erreurs);
        }
    }
}

/// Stocks d'un dépôt : ressources nommées, quantités dans [0, 1e9].
fn verifier_stocks(ou: &str, stocks: &std::collections::BTreeMap<String, f64>, erreurs: &mut Vec<String>) {
    for (ressource, &q) in stocks {
        if ressource.trim().is_empty() {
            erreurs.push(format!("{ou} : ressource sans nom"));
        }
        if !(0.0..=1.0e9).contains(&q) {
            erreurs.push(format!("{ou}.stocks.{ressource} = {q} hors des bornes [0, 1e9]"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_dans_l_ordre_de_common() {
        let zones = [
            ZoneProjection::Lamb93,
            ZoneProjection::Utm20,
            ZoneProjection::Utm22,
            ZoneProjection::Utm40s,
            ZoneProjection::Utm38s,
            ZoneProjection::Utm21,
        ];
        assert_eq!(zones.len(), beta1_common::geo::ZONES.len());
        for z in zones {
            let texte =
                format!("zone = \"{}\"\nx = [0, 0]\ny = [0, 0]\n", beta1_common::geo::ZONES[z.indice() as usize]);
            let r: Rectangle = toml::from_str(&texte).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(r.zone, z);
        }
    }
}

parametres! {
    /// Vitesse maximale par nature de route de la BD TOPO (km/h) ; 0 : interdite.
    pub struct Vitesses {
        /// Type autoroutier.
        autoroute: [0.0, 150.0],
        /// Route à 2 chaussées.
        deux_chaussees: [0.0, 150.0],
        /// Route à 1 chaussée.
        une_chaussee: [0.0, 150.0],
        /// Bretelle.
        bretelle: [0.0, 150.0],
        /// Rond-point.
        rond_point: [0.0, 150.0],
        /// Route empierrée.
        empierree: [0.0, 150.0],
        /// Chemin.
        chemin: [0.0, 150.0],
    }
}

parametres! {
    /// Masse et gabarit d'une classe d'itinéraire.
    pub struct Gabarit {
        /// Masse en charge (t), comparée aux restrictions de poids et à la charge des ponts.
        masse: [0.0, 200.0],
        /// Largeur (m).
        largeur: [0.0, 10.0],
        /// Hauteur (m).
        hauteur: [0.0, 10.0],
    }
}

/// Classe d'itinéraire : une métrique de la recherche de chemin (A-07).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Itineraire {
    /// Masse et gabarit.
    pub gabarit: Gabarit,
    /// Chenillé : passe sur les chemins « physiquement impossibles » pour un VL, déborde sur les accotements.
    pub chenille: bool,
    /// Vitesse maximale par nature de route.
    pub vitesses: Vitesses,
}

impl Itineraire {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        self.gabarit.verifier(erreurs);
        self.vitesses.verifier(erreurs);
    }
}

/// Type d'unité. Valeurs de départ : hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Unite {
    /// Classe d'itinéraire sur le réseau routier (identifiant d'un objet `itineraire`).
    pub itineraire: String,
    /// Vitesse de marche, ou de route (m/s).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub vitesse_marche: f64,
    /// Vitesse de course, ou maximale (m/s).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub vitesse_course: f64,
    /// Armes, la principale d'abord (4 au plus, chacune une fois) : `[[unite.armes]]`.
    #[serde(default)]
    pub armes: Vec<ArmeUnite>,
    /// Modèle 3D (nom dans `modeles/vehicules.p24v` de beta1-assets) : de l'affichage,
    /// hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
    /// Motorisation : l'unité est un véhicule terrestre. `vitesse_marche` est alors sa
    /// vitesse hors route, `vitesse_course` sa vitesse maximale sur route.
    #[serde(default)]
    pub vehicule: Option<Vehicule>,
    /// Seuil de l'alerte « munitions basses » (D-04), part de la dotation, comparée arme par
    /// arme ; 0,25 par défaut.
    #[serde(default = "seuil_alerte")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub seuil_alerte: f64,
    /// Équipe sanitaire (A-16) : elle manipule les corps sans risque de tomber malade.
    #[serde(default)]
    pub sanitaire: bool,
    /// Poste à l'arrière d'un amputé de ce type, pertinent pour son métier (identifiant d'un
    /// objet `unite`, un fantassin) ; sans poste, l'amputé devient blessé de guerre (A-18).
    #[serde(default)]
    pub reaffectation: Option<String>,
    /// Infirmier de combat (A-18), un fantassin : il soigne les blessés légers à portée avec sa
    /// trousse et stabilise les blessés graves (paramètres dans l'objet `sante`).
    #[serde(default)]
    pub infirmier: bool,
    /// JTAC : distance (m) sous laquelle il guide une frappe (bombe, obus, roquette) sur son
    /// point visé, qui a alors la précision de sa bombe ; 0 (par défaut) : il ne guide pas.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub guidage: f64,
    /// Rayon (m) de ses drones de reconnaissance : les tiles à cette distance s'activent ;
    /// 0 (par défaut) : sans drones.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub reconnaissance: f64,
    /// Expérience au départ, dans [0, 1] (A-18) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub experience: f64,
}

/// Déclare [`ParametresSante`] (réels bornés, comme [`parametres!`]) et sa compilation : mêmes
/// noms que dans [`beta1_common::catalogue::ReglesSante`].
macro_rules! parametres_sante {
    ( $( #[doc = $doc:literal] $champ:ident : [$min:literal, $max:literal], )* ) => {
        parametres! {
            /// Paramètres de santé : jauges dans [0, 1], taux par heure de jeu, durées en
            /// secondes, distances en mètres. Hypothèses, à régler en tests de jeu (D-06).
            pub struct ParametresSante {
                $( #[doc = $doc] $champ: [$min, $max], )*
            }
        }

        impl ParametresSante {
            /// Règles compilées : ces paramètres, et les ressources de `ressources`.
            pub fn regles(
                &self,
                ressources: beta1_common::catalogue::ReglesSante,
            ) -> beta1_common::catalogue::ReglesSante {
                beta1_common::catalogue::ReglesSante { $( $champ: self.$champ as f32, )* ..ressources }
            }
        }
    };
}

parametres_sante! {
    /// Faim gagnée par heure.
    faim_par_heure: [0.0, 1.0],
    /// Soif gagnée par heure.
    soif_par_heure: [0.0, 1.0],
    /// Au-delà, la personne demande une ration ou de l'eau ; une prise remet la jauge à zéro.
    seuil_vivres: [0.0, 1.0],
    /// Eau bue par prise (L).
    eau_par_prise: [0.0, 20.0],
    /// Fatigue gagnée par heure de marche.
    fatigue_marche_par_heure: [0.0, 10.0],
    /// Fatigue gagnée par heure de course.
    fatigue_course_par_heure: [0.0, 10.0],
    /// Fatigue gagnée par heure de travail (chantier, corps).
    fatigue_travail_par_heure: [0.0, 10.0],
    /// Fatigue gagnée par heure de combat.
    fatigue_combat_par_heure: [0.0, 10.0],
    /// Fatigue perdue par heure de repos.
    repos_par_heure: [0.0, 10.0],
    /// Moral regagné par heure hors combat, besoins satisfaits.
    moral_repos_par_heure: [0.0, 10.0],
    /// Moral regagné en plus par heure, chef de groupe vivant à portée.
    moral_chef_par_heure: [0.0, 10.0],
    /// Moral perdu par heure de combat.
    moral_combat_par_heure: [0.0, 10.0],
    /// Moral perdu par heure quand un besoin est pressant.
    moral_besoins_par_heure: [0.0, 10.0],
    /// Seuil des besoins pressants (faim, soif, fatigue).
    seuil_besoins: [0.0, 1.0],
    /// Moral perdu à la mort d'un ami à portée.
    moral_perte_ami: [0.0, 1.0],
    /// Moral perdu par le groupe à la mort de son chef.
    moral_perte_chef: [0.0, 1.0],
    /// Moral perdu par heure de manipulation des corps.
    moral_corps_par_heure: [0.0, 10.0],
    /// Portée où la mort d'un ami se ressent (m).
    rayon_pertes: [0.0, 5000.0],
    /// Sous ce moral, la personne se débande.
    seuil_debandade: [0.0, 1.0],
    /// Moral à retrouver pour cesser la débandade.
    sortie_debandade: [0.0, 1.0],
    /// Distance de fuite d'une débandade (m).
    distance_fuite: [10.0, 5000.0],
    /// Portée du chef de groupe (m).
    rayon_chef: [0.0, 1000.0],
    /// Précision en plus, chef de groupe à portée (fraction).
    precision_chef: [0.0, 1.0],
    /// Usure gagnée par heure de combat.
    usure_combat_par_heure: [0.0, 10.0],
    /// Usure gagnée à la mort d'un ami à portée.
    usure_perte_ami: [0.0, 1.0],
    /// Usure gagnée par le groupe à la mort de son chef.
    usure_perte_chef: [0.0, 1.0],
    /// Usure gagnée par heure de manipulation des corps.
    usure_corps_par_heure: [0.0, 10.0],
    /// Usure perdue par heure de repos en tile sûre.
    usure_repos_par_heure: [0.0, 10.0],
    /// Usure de l'alerte « relève ».
    seuil_releve: [0.0, 1.0],
    /// Au-delà, la personne devient blessé psychique.
    seuil_psychique: [0.0, 1.0],
    /// Le blessé psychique revient avec cette usure de moins que le seuil.
    marge_retour: [0.0, 1.0],
    /// Inaptitude d'un blessé psychique, en tile sûre (s).
    duree_psychique: [0.0, 2592000.0],
    /// Chance d'accident par heure de travail sur un chantier.
    accident_chantier_par_heure: [0.0, 1.0],
    /// Chance d'accident par heure à bord d'un véhicule terrestre en marche.
    accident_vehicule_par_heure: [0.0, 1.0],
    /// Le risque d'accident est multiplié par (1 + ce facteur × fatigue).
    facteur_fatigue: [0.0, 100.0],
    /// Chance d'une blessure par un éclat d'obus ami, au point d'impact.
    eclats: [0.0, 1.0],
    /// Part des blessures qui sont graves.
    part_grave: [0.0, 1.0],
    /// Délai où un blessé grave doit être opéré (s).
    delai_chirurgie: [60.0, 604800.0],
    /// Durée d'une opération (s).
    duree_chirurgie: [1.0, 86400.0],
    /// Inaptitude d'un blessé grave opéré (s).
    duree_convalescence: [0.0, 2592000.0],
    /// Part des blessés graves opérés qui sont amputés.
    part_amputation: [0.0, 1.0],
    /// Guérison d'une blessure légère soignée (s).
    duree_legere: [0.0, 2592000.0],
    /// Médicaments d'une opération (kg).
    medicaments_chirurgie: [0.0, 100.0],
    /// Matériel médical d'une opération (kg).
    materiel_chirurgie: [0.0, 100.0],
    /// Matériel médical d'une blessure légère (kg).
    materiel_legere: [0.0, 100.0],
    /// Facteur de vitesse d'un blessé grave (porté par ses camarades).
    vitesse_grave: [0.0, 1.0],
    /// Facteur de précision et de vitesse d'un blessé léger ou d'un malade.
    malus: [0.0, 1.0],
    /// Lits d'un hôpital fixe.
    lits_hopital: [0.0, 1000.0],
    /// Rayon où un hôpital fixe prend les blessés (m).
    rayon_hopital: [0.0, 2000.0],
    /// Un hôpital fixe opère s'il n'a aucun zombie à moins de cette distance (m).
    rayon_tenu: [0.0, 5000.0],
    /// Expérience gagnée par zombie abattu.
    xp_abattu: [0.0, 1.0],
    /// Expérience gagnée par heure de combat.
    xp_combat_par_heure: [0.0, 1.0],
    /// Expérience gagnée par heure de travail.
    xp_travail_par_heure: [0.0, 1.0],
    /// Précision en plus à expérience 1 (fraction).
    precision_xp: [0.0, 2.0],
    /// Usure gagnée en moins à expérience 1 (fraction).
    resistance_xp: [0.0, 1.0],
    /// Rendement en plus au travail à expérience 1 (fraction).
    rendement_xp: [0.0, 2.0],
    /// Risque sanitaire partout, sans source.
    risque_fond: [0.0, 10.0],
    /// Risque sanitaire par corps dans la case de 100 m.
    risque_corps: [0.0, 10.0],
    /// Part du risque d'une case qui déborde sur chacune de ses voisines.
    flou: [0.0, 0.125],
    /// Chance de tomber malade par heure, à risque 1, sans froid, ni faim ni fatigue.
    maladie_par_heure: [0.0, 1.0],
    /// Température ressentie (°C) sous laquelle on a froid.
    temperature_froid: [-50.0, 40.0],
    /// Écart de température (°C) qui double la chance de tomber malade.
    echelle_froid: [0.1, 100.0],
    /// Part du froid qu'enlèvent les vêtements chauds.
    protection_vetements: [0.0, 1.0],
    /// Part du froid qu'enlèvent les couvertures.
    protection_couvertures: [0.0, 1.0],
    /// Part du froid qu'enlève un abri (à bord).
    protection_abri: [0.0, 1.0],
    /// Médicaments pour soigner un malade (kg).
    medicaments_maladie: [0.0, 100.0],
    /// Guérison d'un malade soigné (s).
    duree_guerison: [0.0, 2592000.0],
    /// Chance de mourir par heure d'un malade sans médicaments.
    mortalite_par_heure: [0.0, 1.0],
    /// Risque sanitaire en plus en manipulant les corps (hors équipes sanitaires).
    risque_decontamination: [0.0, 100.0],
    /// Corps ramassés par minute et par personne qui décontamine.
    debit_decontamination: [0.0, 100.0],
    /// Portée des soins d'un infirmier (m).
    rayon_soins: [0.0, 1000.0],
    /// Matériel médical de la trousse d'un infirmier.
    trousse: [0.0, 100.0],
    /// Vitesse du délai avant la mort d'un blessé grave stabilisé par un infirmier, dans [0, 1].
    stabilisation: [0.0, 1.0],
    /// Matériel médical par heure pour stabiliser un blessé grave.
    materiel_stabilisation_par_heure: [0.0, 100.0],
    /// Explosion nucléaire (G-05) : fluence (cal/cm²) qui tue un humain exposé (brûlures).
    brulure_mortelle: [0.1, 1000.0],
    /// Fluence (cal/cm²) qui blesse un humain exposé, sous la mortelle.
    brulure_blessure: [0.1, 1000.0],
    /// Surpression de crête (psi) qui tue un humain.
    souffle_mortel: [0.1, 1000.0],
    /// Surpression de crête (psi) qui blesse un humain, sous la mortelle.
    souffle_blessure: [0.1, 1000.0],
    /// Fluence (cal/cm²) qui enflamme un zombie exposé.
    brulure_zombie: [0.1, 1000.0],
}

/// Ressources des règles de santé (identifiants d'objets `ressource`).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RessourcesSante {
    /// Ration consommée quand la faim passe le seuil.
    pub ration: String,
    /// Eau bue quand la soif passe le seuil (en litres).
    pub eau: String,
    /// Médicaments : malades, chirurgie.
    pub medicaments: String,
    /// Matériel médical : chirurgie, blessures légères.
    pub materiel: String,
    /// Vêtements chauds (un par personne).
    pub vetements: String,
    /// Couvertures (une par personne).
    pub couvertures: String,
    /// Corps : ce que ramasse la décontamination.
    pub corps: String,
}

/// Règles de santé, de moral et d'usure (A-16 à A-18) : un objet `sante` au plus dans le catalogue.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sante {
    /// Ressources consommées : `[sante.ressources]`.
    pub ressources: RessourcesSante,
    /// Paramètres : `[sante.parametres]`.
    pub parametres: ParametresSante,
}

/// Régiment et ses traits (SYSTEMES, traits de régiment).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Regiment {
    /// Facteur des pertes de moral de ses soldats (1 par défaut : sans trait).
    #[serde(default = "un_f64")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub moral: f64,
    /// Facteur du seuil de débandade (1 par défaut ; 0 : il ne se débande jamais).
    #[serde(default = "un_f64")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub debandade: f64,
}

impl Regiment {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("moral", self.moral, 0.0, 1.0, erreurs);
        borne("debandade", self.debandade, 0.0, 1.0, erreurs);
    }
}

/// Une munition d'une arme (RESOURCES.md : une ressource par variante) et son effet.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MunitionArme {
    /// Ressource (identifiant d'un objet `ressource`).
    pub ressource: String,
    /// Rayon d'effet d'un projectile explosif (m) ; 0 (par défaut) : une balle ou un obus
    /// flèche, qui n'atteint que le zombie visé.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 200.0))]
    pub rayon_effet: f64,
    /// Efficacité sur un zombie, facteur de la probabilité d'abattre ; 1 (par défaut).
    #[serde(default = "un_f64")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub efficacite: f64,
    /// Tir indirect : l'obus tiré (identifiant d'un objet `bombe` : vol, souffle, feu, bruit) ;
    /// obligatoire pour une arme à tir indirect, interdit sinon.
    #[serde(default)]
    pub obus: Option<String>,
    /// Munition incendiaire (lance-flammes, grenade incendiaire ; tir direct seulement) : au
    /// lieu d'abattre, elle enflamme le zombie touché (ceux de son rayon d'effet) et allume la
    /// végétation au point d'impact ; non par défaut.
    #[serde(default)]
    pub incendiaire: bool,
    /// Vitesse du projectile au départ (m/s) ; obligatoire au tir direct, interdite au tir
    /// indirect (l'obus vole comme une bombe). Le coup produit son effet à son arrivée, et les
    /// clients dessinent le projectile à cette vitesse. Valeurs publiques approchées.
    #[serde(default)]
    #[schemars(range(min = 1.0, max = 3000.0))]
    pub vitesse: Option<f64>,
}

/// Tir indirect d'une arme (artillerie) : elle tire sur ordre (mission de feu), jamais au
/// contact. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TirIndirect {
    /// Portée minimale (km).
    #[schemars(range(min = 0.0, max = 100.0))]
    pub portee_min: f64,
    /// Portée maximale (km), au-delà de la portée minimale.
    #[schemars(range(min = 0.1, max = 100.0))]
    pub portee_max: f64,
    /// Mise en batterie, de l'arrêt au premier coup (s).
    #[schemars(range(min = 0.0, max = 3600.0))]
    pub mise_en_batterie: f64,
}

fn un_f64() -> f64 {
    1.0
}

/// Coups au départ d'une arme : un nombre (une munition), ou un par munition de l'arme.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum DotationArme {
    /// Coups de la seule munition, ou de la première.
    Un(u32),
    /// Coups par munition, dans l'ordre de l'arme.
    ParMunition(Vec<u32>),
}

/// Une arme d'une unité.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ArmeUnite {
    /// Arme (identifiant d'un objet `arme`).
    pub arme: String,
    /// Coups portés au départ : un nombre, ou une liste par munition de l'arme.
    pub dotation: DotationArme,
}

impl Unite {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("seuil_alerte", self.seuil_alerte, 0.0, 1.0, erreurs);
        if self.armes.len() > beta1_common::catalogue::MAX_ARMES_UNITE {
            erreurs.push(format!("{} armes : 4 au plus", self.armes.len()));
        }
        for (k, a) in self.armes.iter().enumerate() {
            if self.armes[..k].iter().any(|b| b.arme == a.arme) {
                erreurs.push(format!("arme « {} » deux fois", a.arme));
            }
        }
        borne("vitesse_marche", self.vitesse_marche, 0.1, 100.0, erreurs);
        borne("vitesse_course", self.vitesse_course, 0.1, 100.0, erreurs);
        if self.vitesse_course < self.vitesse_marche {
            erreurs.push("vitesse_course inférieure à vitesse_marche".to_owned());
        }
        verifier_modele(&self.modele, erreurs);
        if let Some(v) = &self.vehicule {
            v.verifier(erreurs);
        }
        borne("guidage", self.guidage, 0.0, 20000.0, erreurs);
        borne("reconnaissance", self.reconnaissance, 0.0, 5000.0, erreurs);
        borne("experience", self.experience, 0.0, 1.0, erreurs);
        if self.infirmier && self.vehicule.is_some() {
            erreurs.push("infirmier : seulement un fantassin".to_owned());
        }
    }
}

fn verifier_modele(modele: &Option<String>, erreurs: &mut Vec<String>) {
    if let Some(m) = modele
        && !beta1_common::catalogue::identifiant_valide(m)
    {
        erreurs.push(format!("modele « {m} » invalide (minuscules ASCII, chiffres et tirets)"));
    }
}

/// Motorisation d'un véhicule terrestre. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Vehicule {
    /// Passagers au plus (l'équipage n'en fait pas partie).
    pub places: u16,
    /// Carburant (identifiant d'un objet `ressource`).
    pub carburant: String,
    /// Contenance du réservoir (L).
    #[schemars(range(min = 1.0, max = 100000.0))]
    pub reservoir: f64,
    /// Consommation en roulant (L/100 km).
    #[schemars(range(min = 0.0, max = 10000.0))]
    pub consommation: f64,
    /// Débit du plein à l'arrêt, depuis un dépôt (L/min).
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub debit_plein: f64,
    /// Portée du bruit du moteur en marche (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub portee_bruit: f64,
    /// Écart entre deux véhicules d'une formation, ou au déploiement (m) ; 12 par défaut.
    #[serde(default = "ecart_vehicules")]
    #[schemars(range(min = 2.0, max = 100.0))]
    pub ecart: f64,
    /// Gabarit au sol : longueur hors tout (m), canon compris. Colonnes et évitement.
    #[schemars(range(min = 1.0, max = 40.0))]
    pub longueur: f64,
    /// Gabarit au sol : largeur hors tout (m), au plus la longueur.
    #[schemars(range(min = 0.5, max = 10.0))]
    pub largeur: f64,
    /// Vitesse de rotation de la tourelle (°/s) ; 0 (par défaut) : pas de tourelle.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub vitesse_tourelle: f64,
    /// Seuil de l'alerte « carburant bas » (D-04), part du réservoir ; 0,25 par défaut.
    #[serde(default = "seuil_alerte")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub seuil_alerte: f64,
    /// Fret d'un véhicule logistique (D-05) ; absent : il n'emporte que ses passagers et les
    /// munitions de ses armes.
    #[serde(default)]
    pub fret: Option<Fret>,
}

/// Fret d'un véhicule logistique (D-05). Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fret {
    /// Charge utile (kg), citerne comprise.
    #[schemars(range(min = 1.0, max = 1.0e6))]
    pub charge_utile: f64,
    /// Volume utile du plateau (m³), hors citerne.
    #[schemars(range(min = 0.0, max = 10000.0))]
    pub volume: f64,
    /// Contenance de la citerne (L), pour un liquide à la fois ; 0 (par défaut) : pas de citerne.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0e6))]
    pub citerne: f64,
    /// Débit du chargement et du déchargement (t/min) : grue, hayon, équipage.
    #[schemars(range(min = 0.01, max = 1000.0))]
    pub debit: f64,
}

impl Fret {
    fn verifier(&self, prefixe: &str, erreurs: &mut Vec<String>) {
        borne(&format!("{prefixe}.charge_utile"), self.charge_utile, 1.0, 1.0e6, erreurs);
        borne(&format!("{prefixe}.volume"), self.volume, 0.0, 10000.0, erreurs);
        borne(&format!("{prefixe}.citerne"), self.citerne, 0.0, 1.0e6, erreurs);
        borne(&format!("{prefixe}.debit"), self.debit, 0.01, 1000.0, erreurs);
    }

    /// Fret compilé : kg, L, L et kg/s.
    pub fn compiler(&self) -> beta1_common::catalogue::Fret {
        beta1_common::catalogue::Fret {
            masse: self.charge_utile as f32,
            volume: (self.volume * 1000.0) as f32,
            citerne: self.citerne as f32,
            debit: (self.debit * 1000.0 / 60.0) as f32,
        }
    }
}

fn ecart_vehicules() -> f64 {
    12.0
}

impl Vehicule {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("vehicule.reservoir", self.reservoir, 1.0, 1.0e5, erreurs);
        borne("vehicule.consommation", self.consommation, 0.0, 1.0e4, erreurs);
        borne("vehicule.debit_plein", self.debit_plein, 1.0, 1.0e4, erreurs);
        borne("vehicule.portee_bruit", self.portee_bruit, 0.0, 20000.0, erreurs);
        borne("vehicule.ecart", self.ecart, 2.0, 100.0, erreurs);
        borne("vehicule.longueur", self.longueur, 1.0, 40.0, erreurs);
        borne("vehicule.largeur", self.largeur, 0.5, 10.0, erreurs);
        borne("vehicule.vitesse_tourelle", self.vitesse_tourelle, 0.0, 360.0, erreurs);
        borne("vehicule.seuil_alerte", self.seuil_alerte, 0.0, 1.0, erreurs);
        if let Some(f) = &self.fret {
            f.verifier("vehicule.fret", erreurs);
        }
        if self.largeur > self.longueur {
            erreurs.push("vehicule.largeur plus grande que vehicule.longueur".to_owned());
        }
        if self.carburant.trim().is_empty() {
            erreurs.push("vehicule.carburant vide".to_owned());
        }
    }
}

/// Aéronef. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Aeronef {
    /// Vitesse de croisière (km/h).
    #[schemars(range(min = 1.0, max = 3000.0))]
    pub vitesse: f64,
    /// Vitesse de montée et de descente (m/s).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub vitesse_verticale: f64,
    /// Hauteur de croisière au-dessus du sol (m).
    #[schemars(range(min = 1.0, max = 15000.0))]
    pub hauteur_croisiere: f64,
    /// Passagers au plus (l'équipage n'en fait pas partie).
    pub places: u16,
    /// Carburant (identifiant d'un objet `ressource`).
    pub carburant: String,
    /// Contenance du réservoir (L).
    #[schemars(range(min = 1.0, max = 1000000.0))]
    pub reservoir: f64,
    /// Consommation en vol (L/h).
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub consommation: f64,
    /// Débit du plein au sol, depuis un dépôt (L/min).
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub debit_plein: f64,
    /// Portée du bruit du rotor ou des réacteurs en vol (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 50000.0))]
    pub portee_bruit: f64,
    /// Modèle 3D (nom dans `modeles/vehicules.p24v` de beta1-assets) : de l'affichage,
    /// hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
    /// Avion : il décolle et atterrit sur une piste en dur, et ne tient pas en l'air sur place.
    #[serde(default)]
    pub voilure_fixe: Option<VoilureFixe>,
    /// Chargements d'armement possibles (presets), le premier au départ ; aucun par défaut.
    #[serde(default)]
    pub chargements: Vec<Chargement>,
    /// Fret d'un avion de transport, comme celui d'un véhicule logistique (D-05) : des lots
    /// chargés et déchargés posé, à un dépôt à portée ; absent : passagers seulement.
    #[serde(default)]
    pub fret: Option<Fret>,
    /// Largage de son fret en plateformes sous voile (ordre Larguer) ; il lui faut du fret.
    #[serde(default)]
    pub largage: Option<LargageFret>,
    /// Rayon (m) de sa reconnaissance en vol (drone) : les tiles à cette distance de son
    /// point d'observation s'activent ; 0 (par défaut) : aucune.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub reconnaissance: f64,
    /// Armes de bord, servies par l'équipage (`[[aeronef.armes]]`, 4 au plus) : elles tirent
    /// seules, en vol comme posé, chacune dans son secteur ; la même peut y être deux fois, une
    /// par bord. La hauteur de croisière d'un aéronef armé ne dépasse pas 255 m.
    #[serde(default)]
    pub armes: Vec<ArmeDeBord>,
}

/// Une arme de bord d'un aéronef : mitrailleuse de sabord.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ArmeDeBord {
    /// Arme (identifiant d'un objet `arme`), ni en tourelle ni à tir indirect.
    pub arme: String,
    /// Coups portés au départ : un nombre, ou une liste par munition de l'arme.
    pub dotation: DotationArme,
    /// Milieu de son secteur de tir (degrés depuis le nez, sens horaire) : 90 à droite, 270 à
    /// gauche.
    #[schemars(range(min = 0.0, max = 360.0))]
    pub axe: f64,
    /// Ouverture de son secteur de tir (degrés).
    #[schemars(range(min = 1.0, max = 360.0))]
    pub ouverture: f64,
}

/// Navire, version minimale (UNITS.md, naval) : il navigue là où la mer dépasse son tirant
/// d'eau (G-02), porte des unités et des embarcations, reçoit des hélicoptères sur son pont ;
/// ni armes, ni carburant, ni avions. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Navire {
    /// Vitesse (km/h).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub vitesse: f64,
    /// Taux de virage (degrés par seconde).
    #[schemars(range(min = 0.1, max = 30.0))]
    pub virage: f64,
    /// Tirant d'eau (m) : il ne va pas là où la mer est moins profonde.
    #[schemars(range(min = 0.0, max = 20.0))]
    pub tirant_eau: f64,
    /// Longueur hors tout (m).
    #[schemars(range(min = 1.0, max = 400.0))]
    pub longueur: f64,
    /// Largeur (m).
    #[schemars(range(min = 1.0, max = 80.0))]
    pub largeur: f64,
    /// Unités à pied à bord au plus.
    #[serde(default)]
    pub passagers: u16,
    /// Véhicules terrestres à bord au plus.
    #[serde(default)]
    pub vehicules: u16,
    /// Embarcations à bord au plus (radier), mises à l'eau par l'ordre Débarquer.
    #[serde(default)]
    pub embarcations: u16,
    /// Engin de débarquement : il s'échoue sur l'estran pour débarquer ses unités, et se met
    /// à l'eau depuis le radier d'un autre navire.
    #[serde(default)]
    pub embarcation: bool,
    /// Portée du bruit de ses moteurs en marche (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 50000.0))]
    pub portee_bruit: f64,
    /// Engin de débarquement : durée d'un chargement bord à bord d'un navire (s).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 7200.0))]
    pub chargement: f64,
    /// Engin de débarquement : stocks qu'il porte d'un navire à la grève (kg).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000000.0))]
    pub charge: f64,
    /// Pont d'envol : des hélicoptères s'y posent et s'y ravitaillent.
    #[serde(default)]
    pub pont: Option<PontEnvol>,
    /// Modèle 3D (nom dans les modèles des véhicules de beta1-assets) : de l'affichage,
    /// hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
}

/// Pont d'envol d'un navire : des spots d'appontage, un hélicoptère chacun.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PontEnvol {
    /// Hauteur du pont au-dessus de la flottaison (m).
    #[schemars(range(min = 1.0, max = 40.0))]
    pub hauteur: f64,
    /// Spots, dans l'ordre où ils se remplissent (1 à 16) : écart au milieu du navire (m), vers
    /// l'avant et vers bâbord.
    pub spots: Vec<[f64; 2]>,
    /// Catapultes et brins d'arrêt (porte-avions) : les avions embarqués s'y posent aussi ; non
    /// par défaut.
    #[serde(default)]
    pub avions: bool,
}

impl Navire {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("vitesse", self.vitesse, 1.0, 100.0, erreurs);
        borne("virage", self.virage, 0.1, 30.0, erreurs);
        borne("tirant_eau", self.tirant_eau, 0.0, 20.0, erreurs);
        borne("longueur", self.longueur, 1.0, 400.0, erreurs);
        borne("largeur", self.largeur, 1.0, 80.0, erreurs);
        borne("portee_bruit", self.portee_bruit, 0.0, 50000.0, erreurs);
        borne("chargement", self.chargement, 0.0, 7200.0, erreurs);
        borne("charge", self.charge, 0.0, 1_000_000.0, erreurs);
        if !self.embarcation && (self.chargement > 0.0 || self.charge > 0.0) {
            erreurs.push("chargement et charge : pour un engin de débarquement seulement (embarcation = true)".into());
        }
        if let Some(p) = &self.pont {
            borne("pont.hauteur", p.hauteur, 1.0, 40.0, erreurs);
            if !(1..=beta1_common::catalogue::MAX_SPOTS).contains(&p.spots.len()) {
                erreurs.push(format!("pont.spots : {} spots, de 1 à 16", p.spots.len()));
            }
            for (k, x) in p.spots.iter().enumerate() {
                borne(&format!("pont.spots[{k}] (avant)"), x[0], -self.longueur / 2.0, self.longueur / 2.0, erreurs);
                borne(&format!("pont.spots[{k}] (bâbord)"), x[1], -self.largeur / 2.0, self.largeur / 2.0, erreurs);
            }
        }
    }
}

/// Largage de fret en plateformes de largage lourd sous voile. Valeurs publiques
/// approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LargageFret {
    /// Plateforme posée au sol (identifiant d'un objet `construction`).
    pub plateforme: String,
    /// Masse au plus sur une plateforme (kg).
    #[schemars(range(min = 1.0, max = 100000.0))]
    pub charge: f64,
    /// Hauteur de largage au-dessus du sol (m).
    #[schemars(range(min = 50.0, max = 5000.0))]
    pub hauteur: f64,
    /// Vitesse de descente sous voile (m/s).
    #[schemars(range(min = 1.0, max = 30.0))]
    pub descente: f64,
    /// Écart entre deux plateformes le long de l'axe (m).
    #[schemars(range(min = 5.0, max = 1000.0))]
    pub intervalle: f64,
}

/// Ce qu'un avion a de plus qu'un hélicoptère. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VoilureFixe {
    /// Vitesse de décollage et d'approche (km/h), au plus la vitesse de croisière.
    #[schemars(range(min = 50.0, max = 1000.0))]
    pub vitesse_min: f64,
    /// Longueur de roulage au décollage comme à l'atterrissage (m).
    #[schemars(range(min = 10.0, max = 5000.0))]
    pub roulage: f64,
    /// Taux de virage (degrés par seconde).
    #[schemars(range(min = 0.5, max = 60.0))]
    pub virage: f64,
    /// Vitesse de roulage au sol, entre son emplacement et la piste (km/h), au plus `vitesse_min`.
    #[schemars(range(min = 5.0, max = 200.0))]
    pub vitesse_roulage: f64,
    /// Gabarit : les emplacements où il stationne, du même gabarit ou d'un plus grand (B-07).
    pub gabarit: GabaritAvion,
    /// Embarqué : il se pose aussi sur le pont d'un porte-avions, d'où il est catapulté ; non
    /// par défaut.
    #[serde(default)]
    pub embarque: bool,
}

/// Un chargement d'armement d'un aéronef (preset) : des bombes d'un seul type.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Chargement {
    /// Identifiant, unique dans l'aéronef (clé de traduction `chargement-<id>`).
    pub id: String,
    /// Bombe ou missile (identifiant d'un objet `bombe`, pas balistique).
    pub bombe: String,
    /// Nombre.
    #[schemars(range(min = 1, max = 64))]
    pub nombre: u16,
}

impl Aeronef {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        verifier_modele(&self.modele, erreurs);
        borne("vitesse", self.vitesse, 1.0, 3000.0, erreurs);
        borne("reconnaissance", self.reconnaissance, 0.0, 5000.0, erreurs);
        borne("vitesse_verticale", self.vitesse_verticale, 0.1, 100.0, erreurs);
        borne("hauteur_croisiere", self.hauteur_croisiere, 1.0, 15000.0, erreurs);
        if let Some(l) = &self.largage {
            borne("largage.charge", l.charge, 1.0, 100000.0, erreurs);
            borne("largage.hauteur", l.hauteur, 50.0, 5000.0, erreurs);
            borne("largage.descente", l.descente, 1.0, 30.0, erreurs);
            borne("largage.intervalle", l.intervalle, 5.0, 1000.0, erreurs);
            if self.fret.is_none() {
                erreurs.push("largage sans fret".to_owned());
            }
        }
        if let Some(f) = &self.voilure_fixe {
            borne("voilure_fixe.vitesse_min", f.vitesse_min, 50.0, 1000.0, erreurs);
            borne("voilure_fixe.roulage", f.roulage, 10.0, 5000.0, erreurs);
            borne("voilure_fixe.virage", f.virage, 0.5, 60.0, erreurs);
            borne("voilure_fixe.vitesse_roulage", f.vitesse_roulage, 5.0, 200.0, erreurs);
            if f.vitesse_min > self.vitesse {
                erreurs.push("voilure_fixe.vitesse_min supérieure à vitesse".to_owned());
            }
            if f.vitesse_roulage > f.vitesse_min {
                erreurs.push("voilure_fixe.vitesse_roulage supérieure à vitesse_min".to_owned());
            }
        }
        if self.chargements.len() > beta1_common::catalogue::MAX_CHARGEMENTS {
            erreurs.push(format!("{} chargements : 8 au plus", self.chargements.len()));
        }
        for (k, c) in self.chargements.iter().enumerate() {
            if !(1..=64).contains(&c.nombre) {
                erreurs.push(format!("chargements[{k}].nombre = {} hors des bornes [1, 64]", c.nombre));
            }
            if !beta1_common::catalogue::identifiant_valide(&c.id) {
                erreurs.push(format!("chargements[{k}].id « {} » : identifiant invalide", c.id));
            }
            if self.chargements[..k].iter().any(|x| x.id == c.id) {
                erreurs.push(format!("chargements[{k}].id « {} » en double", c.id));
            }
        }
        if let Some(f) = &self.fret {
            f.verifier("fret", erreurs);
        }
        if self.armes.len() > beta1_common::catalogue::MAX_ARMES_UNITE {
            erreurs.push(format!("{} armes : 4 au plus", self.armes.len()));
        }
        for (k, a) in self.armes.iter().enumerate() {
            borne(&format!("armes[{k}].axe"), a.axe, 0.0, 360.0, erreurs);
            borne(&format!("armes[{k}].ouverture"), a.ouverture, 1.0, 360.0, erreurs);
        }
        if !self.armes.is_empty() && self.hauteur_croisiere > f64::from(beta1_common::catalogue::HAUTEUR_TIR_MAX) {
            erreurs.push("hauteur_croisiere : 255 m au plus pour un aéronef armé".to_owned());
        }
        borne("reservoir", self.reservoir, 1.0, 1.0e6, erreurs);
        borne("consommation", self.consommation, 0.0, 1.0e5, erreurs);
        borne("debit_plein", self.debit_plein, 1.0, 1.0e4, erreurs);
        borne("portee_bruit", self.portee_bruit, 0.0, 50000.0, erreurs);
        if self.carburant.trim().is_empty() {
            erreurs.push("carburant vide".to_owned());
        }
    }
}

/// Arme à balles. Valeurs publiques approchées, à vérifier ; la précision est une
/// hypothèse, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Arme {
    /// Munitions qu'elle tire, dans l'ordre de préférence (`[[arme.munitions]]`, 1 à 4) : elle
    /// tire la première qu'elle a.
    pub munitions: Vec<MunitionArme>,
    /// Portée de tir (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub portee: f64,
    /// Portée sur un zombie qui erre (m) : on ne réveille pas la horde de loin.
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub portee_errants: f64,
    /// Cadence dans la rafale (coups par minute).
    #[schemars(range(min = 1.0, max = 6000.0))]
    pub cadence: f64,
    /// Coups par rafale, [min, max].
    pub rafale: [u16; 2],
    /// Pause entre deux rafales (s), [min, max].
    pub pause: [f64; 2],
    /// Coups par chargeur (ou bande).
    #[schemars(range(min = 1))]
    pub chargeur: u16,
    /// Rechargement (s).
    #[schemars(range(min = 0.0, max = 600.0))]
    pub rechargement: f64,
    /// Temps de réaction au premier contact (s), [min, max].
    pub reaction: [f64; 2],
    /// Probabilité d'abattre au contact.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub touche_pres: f64,
    /// Distance de décroissance de la probabilité (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub distance_touche: f64,
    /// Probabilité plancher, au loin.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub touche_plancher: f64,
    /// Facteur de la probabilité quand le tireur se déplace.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub facteur_mouvement: f64,
    /// Portée du bruit d'un tir (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub portee_bruit: f64,
    /// Arme en tourelle (canon, coaxiale) : elle tire dans l'axe de la tourelle du
    /// véhicule ; sinon (par défaut), tout autour.
    #[serde(default)]
    pub tourelle: bool,
    /// Tir indirect (artillerie) : l'arme ne tire que sur ordre, sur une zone ; sa portée,
    /// ses probabilités et son temps de réaction ne servent pas.
    #[serde(default)]
    pub indirect: Option<TirIndirect>,
    /// Zombies au moins dans le rayon d'effet de la munition, autour de la cible, pour qu'elle
    /// tire : une roquette ou un missile antichar ne part que sur un groupe ; 1 par défaut
    /// (tout zombie).
    #[serde(default = "un_u16")]
    #[schemars(range(min = 1))]
    pub groupe_min: u16,
}

fn un_u16() -> u16 {
    1
}

fn seuil_alerte() -> f64 {
    0.25
}

impl Arme {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("portee", self.portee, 1.0, 5000.0, erreurs);
        borne("portee_errants", self.portee_errants, 0.0, 5000.0, erreurs);
        borne("cadence", self.cadence, 1.0, 6000.0, erreurs);
        borne("rechargement", self.rechargement, 0.0, 600.0, erreurs);
        borne("touche_pres", self.touche_pres, 0.0, 1.0, erreurs);
        borne("distance_touche", self.distance_touche, 1.0, 5000.0, erreurs);
        borne("touche_plancher", self.touche_plancher, 0.0, 1.0, erreurs);
        borne("facteur_mouvement", self.facteur_mouvement, 0.0, 1.0, erreurs);
        borne("portee_bruit", self.portee_bruit, 0.0, 20000.0, erreurs);
        if !(1..=beta1_common::catalogue::MAX_MUNITIONS_ARME).contains(&self.munitions.len()) {
            erreurs.push(format!("{} munitions : de 1 à 4", self.munitions.len()));
        }
        if let Some(t) = &self.indirect {
            borne("indirect.portee_min", t.portee_min, 0.0, 100.0, erreurs);
            borne("indirect.portee_max", t.portee_max, 0.1, 100.0, erreurs);
            borne("indirect.mise_en_batterie", t.mise_en_batterie, 0.0, 3600.0, erreurs);
            if t.portee_min >= t.portee_max {
                erreurs.push("indirect.portee_min au moins égale à portee_max".to_owned());
            }
        }
        for (k, m) in self.munitions.iter().enumerate() {
            match (&m.obus, &self.indirect) {
                (None, Some(_)) => erreurs.push(format!("munitions[{k}] : un obus pour une arme à tir indirect")),
                (Some(_), None) => erreurs.push(format!("munitions[{k}].obus : seulement pour le tir indirect")),
                _ => {}
            }
            borne(&format!("munitions[{k}].rayon_effet"), m.rayon_effet, 0.0, 200.0, erreurs);
            match (m.vitesse, &self.indirect) {
                (None, None) => erreurs.push(format!("munitions[{k}].vitesse : obligatoire au tir direct")),
                (Some(_), Some(_)) => erreurs.push(format!("munitions[{k}].vitesse : seulement au tir direct")),
                (Some(v), None) => borne(&format!("munitions[{k}].vitesse"), v, 1.0, 3000.0, erreurs),
                (None, Some(_)) => {}
            }
            if m.incendiaire && self.indirect.is_some() {
                erreurs.push(format!("munitions[{k}].incendiaire : seulement pour le tir direct"));
            }
            borne(&format!("munitions[{k}].efficacite"), m.efficacite, 0.0, 1.0, erreurs);
            if self.munitions[..k].iter().any(|x| x.ressource == m.ressource) {
                erreurs.push(format!("munition « {} » deux fois", m.ressource));
            }
        }
        if self.rafale[0] == 0 || self.rafale[0] > self.rafale[1] {
            erreurs.push(format!("rafale = {:?} : il faut 1 ≤ min ≤ max", self.rafale));
        }
        if self.chargeur == 0 {
            erreurs.push("chargeur = 0".to_owned());
        }
        if self.groupe_min == 0 {
            erreurs.push("groupe_min = 0 : au moins 1".to_owned());
        }
        for (nom, [a, b]) in [("pause", self.pause), ("reaction", self.reaction)] {
            if !(0.0..=b).contains(&a) || b > 600.0 {
                erreurs.push(format!("{nom} = [{a}, {b}] : il faut 0 ≤ min ≤ max ≤ 600"));
            }
        }
        if self.portee_errants > self.portee {
            erreurs.push("portee_errants supérieure à portee".to_owned());
        }
        if self.touche_pres + self.touche_plancher > 1.0 {
            erreurs.push("touche_pres + touche_plancher au-delà de 1".to_owned());
        }
    }
}

/// Teintes d'un matériau : de 1 à 16 couleurs `#rrggbb` (sRGB) ; une est tirée
/// par bâtiment, toujours la même.
pub type Teintes = Vec<String>;

/// Teintes des murs, par matériau principal (code des fichiers fonciers repris
/// par la BD TOPO) ; `inconnu` : la tile ne connaît aucun matériau.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MursStyle {
    /// Matériau inconnu dans toute la tile.
    pub inconnu: Teintes,
    /// Pierre.
    pub pierre: Teintes,
    /// Meulière.
    pub meuliere: Teintes,
    /// Béton.
    pub beton: Teintes,
    /// Briques.
    pub briques: Teintes,
    /// Aggloméré (parpaing).
    pub agglomere: Teintes,
    /// Bois.
    pub bois: Teintes,
}

/// Teintes des toits, par matériau principal.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToitsStyle {
    /// Matériau inconnu dans toute la tile.
    pub inconnu: Teintes,
    /// Tuiles.
    pub tuiles: Teintes,
    /// Ardoises.
    pub ardoises: Teintes,
    /// Zinc, aluminium, tôle.
    pub zinc: Teintes,
    /// Béton (toit-terrasse).
    pub beton: Teintes,
}

/// Style régional des bâtiments (B-02) : les départements qu'il couvre et ses
/// teintes. Le style `defaut` (obligatoire) ne cite aucun département et
/// couvre tous les autres ; un département est dans un seul style.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Style {
    /// Départements couverts (`D029`, `D02A`, `D974`) ; vide pour `defaut`.
    #[serde(default)]
    pub departements: Vec<String>,
    /// Teintes des murs.
    pub murs: MursStyle,
    /// Teintes des toits.
    pub toits: ToitsStyle,
    /// Façades ; absente : valeurs de départ (travées de 3 m, un volet fermé sur cinq).
    #[serde(default)]
    pub facade: FacadeStyle,
}

/// Façades d'un style (B-02) : dessinées par le shader du client.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FacadeStyle {
    /// Largeur visée d'une travée (m) ; chaque mur en compte un nombre entier.
    #[schemars(range(min = 2.0, max = 6.0))]
    pub travee: f64,
    /// Largeur moyenne d'une fenêtre, en part de la travée.
    #[schemars(range(min = 0.15, max = 0.8))]
    pub fenetre_largeur: f64,
    /// Hauteur moyenne d'une fenêtre, en part du niveau (3 m).
    #[schemars(range(min = 0.2, max = 0.8))]
    pub fenetre_hauteur: f64,
    /// Couleurs des volets `#rrggbb` (1 à 4) ; une tirée par bâtiment.
    pub volets: Teintes,
    /// Part des fenêtres aux volets fermés.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub volets_fermes: f64,
    /// Part des vitres brisées.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub vitres_brisees: f64,
    /// Part des fenêtres murées ; les trois parts font 1 au plus.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub fenetres_murees: f64,
    /// Part des bâtiments à balcons filants (deuxième et dernier étages).
    #[schemars(range(min = 0.0, max = 1.0))]
    pub balcons: f64,
}

impl Default for FacadeStyle {
    fn default() -> FacadeStyle {
        let f = beta1_common::affichage::Facade::default();
        let pc = |v: u8| f64::from(v) / 100.0;
        FacadeStyle {
            travee: f64::from(f.travee_dm) / 10.0,
            fenetre_largeur: pc(f.fenetre_largeur),
            fenetre_hauteur: pc(f.fenetre_hauteur),
            volets: f.volets.iter().map(|t| format!("#{:02x}{:02x}{:02x}", t[0], t[1], t[2])).collect(),
            volets_fermes: pc(f.volets_fermes),
            vitres_brisees: pc(f.vitres_brisees),
            fenetres_murees: pc(f.fenetres_murees),
            balcons: pc(f.balcons),
        }
    }
}

impl FacadeStyle {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("facade.travee", self.travee, 2.0, 6.0, erreurs);
        borne("facade.fenetre_largeur", self.fenetre_largeur, 0.15, 0.8, erreurs);
        borne("facade.fenetre_hauteur", self.fenetre_hauteur, 0.2, 0.8, erreurs);
        for (n, v) in [
            ("volets_fermes", self.volets_fermes),
            ("vitres_brisees", self.vitres_brisees),
            ("fenetres_murees", self.fenetres_murees),
            ("balcons", self.balcons),
        ] {
            borne(&format!("facade.{n}"), v, 0.0, 1.0, erreurs);
        }
        if self.volets_fermes + self.vitres_brisees + self.fenetres_murees > 1.0 + 1e-9 {
            erreurs.push("facade : volets_fermes + vitres_brisees + fenetres_murees dépasse 1".into());
        }
        if self.volets.is_empty() || self.volets.len() > beta1_common::affichage::VOLETS_MAX {
            erreurs.push(format!("facade.volets : de 1 à {} teintes", beta1_common::affichage::VOLETS_MAX));
        }
        for t in &self.volets {
            if teinte(t).is_none() {
                erreurs.push(format!("facade.volets : teinte « {t} » invalide (#rrggbb)"));
            }
        }
    }

    /// Compilé en petits entiers (décimètres, pourcentages).
    pub fn compiler(&self) -> beta1_common::affichage::Facade {
        let pc = |v: f64| (v * 100.0).round().clamp(0.0, 100.0) as u8;
        beta1_common::affichage::Facade {
            travee_dm: (self.travee * 10.0).round().clamp(20.0, 60.0) as u8,
            fenetre_largeur: pc(self.fenetre_largeur),
            fenetre_hauteur: pc(self.fenetre_hauteur),
            volets: self.volets.iter().filter_map(|t| teinte(t)).collect(),
            volets_fermes: pc(self.volets_fermes),
            vitres_brisees: pc(self.vitres_brisees),
            fenetres_murees: pc(self.fenetres_murees),
            balcons: pc(self.balcons),
        }
    }
}

/// Teinte `#rrggbb` → octets sRGB.
pub fn teinte(t: &str) -> Option<[u8; 3]> {
    let h = t.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let o = |k: usize| u8::from_str_radix(&h[k..k + 2], 16).ok();
    Some([o(0)?, o(2)?, o(4)?])
}

impl MursStyle {
    /// Listes dans l'ordre de `beta1_common::affichage::MURS`.
    pub fn listes(&self) -> [(&'static str, &Teintes); 7] {
        [
            ("inconnu", &self.inconnu),
            ("pierre", &self.pierre),
            ("meuliere", &self.meuliere),
            ("beton", &self.beton),
            ("briques", &self.briques),
            ("agglomere", &self.agglomere),
            ("bois", &self.bois),
        ]
    }
}

impl ToitsStyle {
    /// Listes dans l'ordre de `beta1_common::affichage::TOITS`.
    pub fn listes(&self) -> [(&'static str, &Teintes); 5] {
        [
            ("inconnu", &self.inconnu),
            ("tuiles", &self.tuiles),
            ("ardoises", &self.ardoises),
            ("zinc", &self.zinc),
            ("beton", &self.beton),
        ]
    }
}

impl Style {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        for d in &self.departements {
            if !beta1_common::affichage::departement_valide(d) {
                erreurs
                    .push(format!("département « {d} » invalide (D suivi de trois chiffres ou lettres : D029, D02A)"));
            }
        }
        self.facade.verifier(erreurs);
        let listes = self.murs.listes().map(|(n, l)| (format!("murs.{n}"), l));
        let toits = self.toits.listes().map(|(n, l)| (format!("toits.{n}"), l));
        for (nom, l) in listes.into_iter().chain(toits) {
            if l.is_empty() || l.len() > beta1_common::affichage::TEINTES_MAX {
                erreurs.push(format!("{nom} : de 1 à {} teintes", beta1_common::affichage::TEINTES_MAX));
            }
            for t in l {
                if teinte(t).is_none() {
                    erreurs.push(format!("{nom} : teinte « {t} » invalide (#rrggbb)"));
                }
            }
        }
    }
}
