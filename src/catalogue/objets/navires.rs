//! Navires du catalogue (UNITS.md, naval) : gabarit, emport, pont d'envol, moteurs, canon et armes de bord, ravitaillement à la mer.

use beta1_common::catalogue::Cargaison;
use schemars::JsonSchema;
use serde::Deserialize;

use super::sieges::{self, Siege};
use super::vehicules::ReparationVehicule;
use super::{ArmeDeBord, armes_de_bord, borne, seuil_alerte, verifier_seuils};

/// Navire, version minimale (UNITS.md, naval) : il navigue là où la mer dépasse son tirant
/// d'eau (G-02), porte des unités et des embarcations, reçoit des hélicoptères sur son pont,
/// brûle du carburant, tire sur la côte au canon et avec ses armes de bord ; ni missiles, ni torpilles. Valeurs
/// publiques approchées, à vérifier (D-06).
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
    /// Colons qu'il peut transporter, sur ces places (A-15) ; 0 (par défaut) : il n'en prend pas.
    #[serde(default)]
    pub colons: u16,
    /// Véhicules terrestres à bord au plus.
    #[serde(default)]
    pub vehicules: u16,
    /// Embarcations à bord au plus (radier), mises à l'eau par l'ordre Débarquer.
    #[serde(default)]
    pub embarcations: u16,
    /// Lits de son hôpital de bord : il opère les blessés graves à son bord, avec ses propres stocks (A-18).
    #[serde(default)]
    pub lits: u16,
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
    /// Stocks qu'il porte au plus dans ses cales (kg) : d'un port à l'autre (D-03) ou, pour un engin de
    /// débarquement, d'un navire à la grève. Absent : aucun.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 100000000.0))]
    pub charge: f64,
    /// Ce que prennent ces cales : tout (par défaut), des liquides en vrac, ou tout sauf eux.
    #[serde(default)]
    pub cargaison: CargaisonNavire,
    /// Hauteur des vagues (m) au-delà de laquelle un engin de débarquement ne s'échoue plus, et rien n'apponte plus sur ce
    /// navire (A-11) ; 0 (par défaut) : la mer ne le gêne pas.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 20.0))]
    pub mer: f64,
    /// Pont d'envol : des hélicoptères s'y posent et s'y ravitaillent.
    #[serde(default)]
    pub pont: Option<PontEnvol>,
    /// Moteurs à carburant. Absents : propulsion nucléaire, il navigue sans compter.
    #[serde(default)]
    pub propulsion: Option<Propulsion>,
    /// Canon, pour l'appui-feu : il tire des missions de feu, comme l'artillerie (D-02).
    #[serde(default)]
    pub canon: Option<CanonNaval>,
    /// Armes de bord (`[[navire.armes]]`, 4 au plus) : elles tirent seules, à flot comme à quai, chacune dans son
    /// secteur ; leurs servants ont une optique de nuit. La même peut y être deux fois, une par bord.
    #[serde(default)]
    pub armes: Vec<ArmeDeBord>,
    /// Hauteur de leurs affûts au-dessus de l'eau (m), s'il en a.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 60.0))]
    pub hauteur_tir: f64,
    /// Ravitailleur : il refait à la mer les pleins des navires proches, de ce qu'il a dans ses cales.
    #[serde(default)]
    pub ravitailleur: Option<Ravitailleur>,
    /// Sa coque (`[navire.coque]`) : ce que le souffle des explosions lui fait (G-05), et ce que coûte sa réparation.
    pub coque: Coque,
    /// Modèle 3D (nom dans les modèles des véhicules de beta1-assets) : de l'affichage,
    /// hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
    /// Places où l'on voit son équipage et ses passagers, s'il est ouvert : `[[navire.sieges]]`. De l'affichage.
    #[serde(default)]
    pub sieges: Vec<Siege>,
}

/// Coque d'un navire : sa barre de vie. Ordres de grandeur de Glasstone et Dolan (1977, chapitre V : navires), à vérifier.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Coque {
    /// Surpressions de crête (psi) qui l'avarient, puis le mettent hors de combat, croissantes.
    pub seuils: [f64; 2],
    /// Part de sa vitesse qui lui reste une fois avarié ; 0,5 par défaut.
    #[serde(default = "demi_allure")]
    #[schemars(range(min = 0.05, max = 1.0))]
    pub allure: f64,
    /// Sa réparation, à quai d'un port tenu, d'une barre de vie vide à pleine.
    pub reparation: ReparationVehicule,
}

fn demi_allure() -> f64 {
    0.5
}

