//! Logistique (SYSTEMES, cargaison et logistique ; A-09, G-03, D-03, D-05) : dépôts,
//! cargaisons, prélèvements, chargement et déchargement.
//!
//! - **Dépôts** ([`Depot`]) : un point, un rayon et des stocks par ressource, communs à
//!   tous, sans limite de capacité. Ceux du scénario, et les **dépôts au sol** qu'un
//!   véhicule crée en déchargeant hors d'un dépôt : rayon court, ils disparaissent vides.
//! - **Cargaisons** ([`Cargaison`]) : un véhicule qui a du fret au catalogue porte des
//!   lots d'objets identiques (A-09) sur son plateau (masse et volume limités, emballage compris dans le volume de
//!   la ressource) et un liquide dans sa citerne, s'il en a une.
//! - **Service** : un plugin qui a besoin d'une ressource envoie une [`Demande`] ; le
//!   premier dépôt à portée qui en a la sert (par numéro), puis, à défaut, un **dépôt
//!   mobile** : un véhicule logistique à l'arrêt à moins de [`RAYON_MOBILE`] (D-05). Il
//!   répond par une [`Livraison`]. Comme une file de requêtes traitée dans l'ordre des
//!   numéros des demandeurs : le résultat ne dépend pas de l'ordre d'arrivée.
//! - **Manutention** : l'ordre `Charger` (D-03) passe par quatre étapes, que le plugin
//!   des unités fait avancer ([`crate::unites::Etape`]) ; ici, le chargement au dépôt A
//!   et le déchargement en B, au débit de manutention du véhicule, puis un
//!   [`EtapeFinie`]. Décharger auprès d'une unité, c'est s'arrêter près d'elle : le
//!   véhicule la ravitaille ensuite en dépôt mobile. Sans destination, l'ordre finit au
//!   chargement : il garde tout à bord.
//!
//! - **Approvisionnement des chantiers** ([`chantiers`], ordre permanent `Approvisionner`, D-03).
//!
//! - **Emballage** ([`emballage`]) : caisses et palettes d'un stock ou d'une cargaison ; les
//!   dépôts ne distribuent pas ce qui est sur palettes.
//!
//! - **Constructions disparues** ([`batis`]) : leurs matériaux et leur dépôt restent au sol.
//!
//! - **Conteneurs** ([`conteneurs`]) : des palettes de plusieurs ressources, portées ensemble par
//!   un camion à bras.
//!
//! Viendra la production (A-09).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{Catalogue as Donnees, Fret, IdRessource, UniteCompte};
use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::Destination;

use crate::aeronefs::navette::{EtapeRotation, NavetteLargage};
use crate::aeronefs::{Aeronef, MissionFret, Vol};
use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::lieux::{Lieux, Tenue};
use crate::mairies::Ruines;
use crate::navires::{Nage, Navire};
use crate::unites::{Etape, EtapeAppro, EtapeRavitaillement, Mobile, Ordre, Unite};
use crate::zombies::presence::Presence;

mod batis;
pub mod chantiers;
pub mod conteneurs;
pub mod emballage;
mod lieux;
pub mod plateformes;
pub mod traitement;

pub use conteneurs::Conteneur;
pub use emballage::{Emballe, Parts};
pub use lieux::disponibles;
pub use traitement::{Incineres, Traites};

/// Rayon où un véhicule logistique à l'arrêt ravitaille ceux qui l'entourent (m).
pub const RAYON_MOBILE: f32 = 25.0;
/// Rayon d'un dépôt au sol (m).
pub const RAYON_SOL: f32 = 15.0;
/// Les stocks débarqués d'une même grève se rassemblent à cette portée (m).
pub const PORTEE_GREVE: f32 = 100.0;
/// Sous cette vitesse lissée, un véhicule est à l'arrêt (m/s).
const ARRET: f32 = 0.2;
/// Quantité sous laquelle un lot est vide.
pub const VIDE: f32 = 1e-4;

/// Dépôt : un stock par ressource, puisé dans un rayon.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Depot {
    /// Numéro : rang dans le scénario, puis [`ProchainDepot`] ; ordre de service et du hash d'état.
    pub numero: u32,
    /// Position.
    pub pos: Pos,
    /// Rayon où l'on y puise (m).
    pub rayon: f32,
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
    /// Part emballée de ces stocks, ressources strictement croissantes.
    pub emballes: Vec<Emballe>,
    /// Conteneurs pleins, à part de ces stocks : rien ne s'y puise.
    pub conteneurs: Vec<Conteneur>,
    /// Dépôt au sol, né d'un déchargement : il disparaît une fois vide.
    pub sol: bool,
    /// Lieu dont ce sont les stocks (LOCATIONS, son indice dans [`Lieux`]).
    pub lieu: Option<u32>,
    /// Dépôt d'une mairie : utilisable seulement reprise.
    pub mairie: bool,
    /// Utilisable : toujours, sauf un lieu qui n'a pas sa garnison, et une mairie, tant que des
    /// zombies sont dans son rayon, ou que personne ne l'a reprise, ou qu'elle est en ruine
    /// ([`ouvrir_lieux`]).
    pub libre: bool,
    /// Construction bâtie dont c'est le dépôt (son numéro, [`ouvrir_depots`]) : dépôt de carburant ou
    /// de munitions, incinérateur, fosse commune.
    pub construction: Option<u32>,
    /// Dépôt d'un site de traitement des corps (A-16) : il les brûle, ou les met en terre
    /// ([`traitement`]).
    pub traites: Option<Traites>,
    /// Soute d'aviation de ce navire (son numéro), qu'elle suit ([`suivre_navires`]) : elle ne
    /// sert que les hélicoptères de son pont, ni chantier, ni véhicule, ni avion.
    pub navire: Option<u32>,
}

impl Depot {
    /// Dépôt qui reste une fois vide, utilisable, tout en vrac.
    pub fn fixe(numero: u32, pos: Pos, rayon: f32, stocks: Vec<(IdRessource, f32)>) -> Depot {
        Depot {
            numero,
            pos,
            rayon,
            stocks,
            emballes: Vec::new(),
            conteneurs: Vec::new(),
            sol: false,
            lieu: None,
            mairie: false,
            libre: true,
            construction: None,
            traites: None,
            navire: None,
        }
    }

    /// Dépôt au sol, tout en vrac.
    pub fn au_sol(numero: u32, pos: Pos, stocks: Vec<(IdRessource, f32)>) -> Depot {
        Depot { sol: true, ..Depot::fixe(numero, pos, RAYON_SOL, stocks) }
    }

    /// Quantité de `r`, emballée ou non.
    pub fn quantite(&self, r: IdRessource) -> f32 {
        quantite(&self.stocks, r)
    }
}

/// Numéro du prochain dépôt (au sol).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProchainDepot(pub u32);

