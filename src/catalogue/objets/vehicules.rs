//! Véhicules terrestres du catalogue : leur motorisation, et leur catégorie de blindage, ce que
//! le souffle d'une explosion leur fait (G-05) et ce que coûte leur réparation.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{
    Depannage, IdItineraire, IdRessource, Motorisation, Ouvert, Plateau, Reparation, Travaux,
};

use super::{Fret, borne, ecart_vehicules, seuil_alerte};

/// Catégorie de blindage d'un véhicule (G-05) : non blindé, blindé léger, blindé lourd. Ordres de
/// grandeur de Glasstone et Dolan (1977, chapitre V), à vérifier ; à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Blindage {
    /// Surpressions de crête (psi) qui l'immobilisent (la moitié de sa barre de vie), puis le
    /// détruisent.
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub seuils: [f64; 2],
    /// Sa réparation en atelier de maintenance, d'une barre de vie vide à pleine.
    pub reparation: ReparationVehicule,
}

/// Réparation d'un véhicule en atelier (SYSTEMES, véhicules), d'un navire au port, d'un aéronef dans une base : une avarie
/// partielle en coûte sa part. Hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReparationVehicule {
    /// Pièces et liquides pris au dépôt : quantité par ressource (identifiant d'un objet `ressource`).
    #[serde(default)]
    pub cout: BTreeMap<String, f64>,
    /// Durée (min).
    #[schemars(range(min = 0.1, max = 10080.0))]
    pub duree: f64,
}

/// Le plateau d'un porte-char (SYSTEMES, véhicules) : il porte le véhicule au lieu de le tirer.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlateauVehicule {
    /// Classe d'itinéraire du porte-char, un véhicule dessus (identifiant d'un objet `itineraire`).
    pub itineraire: String,
    /// Milieu du plateau, en arrière du centre du porte-char (m).
    #[schemars(range(min = 0.0, max = 20.0))]
    pub recul: f64,
    /// Hauteur du plancher au-dessus du sol (m).
    #[schemars(range(min = 0.0, max = 3.0))]
    pub hauteur: f64,
}

/// Ce qu'un dépanneur a de plus qu'un autre véhicule (SYSTEMES, véhicules).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DepannageVehicule {
    /// Classes des véhicules qu'il remorque (identifiants d'objets `itineraire`).
    pub classes: Vec<String>,
    /// Vitesse au plus, un véhicule derrière lui (km/h).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub vitesse: f64,
    /// Temps qu'il met à atteler (s) ; un porte-char, à baisser ses rampes.
    #[schemars(range(min = 0.0, max = 3600.0))]
    pub attelage: f64,
    /// Porte-char : son plateau, où il prend aussi un véhicule en état de rouler ; absent : il remorque.
    #[serde(default)]
    pub plateau: Option<PlateauVehicule>,
}

impl DepannageVehicule {
    /// Dépannage compilé, ses `classes` et celle de son plateau en charge déjà résolues en indices : m/s et secondes.
    pub fn compiler(&self, mut classes: Vec<IdItineraire>, charge: Option<IdItineraire>) -> Depannage {
        classes.sort_unstable();
        let plateau = self.plateau.as_ref().zip(charge).map(|(p, charge)| Plateau {
            charge,
            recul: p.recul as f32,
            hauteur: p.hauteur as f32,
        });
        Depannage { classes, vitesse: (self.vitesse / 3.6) as f32, attelage: self.attelage as f32, plateau }
    }

    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("vehicule.depannage.vitesse", self.vitesse, 1.0, 100.0, erreurs);
        borne("vehicule.depannage.attelage", self.attelage, 0.0, 3600.0, erreurs);
        if let Some(p) = &self.plateau {
            borne("vehicule.depannage.plateau.recul", p.recul, 0.0, 20.0, erreurs);
            borne("vehicule.depannage.plateau.hauteur", p.hauteur, 0.0, 3.0, erreurs);
        }
        if self.classes.is_empty() {
            erreurs.push("vehicule.depannage.classes vide : au moins une classe d'itinéraire".to_owned());
        }
        for (k, c) in self.classes.iter().enumerate() {
            if self.classes[..k].contains(c) {
                erreurs.push(format!("vehicule.depannage.classes : « {c} » deux fois"));
            }
        }
    }
}

