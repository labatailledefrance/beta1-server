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
//!   véhicule la ravitaille ensuite en dépôt mobile.
//!
//! - **Approvisionnement des chantiers** (ordre permanent `Approvisionner`, D-03) : ce qui
//!   manque aux chantiers d'une zone et qu'aucun dépôt à leur portée n'a ([`besoins_zone`]),
//!   le dépôt où le charger ([`depot_pour`]) ; ici, le chargement au dépôt et le
//!   déchargement dans la zone ; le plugin des unités enchaîne les étapes.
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
use crate::navires::{Nage, Navire};
use crate::unites::incineration::{Apport, CorpsApportes};
use crate::unites::{Etape, EtapeAppro, EtapeIncineration, EtapeRavitaillement, Mobile, Ordre, Unite};

mod batis;
pub mod conteneurs;
pub mod emballage;
pub mod plateformes;

pub use conteneurs::Conteneur;
pub use emballage::{Emballe, Parts};

/// Rayon où un véhicule logistique à l'arrêt ravitaille ceux qui l'entourent (m).
pub const RAYON_MOBILE: f32 = 25.0;
/// Rayon d'un dépôt au sol (m).
pub const RAYON_SOL: f32 = 15.0;
/// Les stocks débarqués d'une même grève se rassemblent à cette portée (m).
const PORTEE_GREVE: f32 = 100.0;
/// Un camion affecté à un incinérateur y décharge ses corps à moins de cela (m) de son dépôt.
pub const PORTEE_FOUR: f32 = 50.0;
/// Dépôts examinés pour une zone à approvisionner : à moins de cela de son centre (m), au-delà
/// de toute portée des matériaux d'un chantier de la zone.
const PORTEE_ZONE: f32 = 5000.0 + crate::constructions::RAYON_ZONE;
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
    /// Dépôt d'une mairie (stocks des lieux, LOCATIONS.md) : utilisable seulement reprise.
    pub mairie: bool,
    /// Utilisable : toujours, sauf une mairie, tant que des zombies sont dans son rayon ou
    /// que sa tile dort ([`reprendre_mairies`]).
    pub libre: bool,
    /// Construction bâtie dont c'est le dépôt (son numéro, [`ouvrir_depots`]) : dépôt de carburant ou
    /// de munitions, incinérateur.
    pub construction: Option<u32>,
    /// Dépôt d'un incinérateur (A-16) : il brûle ses corps ([`bruler`]).
    pub four: Option<Four>,
    /// Soute d'aviation de ce navire (son numéro), qu'elle suit ([`suivre_navires`]) : elle ne
    /// sert que les hélicoptères de son pont, ni chantier, ni véhicule, ni avion.
    pub navire: Option<u32>,
}

/// Ce qu'un dépôt d'incinérateur a de plus (A-16).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Four {
    /// Combustion du corps en cours, de 0 à 1.
    pub progres: f32,
}

/// Corps brûlés dans les incinérateurs depuis le début (D-04, bandeau).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Incineres(pub u64);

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
            mairie: false,
            libre: true,
            construction: None,
            four: None,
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
fn ajouter(liste: &mut Vec<(IdRessource, f32)>, r: IdRessource, q: f32) {
    match liste.binary_search_by_key(&r, |x| x.0) {
        Ok(k) => liste[k].1 += q,
        Err(k) => liste.insert(k, (r, q)),
    }
}

/// Retire jusqu'à `q` de `r` d'une liste triée (un lot vide disparaît) ; rend ce qui a été retiré.
fn retirer(liste: &mut Vec<(IdRessource, f32)>, r: IdRessource, q: f32) -> f32 {
    let Ok(k) = liste.binary_search_by_key(&r, |x| x.0) else { return 0.0 };
    let pris = liste[k].1.min(q).max(0.0);
    liste[k].1 -= pris;
    if liste[k].1 <= VIDE {
        liste.remove(k);
    }
    pris
}