/// Cargaison d'un véhicule logistique.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Cargaison {
    /// Plateau : (ressource, quantité), ressources strictement croissantes.
    pub lots: Vec<(IdRessource, f32)>,
    /// Citerne : un liquide à la fois.
    pub citerne: Option<(IdRessource, f32)>,
    /// Part emballée des lots, ressources strictement croissantes.
    pub emballes: Vec<Emballe>,
    /// Conteneurs pleins, à part de ces lots.
    pub conteneurs: Vec<Conteneur>,
    /// Manutention en cours : (tick de l'ordre, quantité déjà chargée ou déchargée).
    pub transfert: (u64, f32),
    /// Temps déjà passé (s) à prendre, à poser ou à ouvrir un conteneur ; 0 : aucun en cours.
    pub geste: f32,
}

impl Cargaison {
    /// Repart de zéro si l'ordre donné au tick `depuis` n'est pas celui de la manutention en cours.
    fn commencer(&mut self, depuis: u64) {
        if self.transfert.0 != depuis {
            (self.transfert, self.geste) = ((depuis, 0.0), 0.0);
        }
    }

    /// Quantité de `r`, plateau et citerne, hors des conteneurs.
    pub fn quantite(&self, r: IdRessource) -> f32 {
        quantite(&self.lots, r) + self.citerne.filter(|c| c.0 == r).map_or(0.0, |c| c.1)
    }

    /// Masse (kg), citerne et conteneurs compris.
    pub fn masse(&self, catalogue: &Donnees) -> f32 {
        let m = |&(r, q): &(IdRessource, f32)| catalogue.ressource(r).map_or(0.0, |t| t.masse * q);
        let conteneurs: f32 = self.conteneurs.iter().map(|k| k.porte(catalogue).masse).sum();
        self.lots.iter().map(m).sum::<f32>() + self.citerne.as_ref().map_or(0.0, m) + conteneurs
    }

    /// Volume du plateau (L), conteneurs compris.
    pub fn volume(&self, catalogue: &Donnees) -> f32 {
        let lots = self.lots.iter().map(|&(r, q)| catalogue.ressource(r).map_or(0.0, |t| t.volume * q));
        lots.chain(self.conteneurs.iter().map(|k| k.porte(catalogue).volume)).sum()
    }

    /// Quantité de `r` qu'on peut encore y mettre.
    pub fn place(&self, catalogue: &Catalogue, fret: &Fret, r: IdRessource) -> f32 {
        let Some(t) = catalogue.ressource(r) else { return 0.0 };
        let par_masse = if t.masse > 0.0 { (fret.masse - self.masse(catalogue)) / t.masse } else { f32::INFINITY };
        let lieu = if self.en_citerne(catalogue, fret, r) {
            fret.citerne - self.citerne.map_or(0.0, |c| c.1)
        } else if t.volume > 0.0 {
            (fret.volume - self.volume(catalogue)) / t.volume
        } else {
            f32::INFINITY
        };
        par_masse.min(lieu).max(0.0)
    }

    /// `r` va dans la citerne : un liquide, une citerne vide ou qui en a déjà.
    fn en_citerne(&self, catalogue: &Catalogue, fret: &Fret, r: IdRessource) -> bool {
        fret.citerne > 0.0
            && catalogue.ressource(r).is_some_and(|t| t.unite == UniteCompte::Litre)
            && self.citerne.is_none_or(|c| c.0 == r)
    }

    /// Ajoute `q` de `r` (sans contrôle de place).
    pub fn ajouter(&mut self, catalogue: &Catalogue, fret: &Fret, r: IdRessource, q: f32) {
        if self.en_citerne(catalogue, fret, r) {
            let avant = self.citerne.map_or(0.0, |c| c.1);
            self.citerne = Some((r, avant + q));
        } else {
            ajouter(&mut self.lots, r, q);
        }
    }

    /// Retire jusqu'à `q` de `r`, la citerne d'abord, les palettes en dernier ; rend ce qui a été
    /// retiré.
    pub fn retirer(&mut self, r: IdRessource, q: f32) -> f32 {
        let mut reste = q;
        if let Some((c, v)) = self.citerne
            && c == r
        {
            let pris = v.min(reste);
            reste -= pris;
            self.citerne = (v - pris > VIDE).then_some((c, v - pris));
        }
        reste -= retirer(&mut self.lots, r, reste);
        let p = self.parts(r);
        self.fixer(r, p.caisses, p.palettes);
        q - reste
    }

    /// Lots, plateau et citerne réunis, ressources strictement croissantes.
    pub fn tout(&self) -> Vec<(IdRessource, f32)> {
        let mut v = self.lots.clone();
        if let Some((r, q)) = self.citerne {
            ajouter(&mut v, r, q);
        }
        v
    }
}

/// Quantité de `r` dans une liste triée.
fn quantite(liste: &[(IdRessource, f32)], r: IdRessource) -> f32 {
    liste.binary_search_by_key(&r, |x| x.0).map_or(0.0, |k| liste[k].1)
}

/// Ajoute `q` de `r` à une liste triée.
pub fn ajouter(liste: &mut Vec<(IdRessource, f32)>, r: IdRessource, q: f32) {
    match liste.binary_search_by_key(&r, |x| x.0) {
        Ok(k) => liste[k].1 += q,
        Err(k) => liste.insert(k, (r, q)),
    }
}

/// Retire jusqu'à `q` de `r` d'une liste triée (un lot vide disparaît) ; rend ce qui a été retiré.
pub fn retirer(liste: &mut Vec<(IdRessource, f32)>, r: IdRessource, q: f32) -> f32 {
    let Ok(k) = liste.binary_search_by_key(&r, |x| x.0) else { return 0.0 };
    let pris = liste[k].1.min(q).max(0.0);
    liste[k].1 -= pris;
    if liste[k].1 <= VIDE {
        liste.remove(k);
    }
    pris
}

/// Qui demande une ressource à un dépôt. Dans l'ordre où ils sont servis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Demandeur {
    /// Unité ou aéronef, par son numéro.
    Unite(u32),
    /// Chantier, par son numéro.
    Chantier(u32),
    /// Les colons d'une commune (A-15), par son code : leur demande est celle de tous ceux que le tick
    /// examine.
    Commune(u32),
    /// Les groupes électrogènes d'un lieu, par son indice (G-04) : une centrale qui redémarre, un lieu sans courant.
    Lieu(u32),
    /// Une installation électrique bâtie, par son numéro : un groupe électrogène, un point d'eau.
    Installation(u32),
    /// La production d'une usine ou d'une raffinerie (A-09), par son indice dans les lieux : après ses groupes.
    Usine(u32),
    /// Les soutes d'un navire au port, par son numéro : son carburant, ses obus, sa soute d'aviation.
    Soutes(u32),
    /// Un navire ou un train qui charge du fret (D-03), par son numéro : après tous les autres, il prend ce qui reste.
    Fret(u32),
}

