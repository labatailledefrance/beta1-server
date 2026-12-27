//! Transport aérien au catalogue : véhicules en soute, parachutistes (D-05), treuil, élingue et héliportage des
//! hélicoptères, ravitaillement en vol.

use std::collections::BTreeMap;

use beta1_common::catalogue as compile;
use schemars::JsonSchema;
use serde::Deserialize;

use super::vehicules::ReparationVehicule;
use super::{Aeronef, borne, verifier_seuils};

/// Soute à véhicules (`[aeronef.soute]`) : posé, des véhicules y montent par la rampe, l'un derrière l'autre. Valeurs
/// publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SouteVehicules {
    /// Masse des véhicules au plus (kg).
    #[schemars(range(min = 1.0, max = 200000.0))]
    pub masse: f64,
    /// Longueur du plancher (m).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub longueur: f64,
    /// Largeur du plancher (m).
    #[schemars(range(min = 0.5, max = 10.0))]
    pub largeur: f64,
}

impl SouteVehicules {
    /// Soute compilée.
    pub fn compiler(&self) -> compile::SouteVehicules {
        let [masse, longueur, largeur] = [self.masse, self.longueur, self.largeur].map(|v| v as f32);
        compile::SouteVehicules { masse, longueur, largeur }
    }
}

/// Saut de ses passagers en parachute (`[aeronef.saut]`, ordre Larguer). Valeurs publiques approchées, à vérifier
/// (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Saut {
    /// Hauteur du saut au-dessus du sol (m).
    #[schemars(range(min = 50.0, max = 5000.0))]
    pub hauteur: f64,
    /// Vitesse de descente sous voile (m/s).
    #[schemars(range(min = 1.0, max = 30.0))]
    pub descente: f64,
    /// Écart entre deux parachutistes le long de l'axe (m).
    #[schemars(range(min = 1.0, max = 1000.0))]
    pub intervalle: f64,
}

impl Saut {
    /// Saut compilé.
    pub fn compiler(&self) -> compile::Saut {
        let [hauteur, descente, intervalle] = [self.hauteur, self.descente, self.intervalle].map(|v| v as f32);
        compile::Saut { hauteur, descente, intervalle }
    }
}

/// Sièges éjectables d'un avion (`[aeronef.ejection]`) : à sec, son équipage le quitte et descend en parachute ; au sol, il
/// est à récupérer. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Ejection {
    /// Ceux qui s'éjectent (identifiants d'objets `unite`, à pied), quatre au plus.
    pub equipage: Vec<String>,
    /// Hauteur sous laquelle ils quittent l'avion perdu (m).
    #[schemars(range(min = 50.0, max = 10000.0))]
    pub hauteur: f64,
    /// Vitesse de descente sous voile (m/s).
    #[schemars(range(min = 1.0, max = 30.0))]
    pub descente: f64,
}

/// Entretien d'un aéronef (`[aeronef.entretien]`) : après `intervalle` en vol, il ne redécolle que pour rejoindre une base
/// ou un pont, où il se refait. Hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entretien {
    /// Temps de vol entre deux entretiens (h).
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub intervalle: f64,
    /// Pièces et liquides de l'entretien entier, pris au dépôt : quantité par ressource (identifiant d'un objet
    /// `ressource`).
    pub cout: BTreeMap<String, f64>,
    /// Durée de l'entretien entier (min).
    #[schemars(range(min = 0.1, max = 10080.0))]
    pub duree: f64,
}

/// Cellule d'un aéronef : sa barre de vie. Ordres de grandeur de Glasstone et Dolan (1977, chapitre V : aéronefs au sol), à
/// vérifier.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Cellule {
    /// Surpressions de crête (psi) qui l'avarient, puis le détruisent, croissantes.
    pub seuils: [f64; 2],
    /// Sa réparation, dans une base ou sur un pont, d'une barre de vie vide à pleine.
    pub reparation: ReparationVehicule,
}

/// Treuil d'un hélicoptère (`[aeronef.treuil]`) : là où il ne peut pas se poser, ou au-dessus d'un bâtiment, on y monte un
/// par un au câble et on en descend à la corde lisse. Durées : hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Treuil {
    /// Hauteur du vol stationnaire au-dessus du sol, ou du toit (m).
    #[schemars(range(min = 5.0, max = 100.0))]
    pub hauteur: f64,
    /// Durée de la montée d'une personne au câble (s).
    #[schemars(range(min = 1.0, max = 600.0))]
    pub montee: f64,
    /// Durée de la descente d'une personne à la corde lisse (s).
    #[schemars(range(min = 1.0, max = 600.0))]
    pub descente: f64,
}

impl Treuil {
    /// Treuil compilé.
    pub fn compiler(&self) -> compile::Treuil {
        let [hauteur, montee, descente] = [self.hauteur, self.montee, self.descente].map(|v| v as f32);
        compile::Treuil { hauteur, montee, descente }
    }
}

/// Élingue d'un hélicoptère (`[aeronef.elingue]`) : posé, il accroche un véhicule léger et l'emporte suspendu sous lui.
/// Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Elingue {
    /// Masse suspendue au plus (kg).
    #[schemars(range(min = 100.0, max = 30000.0))]
    pub masse: f64,
    /// Longueur des sangles (m) : le véhicule pend à cette distance sous l'hélicoptère.
    #[schemars(range(min = 2.0, max = 50.0))]
    pub longueur: f64,
    /// Vitesse de croisière avec une charge suspendue (km/h), au plus celle de l'hélicoptère.
    #[schemars(range(min = 10.0, max = 400.0))]
    pub vitesse: f64,
}

