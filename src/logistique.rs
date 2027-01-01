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
//!   chargement : il garde tout à bord, jusqu'à un ordre `Decharger`, qui vide sa cargaison.
//!
//! - **Approvisionnement des chantiers** ([`chantiers`], ordre permanent `Approvisionner`, D-03).
//!
//! - **Emballage** ([`emballage`]) : caisses et palettes d'un stock ou d'une cargaison ; les
//!   dépôts ne distribuent pas ce qui est sur palettes.
//!
//! - **Stock** ([`stock`]) : ce que gardent un dépôt, les cales d'un navire et les wagons d'un train, et ce qui passe de
//!   l'un à l'autre sans perdre son emballage ; le **fret** est servi après toutes les demandes ([`fret_servi`]).
//!
//! - **Dépôts ouverts et fermés** ([`ouverture`]) : seuls les ouverts servent.
//!
//! - **Constructions disparues** ([`batis`]) : leurs matériaux et leur dépôt restent au sol.
//!
//! - **Travaux de mécanicien** ([`travail`]) : les pièces d'une réparation ou d'un entretien, prises à mesure.
//!
//! - **Conteneurs** ([`conteneurs`]) : des palettes de plusieurs ressources, portées ensemble par
//!   un camion à bras.
//!
//! - **Ajustements** ([`ajustements`]) : ce que l'administrateur change d'un stock.
//!
//! Viendra la production (A-09).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{Catalogue as Donnees, Fret, IdRessource, UniteCompte};
use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::Destination;

use crate::aeronefs::navette::{EtapeRotation, NavetteLargage};
use crate::aeronefs::{Aeronef, MissionFret, Prise, Vol};
use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::lieux::Lieux;
use crate::unites::{Etape, EtapeAppro, EtapeRavitaillement, EtapeTravail, Mobile, Ordre, Unite};

pub mod ajustements;
mod batis;
pub mod chantiers;
pub mod conteneurs;
pub mod emballage;
pub mod feu;
mod fret_servi;
mod lieux;
mod ouverture;
pub mod plateformes;
pub mod stock;
pub mod traitement;
pub mod travail;
mod vues;

pub use ajustements::AjustementStock;
pub use conteneurs::Conteneur;
pub use emballage::{Emballe, Parts};
pub use fret_servi::{DemandeDeFret, LivraisonDeFret};
pub use lieux::{disponibles, reunis};
pub use ouverture::{Depots, Ferme};
pub use stock::{Manutention, Stock};
pub use traitement::{Incineres, Traites};
pub use vues::{conteneurs_vus, emballes_vus, lots_vus};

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
    /// Ce qu'il garde.
    pub stock: Stock,
    /// Dépôt au sol, né d'un déchargement : il disparaît une fois vide.
    pub sol: bool,
    /// Lieu dont ce sont les stocks (LOCATIONS, son indice dans [`Lieux`]).
    pub lieu: Option<u32>,
    /// Dépôt d'une mairie : utilisable seulement reprise ([`Ferme`]).
    pub mairie: bool,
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
            stock: stocks.into(),
            sol: false,
            lieu: None,
            mairie: false,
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
        self.stock.quantite(r)
    }
}

/// Numéro du prochain dépôt (au sol).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProchainDepot(pub u32);