/// Demande d'une ressource (phase Logistique, avant [`Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Demande {
    /// Qui demande.
    pub demandeur: Demandeur,
    /// Où il est.
    pub pos: Pos,
    /// Ressource.
    pub ressource: IdRessource,
    /// Ce qui la remplace là où elle manque (carburant de secours).
    pub secours: Option<IdRessource>,
    /// Quantité voulue.
    pub quantite: f32,
    /// Le demandeur puise aussi aux dépôts (et véhicules à l'arrêt) à moins de cela, même hors de
    /// leur rayon : un chantier ou une installation électrique (sa portée des matériaux, catalogue), un
    /// lieu (son emprise) ; 0 pour les autres.
    pub portee: f32,
}

/// Un aéronef posé rend au dépôt à portée (ou à la soute de son navire) des bombes qu'il ne
/// garde pas (changement de chargement) ; servi avant les demandes du tick.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Rendu {
    /// Numéro de l'aéronef.
    pub demandeur: u32,
    /// Où il est.
    pub pos: Pos,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité rendue.
    pub quantite: f32,
}

/// Ce qu'un dépôt a repris d'un [`Rendu`] (phase Logistique, après [`Service`]) : tout ou rien.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Repris {
    /// Numéro de l'aéronef.
    pub demandeur: u32,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité reprise.
    pub quantite: f32,
}

/// Ce qu'un dépôt a donné (phase Logistique, après [`Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Livraison {
    /// Qui a demandé.
    pub demandeur: Demandeur,
    /// Ressource donnée : celle de la demande, ou son secours.
    pub ressource: IdRessource,
    /// Quantité donnée, plus de zéro.
    pub quantite: f32,
}

/// Livraisons de ce tick aux unités et aéronefs, par (numéro, ressource).
pub fn livrees<'a>(livraisons: impl Iterator<Item = &'a Livraison>) -> BTreeMap<(u32, IdRessource), f32> {
    let mut recues = BTreeMap::new();
    for l in livraisons {
        if let Demandeur::Unite(n) = l.demandeur {
            *recues.entry((n, l.ressource)).or_insert(0.0) += l.quantite;
        }
    }
    recues
}

/// Une étape de manutention finie (phase Logistique) : le plugin des unités passe à la suivante.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtapeFinie {
    /// Véhicule.
    pub unite: u32,
    /// Tick de son ordre : une étape d'un ordre remplacé depuis ne compte pas.
    pub depuis: u64,
}

/// Des stocks laissés à terre (phases Entrees et Logistique, avant [`MisesAuSol`]) : débarqués sur la grève
/// par une navette, rendus par un démontage, restes d'une poche de survivants. La logistique en fait un dépôt
/// au sol.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct StocksATerre {
    /// Où.
    pub pos: Pos,
    /// Ils s'ajoutent au dépôt au sol le plus proche à moins de cette distance (m), s'il y en a un.
    pub portee: f32,
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
}

/// Des stocks laissés dans un lieu (phase Logistique, avant [`MisesAuSol`]) : ce qu'une usine a produit (A-09),
/// un arrivage (G-03). Ils vont au dépôt du lieu, qui s'ouvre s'il n'en a pas.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct StocksDeLieu {
    /// Indice du lieu dans [`Lieux`].
    pub lieu: u32,
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
}

/// Des stocks livrés à la soute d'aviation d'un navire (phase Logistique, avant [`MisesAuSol`]) : le carburant et les
/// munitions des aéronefs de son pont.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct StocksDeSoute {
    /// Numéro du navire.
    pub navire: u32,
    /// (ressource, quantité), ressources différentes.
    pub stocks: Vec<(IdRessource, f32)>,
}

/// Des stocks livrés au dépôt d'une construction bâtie (phase Logistique, avant [`MisesAuSol`]) : l'eau d'un point
/// d'eau.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct StocksDeConstruction {
    /// Numéro de la construction.
    pub construction: u32,
    /// (ressource, quantité), ressources différentes.
    pub stocks: Vec<(IdRessource, f32)>,
}

/// Les dépôts sont ouverts, fermés et à leur place pour ce tick (phase Logistique) : qui lit leurs stocks avant le
/// [`Service`] se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DepotsPrets;

/// Service des demandes : les demandeurs se rangent avant, les livraisons se lisent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Service;

/// Les stocks laissés à terre deviennent des dépôts au sol : qui en laisse se range avant.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MisesAuSol;

/// Plugin de la logistique.
pub struct LogistiquePlugin;

impl Plugin for LogistiquePlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_entites::<Depot>("logistique.depots")
            .inscrire_composant::<Unite, Cargaison>("logistique.cargaison")
            .inscrire_ressource::<ProchainDepot>("logistique.prochain")
            .inscrire_ressource::<Incineres>("logistique.incineres")
            .inscrire_messages::<EtapeFinie>("logistique.etapes_finies");
        let scenario = app.world().resource::<ScenarioEnCours>().0.clone();
        let mut depots: Vec<Depot> = scenario
            .as_ref()
            .map(|s| {
                s.depots
                    .iter()
                    .enumerate()
                    .map(|(k, d)| Depot::fixe(k as u32, d.position, d.rayon, d.stocks.clone()))
                    .collect()
            })
            .unwrap_or_default();
        // Stocks partiels des lieux (G-06) : un dépôt par lieu des catégories du scénario,
        // dans l'ordre de `lieux.bin` (catégorie, tile, nom), après ceux du scénario.
        let stocks_lieux = scenario.as_ref().map(|s| s.stocks_lieux.clone()).unwrap_or_default();
        let lieux = app.world().resource::<Lieux>();
        for x in &stocks_lieux {
            let avant = depots.len();
            let nom = beta1_common::lieux::CATEGORIES[usize::from(x.categorie)];
            let mairie = nom == "mairies";
            for (k, pos) in lieux.de(nom) {
                let d = Depot::fixe(depots.len() as u32, pos, x.rayon, x.stocks.clone());
                depots.push(Depot { mairie, lieu: Some(k), libre: !mairie && lieux.exigee(k) == 0, ..d });
            }
            info!("stocks partiels : {} dépôts « {nom} »", depots.len() - avant);
        }
        app.insert_resource(ProchainDepot(depots.len() as u32));
        for d in depots {
            app.world_mut().spawn(d);
        }
        app.add_message::<Demande>()
            .add_message::<Livraison>()
            .add_message::<Rendu>()
            .add_message::<Repris>()
            .add_message::<StocksATerre>()
            .add_message::<StocksDeLieu>()
            .add_message::<StocksDeSoute>()
            .add_message::<StocksDeConstruction>()
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(crate::unites::Deploiement))
            .add_systems(
                FixedUpdate,
                (ouvrir_soutes, suivre_navires, ouvrir_lieux, deposer_fret)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(DepotsPrets)
                    .before(Service),
            )
            .add_systems(FixedUpdate, servir.in_set(Phase::Logistique).in_set(Service))
            .add_systems(
                FixedUpdate,
                (manutentionner, emballage::emballer, emballage::transvaser)
                    .chain()
                    .in_set(Phase::Logistique)
                    .after(Service)
                    .after(crate::constructions::Travaux),
            )
            .add_systems(
                FixedUpdate,
                deposer_corps.in_set(Phase::Logistique).after(emballage::transvaser).after(crate::corps::Ramassage),
            )
            .init_resource::<Incineres>()
            .add_systems(
                FixedUpdate,
                (
                    (deposer_a_terre, lieux::deposer, remplir_soutes, batis::remplir).chain().in_set(MisesAuSol),
                    traitement::apporter_corps,
                    traitement::decharger_corps,
                    batis::fermer_depots,
                    ouvrir_depots,
                    traitement::traiter,
                )
                    .chain()
                    .in_set(Phase::Logistique)
                    .after(deposer_corps)
                    .after(crate::quais::Debarquements)
                    .after(crate::constructions::Travaux),
            )
            .add_systems(FixedUpdate, retirer_vides.in_set(Phase::Nettoyage));
    }
}

