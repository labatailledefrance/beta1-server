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

mod abri;
mod arbres;
mod batiments;
mod bombes;
mod bruits;
mod categories;
mod civils;
mod colons;
mod combustibles;
mod constructions;
mod crateres;
mod eaux;
mod electriques;
mod emballages;
mod epaves;
mod feu;
mod fleuves;
mod grands_ouvrages;
mod gravats;
mod instruction;
mod inventaire;
mod lieux;
mod marche;
mod marquage;
mod metiers;
mod mobilier;
mod monuments;
mod navires;
mod oceans;
mod ouvrages;
mod poches;
mod recettes;
mod sante;
mod servie;
mod sieges;
mod styles;
mod surcharges;
mod trains;
mod transport;
mod vehicules;
mod vue;
pub use abri::Abri;
pub use arbres::{ChuteArbre, Essence, EssencePeuplement, ModeleArbre, Peuplement, SaisonArbre, SousEtage};
pub use batiments::{ClasseBatiment, Resistance};
pub use bombes::{ArmeNucleaire, Balistique, Bombe, Charge, Eclats};
pub use bruits::{SigneUnite, SonsAeronef, SonsArme, SonsBombe};
pub use categories::{CategorieLieux, Symbole};
pub use civils::Civils;
pub use colons::{Colons, JourneeColons, ParametresColons, Refugies};
pub use combustibles::Combustible;
pub use constructions::{
    AtelierBati, CategorieConstruction, Construction, EmplacementAvion, FosseCommune, GabaritAvion, HopitalCampagne,
    Incinerateur, RemiseConstruction,
};
pub use crateres::Crateres;
pub use eaux::Eaux;
pub use electriques::{EauBatie, EclairageBati, GroupeBati, compiler as compiler_electrique};
pub use emballages::{Emballage, Emballages};
pub use epaves::{Epaves, ModeleEpave, RemiseEnRoute};
pub use feu::{Ecopage, Extinction, Feu, LargageEau};
pub use fleuves::Fleuve;
pub use grands_ouvrages::GrandOuvrage;
pub use gravats::Gravats;
pub use instruction::Instruction;
pub use inventaire::{Contenance, Inventaire};
pub use lieux::{Lieu, Renvois};
pub use marche::Marche;
pub use marquage::Marquage;
pub use metiers::{Emploi, Metier};
pub use mobilier::{Mobilier, RueMobilier, SignalMobilier};
pub use monuments::Monument;
pub use navires::{CanonNaval, Navire, PontEnvol, Propulsion, Ravitailleur};
pub use oceans::{CanalMer, Ocean, PassageMer, PorteMer};
pub use ouvrages::Ouvrage;
pub use poches::{LieuPose, PochePosee, SitePose};
pub use recettes::{Arrivages, EnginNeuf, Recette};
pub use sante::{ParametresSante, RessourcesSante, Sante};
pub use servie::ArmeServie;
pub use sieges::Siege;
pub use styles::{FacadeStyle, MursStyle, Style, Teintes, ToitsStyle, teinte};
pub use surcharges::{BatimentAjoute, BatimentDesigne, BatimentEndommage, Batiments};
pub use trains::{Train, Voiture};
pub use transport::{
    Cellule, Ejection, Elingue, Entretien, Heliportage, RavitailleurEnVol, Saut, SouteVehicules, Treuil,
};
pub use vehicules::{Blindage, Vehicule};
pub use vue::VueDeNuit;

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
    /// Train : voitures, marche, passagers et fret, part des gares qui en ont un (UNITS.md, véhicules lourds).
    Train(Train),
    /// Bombe guidée : largage, vol, souffle, feu (UNITS.md, aérien ; SYSTEMES, appuis-feux).
    Bombe(Bombe),
    /// Catégorie de blindage d'un véhicule : les surpressions qui l'immobilisent, puis le
    /// détruisent (G-05).
    Blindage(Blindage),
    /// Type d'ouvrage d'art (pont) : les surpressions qui l'endommagent, puis le détruisent
    /// (B-05).
    Ouvrage(Ouvrage),
    /// Combustible : comment brûle une classe de végétation (SYSTEMES, feu ; A-06).
    Combustible(Combustible),
    /// Règles du feu : l'eau d'un bâtiment, la tempête de feu (A-06) ; un objet de ce genre.
    Feu(Feu),
    /// Règles des bâtiments : ce que leur font le souffle, l'éclair et le feu (B-02, A-06) ; un objet de ce genre au
    /// plus ; sans lui, rien ne les abîme ni ne les brûle.
    Batiments(Resistance),
    /// Règles des gravats d'un bâtiment effondré (B-02) : un objet de ce genre au plus ; sans lui, il
    /// ne laisse rien au sol.
    Gravats(Gravats),
    /// Règles des cratères des explosions au sol (B-05) : un objet de ce genre, dès qu'une arme en
    /// creuse.
    Crateres(Crateres),
    /// Règles des cours d'eau (A-08) : un objet de ce genre au plus ; sans lui, toute eau douce se passe à
    /// gué, sans ralentir.
    Eaux(Eaux),
    /// Règles des épaves des routes (B-05) : un objet de ce genre au plus ; sans lui, les routes sont vides.
    Epaves(Epaves),
    /// Règles de la marche motorisée (D-01) : un objet de ce genre au plus ; sans lui, on va partout à pied, sauf ordre
    /// d'embarquer.
    Marche(Marche),
    /// Règles des colons (A-15) : un objet de ce genre, dès qu'un navire d'un scénario en embarque.
    Colons(Colons),
    /// Type de lieu : la garnison qui le tient (LOCATIONS) ; un camp d'entraînement, dès qu'une formation
    /// s'instruit.
    Lieu(Lieu),
    /// Catégorie de lieux : son symbole sur la carte, et ce qu'on en montre (C-02). De l'affichage ; une catégorie que la
    /// chaîne ne connaît pas s'ajoute aux siennes.
    CategorieLieux(CategorieLieux),
    /// Recette de la production : ce qu'une usine ou une raffinerie consomme et rend (A-09).
    Recette(Recette),
    /// Métier d'un colon (A-15, A-18) : la part de ceux qui l'ont.
    Metier(Metier),
    /// Océan : les passages où se croisent les routes maritimes, et les portes des territoires (G-01).
    Ocean(Ocean),
    /// Essence d'arbre : ses modèles, le souffle qui l'abat (B-04, G-05).
    Essence(Essence),
    /// Peuplement : les arbres d'une classe de végétation, et leur densité (B-04).
    Peuplement(Peuplement),
    /// Construction : un élément posé en chantier, bâti par des bâtisseurs (CONSTRUCTIONS.md).
    Construction(Construction),
    /// Style régional des bâtiments : teintes par matériau, par département (B-02).
    /// De l'affichage : hors du hash d'état.
    Style(Box<Style>),
    /// Marquage des routes : les nombres de l'IISR (C-09). De l'affichage : hors du hash
    /// d'état ; un objet de ce genre au plus.
    Marquage(Box<Marquage>),
    /// Grand ouvrage célèbre : un pont à haubans, suspendu, levant ou en arc, décrit en données
    /// (C-09). De l'affichage, sauf sa charge limite (B-03).
    GrandOuvrage(Box<GrandOuvrage>),
    /// Monument : un modèle à la place des bâtiments générés (B-02). De l'affichage : hors du hash d'état.
    Monument(Monument),
    /// Mobilier ou signalisation des rues : un modèle et sa règle (G-06, C-09). De l'affichage :
    /// hors du hash d'état.
    Mobilier(Mobilier),
    /// Identité et allure des civils (A-15) : un objet de ce genre au plus ; sans lui, on ne les voit pas dans les rues. De
    /// l'affichage : hors du hash d'état.
    Civils(Box<Civils>),
    /// Surcharge des constantes de marée là où FES2022 se trompe (A-11).
    SurchargeMaree(SurchargeMaree),
    /// Fleuve où les navires entrent depuis la mer (G-01).
    Fleuve(Fleuve),
    /// Bâtiments que le mod supprime, ajoute ou endommage dans tous les scénarios (B-02) : ses monuments.
    SurchargeBatiments(Batiments),
    /// Règles de santé, de moral et d'usure (A-16 à A-18) : un objet de ce genre au plus ;
    /// sans lui, la santé n'est pas simulée.
    Sante(Box<Sante>),
    /// Emballages : caisses, palettes et conteneurs (D-05) : un objet de ce genre au plus ; sans
    /// lui, rien ne s'emballe.
    Emballages(Emballages),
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
            Objet::Train(_) => "train",
            Objet::Bombe(_) => "bombe",
            Objet::Blindage(_) => "blindage",
            Objet::Ouvrage(_) => "ouvrage",
            Objet::Combustible(_) => "combustible",
            Objet::Feu(_) => "feu",
            Objet::Batiments(_) => "batiments",
            Objet::Gravats(_) => "gravats",
            Objet::Crateres(_) => "crateres",
            Objet::Eaux(_) => "eaux",
            Objet::Epaves(_) => "epaves",
            Objet::Marche(_) => "marche",
            Objet::Colons(_) => "colons",
            Objet::Lieu(_) => "lieu",
            Objet::CategorieLieux(_) => "categorie_lieux",
            Objet::Recette(_) => "recette",
            Objet::Metier(_) => "metier",
            Objet::Ocean(_) => "ocean",
            Objet::Essence(_) => "essence",
            Objet::Peuplement(_) => "peuplement",
            Objet::Construction(_) => "construction",
            Objet::Style(_) => "style",
            Objet::Marquage(_) => "marquage",
            Objet::GrandOuvrage(_) => "grand_ouvrage",
            Objet::Monument(_) => "monument",
            Objet::Mobilier(_) => "mobilier",
            Objet::Civils(_) => "civils",
            Objet::SurchargeMaree(_) => "surcharge_maree",
            Objet::Fleuve(_) => "fleuve",
            Objet::SurchargeBatiments(_) => "surcharge_batiments",
            Objet::Sante(_) => "sante",
            Objet::Emballages(_) => "emballages",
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
            Objet::Train(t) => t.verifier(erreurs),
            Objet::Bombe(b) => b.verifier(erreurs),
            Objet::Blindage(b) => b.verifier(erreurs),
            Objet::Ouvrage(o) => o.verifier(erreurs),
            Objet::Combustible(c) => c.verifier(erreurs),
            Objet::Feu(f) => f.verifier(erreurs),
            Objet::Batiments(b) => b.verifier(erreurs),
            Objet::Gravats(g) => g.verifier(erreurs),
            Objet::Crateres(c) => c.verifier(erreurs),
            Objet::Eaux(e) => e.verifier(erreurs),
            Objet::Epaves(e) => e.verifier(erreurs),
            Objet::Marche(m) => m.verifier(erreurs),
            Objet::Colons(c) => c.verifier(erreurs),
            Objet::Lieu(l) => l.verifier(erreurs),
            Objet::CategorieLieux(c) => c.verifier(erreurs),
            Objet::Recette(r) => r.verifier(erreurs),
            Objet::Metier(m) => m.verifier(erreurs),
            Objet::Ocean(o) => o.verifier(erreurs),
            Objet::Essence(e) => e.verifier(erreurs),
            Objet::Peuplement(p) => p.verifier(erreurs),
            Objet::Construction(c) => c.verifier(erreurs),
            Objet::Style(s) => s.verifier(erreurs),
            Objet::Marquage(m) => m.verifier(erreurs),
            Objet::GrandOuvrage(o) => o.verifier(erreurs),
            Objet::Monument(m) => m.verifier(erreurs),
            Objet::Mobilier(m) => m.verifier(erreurs),
            Objet::Civils(c) => c.verifier(erreurs),
            Objet::SurchargeMaree(s) => s.verifier(erreurs),
            Objet::Fleuve(f) => f.verifier(erreurs),
            Objet::SurchargeBatiments(b) => b.verifier("", erreurs),
            Objet::Sante(s) => s.parametres.verifier(erreurs),
            Objet::Emballages(e) => e.verifier(erreurs),
            Objet::Regiment(r) => r.verifier(erreurs),
            Objet::Plan(p) => p.verifier(erreurs),
            Objet::Formation(f) => f.verifier(erreurs),
        }
    }
}