/// Demande d'une ressource (phase Logistique, avant [`Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Demande {
    /// Numéro du demandeur : unité, aéronef, ou chantier.
    pub demandeur: u32,
    /// Le demandeur est un chantier (leurs numéros sont une autre suite).
    pub chantier: bool,
    /// Où il est.
    pub pos: Pos,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité voulue.
    pub quantite: f32,
    /// Le demandeur puise aussi aux dépôts (et véhicules à l'arrêt) à moins de cela, même hors de
    /// leur rayon : un chantier (sa portée des matériaux, catalogue), le CTM (son emprise) ; 0
    /// pour les autres.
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
    /// Numéro du demandeur.
    pub demandeur: u32,
    /// Le demandeur est un chantier.
    pub chantier: bool,
    /// Ressource donnée (celle de la demande).
    pub ressource: IdRessource,
    /// Quantité donnée, plus de zéro.
    pub quantite: f32,
}

/// Livraisons de ce tick aux unités et aéronefs (pas aux chantiers), par (demandeur, ressource).
pub fn livrees<'a>(livraisons: impl Iterator<Item = &'a Livraison>) -> BTreeMap<(u32, IdRessource), f32> {
    livraisons.filter(|l| !l.chantier).fold(BTreeMap::new(), |mut m, l| {
        *m.entry((l.demandeur, l.ressource)).or_insert(0.0) += l.quantite;
        m
    })
}

/// Une étape de manutention finie (phase Logistique) : le plugin des unités passe à la suivante.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtapeFinie {
    /// Véhicule.
    pub unite: u32,
    /// Tick de son ordre : une étape d'un ordre remplacé depuis ne compte pas.
    pub depuis: u64,
}

/// Service des demandes : les demandeurs se rangent avant, les livraisons se lisent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Service;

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
        if !stocks_lieux.is_empty() {
            let racine =
                app.world().get_resource::<crate::tiles::Donnees>().and_then(|d| d.0.clone()).map(|p| p.racine.clone());
            match racine.map(|r| std::fs::read(r.join("lieux.bin"))) {
                Some(Ok(octets)) => match beta1_common::lieux::Lieux::decode(&octets) {
                    Ok(lieux) => {
                        let mairies = beta1_common::lieux::CATEGORIES.iter().position(|c| *c == "mairies");
                        for x in &stocks_lieux {
                            let avant = depots.len();
                            let mairie = mairies == Some(usize::from(x.categorie));
                            for l in lieux.lieux().iter().filter(|l| l.categorie == x.categorie) {
                                let d = Depot::fixe(depots.len() as u32, l.pos, x.rayon, x.stocks.clone());
                                depots.push(Depot { mairie, libre: !mairie, ..d });
                            }
                            let nom = beta1_common::lieux::CATEGORIES[usize::from(x.categorie)];
                            info!("stocks partiels : {} dépôts « {nom} »", depots.len() - avant);
                        }
                    }
                    Err(_) => warn!("lieux.bin illisible : pas de stocks dans les lieux"),
                },
                Some(Err(e)) => warn!("lieux.bin absent ({e}) : pas de stocks dans les lieux"),
                None => {}
            }
        }
        app.insert_resource(ProchainDepot(depots.len() as u32));
        for d in depots {
            app.world_mut().spawn(d);
        }
        app.add_message::<Demande>()
            .add_message::<Livraison>()
            .add_message::<Rendu>()
            .add_message::<Repris>()
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(crate::unites::Deploiement))
            .add_systems(
                FixedUpdate,
                (ouvrir_soutes, suivre_navires).chain().in_set(Phase::Logistique).before(reprendre_mairies),
            )
            .add_systems(FixedUpdate, reprendre_mairies.in_set(Phase::Logistique).before(Service))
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
            .add_systems(
                FixedUpdate,
                (deposer_fret.after(reprendre_mairies), deposer_a_terre.after(crate::navires::Debarquements))
                    .chain()
                    .in_set(Phase::Logistique)
                    .before(Service),
            )
            .init_resource::<Incineres>()
            .add_systems(
                FixedUpdate,
                (batis::poser_materiaux, apporter_corps, decharger_corps, batis::fermer_depots, ouvrir_depots, bruler)
                    .chain()
                    .in_set(Phase::Logistique)
                    .after(deposer_corps)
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
        if let Some((i, r)) = t.inventaire.as_ref().zip(catalogue.sante()) {
            for (x, q) in i.provisions.par_ressource(r) {
                *v.entry(x).or_insert(0.0) += q;
            }
        }
    }
    v.retain(|_, q| *q > 0.0);
    v
}