/// Fret du type d'une unité, si c'est un véhicule logistique.
pub fn fret(catalogue: &Catalogue, u: &Unite) -> Option<Fret> {
    catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).and_then(|v| v.fret)
}

/// Ce qu'il faut pour refaire la dotation complète d'un groupe (ordre `Ravitailler`) : les
/// munitions des armes de ses membres, les provisions de ses soldats (D-05) et le carburant de
/// ses véhicules, sauf `sauf` (le véhicule logistique lui-même). Ressource → quantité.
pub fn dotation_du_groupe<'a>(
    catalogue: &Catalogue,
    membres: impl Iterator<Item = &'a Unite>,
    sauf: u32,
) -> BTreeMap<IdRessource, f32> {
    let mut v = BTreeMap::new();
    for u in membres.filter(|u| u.numero != sauf) {
        let Some(t) = catalogue.unite(u.genre) else { continue };
        for d in &t.armes {
            let Some(a) = catalogue.arme(d.arme) else { continue };
            for (m, &k) in a.munitions.iter().zip(&d.coups) {
                *v.entry(m.ressource).or_insert(0.0) += k as f32;
            }
        }
        if let Some(m) = &t.vehicule {
            *v.entry(m.carburant).or_insert(0.0) += m.reservoir;
        }
        if let (Some(i), Some(r), Some(repas)) = (&t.inventaire, catalogue.sante(), catalogue.repas(t)) {
            for (x, q) in i.provisions.par_ressource(r, repas) {
                *v.entry(x).or_insert(0.0) += q;
            }
        }
    }
    v.retain(|_, q| *q > 0.0);
    v
}

/// Leur cargaison aux véhicules logistiques et aux avions de transport qui viennent d'être déployés : la
/// dotation du type, ou rien.
fn equiper(
    catalogue: Res<Catalogue>,
    nouveaux: Query<(Entity, &Unite), Without<Cargaison>>,
    aeronefs: Query<(Entity, &Aeronef), Without<Cargaison>>,
    mut commands: Commands,
) {
    for (e, u) in &nouveaux {
        let vehicule = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref());
        if let Some(v) = vehicule.filter(|v| v.fret.is_some()) {
            commands.entity(e).insert(Cargaison { lots: v.dotation.clone(), ..Cargaison::default() });
        }
    }
    for (e, a) in &aeronefs {
        if catalogue.aeronef(a.genre).is_some_and(|t| t.fret.is_some()) {
            commands.entity(e).insert(Cargaison::default());
        }
    }
}

/// À l'arrêt.
fn a_l_arret(m: &Mobile) -> bool {
    m.vitesse[0].hypot(m.vitesse[1]) < ARRET
}

/// Rangs d'une liste rangés par tile de leur position : une demande ne regarde que ceux des
/// tiles à sa portée, au lieu de toute la liste (comme un index de base de données).
struct ParTile(std::collections::HashMap<TileId, Vec<usize>>);

impl ParTile {
    fn new(positions: impl IntoIterator<Item = Pos>) -> ParTile {
        let mut t: std::collections::HashMap<TileId, Vec<usize>> = Default::default();
        for (k, p) in positions.into_iter().enumerate() {
            t.entry(p.tile).or_default().push(k);
        }
        ParTile(t)
    }

    /// Rangs, croissants, de ceux des tiles que touche le carré de côté 2 `r` autour de `p` :
    /// tous ceux à moins de `r`, et d'autres, que la distance écarte ensuite.
    fn autour(&self, p: Pos, r: f32) -> Vec<usize> {
        let plage = |i: i32, l: f32| {
            let x = f64::from(l) + f64::from(TILE_SIZE / 2.0);
            let bout = |v: f64| (v / f64::from(TILE_SIZE)).floor() as i32;
            i + bout(x - f64::from(r))..=i + bout(x + f64::from(r))
        };
        let mut v = Vec::new();
        for ix in plage(p.tile.ix, p.local[0]) {
            for iy in plage(p.tile.iy, p.local[1]) {
                v.extend(self.0.get(&TileId { ix, iy }).into_iter().flatten());
            }
        }
        v.sort_unstable();
        v
    }
}