/// Ce que prennent les cales d'un navire.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CargaisonNavire {
    /// Tout.
    #[default]
    Mixte,
    /// Des liquides en vrac : un pétrolier.
    Liquide,
    /// Tout sauf des liquides en vrac : un vraquier, un porte-conteneurs.
    Seche,
}

impl CargaisonNavire {
    /// Compilée.
    pub fn compiler(self) -> Cargaison {
        match self {
            CargaisonNavire::Mixte => Cargaison::Mixte,
            CargaisonNavire::Liquide => Cargaison::Liquide,
            CargaisonNavire::Seche => Cargaison::Seche,
        }
    }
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

/// Moteurs d'un navire (F-76) : il s'arrête à sec, et n'entreprend pas une traversée qu'il ne peut pas finir.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Propulsion {
    /// Carburant (identifiant d'un objet `ressource`).
    pub carburant: String,
    /// Réservoir (L).
    #[schemars(range(min = 1.0, max = 100000000.0))]
    pub reservoir: f64,
    /// Consommation à sa vitesse (L/km).
    #[schemars(range(min = 0.01, max = 10000.0))]
    pub consommation: f64,
    /// Seuil de l'alerte « carburant bas » (D-04), part du réservoir ; 0,25 par défaut.
    #[serde(default = "seuil_alerte")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub seuil_alerte: f64,
}

/// Canon d'un navire.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CanonNaval {
    /// Arme à tir indirect (identifiant d'un objet `arme`), dont la première munition est un obus.
    pub arme: String,
    /// Obus à bord.
    #[schemars(range(min = 1, max = 10000))]
    pub dotation: u16,
}

/// Postes de ravitaillement à la mer.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Ravitailleur {
    /// Il ravitaille les navires à moins de cette distance (m).
    #[schemars(range(min = 50.0, max = 10000.0))]
    pub portee: f64,
    /// Débit, partagé entre eux (t/h).
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub debit: f64,
}

impl Navire {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("vitesse", self.vitesse, 1.0, 100.0, erreurs);
        borne("virage", self.virage, 0.1, 30.0, erreurs);
        borne("tirant_eau", self.tirant_eau, 0.0, 20.0, erreurs);
        borne("longueur", self.longueur, 1.0, 400.0, erreurs);
        borne("largeur", self.largeur, 1.0, 80.0, erreurs);
        borne("portee_bruit", self.portee_bruit, 0.0, 50000.0, erreurs);
        borne("chargement", self.chargement, 0.0, 7200.0, erreurs);
        borne("charge", self.charge, 0.0, 100_000_000.0, erreurs);
        borne("mer", self.mer, 0.0, 20.0, erreurs);
        armes_de_bord(&self.armes, erreurs);
        sieges::verifier(&self.sieges, usize::from(self.passagers), erreurs);
        if self.colons > self.passagers {
            erreurs.push(format!("colons = {} : plus que ses places à pied ({})", self.colons, self.passagers));
        }
        borne("hauteur_tir", self.hauteur_tir, 0.0, 60.0, erreurs);
        if self.armes.is_empty() != (self.hauteur_tir == 0.0) {
            erreurs.push("hauteur_tir : celle des affûts des armes de bord, ni plus ni moins".into());
        }
        if self.mer > 0.0 && !self.embarcation && self.pont.is_none() {
            erreurs.push("mer : pour un engin de débarquement (embarcation = true) ou un pont d'envol".into());
        }
        if !self.embarcation && self.chargement > 0.0 {
            erreurs.push("chargement : pour un engin de débarquement seulement (embarcation = true)".into());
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
        if let Some(p) = &self.propulsion {
            borne("propulsion.reservoir", p.reservoir, 1.0, 100_000_000.0, erreurs);
            borne("propulsion.consommation", p.consommation, 0.01, 10_000.0, erreurs);
            borne("propulsion.seuil_alerte", p.seuil_alerte, 0.0, 1.0, erreurs);
        }
        if let Some(c) = &self.canon {
            borne("canon.dotation", f64::from(c.dotation), 1.0, 10_000.0, erreurs);
        }
        if let Some(r) = &self.ravitailleur {
            borne("ravitailleur.portee", r.portee, 50.0, 10_000.0, erreurs);
            borne("ravitailleur.debit", r.debit, 1.0, 10_000.0, erreurs);
            if self.charge <= 0.0 {
                erreurs.push("ravitailleur : il lui faut des cales (charge)".into());
            }
        }
        verifier_seuils(self.coque.seuils, 1000.0, "avarié", erreurs);
        borne("coque.allure", self.coque.allure, 0.05, 1.0, erreurs);
        self.coque.reparation.verifier("coque.reparation", erreurs);
    }
}