/// Vérifie des seuils de surpression `[endommagé, détruit]` (psi) : dans [0,1 ; `max`], le
/// premier (`premier` : son nom) au plus le second.
fn verifier_seuils(seuils: [f64; 2], max: f64, premier: &str, erreurs: &mut Vec<String>) {
    for s in seuils {
        borne("seuils", s, 0.1, max, erreurs);
    }
    if seuils[0] > seuils[1] {
        erreurs.push(format!("seuils : le premier ({premier}) au plus le second (détruit)"));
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
            pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
                $( borne(stringify!($champ), self.$champ, $min, $max, erreurs); )*
            }
        }
    };
}
use parametres;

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
        /// Portée de la vue à découvert (m) ; le bâti coupe la ligne de vue.
        portee_vue: [0.0, 5000.0],
        /// Portée de la vue en ville (m), au plus celle à découvert ; entre les deux, selon la part de bâti de la tile.
        portee_vue_ville: [0.0, 5000.0],
        /// Part de bâti d'une tile à partir de laquelle elle compte comme ville (0,2 : un cinquième du sol).
        bati_ville: [0.01, 1.0],
        /// Distance de vue par nuit noire (m) ; son ouïe ne change pas.
        vue_nuit_noire: [1.0, 5000.0],
        /// Distance de vue la nuit sous la pleine lune (m), par temps clair ; au moins celle de la nuit noire.
        vue_pleine_lune: [1.0, 5000.0],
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
        /// Distance sous laquelle la fumée d'un incendie l'attire, par temps calme (m).
        rayon_fumee: [0.0, 20000.0],
        /// Vent (m/s) à partir duquel une fumée porte deux fois plus loin sous le vent, et plus du tout contre lui.
        vent_fumee: [0.1, 100.0],
        /// Part des zombies d'une tile inerte qui passent à la tile voisine, par minute, vers un bruit ou une fumée à leur portée.
        migration: [0.0, 1.0],
        /// Durée d'attirance par un bruit ou une fumée (s).
        duree_attirance: [0.05, 3600.0],
        /// Distance de contact, de morsure (m).
        rayon_contact: [0.1, 5.0],
        /// Délai de zombification d'un humain mordu (s).
        delai_zombification: [0.05, 3600.0],
        /// Durée pendant laquelle un zombie en feu avance encore, avant que le feu détruise sa tête (s).
        duree_brulure: [0.05, 3600.0],
        /// Surpression de crête (psi) qui le tue (G-05) : plus que celle d'une explosion nucléaire aérienne au sol.
        souffle_letal: [1.0, 1000.0],
        /// Chance, par seconde, qu'un zombie entré dans un bâtiment occupé y expose un humain (B-02).
        morsure_interieur: [0.0, 1.0],
        /// Points de barre de vie qu'il enlève par seconde à une construction qui l'arrête, en chasse.
        coups: [0.0, 10000.0],
        /// Zombies et corps sur 100 m² au pied d'un obstacle pour qu'il y monte, par mètre de hauteur au carré.
        entassement: [0.0, 10000.0],
        /// Facteur de vitesse sur l'obstacle qu'il escalade.
        escalade: [0.01, 1.0],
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
    /// Part qui en brûle chaque minute dans un dépôt en feu ; elle ne brûle pas par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub feu: f64,
    /// Famille de modèles 3D d'un stock posé au sol (D-05) : `palette-<famille>` et
    /// `tas-<famille>` dans `modeles/objets-projet.p24v` de beta1-assets, ou le nom d'un modèle de
    /// construction (conteneur) ; sans elle, rien n'est dessiné. De l'affichage, hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
}