/// Sert les demandes dans l'ordre des demandeurs : au premier dépôt à portée qui a la
/// ressource, sinon au premier véhicule logistique à l'arrêt à portée qui en porte ; à défaut, son secours
/// de même. Dépôts et véhicules sont rangés par tile : une demande ne regarde que ceux de sa portée.
#[allow(clippy::too_many_arguments)]
fn servir(
    mut lues: MessageReader<Demande>,
    mut rendus: MessageReader<Rendu>,
    mut depots: Query<&mut Depot>,
    mut mobiles: Query<(&Unite, &Mobile, &mut Cargaison)>,
    mut livraisons: MessageWriter<Livraison>,
    mut repris: MessageWriter<Repris>,
) {
    // Bombes rendues : au premier dépôt utilisable à portée, par numéro.
    let mut rendus: Vec<&Rendu> = rendus.read().collect();
    if !rendus.is_empty() {
        rendus.sort_by_key(|r| r.demandeur);
        let mut liste: Vec<Mut<Depot>> = depots.iter_mut().collect();
        liste.sort_by_key(|d| d.numero);
        for r in rendus {
            if let Some(d) =
                liste.iter_mut().find(|d| d.libre && d.traites.is_none() && d.pos.distance(r.pos) <= d.rayon)
            {
                d.ajouter(r.ressource, r.quantite);
                repris.write(Repris { demandeur: r.demandeur, ressource: r.ressource, quantite: r.quantite });
            }
        }
    }
    let mut demandes: Vec<&Demande> = lues.read().collect();
    if demandes.is_empty() {
        return;
    }
    demandes.sort_by_key(|d| d.demandeur);
    let mut liste: Vec<Mut<Depot>> = depots.iter_mut().collect();
    liste.sort_by_key(|d| d.numero);
    let mut vehicules: Vec<_> = mobiles.iter_mut().filter(|(_, m, _)| a_l_arret(m)).collect();
    vehicules.sort_by_key(|(u, ..)| u.numero);
    let (index_depots, index_vehicules) =
        (ParTile::new(liste.iter().map(|d| d.pos)), ParTile::new(vehicules.iter().map(|(_, m, _)| m.pos)));
    let rayon_depots = liste.iter().map(|d| d.rayon).fold(0.0f32, f32::max);
    for d in demandes {
        if d.quantite.is_nan() || d.quantite <= 0.0 {
            continue;
        }
        let portee = |rayon: f32| rayon.max(d.portee);
        for ressource in std::iter::once(d.ressource).chain(d.secours) {
            let mut donne = 0.0;
            for k in index_depots.autour(d.pos, portee(rayon_depots)) {
                let depot = &mut liste[k];
                let interdit = !depot.libre || depot.navire.is_some() && !matches!(d.demandeur, Demandeur::Unite(_));
                if interdit || depot.pos.distance(d.pos) > portee(depot.rayon) || depot.disponible(ressource) <= 0.0 {
                    continue;
                }
                donne = depot.puiser(ressource, d.quantite);
                break;
            }
            if donne == 0.0 {
                for k in index_vehicules.autour(d.pos, portee(RAYON_MOBILE)) {
                    let (u, m, c) = &mut vehicules[k];
                    let soi = d.demandeur == Demandeur::Unite(u.numero);
                    if soi || m.pos.distance(d.pos) > portee(RAYON_MOBILE) || c.disponible(ressource) <= 0.0 {
                        continue;
                    }
                    donne = c.puiser(ressource, d.quantite);
                    break;
                }
            }
            if donne > 0.0 {
                livraisons.write(Livraison { demandeur: d.demandeur, ressource, quantite: donne });
                break;
            }
        }
    }
}

/// Chargement au dépôt A et déchargement en B des véhicules, puis des avions de transport,
/// qui en sont à cette étape, à leur débit, par numéro croissant ; une étape finie s'annonce
/// par un [`EtapeFinie`].
#[allow(clippy::too_many_arguments)]
fn manutentionner(
    catalogue: Res<Catalogue>,
    mut prochain: ResMut<ProchainDepot>,
    mut vehicules: Query<(&Unite, &Mobile, &Ordre, &mut Cargaison), Without<Aeronef>>,
    mut aeronefs: Query<(&Aeronef, &Vol, &MissionFret, &NavetteLargage, &mut Cargaison), Without<Unite>>,
    membres: Query<&Unite>,
    chantiers: Query<&crate::constructions::Construction>,
    mut depots: Query<&mut Depot>,
    mut finies: MessageWriter<EtapeFinie>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> = vehicules
        .iter_mut()
        .filter(|(_, _, o, _)| {
            matches!(
                o,
                Ordre::Charger { etape: Etape::Chargement | Etape::Dechargement, .. }
                    | Ordre::Ravitailler { etape: EtapeRavitaillement::Chargement, .. }
                    | Ordre::Approvisionner { etape: EtapeAppro::Chargement | EtapeAppro::Dechargement, .. }
            )
        })
        .collect();
    let mut avions: Vec<_> = aeronefs
        .iter_mut()
        .filter(|(_, _, m, n, _)| {
            m.0.is_some_and(|m| matches!(m.etape, Etape::Chargement | Etape::Dechargement))
                || n.0.as_ref().is_some_and(|r| r.etape == EtapeRotation::Chargement)
        })
        .collect();
    if liste.is_empty() && avions.is_empty() {
        return;
    }
    liste.sort_by_key(|(u, ..)| u.numero);
    avions.sort_by_key(|(a, ..)| a.numero);
    let mut stocks: Vec<Mut<Depot>> = depots.iter_mut().collect();
    stocks.sort_by_key(|d| d.numero);
    let (mut fins, mut nouveaux) = (Vec::new(), Vec::new());
    let mut ctx = Contexte {
        catalogue: &catalogue,
        stocks: &mut stocks,
        prochain: &mut prochain,
        finies: &mut fins,
        nouveaux: &mut nouveaux,
    };
    for (u, m, ordre, c) in liste.iter_mut() {
        // Approvisionner : ce qui manque aux chantiers de la zone, une ressource à la fois.
        if let Ordre::Approvisionner { zone, rayon, depot, etape, depuis, .. } = **ordre {
            let Some(f) = fret(ctx.catalogue, u) else { continue };
            c.commencer(depuis);
            let appro = chantiers::Appro { zone: (zone, rayon), depot, etape, depuis };
            chantiers::approvisionner(&mut ctx, (u.numero, m.pos), &f, c, appro, &chantiers);
            continue;
        }
        // Ravitailler : de quoi refaire la dotation complète du groupe, une ressource à la fois.
        if let Ordre::Ravitailler { groupe, depot, depuis, .. } = **ordre {
            let Some(f) = fret(ctx.catalogue, u) else { continue };
            let fin = EtapeFinie { unite: u.numero, depuis };
            // Sans la marquer changée tant qu'il attend.
            if c.transfert.0 != depuis {
                c.commencer(depuis);
            }
            let Some(d) =
                ctx.stocks.iter_mut().find(|d| d.numero == depot && d.libre && m.pos.distance(d.pos) <= d.rayon)
            else {
                ctx.finies.push(fin);
                continue;
            };
            let voulu = dotation_du_groupe(ctx.catalogue, membres.iter().filter(|x| x.formation == groupe), u.numero);
            let suivante = voulu.iter().find_map(|(&r, &q)| {
                let manque = (q - c.disponible(r)).min(c.place(ctx.catalogue, &f, r)).min(d.disponible(r));
                (manque > VIDE).then_some((r, manque))
            });
            let Some((r, manque)) = suivante else {
                // Rien chargé et rien à bord pour le groupe : il attend au dépôt qu'il y en ait.
                let rien = c.transfert.1 <= VIDE && voulu.keys().all(|&r| c.disponible(r) <= VIDE);
                if !rien {
                    info!("véhicule {} : chargé au dépôt {depot} pour le groupe {groupe} : {:?}", u.numero, c.tout());
                    ctx.finies.push(fin);
                }
                continue;
            };
            let pris = d.puiser(r, emballage::debits(ctx.catalogue, &f, r).vrac.min(manque));
            c.ajouter(ctx.catalogue, &f, r, pris);
            c.transfert.1 += pris;
            continue;
        }
        let Ordre::Charger { depot, ressource, quantite, vers, etape, depuis, navette, .. } = **ordre else { continue };
        let Some(f) = fret(ctx.catalogue, u) else { continue };
        let travail = Travail { depot, ressource, quantite, vers, etape, depuis, navette, mobile: true };
        manutention(&mut ctx, ("véhicule", u.numero), m.pos, &f, c, travail);
    }
    // Avions de transport (D-03) : posés, comme un véhicule à l'arrêt ; jamais en dépôt mobile.
    for (a, vol, mission, navette, c) in avions.iter_mut() {
        let Some(t) = ctx.catalogue.aeronef(a.genre) else { continue };
        let Some(f) = t.fret else { continue };
        if let (Some(r), Some(l)) = (&navette.0, t.largage) {
            charger_plateformes(&mut ctx, (a.numero, vol.pos), &f, l.charge, c, r);
            continue;
        }
        let Some(mi) = mission.0 else { continue };
        let travail = Travail {
            depot: mi.depot,
            ressource: mi.ressource,
            quantite: mi.quantite,
            vers: mi.vers,
            etape: mi.etape,
            depuis: mi.depuis,
            navette: false,
            mobile: false,
        };
        manutention(&mut ctx, ("aéronef", a.numero), vol.pos, &f, c, travail);
    }
    finies.write_batch(fins);
    for d in nouveaux {
        commands.spawn(d);
    }
}