/// Cargaison d'un véhicule logistique.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Cargaison {
    /// Plateau.
    pub stock: Stock,
    /// Citerne : un liquide à la fois, en vrac.
    pub citerne: Option<(IdRessource, f32)>,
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
        self.stock.quantite(r) + self.en_vrac(r)
    }

    /// Quantité de `r` en citerne.
    fn en_vrac(&self, r: IdRessource) -> f32 {
        self.citerne.filter(|c| c.0 == r).map_or(0.0, |c| c.1)
    }

    /// Masse (kg), citerne et conteneurs compris.
    pub fn masse(&self, catalogue: &Donnees) -> f32 {
        self.stock.masse(catalogue) + stock::masse(catalogue, self.citerne.as_slice())
    }

    /// Volume du plateau (L), conteneurs compris.
    pub fn volume(&self, catalogue: &Donnees) -> f32 {
        let lots = self.stock.lots.iter().map(|&(r, q)| catalogue.ressource(r).map_or(0.0, |t| t.volume * q));
        lots.chain(self.stock.conteneurs.iter().map(|k| k.porte(catalogue).volume)).sum()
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
            ajouter(&mut self.stock.lots, r, q);
        }
    }

    /// Prend jusqu'à `q` de `r` à la citerne ; rend ce qui a été pris.
    fn tirer(&mut self, r: IdRessource, q: f32) -> f32 {
        let v = self.en_vrac(r);
        let pris = v.min(q).max(0.0);
        if pris > 0.0 {
            self.citerne = (v - pris > VIDE).then_some((r, v - pris));
        }
        pris
    }

    /// Retire jusqu'à `q` de `r`, la citerne d'abord, les palettes en dernier ; rend ce qui a été
    /// retiré.
    pub fn retirer(&mut self, r: IdRessource, q: f32) -> f32 {
        let tire = self.tirer(r, q);
        tire + self.stock.retirer(r, q - tire)
    }

    /// Lots, plateau et citerne réunis, ressources strictement croissantes.
    pub fn tout(&self) -> Vec<(IdRessource, f32)> {
        let mut v = self.stock.lots.clone();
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
    /// Ce qu'on y laisse, tel qu'il est emballé.
    pub stock: Stock,
}

/// Des stocks laissés dans un lieu (phase Logistique, avant [`MisesAuSol`]) : ce qu'une usine a produit (A-09),
/// un arrivage (G-03), le fret d'un navire ou d'un train. Ils vont au dépôt du lieu, qui s'ouvre s'il n'en a pas.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct StocksDeLieu {
    /// Indice du lieu dans [`Lieux`].
    pub lieu: u32,
    /// Ce qu'on y laisse, tel qu'il est emballé.
    pub stock: Stock,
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
            .inscrire_composant::<Depot, Ferme>("logistique.fermes")
            .inscrire_composant::<Unite, Cargaison>("logistique.cargaison")
            .inscrire_ressource::<ProchainDepot>("logistique.prochain")
            .inscrire_ressource::<Incineres>("logistique.incineres")
            .inscrire_ressource::<feu::EnFeu>("logistique.en_feu")
            .inscrire_messages::<EtapeFinie>("logistique.etapes_finies");
        let scenario = app.world().resource::<ScenarioEnCours>().0.clone();
        let lieux = app.world().resource::<Lieux>();
        let depots = scenario.map(|s| lieux::au_depart(&s, lieux)).unwrap_or_default();
        app.insert_resource(ProchainDepot(depots.len() as u32));
        for (d, ouvert) in depots {
            let mut e = app.world_mut().spawn(d);
            if !ouvert {
                e.insert(Ferme);
            }
        }
        app.add_message::<Demande>()
            .add_message::<Livraison>()
            .add_message::<DemandeDeFret>()
            .add_message::<LivraisonDeFret>()
            .add_message::<Rendu>()
            .add_message::<Repris>()
            .add_message::<StocksATerre>()
            .add_message::<StocksDeLieu>()
            .add_message::<StocksDeSoute>()
            .add_message::<StocksDeConstruction>()
            .add_message::<AjustementStock>()
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(crate::unites::Deploiement))
            .add_systems(
                FixedUpdate,
                (
                    ouverture::ouvrir_soutes,
                    ouverture::suivre_navires,
                    ouverture::ouvrir_lieux,
                    deposer_fret,
                    ajustements::ajuster,
                )
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(DepotsPrets)
                    .before(Service),
            )
            .add_systems(
                FixedUpdate,
                plateformes::retirer_larguees.in_set(Phase::Mouvement).after(crate::aeronefs::Vols),
            )
            .add_systems(FixedUpdate, (servir, fret_servi::charger).chain().in_set(Phase::Logistique).in_set(Service))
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
            .init_resource::<feu::EnFeu>()
            .add_systems(FixedUpdate, feu::bruler.in_set(crate::incendies::objets::Embrasement::Depots))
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
            commands.entity(e).insert(Cargaison { stock: v.dotation.clone().into(), ..Cargaison::default() });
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
#[derive(Debug, Default)]
pub struct ParTile(std::collections::HashMap<TileId, Vec<usize>>);