/// Ce qui manque aux chantiers de la zone de centre `zone` (ceux dont le centre est à moins de
/// [`crate::constructions::RAYON_ZONE`]) et que les dépôts libres à leur portée n'ont pas :
/// le service des dépôts est simulé, chantier par chantier par numéro, sur une copie de leurs
/// stocks. Ressource → quantité, plus de zéro.
pub fn besoins_zone<'a>(
    catalogue: &Catalogue,
    chantiers: impl Iterator<Item = &'a crate::constructions::Construction>,
    depots: impl Iterator<Item = &'a Depot>,
    zone: Pos,
) -> BTreeMap<IdRessource, f32> {
    let mut liste: Vec<_> = chantiers
        .filter(|c| !c.manque.is_empty() && c.pos.distance(zone) <= crate::constructions::RAYON_ZONE)
        .collect();
    let mut besoins = BTreeMap::new();
    if liste.is_empty() {
        return besoins;
    }
    liste.sort_unstable_by_key(|c| c.numero);
    // (numéro, position, rayon, copie des stocks) des dépôts libres proches de la zone.
    type Stock = (u32, Pos, f32, Vec<(IdRessource, f32)>);
    let mut stocks: Vec<Stock> = depots
        .filter(|d| d.libre && d.navire.is_none() && d.pos.distance(zone) <= PORTEE_ZONE)
        .map(|d| (d.numero, d.pos, d.rayon, d.disponibles()))
        .collect();
    stocks.sort_unstable_by_key(|d| d.0);
    for c in liste {
        let portee = catalogue.construction(c.genre).map_or(0.0, |t| t.portee_materiaux);
        for &(r, q) in &c.manque {
            let mut reste = q;
            for (_, p, rayon, s) in stocks.iter_mut() {
                if reste <= VIDE {
                    break;
                }
                if p.distance(c.pos) <= rayon.max(portee) {
                    reste -= retirer(s, r, reste);
                }
            }
            if reste > VIDE {
                *besoins.entry(r).or_insert(0.0) += reste;
            }
        }
    }
    besoins
}

/// Dépôt où charger pour des `besoins` : le plus proche du centre de la zone, libre, qui a de
/// l'une de ces ressources (pas un incinérateur) ; à distance égale, le plus petit numéro.
pub fn depot_pour<'a>(
    besoins: &BTreeMap<IdRessource, f32>,
    depots: impl Iterator<Item = &'a Depot>,
    zone: Pos,
) -> Option<u32> {
    depots
        .filter(|d| {
            d.libre && d.four.is_none() && d.navire.is_none() && besoins.keys().any(|&r| d.disponible(r) > VIDE)
        })
        .map(|d| (d.pos.distance(zone), d.numero))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|x| x.1)
}

