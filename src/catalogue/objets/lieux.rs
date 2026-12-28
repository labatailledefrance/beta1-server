//! Types de lieux (LOCATIONS, règles communes) : l'objet `lieu` du catalogue, ce qu'il faut pour tenir un lieu
//! de la carte et pour qu'il serve.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{
    Arrivages as ArrivagesCompiles, Bassin, Emploi as EmploiCompile, Escale as EscaleCompilee,
    Groupes as GroupesCompiles, IdMetier, IdRecette, IdRegiment, IdRessource, IdUnite,
    Redemarrage as RedemarrageCompile, TypeLieu,
};

use super::{Arrivages, AtelierBati, Emploi, borne};

/// Catégorie des gares : on y vient en train, jamais en navire.
const GARES: &str = "gares";

/// Type de lieu : la garnison sans laquelle les lieux de la carte qui en sont ne s'utilisent pas. Un lieu sans
/// type s'utilise sans garnison ; outre-mer, un lieu est tenu d'office.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Lieu {
    /// Catégorie de ses lieux : `ports`, `aerien`… ou celle d'un objet `categorie_lieux`.
    pub categorie: String,
    /// Morceaux de nom, en minuscules, qui reconnaissent ses lieux : l'un d'eux suffit. Absent : tous les lieux
    /// de la catégorie qu'aucun autre type ne reconnaît. De plusieurs types, celui de la plus forte garnison,
    /// puis celui qui en reconnaît le plus long morceau.
    #[serde(default)]
    pub noms: Vec<String>,
    /// Rayon de l'emprise autour du lieu (m).
    #[schemars(range(min = 10.0, max = 5000.0))]
    pub rayon: f64,
    /// Garnison : au moins ce nombre de personnes aptes dans l'emprise.
    #[schemars(range(min = 1, max = 1000))]
    pub garnison: u16,
    /// Types d'unités qui comptent, à pied (identifiants d'objets `unite`) ; absent : toutes.
    #[serde(default)]
    pub unites: Vec<String>,
    /// Régiments seuls à le tenir (identifiants d'objets `regiment`) ; ils ne comptent alors dans aucun autre
    /// type de lieu. Absent : tous les autres.
    #[serde(default)]
    pub regiments: Vec<String>,
    /// C'est un camp d'entraînement : on s'y instruit (A-18).
    #[serde(default)]
    pub instruction: bool,
    /// C'est une centrale (catégories `cnpe` et `barrages`), à l'arrêt au départ : ce que coûte son
    /// redémarrage (G-04). Absent : elle ne redémarre pas.
    #[serde(default)]
    pub redemarrage: Option<Redemarrage>,
    /// Il ne sert pas sans courant : ce que brûlent ses groupes électrogènes quand sa région n'en a pas
    /// (G-04). Absent : il s'en passe.
    #[serde(default)]
    pub groupes: Option<Groupes>,
    /// Ce qu'il peut produire, une recette à la fois (identifiants d'objets `recette`) : une seule, il s'y met de
    /// lui-même ; plusieurs, le joueur choisit (A-09). Absent : il ne produit rien.
    #[serde(default)]
    pub recettes: Vec<String>,
    /// Emplois qu'il offre aux colons des environs, quand il sert (A-15). Absent : aucun.
    #[serde(default)]
    pub emploi: Option<Emploi>,
    /// Un port, ou une raffinerie à son propre terminal : ce qu'il reçoit s'il est en outre-mer (G-03). Absent : rien.
    #[serde(default)]
    pub arrivages: Option<Arrivages>,
    /// C'est un port, ou une gare : les navires, ou les trains, y font escale (D-03). Absent : aucun n'y vient.
    #[serde(default)]
    pub escale: Option<Escale>,
    /// On y répare les véhicules, avec les pièces de ses stocks (SYSTEMES, véhicules). Absent : on ne le peut pas.
    #[serde(default)]
    pub atelier: Option<AtelierBati>,
    /// On y entretient les aéronefs posés dans son emprise (bases aériennes).
    #[serde(default)]
    pub entretien: bool,
    /// Personnes que logent ses bâtiments quand il est tenu, à l'arrêt dans son emprise (A-17). Absent : aucune.
    #[serde(default)]
    pub logement: u16,
}