impl Elingue {
    /// Élingue compilée : mètres par seconde.
    pub fn compiler(&self) -> compile::Elingue {
        let [masse, longueur, vitesse] = [self.masse, self.longueur, self.vitesse / 3.6].map(|v| v as f32);
        compile::Elingue { masse, longueur, vitesse }
    }
}

/// Héliportage (`[aeronef.heliportage]`, ordre Transborder) : un hélicoptère vide un navire à pont d'envol de ses
/// formations à pied, par rotations. Durée : hypothèse, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Heliportage {
    /// Durée d'un embarquement sur le pont (s) : ceux d'une rotation montent ensemble.
    #[schemars(range(min = 1.0, max = 3600.0))]
    pub chargement: f64,
}

impl Heliportage {
    /// Héliportage compilé.
    pub fn compiler(&self) -> compile::Heliportage {
        compile::Heliportage { chargement: self.chargement as f32 }
    }
}

/// Avion ravitailleur (`[aeronef.ravitailleur]`) : en vol, il donne le carburant de son réservoir à ceux qui ont une
/// `perche`. Valeurs publiques approchées, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RavitailleurEnVol {
    /// Aéronefs servis à la fois.
    #[schemars(range(min = 1, max = 8))]
    pub tuyaux: u8,
    /// Débit d'un tuyau (L/min).
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub debit: f64,
}

impl RavitailleurEnVol {
    /// Ravitailleur compilé : litres par seconde.
    pub fn compiler(&self) -> compile::RavitailleurEnVol {
        compile::RavitailleurEnVol { tuyaux: self.tuyaux, debit: (self.debit / 60.0) as f32 }
    }
}

/// Contrôle ce qu'un aéronef transporte et sert en vol.
pub(super) fn verifier(a: &Aeronef, erreurs: &mut Vec<String>) {
    if let Some(s) = &a.soute {
        borne("soute.masse", s.masse, 1.0, 200_000.0, erreurs);
        borne("soute.longueur", s.longueur, 1.0, 100.0, erreurs);
        borne("soute.largeur", s.largeur, 0.5, 10.0, erreurs);
    }
    if let Some(s) = &a.saut {
        borne("saut.hauteur", s.hauteur, 50.0, 5000.0, erreurs);
        borne("saut.descente", s.descente, 1.0, 30.0, erreurs);
        borne("saut.intervalle", s.intervalle, 1.0, 1000.0, erreurs);
        if a.places == 0 {
            erreurs.push("saut sans places : personne ne saute".to_owned());
        }
    }
    if let Some(e) = &a.ejection {
        borne("ejection.hauteur", e.hauteur, 50.0, 10_000.0, erreurs);
        borne("ejection.descente", e.descente, 1.0, 30.0, erreurs);
        if a.voilure_fixe.is_none() || !(1..=compile::MAX_EQUIPAGE).contains(&e.equipage.len()) {
            erreurs.push(format!("ejection : un avion, et un équipage de 1 à {}", compile::MAX_EQUIPAGE));
        }
    }
    if let Some(e) = &a.entretien {
        borne("entretien.intervalle", e.intervalle, 0.1, 1000.0, erreurs);
        borne("entretien.duree", e.duree, 0.1, 10_080.0, erreurs);
        if e.cout.is_empty() {
            erreurs.push("entretien.cout : au moins une ressource".into());
        }
    }
    verifier_seuils(a.cellule.seuils, 1000.0, "avarié", erreurs);
    a.cellule.reparation.verifier("cellule.reparation", erreurs);
    if let Some(t) = &a.treuil {
        borne("treuil.hauteur", t.hauteur, 5.0, 100.0, erreurs);
        borne("treuil.montee", t.montee, 1.0, 600.0, erreurs);
        borne("treuil.descente", t.descente, 1.0, 600.0, erreurs);
        if a.voilure_fixe.is_some() || a.places == 0 || t.hauteur >= a.hauteur_croisiere {
            erreurs.push("treuil : un hélicoptère qui a des places, plus bas qu'en croisière".to_owned());
        }
    }
    if let Some(e) = &a.elingue {
        borne("elingue.masse", e.masse, 100.0, 30_000.0, erreurs);
        borne("elingue.longueur", e.longueur, 2.0, 50.0, erreurs);
        borne("elingue.vitesse", e.vitesse, 10.0, 400.0, erreurs);
        let volerait = e.vitesse <= a.vitesse && e.longueur < a.hauteur_croisiere;
        if a.voilure_fixe.is_some() || a.soute.is_some() || !volerait {
            erreurs.push("elingue : un hélicoptère sans soute, pas plus rapide ainsi chargé".to_owned());
        }
    }
    if let Some(h) = &a.heliportage {
        borne("heliportage.chargement", h.chargement, 1.0, 3600.0, erreurs);
        if a.voilure_fixe.is_some() || a.places == 0 {
            erreurs.push("heliportage : un hélicoptère qui a des places".to_owned());
        }
    }
    if let Some(r) = &a.ravitailleur {
        borne("ravitailleur.debit", r.debit, 1.0, 10_000.0, erreurs);
        if !(1..=8).contains(&r.tuyaux) {
            erreurs.push(format!("ravitailleur.tuyaux = {} : de 1 à 8", r.tuyaux));
        }
        if a.voilure_fixe.is_none() {
            erreurs.push("ravitailleur sans voilure_fixe : un avion seulement".to_owned());
        }
    }
}