/// Un tick de chargement d'une navette de largage (D-05) : l'avion `qui` (numéro, position)
/// remplit ses plateformes de `charge` kg au débit de son fret `f`, une à la fois
/// ([`plateformes::a_charger`]) ; [`EtapeFinie`] quand il n'a plus de place ou que le dépôt n'a plus rien
/// pour lui.
fn charger_plateformes(
    ctx: &mut Contexte,
    qui: (u32, Pos),
    f: &Fret,
    charge: f32,
    c: &mut Cargaison,
    r: &crate::aeronefs::navette::Rotation,
) {
    let (numero, pos) = qui;
    let depot = ctx.stocks.iter_mut().find(|d| d.numero == r.depot && d.libre && pos.distance(d.pos) <= d.rayon);
    let suite = depot.and_then(|d| {
        let x = plateformes::a_charger(ctx.catalogue, f, c, d, &r.ressources, r.suivante, charge)?;
        Some((d, x))
    });
    let Some((d, (ressource, manque))) = suite else {
        ctx.finies.push(EtapeFinie { unite: numero, depuis: r.depuis });
        return;
    };
    let pris = d.puiser(ressource, emballage::debits(ctx.catalogue, f, ressource).vrac.min(manque));
    c.ajouter(ctx.catalogue, f, ressource, pris);
}

/// Ce que la manutention partage d'un porteur à l'autre pendant un tick : les étapes finies
/// et les dépôts au sol nés sont écrits après la boucle.
struct Contexte<'a, 'b> {
    catalogue: &'a Catalogue,
    stocks: &'a mut [Mut<'b, Depot>],
    prochain: &'a mut ProchainDepot,
    finies: &'a mut Vec<EtapeFinie>,
    nouveaux: &'a mut Vec<Depot>,
}

/// Une étape de manutention d'un ordre `Charger` (D-03).
struct Travail {
    depot: u32,
    ressource: IdRessource,
    quantite: f32,
    vers: Destination,
    etape: Etape,
    depuis: u64,
    navette: bool,
    /// Il peut servir de dépôt mobile (un véhicule) : « décharger auprès d'une unité », c'est
    /// rester près d'elle ; sinon (un avion), c'est décharger là où il est, comme en un point.
    mobile: bool,
}

/// Un tick de manutention d'un ordre `Charger`, au débit du fret `f` du porteur `qui`
/// (en `pos`) : chargement au dépôt A, ou déchargement à destination ; [`EtapeFinie`] à la fin.
fn manutention(ctx: &mut Contexte, qui: (&str, u32), pos: Pos, f: &Fret, c: &mut Cargaison, travail: Travail) {
    let Travail { depot, ressource, quantite, vers, etape, depuis, navette, mobile } = travail;
    let (quoi, numero) = qui;
    let catalogue = ctx.catalogue;
    if catalogue.ressource(ressource).is_none() {
        return;
    }
    c.commencer(depuis);
    let debits = emballage::debits(catalogue, f, ressource);
    let fin = EtapeFinie { unite: numero, depuis };
    match etape {
        Etape::Chargement => {
            let voulu = if quantite > 0.0 { quantite - c.transfert.1 } else { f32::INFINITY };
            let place = c.place(catalogue, f, ressource);
            let Some(d) = ctx.stocks.iter_mut().find(|d| d.numero == depot) else {
                ctx.finies.push(fin);
                return;
            };
            let a_portee = d.libre && pos.distance(d.pos) <= d.rayon;
            let mut contenu = if a_portee { d.parts(ressource) } else { Parts::default() };
            // Vers une unité, il la ravitaille en dépôt mobile : ni palettes ni conteneurs, à
            // ouvrir d'abord.
            if mobile && matches!(vers, Destination::Unite(_)) {
                contenu.palettes = 0.0;
            } else if a_portee && let Some(k) = conteneurs::a_prendre(d, c, catalogue, f, ressource, voulu) {
                if c.avancer_geste(f.levage) {
                    let pris = d.conteneurs.remove(k);
                    c.transfert.1 += pris.quantite(ressource);
                    c.conteneurs.push(pris);
                }
                return;
            }
            // Le conteneur qu'il prenait n'est plus là : le prochain geste repart de zéro.
            c.geste = 0.0;
            let contenu = emballage::chargeable(catalogue, ressource, contenu, c.parts(ressource), place);
            let (pris, sans_emploi) = emballage::prises(contenu, debits, voulu.min(place));
            d.retirer_parts(ressource, pris);
            c.ajouter_parts(catalogue, f, ressource, pris);
            c.transfert.1 += pris.total();
            // Fini : la quantité voulue, le plein, ou plus rien à prendre ; en navette, il
            // attend au dépôt d'avoir quelque chose à porter.
            let attend = navette && c.transfert.1 <= VIDE && place > VIDE;
            if !attend && (sans_emploi > 0.0 || voulu - pris.total() <= VIDE) {
                info!("{quoi} {numero} : {:.1} chargés au dépôt {depot}", c.transfert.1);
                ctx.finies.push(fin);
            }
        }
        Etape::Dechargement => {
            let pose = match vers {
                // Auprès d'une unité : il reste là, dépôt mobile ; en navette, jusqu'à être vide.
                Destination::Unite(_) if mobile => {
                    if !navette || c.disponible(ressource) <= VIDE {
                        ctx.finies.push(fin);
                    }
                    return;
                }
                // Il garde tout à bord.
                Destination::ABord => {
                    ctx.finies.push(fin);
                    return;
                }
                Destination::Depot(n) => Some(n),
                Destination::Point(_) | Destination::Unite(_) => None,
            };
            if let Some(k) = conteneurs::a_poser(c, ressource) {
                if c.avancer_geste(f.levage) {
                    let x = c.conteneurs.remove(k);
                    c.transfert.1 += x.quantite(ressource);
                    deposer(ctx, qui, pos, (pose, mobile), |d| d.conteneurs.push(x));
                }
            } else {
                let (donne, _) = emballage::prises(c.parts(ressource), debits, f32::INFINITY);
                c.retirer_parts(ressource, donne);
                c.transfert.1 += donne.total();
                if donne.total() > 0.0 {
                    deposer(ctx, qui, pos, (pose, mobile), |d| d.ajouter_parts(ressource, donne));
                }
            }
            if c.quantite(ressource) <= VIDE && conteneurs::a_poser(c, ressource).is_none() {
                info!("{quoi} {numero} : {:.1} déchargés", c.transfert.1);
                ctx.finies.push(fin);
            }
        }
        Etape::VersA | Etape::VersB => {}
    }
}