impl Ressource {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("masse", self.masse, 0.0, 100000.0, erreurs);
        borne("volume", self.volume, 0.0, 100000.0, erreurs);
        borne("feu", self.feu, 0.0, 1.0, erreurs);
        verifier_modele(&self.modele, erreurs);
    }
}

fn un() -> u8 {
    1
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
    /// Réfugiés de l'outre-mer au départ (A-14), par territoire : les colons qu'un navire peut aller chercher.
    #[serde(default)]
    pub refugies: Vec<Refugies>,
    /// Bases avancées montrées sur la carte (C-02).
    #[serde(default)]
    pub fob: Vec<SitePose>,
    /// Poches de survivants (A-10), montrées sur la carte.
    #[serde(default)]
    pub poches: Vec<PochePosee>,
    /// Lieux qu'il ajoute à ceux de la carte (C-02), d'une catégorie de la chaîne ou d'un mod.
    #[serde(default)]
    pub lieux: Vec<LieuPose>,
    /// Ce qu'il change aux bâtiments (B-02) : ceux qu'il pose, ceux qu'il retire, les dégâts de départ.
    #[serde(default)]
    pub batiments: Batiments,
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
    /// Catégorie de lieux (`militaire`, `raffineries`, `hopitaux`… ou celle d'un mod), une fois par scénario et par
    /// `lieu`.
    pub categorie: String,
    /// Un seul type de lieu de cette catégorie (identifiant d'un objet `lieu`) ; absent : tous ses lieux, sauf ceux
    /// d'un type qui a ses propres stocks.
    #[serde(default)]
    pub lieu: Option<String>,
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
    /// Colons à bord (A-15), dans la limite de ceux que prend son type : ils débarquent par un port repris.
    #[serde(default)]
    pub colons: u16,
    /// Groupe naval : les navires qui portent le même naviguent ensemble, et un ordre se donne à tous ; le premier
    /// du fichier commande.
    #[serde(default)]
    pub groupe: Option<String>,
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
    /// Patrouille : les aéronefs qui portent la même reçoivent leurs ordres ensemble ; le premier du fichier commande.
    #[serde(default)]
    pub patrouille: Option<String>,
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
    /// Comment on l'instruit dans un camp d'entraînement (G-06) ; absente : pas en cours de partie.
    #[serde(default)]
    pub instruction: Option<Instruction>,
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
        if let Some(i) = &self.instruction {
            i.verifier(erreurs);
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
        for (k, g) in self.groupes.iter().enumerate() {
            if hors_zone(g.x, g.y) {
                erreurs.push(format!("groupes[{k}] : position hors de la zone"));
            }
            if g.membres.is_empty() {
                erreurs.push(format!("groupes[{k}] : aucun membre"));
            }
            borne(&format!("groupes[{k}].rayon_degage"), g.rayon_degage, 0.0, 1000.0, erreurs);
            borne(&format!("groupes[{k}].cap"), g.cap, 0.0, 360.0, erreurs);
        }
        for (k, f) in self.formations.iter().enumerate() {
            if hors_zone(f.x, f.y) {
                erreurs.push(format!("formations[{k}] : position hors de la zone"));
            }
            borne(&format!("formations[{k}].rayon_degage"), f.rayon_degage, 0.0, 1000.0, erreurs);
            borne(&format!("formations[{k}].cap"), f.cap, 0.0, 360.0, erreurs);
        }
        for (k, a) in self.aeronefs.iter().enumerate() {
            if hors_zone(a.x, a.y) {
                erreurs.push(format!("aeronefs[{k}] : position hors de la zone"));
            }
            borne(&format!("aeronefs[{k}].carburant"), a.carburant, 0.0, 1.0, erreurs);
            borne(&format!("aeronefs[{k}].cap"), a.cap, 0.0, 360.0, erreurs);
        }
        for (k, c) in self.constructions.iter().enumerate() {
            if hors_zone(c.x, c.y) {
                erreurs.push(format!("constructions[{k}] : position hors de la zone"));
            }
            borne(&format!("constructions[{k}].cap"), c.cap, 0.0, 360.0, erreurs);
        }
        for (k, d) in self.depots.iter().enumerate() {
            if hors_zone(d.x, d.y) {
                erreurs.push(format!("depots[{k}] : position hors de la zone"));
            }
            borne(&format!("depots[{k}].rayon"), d.rayon, 0.0, 5000.0, erreurs);
            verifier_stocks(&format!("depots[{k}]"), &d.stocks, erreurs);
        }
        for (k, x) in self.stocks_lieux.iter().enumerate() {
            if self.stocks_lieux[..k].iter().any(|y| y.categorie == x.categorie && y.lieu == x.lieu) {
                erreurs.push(format!("stocks_lieux[{k}] : catégorie « {} » deux fois", x.categorie));
            }
            borne(&format!("stocks_lieux[{k}].rayon"), x.rayon, 0.0, 5000.0, erreurs);
            verifier_stocks(&format!("stocks_lieux[{k}]"), &x.stocks, erreurs);
        }
        poches::verifier((&self.fob, &self.poches, &self.lieux), erreurs);
        self.batiments.verifier("batiments.", erreurs);
    }
}