/// Escale d'un port, ou d'une gare : ce qu'un navire peut y faire, mouillé devant, ou un train, arrêté à quai.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Escale {
    /// Distance du lieu où un navire mouille au plus, ou d'une gare à sa voie (m).
    #[schemars(range(min = 100.0, max = 20000.0))]
    pub portee: f64,
    /// Fret que ses dockers chargent ou déchargent, par navire ou par train (t/h), en vrac ; emballé, il va plus vite.
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub debit: f64,
    /// Conteneurs pleins que lèvent ses grues, par navire ou par train (par heure). Absent : il n'en a pas, les
    /// conteneurs restent à quai.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub conteneurs: f64,
    /// Unités, à pied ou véhicules, qui montent à bord ou en descendent (par minute).
    #[schemars(range(min = 1.0, max = 1200.0))]
    pub passages: f64,
    /// Les navires que ses quais reçoivent ; les autres restent au mouillage. Absent : tous y accostent.
    #[serde(default)]
    pub quais: Option<QuaisDePort>,
}

/// Quais d'un port : `debit` et `passages` y sont ceux d'un navire à quai.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuaisDePort {
    /// Longueur du plus grand navire qui y accoste (m).
    #[schemars(range(min = 5.0, max = 500.0))]
    pub longueur: f64,
    /// Tirant d'eau qu'ils admettent à la plus basse mer (m) ; plus, la marée le donne à ses heures.
    #[schemars(range(min = 0.0, max = 30.0))]
    pub tirant_eau: f64,
    /// Part du débit et des passages qui reste au mouillage, avec les chalands et les canots du port.
    #[schemars(range(min = 0.01, max = 1.0))]
    pub chalands: f64,
}

/// Redémarrage d'une centrale : le carburant de ses groupes de secours, pris aux dépôts de son emprise tant
/// que sa garnison la tient.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Redemarrage {
    /// Carburant (identifiant d'un objet `ressource`).
    pub ressource: String,
    /// Ce qu'il en faut en tout (unité de la ressource).
    #[schemars(range(min = 1.0, max = 1000000.0))]
    pub quantite: f64,
    /// Durée, quand le carburant ne manque pas (min).
    #[schemars(range(min = 1.0, max = 10000.0))]
    pub duree: f64,
}

/// Groupes électrogènes d'un lieu : leur carburant, pris aux dépôts de son emprise.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Groupes {
    /// Carburant (identifiant d'un objet `ressource`).
    pub ressource: String,
    /// Ce qu'ils en brûlent par heure (unité de la ressource).
    #[schemars(range(min = 0.1, max = 100000.0))]
    pub par_heure: f64,
}

/// Renvois d'un type de lieu, résolus : sa catégorie, les unités, les régiments et les recettes triés, les ressources.
pub struct Renvois {
    /// Code de sa catégorie.
    pub categorie: u8,
    /// Unités qui comptent dans sa garnison.
    pub unites: Vec<IdUnite>,
    /// Régiments seuls à le tenir.
    pub regiments: Vec<IdRegiment>,
    /// Carburant de son redémarrage.
    pub redemarrage: Option<IdRessource>,
    /// Carburant de ses groupes.
    pub groupes: Option<IdRessource>,
    /// Ce qu'il peut produire.
    pub recettes: Vec<IdRecette>,
    /// Le métier de ses emplois.
    pub metier: Option<IdMetier>,
    /// Ce qu'apporte un arrivage.
    pub arrivages: Vec<(IdRessource, f32)>,
}