/// Pose à destination ce que `poser` ajoute à un dépôt : le dépôt visé, s'il est à portée du
/// porteur `qui` (en `pos`) ou si celui-ci est `mobile` ; en un point, celui où il se trouve.
/// Hors d'un dépôt, ou si celui qui était visé a disparu, un dépôt au sol naît sous lui.
fn deposer(
    ctx: &mut Contexte,
    (quoi, numero): (&str, u32),
    pos: Pos,
    (vise, mobile): (Option<u32>, bool),
    poser: impl FnOnce(&mut Depot),
) {
    let ici = |d: &Depot| d.pos.distance(pos) <= d.rayon;
    let cible = ctx.stocks.iter_mut().find(|d| match vise {
        Some(n) => d.numero == n && d.libre && (mobile || ici(d)),
        None => d.libre && ici(d),
    });
    if let Some(d) = cible {
        poser(d);
        return;
    }
    let n = ctx.prochain.0;
    ctx.prochain.0 += 1;
    info!("dépôt au sol {n} posé par le {quoi} {numero}");
    let mut d = Depot::au_sol(n, pos, Vec::new());
    poser(&mut d);
    ctx.nouveaux.push(d);
}

/// Les corps ramassés (A-16) vont au tas de leur zone : le dépôt au sol le plus proche à moins
/// de [`RAYON_SOL`] du centre, ou un nouveau.
fn deposer_corps(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<crate::corps::CorpsRamasses>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot>,
    mut commands: Commands,
) {
    let ramasses: Vec<_> = lus.read().copied().collect();
    let Some(r) = catalogue.sante().map(|s| s.corps).filter(|_| !ramasses.is_empty()) else { return };
    let mut liste: Vec<Mut<Depot>> = depots.iter_mut().filter(|d| d.sol).collect();
    liste.sort_by_key(|d| d.numero);
    let mut nouveaux: Vec<Depot> = Vec::new();
    for x in ramasses {
        let q = f32::from(x.nombre);
        if let Some(d) = liste.iter_mut().find(|d| d.pos.distance(x.zone) <= RAYON_SOL) {
            d.ajouter(r, q);
        } else if let Some(d) = nouveaux.iter_mut().find(|d| d.pos.distance(x.zone) <= RAYON_SOL) {
            d.ajouter(r, q);
        } else {
            let numero = prochain.0;
            prochain.0 += 1;
            info!("tas de corps {numero} commencé");
            nouveaux.push(Depot::au_sol(numero, x.zone, vec![(r, q)]));
        }
    }
    for d in nouveaux {
        commands.spawn(d);
    }
}

/// Une fois par seconde, chaque construction bâtie qui a un dépôt et ne l'a pas encore ouvert en
/// reçoit un, vide, à son centre : dépôt de carburant ou de munitions (D-05), incinérateur ou fosse
/// commune (A-16), où l'on porte les corps.
fn ouvrir_depots(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    constructions: Query<&crate::constructions::Construction>,
    depots: Query<&Depot>,
    mut prochain: ResMut<ProchainDepot>,
    mut commands: Commands,
) {
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    let ouverts: std::collections::BTreeSet<u32> = depots.iter().filter_map(|d| d.construction).collect();
    let mut nouveaux: Vec<_> = constructions
        .iter()
        .filter(|c| c.batie() && !ouverts.contains(&c.numero))
        .filter_map(|c| {
            let t = catalogue.construction(c.genre)?;
            let traites = t.traitement.map(|x| Traites::neuf(x.capacite));
            let rayon = if traites.is_some() { RAYON_SOL } else { t.depot? };
            Some((c.numero, c.pos, rayon, traites))
        })
        .collect();
    nouveaux.sort_by_key(|x| x.0);
    for (construction, pos, rayon, traites) in nouveaux {
        let numero = prochain.0;
        prochain.0 += 1;
        info!("construction {construction} : dépôt {numero} ouvert");
        let construction = Some(construction);
        commands.spawn(Depot { construction, traites, ..Depot::fixe(numero, pos, rayon, Vec::new()) });
    }
}

/// Une fois par seconde, la soute d'aviation de chaque navire à flot que le scénario a approvisionné
/// devient un dépôt qui couvre son pont d'envol (PHA).
fn ouvrir_soutes(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    navires: Query<(&Navire, &Nage)>,
    depots: Query<&Depot>,
    mut prochain: ResMut<ProchainDepot>,
    mut commands: Commands,
) {
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    let Some(s) = scenario.0.as_ref() else { return };
    let ouvertes: std::collections::BTreeSet<u32> = depots.iter().filter_map(|d| d.navire).collect();
    let mut nouvelles: Vec<_> = navires
        .iter()
        .filter(|(n, _)| !ouvertes.contains(&n.numero))
        .filter_map(|(n, x)| {
            let stocks = &s.navires.get(usize::from(n.rang))?.aviation;
            let t = catalogue.navire(n.genre).filter(|t| t.pont.is_some() && !stocks.is_empty())?;
            Some((n.numero, x.pos, t.longueur / 2.0, stocks.clone()))
        })
        .collect();
    nouvelles.sort_by_key(|x| x.0);
    for (navire, pos, rayon, stocks) in nouvelles {
        let numero = prochain.0;
        prochain.0 += 1;
        info!("navire {navire} : soute d'aviation, dépôt {numero}");
        commands.spawn(Depot { navire: Some(navire), ..Depot::fixe(numero, pos, rayon, stocks) });
    }
}

/// Range dans les soutes d'aviation ce qu'on leur livre.
fn remplir_soutes(mut lus: MessageReader<StocksDeSoute>, mut depots: Query<&mut Depot>) {
    for x in lus.read() {
        if let Some(mut d) = depots.iter_mut().find(|d| d.navire == Some(x.navire)) {
            x.stocks.iter().for_each(|&(r, q)| d.ajouter(r, q));
        }
    }
}