/// Un point (m vers l'est, m vers le nord) est hors de la projection d'une zone.
fn hors_zone(x: f64, y: f64) -> bool {
    !(0.0..f64::from(beta1_common::geo::ZONE_STRIDE) * 1000.0).contains(&x) || !(-2.0e7..=2.0e7).contains(&y)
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
    /// Part de sa vitesse qui lui reste sous une forte pluie hors des chaussées revêtues.
    #[schemars(range(min = 0.05, max = 1.0))]
    pub pluie_hors_route: f64,
    /// Part de sa vitesse qui lui reste sur une chaussée revêtue sous une forte neige ou le verglas.
    #[schemars(range(min = 0.05, max = 1.0))]
    pub neige_sur_route: f64,
    /// Pneus ou chenilles qu'il faut pour réparer un de ses véhicules de fond en comble, en plus des pièces de son
    /// blindage : quantité par ressource (identifiant d'un objet `ressource`).
    #[serde(default)]
    pub roulement: std::collections::BTreeMap<String, f64>,
    /// Son de leur moteur en marche ; sans lui, un moteur quelconque. De l'affichage, hors du hash d'état.
    #[serde(default)]
    pub son: Option<String>,
}

impl Itineraire {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        self.gabarit.verifier(erreurs);
        self.vitesses.verifier(erreurs);
        borne("pluie_hors_route", self.pluie_hors_route, 0.05, 1.0, erreurs);
        borne("neige_sur_route", self.neige_sur_route, 0.05, 1.0, erreurs);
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
    /// Places où l'on voit son équipage et ses passagers, s'il est ouvert : `[[unite.sieges]]`. De l'affichage.
    #[serde(default)]
    pub sieges: Vec<Siege>,
    /// Signe d'un fantassin sur la carte ; sans lui, l'infanterie. De l'affichage.
    #[serde(default)]
    pub signe: Option<SigneUnite>,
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
    /// Civil (A-18), un fantassin : un colon mobilisé, ouvrier ou milicien. Il mange les vivres de l'objet
    /// `colons`, pas des rations ; une formation toute de civils se lève parmi les colons.
    #[serde(default)]
    pub civil: bool,
    /// Poste à l'arrière d'un amputé de ce type, pertinent pour son métier (identifiant d'un
    /// objet `unite`, un fantassin) ; sans poste, l'amputé devient blessé de guerre (A-18).
    #[serde(default)]
    pub reaffectation: Option<String>,
    /// Infirmier de combat (A-18), un fantassin : il soigne les blessés légers à portée avec sa
    /// trousse (le matériel médical de son inventaire) et stabilise les blessés graves
    /// (paramètres dans l'objet `sante`).
    #[serde(default)]
    pub infirmier: bool,
    /// Appareil respiratoire (pompier, A-06), un fantassin : la fumée d'un incendie ne l'intoxique pas.
    #[serde(default)]
    pub respirateur: bool,
    /// JTAC : distance (m) sous laquelle il guide une frappe (bombe, obus, roquette) sur son
    /// point visé, qui a alors la précision de sa bombe ; 0 (par défaut) : il ne guide pas.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub guidage: f64,
    /// Officier, ou chef d'un échelon au-dessus du groupe : distance (m) à laquelle sa présence fait, sur tout soldat
    /// au sol, ce que le chef de son groupe fait sur les siens (moral, précision) ; 0 (par défaut) : il n'en est pas un.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 500.0))]
    pub commandement: f64,
    /// Rayon (m) de ses drones de reconnaissance : les tiles à cette distance s'activent ;
    /// 0 (par défaut) : sans drones. Ceux d'un soldat marchent sur ses piles (`[unite.inventaire]`).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub reconnaissance: f64,
    /// Expérience au départ, dans [0, 1] (A-18) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub experience: f64,
    /// Inventaire individuel d'un fantassin (D-05) : `[unite.inventaire]` ; absent : il ne porte
    /// que les munitions de ses armes.
    #[serde(default)]
    pub inventaire: Option<Inventaire>,
    /// Vision ou optique de nuit : il voit la nuit comme le jour. Armé, il a l'une ou l'autre :
    /// elle, ou `vue_de_nuit`. Un soldat a les deux : la sienne marche sur ses piles
    /// (`[unite.inventaire]`), et `vue_de_nuit` lui reste sans elles.
    #[serde(default)]
    pub vision_nocturne: bool,
    /// Vue la nuit sans optique : `[unite.vue_de_nuit]`.
    #[serde(default)]
    pub vue_de_nuit: Option<VueDeNuit>,
    /// Seuils du réflexe d'abri (D-02) d'un groupe à pied qu'elle commande, ou du réflexe de repli d'un véhicule ouvert :
    /// `[unite.abri]`.
    #[serde(default)]
    pub abri: Option<Abri>,
    /// Réflexe de ravitaillement (D-02) : distance (m) où, à court et au calme, elle va seule se refaire à un dépôt, puis
    /// revient à sa place ; 400 par défaut, 0 : jamais.
    #[serde(default = "ravitaillement")]
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub ravitaillement: f64,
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
    /// Eau d'une lance à incendie (tir direct seulement) : elle vise les flammes et jamais un
    /// zombie ; toutes les munitions de l'arme en sont, ou aucune.
    #[serde(default)]
    pub extinction: Option<Extinction>,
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
    /// Ces coups sont pour le tireur que ce soldat seconde (pourvoyeur, D-02) : il ne tire pas avec
    /// cette arme, servie à deux.
    #[serde(default)]
    pub a_passer: bool,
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
            if a.a_passer && self.vehicule.is_some() {
                erreurs.push(format!("arme « {} », a_passer : seulement un fantassin", a.arme));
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
        sieges::verifier(&self.sieges, self.vehicule.as_ref().map_or(0, |v| usize::from(v.places)), erreurs);
        borne("guidage", self.guidage, 0.0, 20000.0, erreurs);
        borne("commandement", self.commandement, 0.0, f64::from(beta1_common::catalogue::COMMANDEMENT_MAX), erreurs);
        if self.commandement > 0.0 && self.vehicule.is_some() {
            erreurs.push("commandement : seulement un fantassin".to_owned());
        }
        borne("reconnaissance", self.reconnaissance, 0.0, 5000.0, erreurs);
        borne("experience", self.experience, 0.0, 1.0, erreurs);
        borne(
            "ravitaillement",
            self.ravitaillement,
            0.0,
            f64::from(beta1_common::catalogue::RAVITAILLEMENT_MAX),
            erreurs,
        );
        let piles = self.inventaire.map_or(0.0, |i| i.piles);
        // Un soldat voit, sans piles, comme qui n'a pas d'optique.
        let sans_piles = self.vision_nocturne && self.vehicule.is_none();
        let drones = self.reconnaissance > 0.0 && self.vehicule.is_none();
        vue::verifier_piles(sans_piles || drones, piles, erreurs);
        vue::verifier(!self.armes.is_empty(), self.vision_nocturne && !sans_piles, self.vue_de_nuit, erreurs);
        if let Some(a) = &self.abri {
            a.verifier(erreurs);
        }
        if self.civil && self.vehicule.is_some() {
            erreurs.push("civil : seulement un fantassin".to_owned());
        }
        if self.respirateur && self.vehicule.is_some() {
            erreurs.push("respirateur : seulement un fantassin".to_owned());
        }
        if self.infirmier && self.vehicule.is_some() {
            erreurs.push("infirmier : seulement un fantassin".to_owned());
        }
        if let Some(i) = &self.inventaire {
            i.verifier(erreurs);
            if self.vehicule.is_some() {
                erreurs.push("inventaire : seulement un fantassin".to_owned());
            }
        }
    }
}