/// Ce qu'un engin du génie a de plus qu'un autre véhicule (CONSTRUCTIONS.md) : il bâtit les constructions dont il
/// est un des `batisseurs`.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TravauxVehicule {
    /// Bâtisseurs qu'il vaut sur un chantier.
    #[schemars(range(min = 1, max = 1000))]
    pub bras: u16,
    /// Consommation au travail, à l'arrêt (L/h).
    #[schemars(range(min = 0.0, max = 10000.0))]
    pub consommation: f64,
}

impl TravauxVehicule {
    /// Travaux compilés : litres par seconde.
    fn compiler(&self) -> Travaux {
        Travaux { bras: self.bras, consommation: (self.consommation / 3600.0) as f32 }
    }

    fn verifier(&self, erreurs: &mut Vec<String>) {
        if !(1..=1000).contains(&self.bras) {
            erreurs.push(format!("vehicule.travaux.bras = {} : de 1 à 1000", self.bras));
        }
        borne("vehicule.travaux.consommation", self.consommation, 0.0, 10000.0, erreurs);
    }
}

impl Blindage {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        super::verifier_seuils(self.seuils, 1000.0, "immobilisé", erreurs);
        self.reparation.verifier("reparation", erreurs);
    }
}

impl ReparationVehicule {
    /// `champ` : où elle est écrite.
    pub(super) fn verifier(&self, champ: &str, erreurs: &mut Vec<String>) {
        borne(&format!("{champ}.duree"), self.duree, 0.1, 10080.0, erreurs);
        for (r, &q) in &self.cout {
            if !(q > 0.0 && q.is_finite()) {
                erreurs.push(format!("{champ}.cout « {r} » = {q} : plus de 0"));
            }
        }
    }
}

fn gue() -> f64 {
    1.0
}

/// Un véhicule qui n'abrite pas ses occupants des morsures (SYSTEMES.md).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VehiculeOuvert {
    /// Son équipage, implicite, mordu après ses passagers ; 0 pour un véhicule qu'un passager conduit, et pour lui seul.
    pub equipage: u8,
}

/// Motorisation d'un véhicule terrestre. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Vehicule {
    /// Passagers au plus (l'équipage n'en fait pas partie).
    pub places: u16,
    /// Sans équipage : un de ses passagers le conduit, et sans passager apte il ne roule pas ; un véhicule civil trouvé.
    #[serde(default)]
    pub conducteur: bool,
    /// Véhicule sanitaire (A-18) : son équipage panse et stabilise les blessés qu'il emporte, avec le matériel du
    /// bord ; un véhicule sans équipage demande un infirmier parmi ses passagers.
    #[serde(default)]
    pub soins: bool,
    /// Ouvert : à l'arrêt, un zombie au contact mord ses occupants ; absent : fermé, il les abrite.
    #[serde(default)]
    pub ouvert: Option<VehiculeOuvert>,
    /// Passagers qui peuvent tirer de leur arme sans descendre (trappes, benne), au plus `places` ; 0 par défaut.
    #[serde(default)]
    pub tireurs: u16,
    /// Catégorie de blindage (identifiant d'un objet `blindage`) : ce que le souffle lui fait.
    pub blindage: String,
    /// Carburant (identifiant d'un objet `ressource`).
    pub carburant: String,
    /// Carburant de secours, dont il fait le plein là où le sien manque (identifiant d'un objet `ressource`) ; absent :
    /// aucun.
    #[serde(default)]
    pub secours: Option<String>,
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
    /// Masse en ordre de combat (kg) : ce qu'il pèse dans la soute d'un avion.
    #[schemars(range(min = 1.0, max = 200000.0))]
    pub masse: f64,
    /// Vitesse de rotation de la tourelle (°/s) ; 0 (par défaut) : pas de tourelle.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub vitesse_tourelle: f64,
    /// Seuil de l'alerte « carburant bas » (D-04), part du réservoir ; 0,25 par défaut.
    #[serde(default = "seuil_alerte")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub seuil_alerte: f64,
    /// Profondeur d'eau qu'il passe à gué (m) ; au-delà, son moteur se noie (A-11) ; 1 par défaut.
    #[serde(default = "gue")]
    #[schemars(range(min = 0.0, max = 10.0))]
    pub gue: f64,
    /// Fret d'un véhicule logistique (D-05) ; absent : il n'emporte que ses passagers et les
    /// munitions de ses armes.
    #[serde(default)]
    pub fret: Option<Fret>,
    /// Ce que son fret porte à son entrée en jeu : quantité par ressource (identifiant d'un objet `ressource`) ; la
    /// travure d'un poseur de pont.
    #[serde(default)]
    pub dotation: BTreeMap<String, f64>,
    /// Dépanneur : il remorque les véhicules immobilisés ; absent : il n'en est pas un.
    #[serde(default)]
    pub depannage: Option<DepannageVehicule>,
    /// Engin du génie : ce qu'il vaut sur un chantier ; absent : il n'y travaille pas.
    #[serde(default)]
    pub travaux: Option<TravauxVehicule>,
}