impl Lieu {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("rayon", self.rayon, 10.0, 5000.0, erreurs);
        if !(1..=1000).contains(&self.garnison) {
            erreurs.push(format!("garnison = {} hors des bornes [1, 1000]", self.garnison));
        }
        for n in self.noms.iter().filter(|n| n.trim().is_empty() || **n != n.to_lowercase()) {
            erreurs.push(format!("noms : « {n} » vide ou pas en minuscules"));
        }
        if let Some(r) = &self.redemarrage {
            borne("redemarrage.quantite", r.quantite, 1.0, 1_000_000.0, erreurs);
            borne("redemarrage.duree", r.duree, 1.0, 10_000.0, erreurs);
            if !["cnpe", "barrages"].contains(&self.categorie.as_str()) {
                erreurs.push("redemarrage : pour une centrale seulement (catégories cnpe et barrages)".into());
            }
        }
        if let Some(g) = &self.groupes {
            borne("groupes.par_heure", g.par_heure, 0.1, 100_000.0, erreurs);
            if self.redemarrage.is_some() {
                erreurs.push("groupes : une centrale donne le courant, elle n'en attend pas".into());
            }
        }
        if let Some(e) = &self.emploi {
            e.verifier(erreurs);
        }
        if let Some(a) = &self.arrivages {
            a.verifier(erreurs);
            if !["ports", "raffineries"].contains(&self.categorie.as_str()) {
                erreurs.push(
                    "arrivages : pour un port ou une raffinerie seulement (catégories ports et raffineries)".into(),
                );
            }
        }
        if let Some(e) = &self.escale {
            borne("escale.portee", e.portee, 100.0, 20_000.0, erreurs);
            borne("escale.debit", e.debit, 1.0, 10_000.0, erreurs);
            borne("escale.conteneurs", e.conteneurs, 0.0, 1000.0, erreurs);
            borne("escale.passages", e.passages, 1.0, 1200.0, erreurs);
            if let Some(q) = &e.quais {
                borne("escale.quais.longueur", q.longueur, 5.0, 500.0, erreurs);
                borne("escale.quais.tirant_eau", q.tirant_eau, 0.0, 30.0, erreurs);
                borne("escale.quais.chalands", q.chalands, 0.01, 1.0, erreurs);
                if self.categorie == GARES {
                    erreurs.push("escale.quais : pour un port, pas pour une gare".into());
                }
            }
        }
        if let Some(a) = &self.atelier {
            a.verifier(erreurs);
        }
    }

    /// Type compilé.
    pub fn compiler(&self, id: &str, renvois: Renvois) -> TypeLieu {
        let mut noms = self.noms.clone();
        noms.sort_unstable();
        noms.dedup();
        TypeLieu {
            id: id.to_owned(),
            categorie: renvois.categorie,
            noms,
            rayon: self.rayon as f32,
            garnison: self.garnison,
            unites: renvois.unites,
            regiments: renvois.regiments,
            instruction: self.instruction,
            redemarrage: self.redemarrage.as_ref().zip(renvois.redemarrage).map(|(x, ressource)| RedemarrageCompile {
                ressource,
                quantite: x.quantite as f32,
                duree: (x.duree * 60.0) as f32,
            }),
            groupes: self
                .groupes
                .as_ref()
                .zip(renvois.groupes)
                .map(|(x, ressource)| GroupesCompiles { ressource, par_heure: x.par_heure as f32 }),
            recettes: renvois.recettes,
            emploi: self
                .emploi
                .as_ref()
                .zip(renvois.metier)
                .map(|(x, metier)| EmploiCompile { postes: x.postes, metier }),
            arrivages: self
                .arrivages
                .as_ref()
                .map(|x| ArrivagesCompiles { periode: (x.periode * 86_400.0) as f32, stocks: renvois.arrivages }),
            escale: self.escale.as_ref().map(|x| EscaleCompilee {
                portee: x.portee as f32,
                debit: (x.debit / 3.6) as f32,
                levage: if x.conteneurs > 0.0 { (3600.0 / x.conteneurs) as f32 } else { 0.0 },
                passages: x.passages as f32,
                rail: self.categorie == GARES,
                bassin: x.quais.as_ref().map(|q| Bassin {
                    longueur: q.longueur as f32,
                    tirant: q.tirant_eau as f32,
                    chalands: q.chalands as f32,
                }),
            }),
            atelier: self.atelier.as_ref().map(AtelierBati::compiler),
            entretien: self.entretien,
            logement: self.logement,
        }
    }
}