pub(super) fn verifier_modele(modele: &Option<String>, erreurs: &mut Vec<String>) {
    if let Some(m) = modele
        && !beta1_common::asset::modele_valide(m)
    {
        erreurs
            .push(format!("modele « {m} » invalide (minuscules ASCII, chiffres et tirets ; `mod:nom` hors de base)"));
    }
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
    /// Temps qu'il met à prendre ou à poser un conteneur plein (s), au bras hydraulique ou à la
    /// grue ; 0 (par défaut) : il n'en porte pas.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 3600.0))]
    pub levage: f64,
}

impl Fret {
    fn verifier(&self, prefixe: &str, erreurs: &mut Vec<String>) {
        borne(&format!("{prefixe}.charge_utile"), self.charge_utile, 1.0, 1.0e6, erreurs);
        borne(&format!("{prefixe}.volume"), self.volume, 0.0, 10000.0, erreurs);
        borne(&format!("{prefixe}.citerne"), self.citerne, 0.0, 1.0e6, erreurs);
        borne(&format!("{prefixe}.debit"), self.debit, 0.01, 1000.0, erreurs);
        borne(&format!("{prefixe}.levage"), self.levage, 0.0, 3600.0, erreurs);
    }

    /// Fret compilé : kg, L, L, kg/s et s.
    pub fn compiler(&self) -> beta1_common::catalogue::Fret {
        beta1_common::catalogue::Fret {
            masse: self.charge_utile as f32,
            volume: (self.volume * 1000.0) as f32,
            citerne: self.citerne as f32,
            debit: (self.debit * 1000.0 / 60.0) as f32,
            levage: self.levage as f32,
        }
    }
}