impl ParTile {
    /// Les rangs des `positions`, dans leur ordre.
    pub fn new(positions: impl IntoIterator<Item = Pos>) -> ParTile {
        let mut t: std::collections::HashMap<TileId, Vec<usize>> = Default::default();
        for (k, p) in positions.into_iter().enumerate() {
            t.entry(p.tile).or_default().push(k);
        }
        ParTile(t)
    }

    /// Rangs, croissants, de ceux des tiles que touche le carré de côté 2 `r` autour de `p` :
    /// tous ceux à moins de `r`, et d'autres, que la distance écarte ensuite.
    pub fn autour(&self, p: Pos, r: f32) -> Vec<usize> {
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
/// de même. Dépôts ouverts et véhicules sont rangés par tile : une demande ne regarde que ceux de sa portée.
#[allow(clippy::too_many_arguments)]
fn servir(
    mut lues: MessageReader<Demande>,
    mut rendus: MessageReader<Rendu>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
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
            if let Some(d) = liste.iter_mut().find(|d| d.traites.is_none() && d.pos.distance(r.pos) <= d.rayon) {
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
    let porte = |c: &Cargaison| c.citerne.is_some() || !c.stock.est_vide();
    let mut vehicules: Vec<_> = mobiles.iter_mut().filter(|(_, m, c)| a_l_arret(m) && porte(c)).collect();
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
                let interdit = depot.navire.is_some() && !matches!(d.demandeur, Demandeur::Unite(_));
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

/// Charge au `depot` de quoi refaire la dotation complète d'un groupe, `voulu` (ordre `Ravitailler`), une ressource à la
/// fois ; tout y est, plein, ou le dépôt n'est plus là : l'étape est finie.
fn charger_dotation(
    ctx: &mut Contexte,
    (numero, pos): (u32, Pos),
    f: &Fret,
    c: &mut Mut<Cargaison>,
    (depot, depuis): (u32, u64),
    voulu: &BTreeMap<IdRessource, f32>,
) {
    let fin = EtapeFinie { unite: numero, depuis };
    let Some(d) = ctx.stocks.iter_mut().find(|d| d.numero == depot && pos.distance(d.pos) <= d.rayon) else {
        ctx.finies.push(fin);
        return;
    };
    let suivante = voulu.iter().find_map(|(&r, &q)| {
        let manque = (q - c.disponible(r)).min(c.place(ctx.catalogue, f, r)).min(d.disponible(r));
        (manque > VIDE).then_some((r, manque))
    });
    if let Some((r, manque)) = suivante {
        let pris = d.puiser(r, emballage::debits(ctx.catalogue, f, r).vrac.min(manque));
        c.ajouter(ctx.catalogue, f, r, pris);
        c.transfert.1 += pris;
        return;
    }
    // Rien chargé et rien à bord pour le groupe : il attend au dépôt qu'il y en ait.
    if c.transfert.1 > VIDE || voulu.keys().any(|&r| c.disponible(r) > VIDE) {
        info!(numero, "véhicule : chargé au dépôt {depot} pour un groupe : {:?}", c.tout());
        ctx.finies.push(fin);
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
    mut depots: Query<&mut Depot, Without<Ferme>>,
    fermes: Query<&Depot, With<Ferme>>,
    mut finies: MessageWriter<EtapeFinie>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> = vehicules
        .iter_mut()
        .filter(|(_, _, o, _)| {
            matches!(
                o,
                Ordre::Charger { etape: Etape::Chargement | Etape::Dechargement, .. }
                    | Ordre::Decharger { etape: EtapeTravail::Travail, .. }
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
        ferme: &|n| fermes.iter().any(|d| d.numero == n),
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
        if let Ordre::Ravitailler { groupe, depot, depuis, .. } = **ordre {
            let Some(f) = fret(ctx.catalogue, u) else { continue };
            // Sans la marquer changée tant qu'il attend.
            if c.transfert.0 != depuis {
                c.commencer(depuis);
            }
            let du_groupe = membres.iter().filter(|x| x.formation == groupe);
            let voulu = dotation_du_groupe(ctx.catalogue, du_groupe, u.numero);
            charger_dotation(&mut ctx, (u.numero, m.pos), &f, c, (depot, depuis), &voulu);
            continue;
        }
        let Some(f) = fret(ctx.catalogue, u) else { continue };
        if let Ordre::Decharger { vers, depuis, .. } = **ordre {
            tout_decharger(&mut ctx, ("véhicule", u.numero), m.pos, &f, c, (vers, depuis, true));
            continue;
        }
        let Ordre::Charger { depot, ressource, quantite, vers, etape, depuis, navette, .. } = **ordre else { continue };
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
        let (qui, Some(mi)) = (("aéronef", a.numero), mission.0) else { continue };
        let Some(Prise { depot, ressource, quantite }) = mi.prise else {
            tout_decharger(&mut ctx, qui, vol.pos, &f, c, (mi.vers, mi.depuis, false));
            continue;
        };
        let (vers, etape, depuis) = (mi.vers, mi.etape, mi.depuis);
        let travail = Travail { depot, ressource, quantite, vers, etape, depuis, navette: false, mobile: false };
        manutention(&mut ctx, qui, vol.pos, &f, c, travail);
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
    let depot = ctx.stocks.iter_mut().find(|d| d.numero == r.depot && pos.distance(d.pos) <= d.rayon);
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
    /// Les dépôts ouverts, par numéro.
    stocks: &'a mut [Mut<'b, Depot>],
    /// Ce dépôt existe, mais il est fermé.
    ferme: &'a dyn Fn(u32) -> bool,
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
    let (depuis, unite) = (travail.depuis, qui.1);
    if ctx.catalogue.ressource(travail.ressource).is_none() {
        return;
    }
    c.commencer(depuis);
    let finie = match travail.etape {
        Etape::Chargement => charger(ctx, qui, pos, f, c, travail),
        Etape::Dechargement => {
            let Travail { ressource, vers, navette, mobile, .. } = travail;
            decharger(ctx, qui, pos, f, c, Dechargement { ressource, vers, navette, mobile })
        }
        Etape::VersA | Etape::VersB => false,
    };
    if finie {
        ctx.finies.push(EtapeFinie { unite, depuis });
    }
}

/// Charge au dépôt pendant un tick ; `true` : c'est fini.
fn charger(ctx: &mut Contexte, qui: (&str, u32), pos: Pos, f: &Fret, c: &mut Cargaison, travail: Travail) -> bool {
    let Travail { depot, ressource, quantite, vers, navette, mobile, .. } = travail;
    let ((quoi, numero), catalogue) = (qui, ctx.catalogue);
    let debits = emballage::debits(catalogue, f, ressource);
    let voulu = if quantite > 0.0 { quantite - c.transfert.1 } else { f32::INFINITY };
    let place = c.place(catalogue, f, ressource);
    // En navette, il attend au dépôt d'avoir quelque chose à porter.
    let attend = |c: &Cargaison| navette && c.transfert.1 <= VIDE && place > VIDE;
    let Some(d) = ctx.stocks.iter_mut().find(|d| d.numero == depot) else {
        // Il attend aussi qu'il rouvre, mais pas qu'il revienne.
        return !(attend(c) && (ctx.ferme)(depot));
    };
    let a_portee = pos.distance(d.pos) <= d.rayon;
    let mut contenu = if a_portee { d.parts(ressource) } else { Parts::default() };
    // Vers une unité, il la ravitaille en dépôt mobile : ni palettes ni conteneurs, à
    // ouvrir d'abord.
    if mobile && matches!(vers, Destination::Unite(_)) {
        contenu.palettes = 0.0;
    } else if a_portee && let Some(k) = conteneurs::a_prendre(d, c, catalogue, f, ressource, voulu) {
        if c.avancer_geste(f.levage) {
            let pris = d.stock.conteneurs.remove(k);
            c.transfert.1 += pris.quantite(ressource);
            c.stock.conteneurs.push(pris);
        }
        return false;
    }
    // Le conteneur qu'il prenait n'est plus là : le prochain geste repart de zéro.
    c.geste = 0.0;
    let contenu = emballage::chargeable(catalogue, ressource, contenu, c.parts(ressource), place);
    let (pris, sans_emploi) = emballage::prises(contenu, debits, voulu.min(place));
    d.retirer_parts(ressource, pris);
    c.ajouter_parts(catalogue, f, ressource, pris);
    c.transfert.1 += pris.total();
    // Fini : la quantité voulue, le plein, ou plus rien à prendre.
    let finie = !attend(c) && (sans_emploi > 0.0 || voulu - pris.total() <= VIDE);
    if finie {
        info!(numero, "{quoi} : {:.1} chargés au dépôt {depot}", c.transfert.1);
    }
    finie
}

/// Un tick d'un ordre `Decharger` (D-03) : le porteur `qui` (en `pos`, `mobile` comme dans [`Travail`]) pose en `vers`
/// tout ce qu'il a à bord, une ressource après l'autre ; [`EtapeFinie`] quand il est vide.
fn tout_decharger(
    ctx: &mut Contexte,
    qui: (&str, u32),
    pos: Pos,
    f: &Fret,
    c: &mut Cargaison,
    (vers, depuis, mobile): (Destination, u64, bool),
) {
    // Ses conteneurs d'abord : ce qu'ils contiennent n'est pas dans ses lots.
    let suivante = |c: &Cargaison| {
        let en_conteneur = c.stock.conteneurs.iter().flat_map(|k| k.contenu.iter().copied());
        en_conteneur.chain(c.tout()).find(|x| x.1 > VIDE).map(|x| x.0)
    };
    c.commencer(depuis);
    if let Some(ressource) = suivante(c) {
        decharger(ctx, qui, pos, f, c, Dechargement { ressource, vers, navette: false, mobile });
    }
    if suivante(c).is_none() {
        ctx.finies.push(EtapeFinie { unite: qui.1, depuis });
    }
}

/// Ce qu'un porteur pose, et où ; `navette` et `mobile` : comme dans [`Travail`].
struct Dechargement {
    ressource: IdRessource,
    vers: Destination,
    navette: bool,
    mobile: bool,
}

/// Décharge à destination pendant un tick ; `true` : c'est fini.
fn decharger(ctx: &mut Contexte, qui: (&str, u32), pos: Pos, f: &Fret, c: &mut Cargaison, quoi: Dechargement) -> bool {
    let Dechargement { ressource, vers, navette, mobile } = quoi;
    let (quoi, numero) = qui;
    let debits = emballage::debits(ctx.catalogue, f, ressource);
    let pose = match vers {
        // Auprès d'une unité : il reste là, dépôt mobile ; en navette, jusqu'à être vide.
        Destination::Unite(_) if mobile => return !navette || c.disponible(ressource) <= VIDE,
        // Il garde tout à bord.
        Destination::ABord => return true,
        Destination::Depot(n) => Some(n),
        Destination::Point(_) | Destination::Unite(_) => None,
    };
    if let Some(k) = conteneurs::a_poser(c, ressource) {
        if c.avancer_geste(f.levage) {
            let x = c.stock.conteneurs.remove(k);
            c.transfert.1 += x.quantite(ressource);
            deposer(ctx, qui, pos, (pose, mobile), |d| d.stock.conteneurs.push(x));
        }
    } else {
        let (donne, _) = emballage::prises(c.parts(ressource), debits, f32::INFINITY);
        c.retirer_parts(ressource, donne);
        c.transfert.1 += donne.total();
        if donne.total() > 0.0 {
            deposer(ctx, qui, pos, (pose, mobile), |d| d.ajouter_parts(ressource, donne));
        }
    }
    let finie = c.quantite(ressource) <= VIDE && conteneurs::a_poser(c, ressource).is_none();
    if finie {
        // Ce compteur suit tout l'ordre, le chargement qui a précédé compris.
        info!(numero, "{quoi} : déchargé ({:.1} manutentionnés en tout pour cet ordre)", c.transfert.1);
    }
    finie
}

/// Pose à destination ce que `poser` ajoute à un dépôt : le dépôt visé, s'il est à portée du
/// porteur `qui` (en `pos`) ou si celui-ci est `mobile` ; en un point, celui où il se trouve.
/// Hors d'un dépôt, ou si celui qui était visé a disparu ou a fermé, un dépôt au sol naît sous lui.
fn deposer(
    ctx: &mut Contexte,
    (quoi, numero): (&str, u32),
    pos: Pos,
    (vise, mobile): (Option<u32>, bool),
    poser: impl FnOnce(&mut Depot),
) {
    let ici = |d: &Depot| d.pos.distance(pos) <= d.rayon;
    let cible = ctx.stocks.iter_mut().find(|d| match vise {
        Some(n) => d.numero == n && (mobile || ici(d)),
        None => ici(d),
    });
    if let Some(d) = cible {
        poser(d);
        return;
    }
    let n = ctx.prochain.0;
    ctx.prochain.0 += 1;
    info!(numero, "{quoi} : dépôt au sol {n} posé");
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
    mut depots: Query<&mut Depot, Without<Ferme>>,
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
    depots: Depots,
    mut prochain: ResMut<ProchainDepot>,
    mut commands: Commands,
) {
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    let ouverts: std::collections::BTreeSet<u32> = depots.ouverts().filter_map(|d| d.construction).collect();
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
        info!(numero = construction, "construction : dépôt {numero} ouvert");
        let construction = Some(construction);
        commands.spawn(Depot { construction, traites, ..Depot::fixe(numero, pos, rayon, Vec::new()) });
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

/// Période de l'ouverture des lieux (ticks) : 1 s.
const PERIODE_LIEUX: u64 = crate::app::secondes(1);

/// Les plateformes de largage arrivées au sol (D-05) : chacune un dépôt au sol qui porte sa
/// cargaison ; vidé, il disparaît, la plateforme reste ([`crate::largages`]). Tombée à portée de
/// main d'un dépôt au sol, sa cargaison s'y ajoute : une navette ne couvre pas sa zone de dépôts.
fn deposer_fret(
    catalogue: Res<Catalogue>,
    mut lues: MessageReader<crate::largages::PlateformeAuSol>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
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
    mut depots: Query<&mut Depot, Without<Ferme>>,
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
            d.stock.absorber(x.stock.clone());
            continue;
        }
        let numero = prochain.0;
        prochain.0 += 1;
        info!("dépôt au sol {numero} ouvert en ({}, {})", x.pos.tile.ix, x.pos.tile.iy);
        nouveaux.push(Depot { stock: x.stock.clone(), ..Depot::au_sol(numero, x.pos, Vec::new()) });
    }
    commands.spawn_batch(nouveaux);
}

/// Les dépôts au sol vides disparaissent.
fn retirer_vides(depots: Query<(Entity, &Depot), Without<Ferme>>, mut commands: Commands) {
    for (e, d) in &depots {
        if d.sol && d.stock.est_vide() {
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
    stock,
    sol,
    lieu,
    mairie,
    construction,
    traites,
    navire
});
crate::etat::format::sauver_struct!(EtapeFinie { unite, depuis });
crate::etat::format::sauver_struct!(Cargaison { stock, citerne, transfert, geste });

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