impl Vehicule {
    /// Motorisation compilée : litres par mètre, litres par seconde, radians par seconde ; ce qui
    /// renvoie à d'autres objets est déjà résolu.
    pub fn compiler(
        &self,
        (carburant, secours): (IdRessource, Option<IdRessource>),
        souffle: [f32; 2],
        depannage: Option<Depannage>,
        (reparation, dotation): (Reparation, Vec<(IdRessource, f32)>),
    ) -> Motorisation {
        Motorisation {
            places: self.places,
            conducteur: self.conducteur,
            soins: self.soins,
            ouvert: self.ouvert.map(|x| Ouvert { equipage: x.equipage }),
            tireurs: self.tireurs,
            carburant,
            secours,
            reservoir: self.reservoir as f32,
            consommation: (self.consommation / 100_000.0) as f32,
            debit_plein: (self.debit_plein / 60.0) as f32,
            portee_bruit: self.portee_bruit as f32,
            ecart: self.ecart as f32,
            longueur: self.longueur as f32,
            largeur: self.largeur as f32,
            masse: self.masse as f32,
            vitesse_tourelle: self.vitesse_tourelle.to_radians() as f32,
            seuil_alerte: self.seuil_alerte as f32,
            souffle,
            gue: self.gue as f32,
            fret: self.fret.as_ref().map(Fret::compiler),
            dotation,
            depannage,
            travaux: self.travaux.as_ref().map(TravauxVehicule::compiler),
            reparation,
        }
    }

    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("vehicule.reservoir", self.reservoir, 1.0, 1.0e5, erreurs);
        borne("vehicule.consommation", self.consommation, 0.0, 1.0e4, erreurs);
        borne("vehicule.debit_plein", self.debit_plein, 1.0, 1.0e4, erreurs);
        borne("vehicule.portee_bruit", self.portee_bruit, 0.0, 20000.0, erreurs);
        borne("vehicule.ecart", self.ecart, 2.0, 100.0, erreurs);
        borne("vehicule.longueur", self.longueur, 1.0, 40.0, erreurs);
        borne("vehicule.largeur", self.largeur, 0.5, 10.0, erreurs);
        borne("vehicule.masse", self.masse, 1.0, 200_000.0, erreurs);
        borne("vehicule.vitesse_tourelle", self.vitesse_tourelle, 0.0, 360.0, erreurs);
        borne("vehicule.seuil_alerte", self.seuil_alerte, 0.0, 1.0, erreurs);
        borne("vehicule.gue", self.gue, 0.0, 10.0, erreurs);
        if let Some(f) = &self.fret {
            f.verifier("vehicule.fret", erreurs);
        }
        if !self.dotation.is_empty() && self.fret.is_none() {
            erreurs.push("vehicule.dotation : sans fret, il ne porte rien".to_owned());
        }
        for (r, &q) in &self.dotation {
            if !(q > 0.0 && q.is_finite()) {
                erreurs.push(format!("vehicule.dotation « {r} » = {q} : plus de 0"));
            }
        }
        if let Some(d) = &self.depannage {
            d.verifier(erreurs);
        }
        if let Some(t) = &self.travaux {
            t.verifier(erreurs);
        }
        if self.largeur > self.longueur {
            erreurs.push("vehicule.largeur plus grande que vehicule.longueur".to_owned());
        }
        if self.carburant.trim().is_empty() {
            erreurs.push("vehicule.carburant vide".to_owned());
        }
        if let Some(x) = self.ouvert
            && (x.equipage == 0) != self.conducteur
        {
            erreurs
                .push(format!("vehicule.ouvert.equipage = {} : 0 si un passager le conduit, et lui seul", x.equipage));
        }
        if self.soins && self.places == 0 {
            erreurs.push("vehicule.soins : il lui faut des places".to_owned());
        }
        if self.tireurs > self.places {
            erreurs.push(format!("vehicule.tireurs = {} : au plus ses places ({})", self.tireurs, self.places));
        }
    }
}