fn ecart_vehicules() -> f64 {
    12.0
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
    /// Longueur (m) : posé, l'aéronef occupe sa longueur et son envergure au sol.
    #[schemars(range(min = 0.5, max = 100.0))]
    pub longueur: f64,
    /// Envergure, ou diamètre du rotor (m).
    #[schemars(range(min = 0.5, max = 100.0))]
    pub envergure: f64,
    /// Passagers au plus (l'équipage n'en fait pas partie).
    pub places: u16,
    /// Carburant (identifiant d'un objet `ressource`).
    pub carburant: String,
    /// Carburant de secours, dont il fait le plein là où le sien manque (identifiant d'un objet `ressource`) ; absent :
    /// aucun.
    #[serde(default)]
    pub secours: Option<String>,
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
    /// Ses sons. De l'affichage, hors du hash d'état.
    #[serde(default)]
    pub sons: SonsAeronef,
    /// Personne à bord : la carte le montre en drone, et il n'a qu'un petit moteur. De l'affichage.
    #[serde(default)]
    pub drone: bool,
    /// Avion : il décolle et atterrit sur une piste, et ne tient pas en l'air sur place.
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
    /// Écopage d'un avion bombardier d'eau ; il lui faut un chargement d'eau.
    #[serde(default)]
    pub ecopage: Option<Ecopage>,
    /// Soute à véhicules d'un avion de transport ; absente : ni véhicule, ni engin à bord.
    #[serde(default)]
    pub soute: Option<SouteVehicules>,
    /// Saut de ses passagers en parachute (ordre Larguer) ; absent : ils ne sautent pas.
    #[serde(default)]
    pub saut: Option<Saut>,
    /// Sièges éjectables d'un avion ; absent : personne n'en réchappe s'il s'écrase.
    #[serde(default)]
    pub ejection: Option<Ejection>,
    /// Entretien ; absent : il s'en passe.
    #[serde(default)]
    pub entretien: Option<Entretien>,
    /// Sa cellule (`[aeronef.cellule]`) : ce que le souffle des explosions lui fait (G-05), et ce que coûte sa réparation.
    pub cellule: Cellule,
    /// Treuil d'un hélicoptère ; absent : on n'y monte et on n'en descend que posé.
    #[serde(default)]
    pub treuil: Option<Treuil>,
    /// Élingue d'un hélicoptère ; absente : il n'emporte pas de véhicule suspendu.
    #[serde(default)]
    pub elingue: Option<Elingue>,
    /// Héliportage depuis un navire à pont d'envol (ordre Transborder) ; absent : il n'en fait pas.
    #[serde(default)]
    pub heliportage: Option<Heliportage>,
    /// Il ravitaille en vol ceux qui ont une `perche` ; absent : non.
    #[serde(default)]
    pub ravitailleur: Option<RavitailleurEnVol>,
    /// Perche de ravitaillement : il prend du carburant en vol à un avion ravitailleur ; non par défaut.
    #[serde(default)]
    pub perche: bool,
    /// Drone léger sans piste ni place à bord, lancé par catapulte et récupéré sous parachute : il monte en avançant, et
    /// redescend sous sa voile ; non par défaut : il décolle et se pose à la verticale.
    #[serde(default)]
    pub catapulte: bool,
    /// Portée (m) de sa désignation laser, en vol (drone MALE, nacelle, viseur) : une frappe sur un point à cette
    /// distance a la précision de sa bombe, comme guidée par un JTAC ; 0 (par défaut) : il ne guide pas.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub guidage: f64,
    /// Plafond (m) qu'il lui faut pour voir le sol (A-11) : sous des nuages plus bas, il ne désigne, n'observe, ne
    /// largue ni ne tire plus rien sur ordre, sauf une arme `tous_temps` ; 0 (par défaut) : les nuages ne le gênent pas.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 3000.0))]
    pub plafond: f64,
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
    /// Ses tireurs ont une optique de nuit ; armé, il a l'une ou l'autre : elle, ou `vue_de_nuit`.
    #[serde(default)]
    pub vision_nocturne: bool,
    /// Vue de ses tireurs la nuit, sans optique : `[aeronef.vue_de_nuit]`.
    #[serde(default)]
    pub vue_de_nuit: Option<VueDeNuit>,
}