/// Une cargaison vide aux véhicules logistiques et aux avions de transport qui viennent
/// d'être déployés.
fn equiper(
    catalogue: Res<Catalogue>,
    nouveaux: Query<(Entity, &Unite), Without<Cargaison>>,
    aeronefs: Query<(Entity, &Aeronef), Without<Cargaison>>,
    mut commands: Commands,
) {
    for (e, u) in &nouveaux {
        if fret(&catalogue, u).is_some() {
            commands.entity(e).insert(Cargaison::default());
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

/// Sert les demandes par numéro de demandeur croissant : au premier dépôt à portée qui a la
/// ressource, sinon au premier véhicule logistique à l'arrêt à portée qui en porte. Dépôts et
/// véhicules sont rangés par tile : une demande ne regarde que ceux de sa portée.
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
            if let Some(d) = liste.iter_mut().find(|d| d.libre && d.four.is_none() && d.pos.distance(r.pos) <= d.rayon)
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
    demandes.sort_by_key(|d| (d.chantier, d.demandeur));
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
        let mut donne = 0.0;
        for k in index_depots.autour(d.pos, portee(rayon_depots)) {
            let depot = &mut liste[k];
            let interdit = !depot.libre || depot.navire.is_some() && d.chantier;
            if interdit || depot.pos.distance(d.pos) > portee(depot.rayon) || depot.disponible(d.ressource) <= 0.0 {
                continue;
            }
            donne = depot.puiser(d.ressource, d.quantite);
            break;
        }
        if donne == 0.0 {
            for k in index_vehicules.autour(d.pos, portee(RAYON_MOBILE)) {
                let (u, m, c) = &mut vehicules[k];
                let soi = !d.chantier && u.numero == d.demandeur;
                if soi || m.pos.distance(d.pos) > portee(RAYON_MOBILE) || c.disponible(d.ressource) <= 0.0 {
                    continue;
                }
                donne = c.puiser(d.ressource, d.quantite);
                break;
            }
        }
        if donne > 0.0 {
            livraisons.write(Livraison {
                demandeur: d.demandeur,
                chantier: d.chantier,
                ressource: d.ressource,
                quantite: donne,
            });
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
        if let Ordre::Approvisionner { zone, depot, etape, depuis, .. } = **ordre {
            let Some(f) = fret(ctx.catalogue, u) else { continue };
            c.commencer(depuis);
            approvisionner(&mut ctx, (u.numero, m.pos), &f, c, (zone, depot, etape, depuis), &chantiers);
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

/// Un tick de manutention d'un ordre `Approvisionner` (D-03) du véhicule `qui` (numéro,
/// position), au débit de son fret `f` : au dépôt, il charge ce qui manque aux chantiers de la
/// zone ([`besoins_zone`]), moins ce qu'il porte ; dans la zone, il décharge ce qui leur manque
/// encore dans le dépôt où il est, ou dans un dépôt au sol qui naît sous lui. Une ressource à la
/// fois ; [`EtapeFinie`] quand il n'y a plus rien à charger ou à décharger.
fn approvisionner(
    ctx: &mut Contexte,
    qui: (u32, Pos),
    f: &Fret,
    c: &mut Cargaison,
    ordre: (Pos, Option<u32>, EtapeAppro, u64),
    chantiers: &Query<&crate::constructions::Construction>,
) {
    let ((numero, pos), (zone, depot, etape, depuis)) = (qui, ordre);
    let catalogue = ctx.catalogue;
    let fin = EtapeFinie { unite: numero, depuis };
    let debit = |r: IdRessource| emballage::debits(catalogue, f, r).vrac;
    match etape {
        EtapeAppro::Chargement => {
            let besoins = besoins_zone(catalogue, chantiers.iter(), ctx.stocks.iter().map(|d| &**d), zone);
            let Some(d) = depot.and_then(|n| {
                ctx.stocks.iter_mut().find(|d| d.numero == n && d.libre && pos.distance(d.pos) <= d.rayon)
            }) else {
                ctx.finies.push(fin);
                return;
            };
            let suivante = besoins.iter().find_map(|(&r, &q)| {
                let manque = (q - c.disponible(r)).min(c.place(catalogue, f, r)).min(d.disponible(r));
                (manque > VIDE).then_some((r, manque))
            });
            let Some((r, manque)) = suivante else {
                info!("véhicule {numero} : chargé au dépôt {} pour les chantiers : {:?}", d.numero, c.tout());
                ctx.finies.push(fin);
                return;
            };
            let pris = d.puiser(r, debit(r).min(manque));
            c.ajouter(catalogue, f, r, pris);
            c.transfert.1 += pris;
        }
        EtapeAppro::Dechargement => {
            // Ce qui manque encore aux chantiers de la zone, quel que soit le dépôt qui l'a.
            let voulues: std::collections::BTreeSet<IdRessource> = chantiers
                .iter()
                .filter(|x| x.pos.distance(zone) <= crate::constructions::RAYON_ZONE)
                .flat_map(|x| x.manque.iter().map(|m| m.0))
                .collect();
            let utile = |r: &IdRessource| voulues.contains(r) && c.disponible(*r) > VIDE;
            let Some(r) = c.tout().into_iter().map(|x| x.0).find(utile) else {
                info!("véhicule {numero} : {:.1} déchargés pour les chantiers", c.transfert.1);
                ctx.finies.push(fin);
                return;
            };
            let donne = c.puiser(r, debit(r));
            c.transfert.1 += donne;
            match ctx.stocks.iter_mut().find(|d| d.libre && d.four.is_none() && d.pos.distance(pos) <= d.rayon) {
                Some(d) => d.ajouter(r, donne),
                None => match ctx.nouveaux.iter_mut().find(|d| d.pos.distance(pos) <= d.rayon) {
                    Some(d) => d.ajouter(r, donne),
                    None => {
                        let n = ctx.prochain.0;
                        ctx.prochain.0 += 1;
                        info!("dépôt au sol {n} posé par le véhicule {numero} pour les chantiers");
                        ctx.nouveaux.push(Depot::au_sol(n, pos, vec![(r, donne)]));
                    }
                },
            }
        }
        EtapeAppro::Bilan | EtapeAppro::VersDepot | EtapeAppro::VersZone => {}
    }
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

/// Les corps qu'apportent les équipes d'un incinérateur (A-16) : au dépôt de l'incinérateur, ou
/// sur le plateau de son camion.
fn apporter_corps(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<CorpsApportes>,
    mut depots: Query<&mut Depot>,
    mut vehicules: Query<(&Unite, &mut Cargaison)>,
) {
    let apports: Vec<_> = lus.read().copied().collect();
    let Some(r) = catalogue.sante().map(|s| s.corps).filter(|_| !apports.is_empty()) else { return };
    for x in apports {
        let q = f32::from(x.nombre);
        match x.vers {
            Apport::Depot(n) => {
                if let Some(mut d) = depots.iter_mut().find(|d| d.numero == n) {
                    d.ajouter(r, q);
                }
            }
            Apport::Vehicule(n) => {
                if let Some((u, mut c)) = vehicules.iter_mut().find(|(u, _)| u.numero == n)
                    && let Some(f) = fret(&catalogue, u)
                {
                    c.ajouter(&catalogue, &f, r, q);
                }
            }
        }
    }
}

/// Les camions d'un incinérateur à l'étape du déchargement (A-16) posent leurs corps à son
/// dépôt, au débit de leur fret ; vides, ils l'annoncent ([`EtapeFinie`]).
fn decharger_corps(
    catalogue: Res<Catalogue>,
    mut vehicules: Query<(&Unite, &Mobile, &Ordre, &mut Cargaison)>,
    mut depots: Query<&mut Depot>,
    mut finies: MessageWriter<EtapeFinie>,
) {
    let Some(r) = catalogue.sante().map(|s| s.corps) else { return };
    let mut liste: Vec<_> = vehicules
        .iter_mut()
        .filter(|(_, _, o, _)| matches!(o, Ordre::Incinerer { etape: EtapeIncineration::Dechargement, .. }))
        .collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_by_key(|(u, ..)| u.numero);
    for (u, m, o, c) in liste.iter_mut() {
        let Ordre::Incinerer { site, depuis, .. } = **o else { continue };
        let fin = EtapeFinie { unite: u.numero, depuis };
        let four = depots.iter_mut().find(|d| d.construction == Some(site) && m.pos.distance(d.pos) <= PORTEE_FOUR);
        let (Some(f), Some(mut d)) = (fret(&catalogue, u), four) else {
            finies.write(fin);
            continue;
        };
        let pose = c.retirer(r, emballage::debits(&catalogue, &f, r).vrac);
        d.ajouter(r, pose);
        if c.quantite(r) <= VIDE {
            info!("véhicule {} : corps déchargés à l'incinérateur {site}", u.numero);
            finies.write(fin);
        }
    }
}

/// Une fois par seconde, chaque construction bâtie qui a un dépôt et ne l'a pas encore ouvert en
/// reçoit un, vide, à son centre : dépôt de carburant ou de munitions (D-05), incinérateur (A-16),
/// où l'on porte les corps et le combustible.
fn ouvrir_depots(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    constructions: Query<&crate::constructions::Construction>,
    depots: Query<&Depot>,
    mut prochain: ResMut<ProchainDepot>,
    mut commands: Commands,
) {
    if !tick.0.is_multiple_of(PERIODE_MAIRIES) {
        return;
    }
    let ouverts: std::collections::BTreeSet<u32> = depots.iter().filter_map(|d| d.construction).collect();
    let mut nouveaux: Vec<_> = constructions
        .iter()
        .filter(|c| c.batie() && !ouverts.contains(&c.numero))
        .filter_map(|c| {
            let four = catalogue.construction(c.genre)?.incinerateur.map(|_| Four { progres: 0.0 });
            let rayon = if four.is_some() { RAYON_SOL } else { catalogue.rayon_depot(c.genre)? };
            Some((c.numero, c.pos, rayon, four))
        })
        .collect();
    nouveaux.sort_by_key(|x| x.0);
    for (construction, pos, rayon, four) in nouveaux {
        let numero = prochain.0;
        prochain.0 += 1;
        info!("construction {construction} : dépôt {numero} ouvert");
        let construction = Some(construction);
        commands.spawn(Depot { construction, four, ..Depot::fixe(numero, pos, rayon, Vec::new()) });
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
    if !tick.0.is_multiple_of(PERIODE_MAIRIES) {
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

/// Les soutes d'aviation suivent leur navire.
fn suivre_navires(navires: Query<(&Navire, &Nage)>, mut depots: Query<&mut Depot>) {
    for mut d in &mut depots {
        let Some(n) = d.navire else { continue };
        if let Some((_, x)) = navires.iter().find(|(x, _)| x.numero == n)
            && d.pos != x.pos
        {
            d.pos = x.pos;
        }
    }
}

/// Corps sous lequel un dépôt n'en a plus un entier (les déchargements se font au débit).
const PRESQUE_UN: f32 = 1.0 - 1e-3;

/// Une fois par seconde, chaque incinérateur brûle les corps de son dépôt, à son débit, tant
/// qu'il a son combustible (A-16) ; sans rien à brûler, le feu ne prend pas d'avance.
fn bruler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    constructions: Query<&crate::constructions::Construction>,
    mut depots: Query<&mut Depot>,
    mut incineres: ResMut<Incineres>,
) {
    if !tick.0.is_multiple_of(PERIODE_MAIRIES) {
        return;
    }
    let Some(r) = catalogue.sante().map(|s| s.corps) else { return };
    let mut liste: Vec<Mut<Depot>> = depots.iter_mut().filter(|d| d.four.is_some()).collect();
    liste.sort_by_key(|d| d.numero);
    for mut d in liste {
        let Some(mut four) = d.four else { continue };
        let Some(t) = constructions
            .iter()
            .find(|c| Some(c.numero) == d.construction)
            .and_then(|c| catalogue.construction(c.genre))
            .and_then(|t| t.incinerateur)
        else {
            continue;
        };
        let assez = |d: &Depot| d.quantite(r) >= PRESQUE_UN && t.combustible.is_none_or(|(b, q)| d.disponible(b) >= q);
        if !assez(&d) {
            continue;
        }
        four.progres += t.debit * PERIODE_MAIRIES as f32 / (beta1_common::protocol::TICKS_PER_SECOND as f32 * 3600.0);
        while four.progres >= 1.0 && assez(&d) {
            d.puiser(r, 1.0);
            if let Some((b, q)) = t.combustible {
                d.puiser(b, q);
            }
            four.progres -= 1.0;
            incineres.0 += 1;
        }
        four.progres = four.progres.min(1.0);
        d.four = Some(four);
    }
}

/// Période de la reprise des mairies (ticks) : 1 s.
const PERIODE_MAIRIES: u64 = crate::app::secondes(1);

/// Une fois par seconde, une mairie est reprise quand sa tile est active et qu'aucun zombie
/// n'est dans son rayon ; perdue sinon. Ses stocks ne servent qu'une fois reprise.
fn reprendre_mairies(
    tick: Res<Tick>,
    actives: Res<crate::tiles::TilesActives>,
    zombies: Query<&crate::zombies::Zombies>,
    mut depots: Query<&mut Depot>,
) {
    if !tick.0.is_multiple_of(PERIODE_MAIRIES) {
        return;
    }
    for mut d in &mut depots {
        if !d.mairie {
            continue;
        }
        let active = actives.0.contains_key(&d.pos.tile);
        let libre = active && !zombie_dans(d.pos, d.rayon, &actives, &zombies);
        if d.libre != libre {
            info!("mairie {} {}", d.numero, if libre { "reprise" } else { "perdue" });
            d.libre = libre;
        }
    }
}

/// Un zombie à moins de `rayon` de `p`, dans les tiles actives.
fn zombie_dans(
    p: Pos,
    rayon: f32,
    actives: &crate::tiles::TilesActives,
    zombies: &Query<&crate::zombies::Zombies>,
) -> bool {
    (-1..=1).any(|dy| {
        (-1..=1).any(|dx| {
            let t = beta1_common::geo::TileId { ix: p.tile.ix + dx, iy: p.tile.iy + dy };
            actives
                .0
                .get(&t)
                .and_then(|&e| zombies.get(e).ok())
                .is_some_and(|z| z.liste.iter().any(|x| p.distance(Pos { tile: t, local: x.local }) < rayon))
        })
    })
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

/// Les stocks débarqués par une navette (G-06) vont au dépôt au sol le plus proche à moins de
/// [`PORTEE_GREVE`], ou en ouvrent un.
fn deposer_a_terre(
    mut lus: MessageReader<crate::navires::StocksATerre>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot>,
    mut commands: Commands,
) {
    if lus.is_empty() {
        return;
    }
    let apports = lus.read().map(|x| (x.pos, x.stocks.as_slice()));
    let nouveaux = laisser_au_sol(apports, PORTEE_GREVE, None, &mut depots, &mut prochain);
    commands.spawn_batch(nouveaux);
}

/// Laisse au sol des stocks, chacun en un point : ils vont au dépôt au sol le plus proche à moins
/// de `portee`, jamais sur un tas de `corps`, ou dans un nouveau, à poser.
fn laisser_au_sol<'a>(
    apports: impl Iterator<Item = (Pos, &'a [(IdRessource, f32)])>,
    portee: f32,
    corps: Option<IdRessource>,
    depots: &mut Query<&mut Depot>,
    prochain: &mut ProchainDepot,
) -> Vec<Depot> {
    let mut liste: Vec<Mut<Depot>> =
        depots.iter_mut().filter(|d| d.sol && corps.is_none_or(|r| d.quantite(r) <= 0.0)).collect();
    liste.sort_by_key(|d| d.numero);
    let mut nouveaux: Vec<Depot> = Vec::new();
    for (pos, stocks) in apports {
        let proche = liste
            .iter_mut()
            .map(|d| &mut **d)
            .chain(nouveaux.iter_mut())
            .map(|d| (d.pos.distance(pos), d))
            .filter(|(m, _)| *m <= portee)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.numero.cmp(&b.1.numero)));
        if let Some((_, d)) = proche {
            for &(r, q) in stocks {
                d.ajouter(r, q);
            }
            continue;
        }
        let numero = prochain.0;
        prochain.0 += 1;
        info!("dépôt au sol {numero} ouvert en ({}, {})", pos.tile.ix, pos.tile.iy);
        nouveaux.push(Depot::au_sol(numero, pos, stocks.to_vec()));
    }
    nouveaux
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

crate::etat::format::sauver_newtype!(ProchainDepot, Incineres);
crate::etat::format::sauver_struct!(Depot {
    numero,
    pos,
    rayon,
    stocks,
    emballes,
    conteneurs,
    sol,
    mairie,
    libre,
    construction,
    four,
    navire
});
crate::etat::format::sauver_struct!(EtapeFinie { unite, depuis });
crate::etat::format::sauver_struct!(Four { progres });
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