/// Les soutes d'aviation suivent leur navire ; en haute mer avec lui (G-01), elles sont fermées.
fn suivre_navires(navires: Query<(&Navire, &Nage)>, mut depots: Query<&mut Depot>) {
    for mut d in &mut depots {
        let Some(n) = d.navire else { continue };
        let ou = navires.iter().find(|(x, _)| x.numero == n).map(|(_, x)| x.pos);
        let (pos, libre) = (ou.unwrap_or(d.pos), ou.is_some());
        if d.pos != pos || d.libre != libre {
            (d.pos, d.libre) = (pos, libre);
        }
    }
}

/// Période de l'ouverture des lieux (ticks) : 1 s.
const PERIODE_LIEUX: u64 = crate::app::secondes(1);

/// Une fois par seconde, les stocks d'un lieu s'ouvrent quand il a sa garnison ([`Tenue`]), et se
/// ferment dès qu'il ne l'a plus. Une mairie s'en passe : elle est reprise quand sa tile est active et qu'aucun zombie
/// n'est dans son rayon ; perdue sinon. Reprise, elle le reste quand sa tile s'endort, tant qu'aucun
/// zombie n'y vient (A-14). Ses stocks ne servent qu'une fois reprise, et debout ([`crate::mairies`]).
fn ouvrir_lieux(
    tick: Res<Tick>,
    (tenue, presence): (Tenue, Presence),
    ruines: Res<Ruines>,
    mut depots: Query<&mut Depot>,
) {
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    for mut d in &mut depots {
        if d.lieu.is_none() && !d.mairie {
            continue;
        }
        let reprise = || {
            let debout = !ruines.mairies.contains_key(&d.numero);
            debout && presence.toujours_tenu(d.pos, d.rayon, d.libre)
        };
        let libre = d.lieu.is_none_or(|k| tenue.tenu(k)) && (!d.mairie || reprise());
        if d.libre != libre {
            if d.mairie {
                info!("mairie {} {}", d.numero, if libre { "reprise" } else { "perdue" });
            }
            d.libre = libre;
        }
    }
}

/// Les plateformes de largage arrivées au sol (D-05) : chacune un dépôt au sol qui porte sa
/// cargaison ; vidé, il disparaît, la plateforme reste ([`crate::largages`]). Tombée à portée de
/// main d'un dépôt au sol, sa cargaison s'y ajoute : une navette ne couvre pas sa zone de dépôts.
fn deposer_fret(
    catalogue: Res<Catalogue>,
    mut lues: MessageReader<crate::largages::PlateformeAuSol>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot>,
    mut commands: Commands,
) {
    let corps = catalogue.sante().map(|s| s.corps);
    for p in lues.read() {
        // Jamais sur un tas de corps.
        let proche = depots
            .iter_mut()
            .filter(|d| d.sol && d.pos.distance(p.pos) <= RAYON_SOL)
            .filter(|d| corps.is_none_or(|r| d.quantite(r) <= 0.0))
            .min_by(|a, b| a.pos.distance(p.pos).total_cmp(&b.pos.distance(p.pos)).then(a.numero.cmp(&b.numero)));
        if let Some(mut d) = proche {
            d.ajouter(p.ressource, p.quantite);
            continue;
        }
        let numero = prochain.0;
        prochain.0 += 1;
        commands.spawn(Depot::au_sol(numero, p.pos, vec![(p.ressource, p.quantite)]));
    }
}

/// Les stocks laissés à terre ([`StocksATerre`]) vont chacun au dépôt au sol le plus proche, à leur portée,
/// jamais sur un tas de corps ; sinon, ils en ouvrent un.
fn deposer_a_terre(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<StocksATerre>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot>,
    mut commands: Commands,
) {
    if lus.is_empty() {
        return;
    }
    let corps = catalogue.sante().map(|s| s.corps);
    let mut liste: Vec<Mut<Depot>> =
        depots.iter_mut().filter(|d| d.sol && corps.is_none_or(|r| d.quantite(r) <= 0.0)).collect();
    liste.sort_by_key(|d| d.numero);
    let mut nouveaux: Vec<Depot> = Vec::new();
    for x in lus.read() {
        let proche = liste
            .iter_mut()
            .map(|d| &mut **d)
            .chain(nouveaux.iter_mut())
            .map(|d| (d.pos.distance(x.pos), d))
            .filter(|(m, _)| *m <= x.portee)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.numero.cmp(&b.1.numero)));
        if let Some((_, d)) = proche {
            for &(r, q) in &x.stocks {
                d.ajouter(r, q);
            }
            continue;
        }
        let numero = prochain.0;
        prochain.0 += 1;
        info!("dépôt au sol {numero} ouvert en ({}, {})", x.pos.tile.ix, x.pos.tile.iy);
        nouveaux.push(Depot::au_sol(numero, x.pos, x.stocks.clone()));
    }
    commands.spawn_batch(nouveaux);
}

/// Les dépôts au sol vides disparaissent.
fn retirer_vides(depots: Query<(Entity, &Depot)>, mut commands: Commands) {
    for (e, d) in &depots {
        if d.sol && d.conteneurs.is_empty() && d.stocks.iter().all(|(_, q)| *q <= VIDE) {
            commands.entity(e).despawn();
        }
    }
}

impl crate::etat::Identite for Depot {
    fn numero(&self) -> u32 {
        self.numero
    }
}

crate::etat::format::sauver_newtype!(ProchainDepot);
crate::etat::format::sauver_struct!(Depot {
    numero,
    pos,
    rayon,
    stocks,
    emballes,
    conteneurs,
    sol,
    lieu,
    mairie,
    libre,
    construction,
    traites,
    navire
});
crate::etat::format::sauver_struct!(EtapeFinie { unite, depuis });
crate::etat::format::sauver_struct!(Cargaison { lots, citerne, emballes, conteneurs, transfert, geste });

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::rng::hash3;

    #[test]
    fn l_index_par_tile_trouve_tout_ce_qui_est_a_portee() {
        let pos = |k: u64| Pos {
            tile: TileId { ix: 140 + (hash3(k, 1, 0) % 4) as i32, iy: 6828 + (hash3(k, 2, 0) % 3) as i32 },
            local: [(hash3(k, 3, 0) % 1001) as f32 - 500.0, (hash3(k, 4, 0) % 1001) as f32 - 500.0],
        };
        let liste: Vec<Pos> = (0..500).map(pos).collect();
        let index = ParTile::new(liste.iter().copied());
        for k in 1000..1300 {
            let (p, r) = (pos(k), [25.0, 300.0, 1200.0][(k % 3) as usize]);
            let attendu: Vec<usize> = (0..liste.len()).filter(|&i| liste[i].distance(p) <= r).collect();
            let trouves: Vec<usize> = index.autour(p, r).into_iter().filter(|&i| liste[i].distance(p) <= r).collect();
            assert_eq!(trouves, attendu, "{p:?} à {r} m");
        }
    }
}