/// Une arme de bord d'un aéronef ou d'un navire : mitrailleuse de sabord, canon.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ArmeDeBord {
    /// Arme (identifiant d'un objet `arme`), ni en tourelle ni à tir indirect.
    pub arme: String,
    /// Coups portés au départ : un nombre, ou une liste par munition de l'arme.
    pub dotation: DotationArme,
    /// Milieu de son secteur de tir (degrés depuis le nez ou l'étrave, sens horaire) : 90 à droite, 270 à
    /// gauche.
    #[schemars(range(min = 0.0, max = 360.0))]
    pub axe: f64,
    /// Ouverture de son secteur de tir (degrés).
    #[schemars(range(min = 1.0, max = 360.0))]
    pub ouverture: f64,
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
    /// Portée du bruit au décollage et à l'atterrissage (m) ; par défaut, celle du vol.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 50000.0))]
    pub portee_bruit: Option<f64>,
    /// Gabarit : les emplacements où il stationne, du même gabarit ou d'un plus grand (B-07).
    pub gabarit: GabaritAvion,
    /// Embarqué : il se pose aussi sur le pont d'un porte-avions, d'où il est catapulté ; non
    /// par défaut.
    #[serde(default)]
    pub embarque: bool,
    /// Il se pose aussi sur une piste sommaire, que bâtit le génie (B-07) ; non par défaut : en dur seulement.
    #[serde(default)]
    pub sommaire: bool,
}

impl VoilureFixe {
    /// Voilure compilée : m/s, m, radians par seconde. `en_vol` : portée du bruit en vol (m).
    pub fn compiler(&self, en_vol: f64) -> beta1_common::catalogue::VoilureFixe {
        beta1_common::catalogue::VoilureFixe {
            vitesse_min: (self.vitesse_min / 3.6) as f32,
            roulage: self.roulage as f32,
            virage: self.virage.to_radians() as f32,
            vitesse_roulage: (self.vitesse_roulage / 3.6) as f32,
            portee_bruit: self.portee_bruit.unwrap_or(en_vol) as f32,
            gabarit: super::gabarit(self.gabarit),
            embarque: self.embarque,
            sommaire: self.sommaire,
        }
    }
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

/// Contrôle des armes de bord : leur nombre, leurs secteurs.
fn armes_de_bord(armes: &[ArmeDeBord], erreurs: &mut Vec<String>) {
    if armes.len() > beta1_common::catalogue::MAX_ARMES_UNITE {
        erreurs.push(format!("{} armes : 4 au plus", armes.len()));
    }
    for (k, a) in armes.iter().enumerate() {
        borne(&format!("armes[{k}].axe"), a.axe, 0.0, 360.0, erreurs);
        borne(&format!("armes[{k}].ouverture"), a.ouverture, 1.0, 360.0, erreurs);
    }
}

impl Aeronef {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        verifier_modele(&self.modele, erreurs);
        borne("vitesse", self.vitesse, 1.0, 3000.0, erreurs);
        borne("guidage", self.guidage, 0.0, 20000.0, erreurs);
        borne("plafond", self.plafond, 0.0, 3000.0, erreurs);
        borne("reconnaissance", self.reconnaissance, 0.0, 5000.0, erreurs);
        borne("vitesse_verticale", self.vitesse_verticale, 0.1, 100.0, erreurs);
        borne("hauteur_croisiere", self.hauteur_croisiere, 1.0, 15000.0, erreurs);
        borne("longueur", self.longueur, 0.5, 100.0, erreurs);
        borne("envergure", self.envergure, 0.5, 100.0, erreurs);
        vue::verifier(!self.armes.is_empty(), self.vision_nocturne, self.vue_de_nuit, erreurs);
        if self.catapulte && (self.voilure_fixe.is_some() || self.places > 0) {
            erreurs.push("catapulte : ni piste (voilure_fixe), ni place à bord".to_owned());
        }
        if let Some(l) = &self.largage {
            borne("largage.charge", l.charge, 1.0, 100000.0, erreurs);
            borne("largage.hauteur", l.hauteur, 50.0, 5000.0, erreurs);
            borne("largage.descente", l.descente, 1.0, 30.0, erreurs);
            borne("largage.intervalle", l.intervalle, 5.0, 1000.0, erreurs);
            if self.fret.is_none() {
                erreurs.push("largage sans fret".to_owned());
            }
        }
        if let Some(e) = &self.ecopage {
            e.verifier(erreurs);
        }
        transport::verifier(self, erreurs);
        if let Some(f) = &self.voilure_fixe {
            borne("voilure_fixe.vitesse_min", f.vitesse_min, 50.0, 1000.0, erreurs);
            borne("voilure_fixe.roulage", f.roulage, 10.0, 5000.0, erreurs);
            borne("voilure_fixe.virage", f.virage, 0.5, 60.0, erreurs);
            borne("voilure_fixe.vitesse_roulage", f.vitesse_roulage, 5.0, 200.0, erreurs);
            borne("voilure_fixe.portee_bruit", f.portee_bruit.unwrap_or(0.0), 0.0, 50000.0, erreurs);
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
        armes_de_bord(&self.armes, erreurs);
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
    /// Arme servie à deux (`[arme.servie]`) : ce que perd son tireur, un soldat, sans second à côté
    /// de lui. Absente : il s'en sert aussi bien seul.
    #[serde(default)]
    pub servie: Option<ArmeServie>,
    /// Longueur de tuyaux d'une lance à incendie (m) : elle prend son eau à un engin arrêté à cette distance au plus, et
    /// sa dotation est ce que tiennent les tuyaux ; 0 (par défaut) : la dotation est sa citerne.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 500.0))]
    pub tuyaux: f64,
    /// Modèle 3D de l'arme seule, que montre l'encyclopédie (nom dans `modeles/vehicules/` de
    /// beta1-assets) ; sans lui, ce qui la porte. De l'affichage, hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
    /// Ses sons. De l'affichage, hors du hash d'état.
    #[serde(default)]
    pub sons: SonsArme,
}

fn un_u16() -> u16 {
    1
}

fn ravitaillement() -> f64 {
    400.0
}

fn seuil_alerte() -> f64 {
    0.25
}

impl Arme {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        verifier_modele(&self.modele, erreurs);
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
        borne("tuyaux", self.tuyaux, 0.0, f64::from(beta1_common::catalogue::TUYAUX_MAX), erreurs);
        if self.tuyaux > 0.0 && self.munitions.iter().any(|m| m.extinction.is_none()) {
            erreurs.push("tuyaux : seulement pour une lance à incendie".to_owned());
        }
        if let Some(s) = &self.servie {
            s.verifier(erreurs);
            if self.tourelle || self.indirect.is_some() {
                erreurs.push("servie : ni en tourelle, ni à tir indirect (leur équipage les sert)".to_owned());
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
            if let Some(e) = &m.extinction {
                e.verifier(&format!("munitions[{k}].extinction"), erreurs);
                if m.incendiaire || m.rayon_effet > 0.0 || self.indirect.is_some() {
                    erreurs.push(format!("munitions[{k}].extinction : ni incendiaire, ni explosive, au tir direct"));
                }
            }
            if m.extinction.is_some() != self.munitions[0].extinction.is_some() {
                erreurs.push("extinction : toutes les munitions d'une lance en ont une, ou aucune".to_owned());
            }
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
