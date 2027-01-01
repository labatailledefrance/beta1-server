//! Réseau : WebSocket sans TLS (l'ingress Traefik porte TLS et les rate limits
//! par adresse IP, H-01), un thread par client. Ni compte ni identité (H-02) : un client
//! n'est qu'un numéro de connexion, et une adresse pour les votes (H-04).
//!
//! Chaque client a une **send queue bornée** : un client trop lent perd des
//! états au lieu de faire grossir la mémoire du serveur (P-24). Ce qui n'est que pour
//! lui (accusés, réponses) a la sienne, vidée d'abord ; et quand son lien ne suit plus,
//! le lointain cède avant le proche ([`liaison`], H-05).
//!
//! À 10 Hz, la simulation publie l'état et un **instantané des zombies**
//! (partagé, jamais recopié par client), une vue par système ([`etat`]). Le thread de chaque client en tire
//! lui-même ce que sa vue demande, par navigation à l'estime ([`Suivi`]) : il
//! n'envoie que les retraits, les poses et les corrections, dans le budget du
//! protocole. Le coût par client reste hors de la simulation, comme un proxy
//! qui filtre un flux commun pour chaque abonné.
//!
//! Les **ordres** des joueurs passent par deux token buckets par client (H-02),
//! puis par une file commune bornée ([`FILE_ORDRES`]) ; la simulation la vide en
//! phase Entrees. Le premier compte les ordres ([`ORDRES_PAR_SECONDE`], rafale de
//! [`RAFALE_ORDRES`]), le second les unités qu'ils font marcher
//! ([`UNITES_PAR_SECONDE`], rafale de [`RAFALE_UNITES`]) : chacune demande un
//! itinéraire. Au-delà, les ordres sont perdus et comptés : comme un rate limit
//! d'API, un client bavard ne ralentit ni les autres ni la simulation.
//!
//! Toutes les 2 s, l'instantané porte aussi la densité des zombies par case de
//! 50 m ; chaque client reçoit celle des tiles à moins de 5 km de sa vue. Il
//! porte enfin les tiles de toute la France dont la population n'est plus
//! celle du départ ([`comptes`]) : chaque client n'en reçoit que les
//! différences avec ce qu'il croit.
//!
//! Météo (A-11) : chaque client reçoit celle du centre de sa vue, calculée
//! par son thread toutes les 5 s (ou quand sa vue saute de plus de 2 km), et
//! envoyée seulement quand elle change ; de même sa prévision, et la météo de tout
//! le territoire de sa vue, pour la carte.
//!
//! Feu (A-06) : toutes les 2 s, l'instantané porte l'état du feu de chaque tile
//! où il est passé, avec sa version (tick du dernier changement) ; chaque client
//! reçoit celles de moins de 5 km de sa vue dont la version a changé depuis son
//! dernier envoi, les plus proches d'abord, dans le budget.
//!
//! Corps (A-16) : de même, toutes les 2 s, le compte par case de 10 m des tiles
//! qui en ont eu, à moins de 2 km de la vue, quand il a changé.
//!
//! Constructions : deux fois par seconde, la simulation tient à jour l'état des
//! constructions de chaque tile, avec sa version ([`crate::constructions`]) ;
//! chaque client reçoit, dès qu'elles changent, celles des tiles à moins de 5 km
//! de sa vue. Dépôts : une fois par seconde, ceux qui sont à portée de sa vue,
//! tous, quand l'un d'eux a changé depuis le dernier envoi. Installations (C-02) :
//! les constructions qui ont un rôle, partout dans le monde, quand l'une d'elles change.
//!
//! Itinéraires : chaque client reçoit ceux des unités qu'il suit
//! ([`itineraires`]), quand ils changent ; de même, la cargaison des véhicules
//! logistiques qu'il suit, et ce qu'il reste dans le monde de la ressource qu'il
//! cherche ([`recherche`]).
//!
//! Paroles (H-03) : la discussion et les signaux de la carte passent d'un thread à l'autre sans que la simulation en sache
//! rien ([`paroles`]). Régiments sous le contrôle exclusif d'un joueur, de même : les ordres des autres s'arrêtent ici
//! ([`verrous`]). Aéronefs : pourquoi l'un d'eux n'exécute pas un ordre, à son seul auteur ([`refus`]).
//!
//! Alertes (D-04) : communes, chaque client reçoit la liste entière à la connexion
//! et quand elle change ([`crate::alertes`]).
//!
//! Tiles actives (A-01) : un bit par tile autour de la vue, quand elles changent
//! ([`actives_vues`]) ; le client met les autres sous le brouillard de guerre.
//!
//! Positions (C-02) : toutes les 2 s, la position de toutes les unités et de tous
//! les aéronefs, pour la carte et le globe ; le même message pour tous, encodé une
//! fois dans l'instantané ([`positions`]).

pub mod administration;
pub mod budgets;
mod client;
pub mod comptes;
pub mod controle;
mod depots;
pub mod etat;
mod http;
pub mod itineraires;
pub mod liaison;
mod meteo;
mod paroles;
mod proches;
pub mod recherche;
mod refus;
mod regards;
mod reveil;
pub mod suivi;
pub mod transports;
pub mod verrous;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use bevy::prelude::*;

use crossbeam_channel::{Receiver, Sender, TryRecvError, TrySendError, bounded};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Bytes, Message};

use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::meteo::Prevision;
use beta1_common::protocol::{
    ActionVue, ActivesVues, AeronefVue, AlerteVue, BatimentVue, CASE_DENSITE, CASES_DENSITE, CargaisonVue, Consigne,
    ConstructionsTile, CorpsTile, DensiteTile, Depart, ETAT_CHASSE, ETAT_ERRANCE, ExplosionVue, FeuTile, GroupementVue,
    MAX_ACTIONS, MAX_CLIENT_MESSAGE, MAX_FORMATIONS_VUES, MAX_POSITIONS, MAX_TILES_CONSTRUCTIONS, MAX_TILES_CORPS,
    MAX_TILES_FEUX, MunitionVue, NavireVue, PassagerVue, PassagersVue, PlateformeVue, PositionVue, RAYON_CONSTRUCTIONS,
    RAYON_CORPS, RAYON_FEUX, RAYON_UNITES, RaisonPerdu, RejectReason, ServerMessage, Sorte, TirVue, TrainVue, UniteVue,
    ZoneActive, cap_octet, handshake, niveau, vitesse_etat,
};

use client::Client;
pub use comptes::{Ecarts, SuiviComptes};
pub use controle::{ControlePublie, SuiviControle};
pub use depots::{DepotsVus, depots_vus};
pub use http::{FORMAT_ETAT, MAGIQUE_CATALOGUE};
pub use itineraires::{Itineraires, SuiviItineraires};
pub use proches::{Rangs, SuiviUnites};
pub use recherche::SuiviRecherche;
pub use regards::Regards;
use reveil::Creneaux;
pub use suivi::Suivi;
pub use transports::SuiviTransports;

use crate::app::Phase;
use crate::commandement::parcours::Suites;
use crate::commandement::{Cible, OrdreRecu, VueOrganigramme};
use crate::energie::EnergieVue;
use crate::identite::{self, Lecture, Proxy};
use crate::meteo::{Horloge, Meteo};
use crate::priorite::{Retrait, en_retrait};
use crate::telemetrie::{JAUGES, Present, instruments};
use crate::tiles::{Donnees, TilesActives};
use crate::unites::ReceptionOrdres;
use crate::zombies::{Stocks, Zombies};

/// Ordres par seconde permis à un client, en régime.
pub const ORDRES_PAR_SECONDE: f32 = 5.0;
/// Rafale d'ordres permise à un client.
pub const RAFALE_ORDRES: f32 = 20.0;
/// Unités par seconde qu'un client peut faire marcher, en régime : une compagnie toutes les deux
/// secondes, un régiment toutes les sept.
pub const UNITES_PAR_SECONDE: f32 = 64.0;
/// Rafale d'unités permise à un client : le plus grand régiment, deux fois de suite (un ordre et
/// sa correction).
pub const RAFALE_UNITES: f32 = 1024.0;
/// Ordres en attente au plus, tous clients confondus.
pub const FILE_ORDRES: usize = 1024;
/// Ordres appliqués au plus par tick.
pub const ORDRES_PAR_TICK: usize = 256;

/// Profondeur de la send queue d'un client, en états.
pub const QUEUE_DEPTH: usize = 16;
/// Profondeur de la queue de ce qui n'est que pour lui, en messages : ses ordres d'une rafale, et leurs suites.
const FILE_URGENTS: usize = 128;
/// États en attente au plus quand un client reprend sa lecture : au-delà, seul le dernier lui dit encore quelque chose.
const ETATS_EN_RETARD: usize = 4;
/// Période des densités (ticks) : toutes les 2 s.
pub const PERIODE_DENSITES: u64 = crate::app::secondes(2);

/// L'état du tick `tick` porte ce qui se voit de loin (densités, positions, communes, feux, corps), pour qui n'en reçoit
/// qu'un sur `sur`.
pub fn au_lointain(tick: u64, sur: u64) -> bool {
    crate::app::a_son_tour(tick, sur * PERIODE_DENSITES, crate::horaire::LOINTAIN)
}

/// Période des dépôts dans l'instantané (ticks) : 1 s.
pub const PERIODE_DEPOTS: u64 = crate::app::secondes(1);
/// Portée des densités autour de la vue (m, jusqu'au centre des tiles).
pub const RAYON_DENSITES: f32 = 5000.0;

/// Un zombie dans l'instantané.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZombieInst {
    /// Identifiant.
    pub id: u32,
    /// Position locale dans sa tile (m).
    pub local: [f32; 2],
    /// Vitesse lissée (m/s).
    pub vitesse: f32,
    /// Cap, comme les clients le lisent ([`cap_octet`]).
    pub cap: u8,
    /// Vitesse et état, de même ([`vitesse_etat`]).
    pub ve: u8,
}

impl ZombieInst {
    /// Le zombie `id` en `local`, de cap `cap` (radians) à l'arrêt, qui va à `vitesse` (m/s) et chasse ou non. Ce que les
    /// clients en liront se calcule ici, une fois pour tous ceux qui le voient.
    pub fn new(id: u32, local: [f32; 2], cap: f32, vitesse: [f32; 2], chasse: bool) -> ZombieInst {
        let allure = (vitesse[0] * vitesse[0] + vitesse[1] * vitesse[1]).sqrt();
        ZombieInst {
            id,
            local,
            vitesse: allure,
            cap: cap_octet(if allure > 0.15 { vitesse[1].atan2(vitesse[0]) } else { cap }),
            ve: vitesse_etat(allure, if chasse { ETAT_CHASSE } else { ETAT_ERRANCE }),
        }
    }
}

/// Zombies des tiles actives à un tick.
#[derive(Debug, Default)]
pub struct Instantane {
    /// Tick.
    pub tick: u64,
    /// Tiles actives, et leurs zombies : ceux de toutes les tiles quand les densités partent, sinon des seules tiles
    /// proches d'une vue, les autres vides.
    pub tiles: BTreeMap<TileId, Vec<ZombieInst>>,
    /// Densité par case de 50 m, les ticks où elle est envoyée ; comptée par le premier joueur qui la lit
    /// ([`Instantane::densites`]).
    pub densites: Option<OnceLock<BTreeMap<TileId, DensiteTile>>>,
    /// Tiles dont la population n'est plus celle du départ, aux mêmes ticks.
    pub ecarts: Option<Ecarts>,
    /// Unités au sol, numéros croissants.
    pub unites: Arc<Vec<UniteVue>>,
    /// Aéronefs, numéros croissants.
    pub aeronefs: Vec<AeronefVue>,
    /// Navires à flot, numéros croissants.
    pub navires: Vec<NavireVue>,
    /// Trains, numéros croissants.
    pub trains: Arc<Vec<TrainVue>>,
    /// Tirs depuis l'instantané précédent.
    pub tirs: Vec<TirVue>,
    /// Explosions depuis l'instantané précédent.
    pub explosions: Vec<ExplosionVue>,
    /// Munitions en vol, numéros croissants.
    pub munitions: Vec<MunitionVue>,
    /// Plateformes de largage sous voile, numéros croissants.
    pub plateformes: Vec<PlateformeVue>,
    /// Bâtiments occupés, (tile, bâtiment) croissants, avec la position de leur porte.
    pub batiments: Vec<(Pos, BatimentVue)>,
    /// Feu des tiles où il est passé, avec leur version, les ticks où il est envoyé.
    pub feux: Option<Arc<Feux>>,
    /// Corps des tiles qui en ont eu, avec leur version, les ticks où ils sont envoyés.
    pub corps: Option<Arc<CorpsVus>>,
    /// Constructions de chaque tile qui en a, avec leur version.
    pub constructions: Arc<ParTile<ConstructionsTile>>,
    /// Dépôts, les ticks où ils sont envoyés.
    pub depots: Option<DepotsVus>,
    /// Itinéraires des unités au sol.
    pub itineraires: Arc<Itineraires>,
    /// Suite du parcours des unités et des navires qui en suivent un.
    pub suites: Suites,
    /// Cargaisons des véhicules logistiques : numéro → lots (plateau et citerne réunis).
    pub cargaisons: Arc<BTreeMap<u32, CargaisonVue>>,
    /// Véhicules logistiques à bord d'un navire, et engins de débarquement dans un radier : numéro → celui qui les
    /// porte.
    pub embarques: Arc<BTreeMap<u32, u32>>,
    /// Passagers des véhicules et des aéronefs qui en ont : numéro → unités à bord, croissantes.
    pub passagers: Arc<BTreeMap<u32, Vec<PassagerVue>>>,
    /// Ceux des navires et des trains.
    pub des_navires: Arc<BTreeMap<u32, Vec<PassagerVue>>>,
    /// Actions en cours, avec leur avancement.
    pub actions: Arc<crate::actions::Actions>,
    /// Transports du monde (D-03), à leur version.
    pub transports: Arc<(u64, beta1_common::protocol::TransportsVus)>,
    /// Alertes communes, avec leur version.
    pub alertes: Arc<(u64, Vec<AlerteVue>)>,
    /// Organigramme (D-01), chaque formation avec sa version.
    pub organigramme: Arc<VueOrganigramme>,
    /// Positions de toutes les unités et de tous les aéronefs, les ticks où elles sont envoyées ; encodées une fois, par le
    /// premier joueur qui les lit ([`Instantane::positions`]).
    pub positions: Option<OnceLock<Bytes>>,
    /// Unités et actions rangées par tile, au premier joueur qui les cherche.
    pub rangs: Rangs,
    /// Explosions nucléaires de la partie (P-27).
    pub nucleaires: Arc<Vec<beta1_common::protocol::ExplosionNucleaire>>,
    /// Dégâts des bâtiments des tiles touchées, avec leur version (P-27).
    pub degats: Arc<ParTile<beta1_common::protocol::DegatsTile>>,
    /// Cratères et ponts touchés, avec leur version (B-05).
    pub coupures: Arc<ParTile<beta1_common::protocol::CoupuresTile>>,
    /// Logements des colons (A-15), les ticks où ils sont envoyés, avec leur version.
    pub habitants: Option<Arc<HabitantsVus>>,
    /// Colons dans les rues (A-15), avec leur version.
    pub passants: Arc<ParTile<beta1_common::protocol::PassantsTile>>,
    /// Votes en cours et récents (H-04), à leur version.
    pub votes: Arc<crate::dissuasion::Votes>,
    /// Votants possibles : les adresses connectées.
    pub votants: u16,
    /// Dissuasion (G-05), à sa version.
    pub dissuasion: Arc<(u64, beta1_common::protocol::EtatDissuasion)>,
    /// Poches de survivants (A-10), à leur version.
    pub poches: Arc<(u64, Vec<beta1_common::protocol::PocheVue>)>,
    /// Garnisons des lieux (LOCATIONS), à leur version.
    pub garnisons: Arc<(u64, Vec<beta1_common::protocol::GarnisonVue>)>,
    /// Électricité (G-04), à sa version.
    pub energie: Arc<(u64, EnergieVue)>,
    /// Production (A-09), à sa version.
    pub production: Arc<(u64, Vec<beta1_common::protocol::ProductionVue>)>,
    /// Traversées de la haute mer (G-01), au tick où elles ont été relevées.
    pub traversees: Arc<(u64, Vec<beta1_common::protocol::TraverseeVue>)>,
    /// Cales, wagons et liaisons de fret des navires et des trains (D-03), au tick où ils ont changé.
    pub cales: Arc<(u64, Vec<beta1_common::protocol::CaleVue>)>,
    /// Constructions bâties qui ont un rôle (C-02), au tick où elles ont changé.
    pub installations: Arc<(u64, Vec<beta1_common::protocol::InstallationVue>)>,
    /// Pistes en service (B-07), au tick où l'une d'elles a changé.
    pub pistes: Arc<(u64, Vec<beta1_common::protocol::PisteVue>)>,
    /// Épaves des aéronefs détruits (G-05), au tick où il y en a eu une de plus ou de moins.
    pub epaves: Arc<(u64, Vec<beta1_common::protocol::EpaveVue>)>,
    /// Consignes de tir (D-02), au tick où l'une d'elles a changé ; 0 tant qu'il n'y en a pas eu.
    pub consignes_tir: Arc<(u64, Vec<beta1_common::protocol::ConsigneTirVue>)>,
    /// Groupements tactiques (D-01), à leur version ; 0 tant qu'il n'y en a pas eu.
    pub groupements: Arc<(u64, Vec<GroupementVue>)>,
}

/// Cargaisons des véhicules suivis qui ont changé depuis l'envoi au client (`envoyees`).
pub fn cargaisons_vues(
    inst: &Instantane,
    suivies: &[u32],
    envoyees: &mut BTreeMap<u32, CargaisonVue>,
) -> Option<ServerMessage> {
    envoyees.retain(|n, _| suivies.binary_search(n).is_ok());
    let mut cargaisons = Vec::new();
    for n in suivies {
        let Some(c) = inst.cargaisons.get(n) else { continue };
        if envoyees.get(n) != Some(c) {
            envoyees.insert(*n, c.clone());
            cargaisons.push(c.clone());
        }
    }
    (!cargaisons.is_empty()).then_some(ServerMessage::Cargaisons { tick: inst.tick, cargaisons })
}

/// Passagers des véhicules et des aéronefs suivis qui ont changé depuis l'envoi au client
/// (`envoyes`) : un véhicule vidé est envoyé vide, un véhicule vide jamais envoyé ne l'est pas.
pub fn passagers_vus(
    inst: &Instantane,
    suivies: &[u32],
    envoyes: &mut BTreeMap<u32, Vec<PassagerVue>>,
) -> Option<ServerMessage> {
    envoyes.retain(|n, _| suivies.binary_search(n).is_ok());
    let vide = Vec::new();
    let mut vehicules = Vec::new();
    for n in suivies {
        let actuels = inst.passagers.get(n).or_else(|| inst.des_navires.get(n)).unwrap_or(&vide);
        match envoyes.get(n) {
            Some(e) if e == actuels => continue,
            None if actuels.is_empty() => continue,
            _ => {}
        }
        envoyes.insert(*n, actuels.clone());
        vehicules.push(PassagersVue { numero: *n, unites: actuels.clone() });
    }
    (!vehicules.is_empty()).then_some(ServerMessage::Passagers { tick: inst.tick, vehicules })
}

/// Alertes, si leur version n'est pas celle déjà envoyée au client (`envoyee`).
pub fn alertes_vues(inst: &Instantane, envoyee: &mut Option<u64>) -> Option<ServerMessage> {
    let (version, liste) = inst.alertes.as_ref();
    if *envoyee == Some(*version) {
        return None;
    }
    *envoyee = Some(*version);
    Some(ServerMessage::Alertes { tick: inst.tick, alertes: liste.clone() })
}

/// Ce qu'un client a reçu de l'organigramme (D-01) : la version de chaque formation, et la
/// génération entière quand il a tout reçu.
#[derive(Debug, Clone, Default)]
pub struct SuiviOrganigramme {
    generation: Option<u64>,
    envoyees: BTreeMap<u32, u64>,
}

impl SuiviOrganigramme {
    /// Les formations dont la version n'est pas celle déjà envoyée, [`MAX_FORMATIONS_VUES`] au
    /// plus : le reste à l'état suivant.
    pub fn maj(&mut self, inst: &Instantane) -> Option<ServerMessage> {
        let vue = inst.organigramme.as_ref();
        if self.generation == Some(vue.generation) {
            return None;
        }
        let mut formations = Vec::new();
        let mut complet = true;
        for (version, f) in &vue.formations {
            if self.envoyees.get(&f.numero) == Some(version) {
                continue;
            }
            if formations.len() == MAX_FORMATIONS_VUES {
                complet = false;
                break;
            }
            self.envoyees.insert(f.numero, *version);
            formations.push(f.clone());
        }
        if complet {
            self.generation = Some(vue.generation);
        }
        (!formations.is_empty()).then_some(ServerMessage::Organigramme { tick: inst.tick, formations })
    }
}

/// État par tile, avec sa version (tick du dernier changement).
pub type ParTile<T> = BTreeMap<TileId, (u64, Arc<T>)>;

/// Tiles de `etats` à moins de `rayon` de `centre` dont la version n'est pas celle déjà
/// envoyée au client (`envoyes`), les plus proches d'abord, dans le budget ; triées.
fn tiles_changees<T: Clone>(
    etats: &ParTile<T>,
    centre: Pos,
    rayon: f32,
    (budget, max): (usize, usize),
    taille: impl Fn(&T) -> usize,
    envoyes: &mut BTreeMap<TileId, u64>,
) -> Option<Vec<T>> {
    // Le coin d'une tile est à 710 m de son centre, et la vue à une demi-tile du centre de la sienne.
    let n = ((rayon + 710.0) / TILE_SIZE + 0.5).ceil() as i32;
    let TileId { ix, iy } = centre.tile;
    let mut proches: Vec<(f32, TileId, u64, &Arc<T>)> = (ix - n..=ix + n)
        .flat_map(move |ix| etats.range(TileId { ix, iy: iy - n }..=TileId { ix, iy: iy + n }))
        .filter(|(t, (v, _))| envoyes.get(t) != Some(v))
        .map(|(t, (v, x))| (centre.distance(Pos { tile: *t, local: [0.0; 2] }), *t, *v, x))
        .filter(|(d, ..)| *d <= rayon + 710.0)
        .collect();
    if proches.is_empty() {
        return None;
    }
    proches.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut total = 1 + 8 + 2;
    let mut tiles = Vec::new();
    for (_, t, v, x) in proches {
        total += taille(x);
        if (total > budget && !tiles.is_empty()) || tiles.len() >= max {
            break;
        }
        envoyes.insert(t, v);
        tiles.push((t, x.as_ref().clone()));
    }
    tiles.sort_by_key(|x| x.0);
    Some(tiles.into_iter().map(|x| x.1).collect())
}

/// Constructions de l'instantané à moins de [`RAYON_CONSTRUCTIONS`] de `centre` qui ont changé
/// depuis l'envoi au client (`envoyes`), les plus proches d'abord, dans le budget.
pub fn constructions_vues(
    inst: &Instantane,
    centre: Pos,
    envoyes: &mut BTreeMap<TileId, u64>,
) -> Option<ServerMessage> {
    let limites = (budgets::budgets().constructions, MAX_TILES_CONSTRUCTIONS);
    let tiles = tiles_changees(&inst.constructions, centre, RAYON_CONSTRUCTIONS, limites, |c| c.taille(), envoyes)?;
    Some(ServerMessage::Constructions { tick: inst.tick, tiles })
}

/// Cratères et ponts touchés de l'instantané à moins de `RAYON_COUPURES` de `centre` qui ont
/// changé depuis l'envoi au client (`envoyes`), les plus proches d'abord, dans le budget (B-05).
pub fn coupures_vues(inst: &Instantane, centre: Pos, envoyes: &mut BTreeMap<TileId, u64>) -> Option<ServerMessage> {
    use beta1_common::protocol::{CoupuresTile, MAX_TILES_COUPURES, RAYON_COUPURES};
    let limites = (budgets::budgets().coupures, MAX_TILES_COUPURES);
    let tiles = tiles_changees(&inst.coupures, centre, RAYON_COUPURES, limites, CoupuresTile::taille, envoyes)?;
    Some(ServerMessage::Coupures { tick: inst.tick, tiles })
}

/// Logements des colons de chaque tile qui en a eu : (version, état).
pub type HabitantsVus = ParTile<beta1_common::protocol::HabitantsTile>;

/// Logements des colons de l'instantané à moins de `RAYON_HABITANTS` de `centre` qui ont changé depuis
/// l'envoi au client (`envoyes`), les plus proches d'abord, dans le budget (A-15).
pub fn habitants_vus(inst: &Instantane, centre: Pos, envoyes: &mut BTreeMap<TileId, u64>) -> Option<ServerMessage> {
    use beta1_common::protocol::{HabitantsTile, MAX_TILES_HABITANTS, RAYON_HABITANTS};
    let limites = (budgets::budgets().habitants, MAX_TILES_HABITANTS);
    let etats = inst.habitants.as_ref()?;
    let tiles = tiles_changees(etats, centre, RAYON_HABITANTS, limites, HabitantsTile::taille, envoyes)?;
    Some(ServerMessage::Habitants { tick: inst.tick, tiles })
}

/// Colons dans les rues, chez eux à moins de `RAYON_PASSANTS` de `centre`, dont la tile a changé depuis l'envoi au client
/// (`envoyes`), les plus proches d'abord, dans le budget (A-15).
pub fn passants_vus(inst: &Instantane, centre: Pos, envoyes: &mut BTreeMap<TileId, u64>) -> Option<ServerMessage> {
    use beta1_common::protocol::{MAX_TILES_PASSANTS, PassantsTile, RAYON_PASSANTS};
    let limites = (budgets::budgets().passants, MAX_TILES_PASSANTS);
    let tiles = tiles_changees(&inst.passants, centre, RAYON_PASSANTS, limites, PassantsTile::taille, envoyes)?;
    Some(ServerMessage::Passants { tick: inst.tick, tiles })
}

/// Actions en cours à portée de la vue (`centre`), si elles diffèrent de celles déjà envoyées :
/// les [`MAX_ACTIONS`] plus proches.
pub fn actions_vues(
    inst: &Instantane,
    centre: Pos,
    envoyees: &mut (Vec<ActionVue>, Vec<ZoneActive>),
) -> Option<ServerMessage> {
    let mut unites: Vec<(f32, ActionVue)> = inst
        .rangs
        .actions(inst, centre)
        .map(|(p, a)| (centre.distance(*p), *a))
        .filter(|x| x.0 <= RAYON_UNITES)
        .collect();
    if unites.len() > MAX_ACTIONS {
        unites.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.numero.cmp(&b.1.numero)));
        unites.truncate(MAX_ACTIONS);
        unites.sort_unstable_by_key(|x| x.1.numero);
    }
    let unites: Vec<ActionVue> = unites.into_iter().map(|x| x.1).collect();
    let zones: Vec<ZoneActive> = inst
        .actions
        .zones
        .iter()
        .filter(|z| centre.distance(z.pos) <= RAYON_UNITES)
        .take(MAX_ACTIONS)
        .copied()
        .collect();
    if (&envoyees.0, &envoyees.1) == (&unites, &zones) {
        return None;
    }
    *envoyees = (unites.clone(), zones.clone());
    Some(ServerMessage::Actions { tick: inst.tick, unites, zones })
}

/// État du feu de chaque tile où il est passé : (version, état).
pub type Feux = ParTile<FeuTile>;

/// Feux de l'instantané à moins de [`RAYON_FEUX`] de `centre` qui ont changé depuis
/// l'envoi au client (`envoyes`), les plus proches d'abord, dans le budget.
pub fn feux_vus(inst: &Instantane, centre: Pos, envoyes: &mut BTreeMap<TileId, u64>) -> Option<ServerMessage> {
    let limites = (budgets::budgets().feux, MAX_TILES_FEUX);
    let tiles = tiles_changees(inst.feux.as_ref()?, centre, RAYON_FEUX, limites, FeuTile::taille, envoyes)?;
    Some(ServerMessage::Feux { tick: inst.tick, tiles })
}

/// Dégâts de l'instantané à moins de [`beta1_common::protocol::RAYON_DEGATS`] de `centre` qui ont
/// changé depuis l'envoi au client (`envoyes`), les plus proches d'abord, dans le budget.
pub fn degats_vus(inst: &Instantane, centre: Pos, envoyes: &mut BTreeMap<TileId, u64>) -> Option<ServerMessage> {
    use beta1_common::protocol::{DegatsTile, MAX_TILES_DEGATS, RAYON_DEGATS};
    let limites = (budgets::budgets().degats, MAX_TILES_DEGATS);
    let tiles = tiles_changees(&inst.degats, centre, RAYON_DEGATS, limites, DegatsTile::taille, envoyes)?;
    Some(ServerMessage::Degats { tick: inst.tick, tiles })
}

/// Corps de chaque tile qui en a eu : (version, état).
pub type CorpsVus = ParTile<CorpsTile>;

/// Corps de l'instantané à moins de [`RAYON_CORPS`] de `centre` qui ont changé depuis
/// l'envoi au client (`envoyes`), les plus proches d'abord, dans le budget.
pub fn corps_vus(inst: &Instantane, centre: Pos, envoyes: &mut BTreeMap<TileId, u64>) -> Option<ServerMessage> {
    let limites = (budgets::budgets().corps, MAX_TILES_CORPS);
    let tiles = tiles_changees(inst.corps.as_ref()?, centre, RAYON_CORPS, limites, CorpsTile::taille, envoyes)?;
    Some(ServerMessage::Corps { tick: inst.tick, tiles })
}

/// Ce que tous les joueurs lisent pareil : fait une fois, par le thread du premier, et non par la simulation, qui ne
/// l'attend pas.
impl Instantane {
    /// Densité de chaque tile active, si elle part à ce tick.
    pub fn densites(&self) -> Option<&BTreeMap<TileId, DensiteTile>> {
        let compter = || self.tiles.iter().map(|(&t, z)| (t, densite(t, z))).collect();
        self.densites.as_ref().map(|d| d.get_or_init(compter))
    }

    /// Message des positions, encodé, s'il part à ce tick.
    pub fn positions(&self) -> Option<Bytes> {
        let encoder = || {
            let toutes = positions(self.tick, (&self.unites, &self.aeronefs), (&self.navires, &self.trains));
            toutes.encode().into()
        };
        self.positions.as_ref().map(|p| p.get_or_init(encoder).clone())
    }
}

/// Toutes les unités, tous les aéronefs, tous les navires à flot et tous les trains de l'instantané,
/// (tile, numéro) croissants, [`MAX_POSITIONS`] au plus.
pub fn positions(
    tick: u64,
    (unites, aeronefs): (&[UniteVue], &[AeronefVue]),
    (navires, trains): (&[NavireVue], &[TrainVue]),
) -> ServerMessage {
    let mut positions: Vec<PositionVue> = unites
        .iter()
        .map(|u| PositionVue::new(u.numero, u.genre, Sorte::Unite, u.pos))
        .chain(aeronefs.iter().map(|a| PositionVue::new(a.numero, a.genre, Sorte::Aeronef, a.pos)))
        .chain(navires.iter().map(|n| PositionVue::new(n.numero, n.genre, Sorte::Navire, n.pos)))
        .chain(trains.iter().map(|t| PositionVue::new(t.numero, t.genre, Sorte::Train, t.pos())))
        .collect();
    positions.sort_unstable_by_key(|p| (p.tile, p.numero));
    positions.truncate(MAX_POSITIONS);
    ServerMessage::Positions { tick, positions }
}

/// Densité des zombies d'une tile : niveau de chaque case de 50 m.
pub fn densite(tile: TileId, zombies: &[ZombieInst]) -> DensiteTile {
    let c = CASES_DENSITE;
    let mut comptes = vec![0u32; c * c];
    for ZombieInst { local: l, .. } in zombies {
        let case = |x: f32| (((x + 500.0) / CASE_DENSITE) as usize).min(c - 1);
        comptes[case(l[1]) * c + case(l[0])] += 1;
    }
    DensiteTile { tile, niveaux: comptes.into_iter().map(niveau).collect() }
}

/// Densités de l'instantané à moins de [`RAYON_DENSITES`] de `centre`, les tiles les plus proches d'abord, dans le budget.
pub fn densites_vues(inst: &Instantane, centre: Pos) -> Option<ServerMessage> {
    let densites = inst.densites()?;
    let n = (RAYON_DENSITES / 1000.0).ceil() as i32;
    let mut proches: Vec<(f32, &DensiteTile)> = Vec::new();
    for dx in -n..=n {
        for dy in -n..=n {
            let t = TileId { ix: centre.tile.ix + dx, iy: centre.tile.iy + dy };
            let Some(d) = densites.get(&t) else { continue };
            let dist = centre.distance(Pos { tile: t, local: [0.0, 0.0] });
            if dist <= RAYON_DENSITES {
                proches.push((dist, d));
            }
        }
    }
    proches.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.tile.cmp(&b.1.tile)));
    // En-tête : type, tick, nombre de tiles.
    let mut taille = 1 + 8 + 3;
    let mut tiles = Vec::new();
    for (_, d) in proches {
        taille += d.taille();
        if taille > budgets::budgets().densites {
            break;
        }
        tiles.push(d.clone());
    }
    Some(ServerMessage::Densites { tick: inst.tick, tiles })
}

/// Tiles actives autour de `centre` (A-01), si elles ont changé depuis le dernier envoi (`envoyees` :
/// tile de la vue, et ce qu'elle a reçu). Cherchées au rythme des densités, ou dès que la vue
/// change de tile.
pub fn actives_vues(
    inst: &Instantane,
    centre: Pos,
    envoyees: &mut Option<(TileId, ActivesVues)>,
) -> Option<ServerMessage> {
    if inst.densites.is_none() && envoyees.is_some_and(|(t, _)| t == centre.tile) {
        return None;
    }
    let v = ActivesVues::autour(centre.tile, |t| inst.tiles.contains_key(&t));
    let change = envoyees.is_none_or(|(_, x)| x != v);
    *envoyees = Some((centre.tile, v));
    change.then_some(ServerMessage::Actives(v))
}

/// Ce que la simulation envoie à chaque client.
#[derive(Clone)]
struct Envoi {
    octets: Bytes,
    zombies: Option<Arc<Instantane>>,
}

/// Un client connecté. Tout ce que la simulation en lit est sous un seul verrou : deux verrous pris
/// dans des ordres différents par la simulation et par une arrivée gèleraient la partie.
struct Abonne {
    /// Numéro de connexion.
    connexion: u64,
    /// Adresse (sa voix aux votes, H-04).
    adresse: String,
    /// Dernier pseudo sous lequel il s'est montré.
    pseudo: Option<String>,
    /// Sa couleur : le plus petit rang, à partir de 1, qu'aucun autre n'a à son arrivée.
    couleur: u16,
    /// Son arrivée.
    depuis: Instant,
    /// File des états.
    file: Sender<Envoi>,
    /// File de ce qui n'est que pour lui, envoyé avant les états.
    urgents: Sender<Vec<u8>>,
}

/// Les files d'un client, côté thread.
struct Files {
    etats: Receiver<Envoi>,
    urgents: Receiver<Vec<u8>>,
}

impl Files {
    /// Les états en attente, les plus vieux d'abord ; au-delà de [`ETATS_EN_RETARD`], le dernier seul, et combien
    /// sont sautés. `None` : la simulation a retiré ce client.
    fn etats(&self) -> Option<(Vec<Envoi>, usize)> {
        let mut etats = Vec::new();
        loop {
            match self.etats.try_recv() {
                Ok(e) => etats.push(e),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) if etats.is_empty() => return None,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        let sautes = if etats.len() > ETATS_EN_RETARD { etats.len() - 1 } else { 0 };
        Some((etats.split_off(sautes), sautes))
    }
}

/// File commune des ordres : des threads des clients vers la simulation.
struct FileOrdres {
    envoi: Sender<OrdreRecu>,
    reception: Receiver<OrdreRecu>,
}

impl Default for FileOrdres {
    fn default() -> Self {
        let (envoi, reception) = bounded(FILE_ORDRES);
        FileOrdres { envoi, reception }
    }
}

/// Token bucket.
struct Seau {
    jetons: f32,
    depuis: Instant,
    /// Jetons rendus par seconde.
    debit: f32,
    /// Jetons au plus.
    rafale: f32,
}

impl Seau {
    fn new(debit: f32, rafale: f32, jetons: f32) -> Seau {
        Seau { jetons, depuis: Instant::now(), debit, rafale }
    }
    /// Prend `n` jetons s'ils y sont ; plus que la rafale : un seau plein suffit.
    fn prendre(&mut self, n: f32) -> bool {
        let maintenant = Instant::now();
        let dt = maintenant.duration_since(self.depuis).as_secs_f32();
        self.depuis = maintenant;
        self.jetons = (self.jetons + dt * self.debit).min(self.rafale);
        let n = n.min(self.rafale);
        let assez = self.jetons >= n;
        if assez {
            self.jetons -= n;
        }
        assez
    }
}

/// Ce qu'un client peut demander (H-02) : des ordres et des requêtes, des unités à faire marcher, des paroles.
struct Quota {
    ordres: Seau,
    unites: Seau,
    paroles: Seau,
}

impl Quota {
    /// Quota d'une nouvelle connexion. Ses unités ne sont qu'à une seconde de crédit, qui se
    /// remplit ensuite : se reconnecter ne le remplit pas plus vite.
    fn new() -> Quota {
        Quota {
            ordres: Seau::new(ORDRES_PAR_SECONDE, RAFALE_ORDRES, RAFALE_ORDRES),
            unites: Seau::new(UNITES_PAR_SECONDE, RAFALE_UNITES, UNITES_PAR_SECONDE),
            paroles: Seau::new(paroles::PAR_SECONDE, paroles::RAFALE, paroles::RAFALE),
        }
    }
    /// Un ordre qui fait marcher `unites` unités passe.
    fn ordre(&mut self, unites: usize) -> bool {
        self.ordres.prendre(1.0) && self.unites.prendre(unites as f32)
    }
    /// Une requête (demande de frappe, voix) passe.
    fn requete(&mut self) -> bool {
        self.ordres.prendre(1.0)
    }
    /// Une parole passe.
    fn parole(&mut self) -> bool {
        self.paroles.prendre(1.0)
    }
}

/// Unités que `ordre` fait marcher, d'après l'organigramme `vue` : `Tenir` les arrête, un réglage de tir
/// ou un groupement ne les déplacent pas ; sans itinéraire, ils passent toujours.
fn unites_en_marche(ordre: &OrdreRecu, vue: &VueOrganigramme) -> usize {
    match (&ordre.consigne, &ordre.cible) {
        (Consigne::Tenir | Consigne::Tirer(_) | Consigne::Grouper(_), _) => 0,
        (_, Cible::Unites(u)) => u.len(),
        (_, Cible::Formation(n)) => vue.effectif(*n),
    }
}

/// État partagé entre la simulation et les threads réseau.
#[derive(Default)]
pub struct Shared {
    tick: AtomicU64,
    camera: Mutex<Option<Pos>>,
    depart: Mutex<Option<Depart>>,
    catalogue: Arc<Vec<u8>>,
    affichage: Arc<Vec<u8>>,
    /// Derniers organigramme et groupements publiés : ce que pèse le quota des ordres, et ce que tient un contrôle exclusif.
    armee: Mutex<verrous::Armee>,
    /// Clients connectés.
    clients: Mutex<Vec<Abonne>>,
    /// Arrivées et départs : tant qu'il n'y en a pas, les adresses sont les mêmes.
    mouvements: AtomicU64,
    /// Calculs des threads des clients, quelques-uns à la fois.
    creneaux: Creneaux,
    /// Dernier numéro de connexion donné (0 : aucun ; l'auteur d'un ordre interne).
    connexions: AtomicU64,
    ordres: FileOrdres,
    /// Ce que les joueurs se disent.
    paroles: paroles::Paroles,
    /// Régiments sous le contrôle exclusif d'un joueur.
    pub verrous: verrous::Verrous,
    /// Ordres perdus : rate limit d'un client, ou file pleine.
    ordres_perdus: AtomicU64,
    /// Heure UTC du tick 0 (ms).
    heure_depart: AtomicI64,
    /// Vitesse du temps (1 hors essai local), envoyée au `Welcome` ; 0 : pas encore fixée (1).
    vitesse: std::sync::atomic::AtomicU8,
    /// Prévision météo en vigueur.
    meteo: Mutex<Option<Arc<Prevision>>>,
    /// Vue contrôle : dernier état des communes et totaux.
    controle: Mutex<Option<Arc<ControlePublie>>>,
    /// Scénario joué, donné par `GET /etat`.
    scenario: Mutex<String>,
    /// Cadence du temps (A-02), en pour cent ; 0 : pas encore publiée (100).
    cadence: std::sync::atomic::AtomicU8,
    /// Tiles actives, données par `GET /etat`.
    tiles_actives: std::sync::atomic::AtomicU32,
    /// Tirs nucléaires reçus (P-27, essai), pris au tick suivant.
    /// Demandes et voix reçues (H-04), en attente du prochain tick.
    requetes: Mutex<Vec<crate::dissuasion::RequeteRecue>>,
    /// Proxy de confiance, qui donne l'adresse du client ; sans lui, l'adresse du pair TCP.
    pub proxy: Option<Proxy>,
    /// Le journal a déjà dit qu'une connexion est arrivée sans la preuve du proxy.
    sans_preuve_dit: AtomicBool,
    /// Centre de la vue de chaque client connecté : seules les tiles de feu proches d'une vue
    /// sont recodées (P-27 : des milliers de tiles en feu à la fois).
    vues: Mutex<BTreeMap<u64, Pos>>,
    /// Joueurs connectés au plus (`--joueurs-max`) ; 0 : sans limite. Au-delà, le handshake
    /// répond « serveur plein » ([`RejectReason::Full`]).
    pub joueurs_max: usize,
    /// Places prises : une par client accepté, du `Welcome` à sa déconnexion.
    places: AtomicUsize,
    /// Adresses exclues par l'administrateur ([`administration`]).
    exclusions: administration::Exclusions,
    /// Dépôts au dernier relevé, pour l'administrateur.
    depots: Mutex<DepotsVus>,
}

/// Place d'un joueur, rendue à sa déconnexion.
struct Place<'a>(&'a AtomicUsize);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Shared {
    /// État partagé, avec la caméra de départ des clients, la population de
    /// départ des tiles, le catalogue et l'affichage encodés (envoyés au `Welcome`).
    pub fn new(camera: Pos, depart: Depart, catalogue: Vec<u8>, affichage: Vec<u8>) -> Shared {
        Shared {
            camera: Mutex::new(Some(camera)),
            depart: Mutex::new(Some(depart)),
            catalogue: Arc::new(catalogue),
            affichage: Arc::new(affichage),
            ..Default::default()
        }
    }
    /// Prend une place de joueur ; `None` si le serveur est plein ([`Shared::joueurs_max`]).
    fn prendre_place(&self) -> Option<Place<'_>> {
        let max = if self.joueurs_max == 0 { usize::MAX } else { self.joueurs_max };
        self.places
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < max).then_some(n + 1))
            .ok()
            .map(|_| Place(&self.places))
    }
    /// Publie l'horloge du monde (heure du tick 0, lue au handshake).
    pub fn fixer_horloge(&self, h: Horloge) {
        self.heure_depart.store(h.depart, Ordering::Relaxed);
    }
    /// Publie le scénario joué (route `/etat`).
    pub fn fixer_scenario(&self, s: &str) {
        *self.scenario.lock().unwrap_or_else(PoisonError::into_inner) = s.to_owned();
    }
    /// Publie la cadence du temps (A-02) et le nombre de tiles actives (route `/etat`).
    pub fn publier_charge(&self, cadence: u8, tiles_actives: usize) {
        JAUGES.tiles_actives.store(tiles_actives as u64, Ordering::Relaxed);
        self.cadence.store(cadence, Ordering::Relaxed);
        self.tiles_actives.store(tiles_actives.min(u32::MAX as usize) as u32, Ordering::Relaxed);
    }
    /// Cadence du temps publiée, en pour cent.
    pub fn cadence(&self) -> u8 {
        match self.cadence.load(Ordering::Relaxed) {
            0 => beta1_common::protocol::CADENCE_PLEINE,
            c => c,
        }
    }
    /// Publie la vitesse du temps (essai local), envoyée au handshake.
    pub fn fixer_vitesse(&self, v: u8) {
        self.vitesse.store(v, Ordering::Relaxed);
    }
    fn horloge(&self) -> Horloge {
        Horloge { depart: self.heure_depart.load(Ordering::Relaxed) }
    }
    /// Publie la prévision en vigueur (lue par les threads des clients).
    pub fn publier_meteo(&self, p: Option<Arc<Prevision>>) {
        *self.meteo.lock().unwrap_or_else(PoisonError::into_inner) = p;
    }
    /// Publie l'état des communes et les totaux (vue contrôle, bandeau).
    pub fn publier_controle(&self, c: Option<Arc<crate::controle::EtatControle>>) {
        let avant = self.controle();
        let suivant = c.map(|etat| Arc::new(ControlePublie::suivant(avant.as_deref(), etat)));
        *self.controle.lock().unwrap_or_else(PoisonError::into_inner) = suivant;
    }
    /// Dernier état des communes publié.
    pub fn controle(&self) -> Option<Arc<ControlePublie>> {
        self.controle.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    /// Ce que `f` tire de la prévision en vigueur, à l'heure du tick `tick`.
    fn d_apres_prevision<T>(&self, tick: u64, f: impl FnOnce(Option<&Prevision>, i64) -> T) -> T {
        let prevision = self.meteo.lock().unwrap_or_else(PoisonError::into_inner).clone();
        f(prevision.as_deref(), self.horloge().heure(tick))
    }
    /// Publie le tick courant (lu au handshake).
    pub fn publish_tick(&self, t: u64) {
        self.tick.store(t, Ordering::Relaxed);
    }
    /// Envoie un message à tous les clients ; retire ceux qui sont partis.
    pub fn broadcast(&self, bytes: Vec<u8>) {
        self.envoyer(Envoi { octets: bytes.into(), zombies: None });
    }
    /// Envoie l'état et l'instantané des zombies, que chaque client filtre selon sa vue.
    pub fn broadcast_etat(&self, bytes: Vec<u8>, zombies: Arc<Instantane>) {
        *self.armee.lock().unwrap_or_else(PoisonError::into_inner) =
            verrous::Armee { organigramme: zombies.organigramme.clone(), groupements: zombies.groupements.clone() };
        if let Some(d) = &zombies.depots {
            *self.depots.lock().unwrap_or_else(PoisonError::into_inner) = d.clone();
        }
        self.envoyer(Envoi { octets: bytes.into(), zombies: Some(zombies) });
    }
    fn envoyer(&self, e: Envoi) {
        let mut c = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        let avant = c.len();
        c.retain(|a| match a.file.try_send(e.clone()) {
            Err(TrySendError::Disconnected(_)) => false,
            Err(TrySendError::Full(_)) => {
                JAUGES.envois_perdus.fetch_add(1, Ordering::Relaxed);
                true
            }
            Ok(()) => true,
        });
        if c.len() < avant {
            self.mouvements.fetch_add(1, Ordering::Release);
        }
        // La vue de qui n'est plus là s'oublie.
        let mut vues = self.vues.lock().unwrap_or_else(PoisonError::into_inner);
        if c.len() < avant || vues.len() > c.len() {
            let presents: BTreeSet<u64> = c.iter().map(|a| a.connexion).collect();
            vues.retain(|n, _| presents.contains(n));
        }
    }
    /// Centre de la vue du client de la connexion `client`.
    pub fn poser_vue(&self, client: u64, centre: Pos) {
        self.vues.lock().unwrap_or_else(PoisonError::into_inner).insert(client, centre);
    }
    /// Centres des vues des clients connectés.
    pub fn vues(&self) -> Regards {
        Regards::new(self.vues.lock().unwrap_or_else(PoisonError::into_inner).values().copied().collect())
    }
    /// Envoie un message au seul client de la connexion `client` (l'auteur d'un ordre), s'il est
    /// encore là, avant les états qui l'attendent ; une file pleine le perd.
    pub fn envoyer_a(&self, client: u64, bytes: Vec<u8>) {
        let c = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(a) = c.iter().find(|a| a.connexion == client)
            && let Err(TrySendError::Full(_)) = a.urgents.try_send(bytes)
        {
            JAUGES.envois_perdus.fetch_add(1, Ordering::Relaxed);
        }
    }
    /// Ordres perdus depuis le démarrage (rate limit ou file pleine).
    pub fn ordres_perdus(&self) -> u64 {
        self.ordres_perdus.load(Ordering::Relaxed)
    }
    /// Retire les ordres en attente, `max` au plus, dans l'ordre d'arrivée.
    pub fn prendre_ordres(&self, max: usize) -> Vec<OrdreRecu> {
        self.ordres.reception.try_iter().take(max).collect()
    }
    fn recevoir_requete(&self, quota: &mut Quota, r: crate::dissuasion::RequeteRecue) -> Result<(), RaisonPerdu> {
        if !quota.requete() {
            return Err(self.perdre(RaisonPerdu::Debit));
        }
        let mut v = self.requetes.lock().unwrap_or_else(PoisonError::into_inner);
        // Bornées comme les ordres ; la file ne grossit pas sans fin.
        if v.len() >= ORDRES_PAR_TICK {
            return Err(self.perdre(RaisonPerdu::Charge));
        }
        v.push(r);
        Ok(())
    }
    /// Compte un ordre perdu.
    fn perdre(&self, raison: RaisonPerdu) -> RaisonPerdu {
        self.ordres_perdus.fetch_add(1, Ordering::Relaxed);
        JAUGES.ordres_perdus.fetch_add(1, Ordering::Relaxed);
        raison
    }
    /// Retire les demandes et les voix reçues, dans l'ordre d'arrivée.
    pub fn prendre_requetes(&self) -> Vec<crate::dissuasion::RequeteRecue> {
        std::mem::take(&mut *self.requetes.lock().unwrap_or_else(PoisonError::into_inner))
    }
    /// Arrivées et départs depuis le démarrage.
    fn mouvements(&self) -> u64 {
        self.mouvements.load(Ordering::Acquire)
    }
    /// Adresses des clients connectés, sans doublon.
    pub fn adresses(&self) -> std::collections::BTreeSet<String> {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|a| a.adresse.clone()).collect()
    }
    /// Derniers organigramme et groupements publiés.
    fn armee(&self) -> verrous::Armee {
        self.armee.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    fn recevoir_ordre(&self, quota: &mut Quota, ordre: OrdreRecu) -> Result<(), RaisonPerdu> {
        let armee = self.armee();
        if !quota.ordre(unites_en_marche(&ordre, &armee.organigramme)) {
            return Err(self.perdre(RaisonPerdu::Debit));
        }
        // Un refus, pas une perte : le joueur en connaît la raison, et le serveur va bien.
        if self.verrous.interdit(&ordre, &armee, Instant::now()) {
            return Err(RaisonPerdu::Verrou);
        }
        self.ordres.envoi.try_send(ordre).map_err(|_| self.perdre(RaisonPerdu::Charge))
    }
    /// Une connexion est arrivée sans la preuve du proxy : dit une fois au journal, sans adresse.
    fn dire_sans_preuve(&self) {
        if !self.sans_preuve_dit.swap(true, Ordering::Relaxed) {
            warn!(
                "connexion sans la preuve du proxy ({}) : l'adresse du joueur n'est pas crue, celle du pair TCP \
                 porte sa voix ; si tous les joueurs sont dans ce cas, le proxy n'envoie pas la bonne preuve",
                identite::ENTETE_PREUVE
            );
        }
    }
    /// Nombre de clients connectés.
    pub fn client_count(&self) -> usize {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
    fn camera(&self) -> Pos {
        self.camera
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or(Pos { tile: TileId { ix: 0, iy: 0 }, local: [0.0; 2] })
    }
    fn depart(&self) -> Depart {
        self.depart.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or(Depart {
            publication: "0".into(),
            densite: 0.0,
            zones: 0,
            sans_zombie: Vec::new(),
        })
    }
    /// Abonne un nouveau client : son numéro de connexion, ses files d'envoi.
    fn subscribe(&self, adresse: String) -> (u64, Files) {
        let (file, etats) = bounded(QUEUE_DEPTH);
        let (envoi, urgents) = bounded(FILE_URGENTS);
        let connexion = self.connexions.fetch_add(1, Ordering::Relaxed) + 1;
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        let prises: BTreeSet<u16> = clients.iter().map(|a| a.couleur).collect();
        let couleur = (1..u16::MAX).find(|c| !prises.contains(c)).unwrap_or(u16::MAX);
        let depuis = Instant::now();
        clients.push(Abonne { connexion, adresse, pseudo: None, couleur, depuis, file, urgents: envoi });
        drop(clients);
        self.mouvements.fetch_add(1, Ordering::Release);
        (connexion, Files { etats, urgents })
    }
}

thread_local! {
    /// Octets envoyés au client de ce thread (un thread par client) depuis la dernière mesure
    /// de son débit (télémétrie, H-08).
    static ENVOYES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Écrit un message encodé pour le client, compté par type de message (télémétrie, H-08). Il part avec les suivants, au
/// `flush` : une écriture réseau par état, pas une par message.
fn emettre(ws: &mut tungstenite::WebSocket<TcpStream>, octets: Bytes) -> tungstenite::Result<()> {
    JAUGES.emis(&octets);
    ENVOYES.with(|n| n.set(n.get() + octets.len() as u64));
    ws.write(Message::Binary(octets))
}

/// Période de la mesure du débit et de la file d'envoi de chaque client.
const MESURE_CLIENT: Duration = Duration::from_secs(1);

/// Accepte les connexions en tâche de fond.
pub fn listen(listener: TcpListener, shared: Arc<Shared>) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let s = shared.clone();
            thread::spawn(move || {
                en_retrait(Retrait::Joueur);
                if let Err(e) = serve(stream, &s) {
                    debug!("client : {e}");
                }
            });
        }
    });
}

/// Une connexion qui ne dit pas ce qu'elle veut dans ce délai est fermée : requête HTTP, poignée
/// de main WebSocket, premier message.
const ATTENTE_REQUETE: Duration = Duration::from_secs(5);
/// Un client qui ne lit plus rien pendant ce délai est déconnecté : il rend sa place et son thread.
const ATTENTE_ECRITURE: Duration = Duration::from_secs(30);
/// Le joueur de cette adresse, tel que le journal le nomme : son pseudonyme du jour.
fn au_journal(adresse: &str) -> String {
    identite::pseudonyme(adresse, crate::telemetrie::maintenant_s() / 86_400)
}

/// Pourquoi la connexion d'un joueur s'est rompue : `coupure`, son jeu s'est fermé ou son réseau est tombé, sans un adieu ;
/// `lent`, il ne lisait plus rien depuis [`ATTENTE_ECRITURE`] ; `erreur`, le reste.
fn rupture(e: &(dyn std::error::Error + 'static)) -> &'static str {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, TimedOut, UnexpectedEof, WouldBlock};
    use tungstenite::Error;
    use tungstenite::error::ProtocolError::ResetWithoutClosingHandshake;
    match e.downcast_ref::<Error>() {
        Some(Error::Protocol(ResetWithoutClosingHandshake) | Error::ConnectionClosed) => "coupure",
        Some(Error::Io(x)) => match x.kind() {
            BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof => "coupure",
            TimedOut | WouldBlock => "lent",
            _ => "erreur",
        },
        _ => "erreur",
    }
}

/// Une connexion : une route HTTP, ou un joueur, servi jusqu'à son départ.
fn serve(stream: TcpStream, shared: &Shared) -> Result<(), Box<dyn std::error::Error>> {
    let Some((mut ws, adresse, _place)) = accueillir(stream, shared)? else { return Ok(()) };
    let (connexion, files) = shared.subscribe(adresse.clone());
    let mut present = Present::arrive(au_journal(&adresse));
    let fin = tenir(&mut ws, &files, Client::new(connexion, adresse), shared, &mut present);
    shared.verrous.partir(connexion);
    if let Err(e) = &fin {
        present.raison = rupture(e.as_ref());
    }
    fin
}

/// Sert un joueur jusqu'à son départ, dont elle note la raison ; en erreur, sa connexion s'est rompue ([`rupture`]).
fn tenir(
    ws: &mut tungstenite::WebSocket<TcpStream>,
    files: &Files,
    mut client: Client,
    shared: &Shared,
    present: &mut Present,
) -> Result<(), Box<dyn std::error::Error>> {
    // Le débit se mesure hors du Welcome (catalogue compris), envoyé une fois.
    ENVOYES.with(|n| n.set(0));
    let mut mesure = Instant::now();
    loop {
        ws.get_mut().set_read_timeout(Some(client.reveil.attente(Instant::now())))?;
        match ws.read() {
            Ok(Message::Binary(b)) => {
                JAUGES.recu(&b);
                if !client.recevoir(&b, shared) {
                    present.raison = "protocole";
                    ws.close(None)?;
                    return Ok(());
                }
            }
            Ok(Message::Close(_)) => {
                present.raison = "fermeture";
                return Ok(());
            }
            Ok(Message::Pong(b)) => client.liaison.retour(&b, Instant::now()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.into()),
        }
        let Some((etats, sautes)) = files.etats() else {
            present.raison = "retire";
            return congedier(ws);
        };
        JAUGES.envois_perdus.fetch_add(sautes as u64, Ordering::Relaxed);
        client.reveil.etats(etats.len() + sautes, Instant::now());
        for envoi in etats {
            for b in files.urgents.try_iter() {
                emettre(ws, b.into())?;
            }
            emettre(ws, envoi.octets)?;
            if let (Some(inst), Some(vue)) = (&envoi.zombies, client.vue) {
                // Le créneau est rendu avant d'écrire : un lien lent n'en retient pas.
                let messages = {
                    let _creneau = shared.creneaux.prendre();
                    client.etat(inst, vue, shared)
                };
                for b in messages {
                    emettre(ws, b)?;
                }
            }
        }
        for b in files.urgents.try_iter() {
            emettre(ws, b.into())?;
        }
        client.sonder(ws)?;
        ws.flush()?;
        let duree = mesure.elapsed();
        if duree >= MESURE_CLIENT {
            let i = instruments();
            i.debit.record(ENVOYES.with(|n| n.replace(0)) as f64 / duree.as_secs_f64(), &[]);
            i.file.record(files.etats.len() as u64, &[]);
            i.liaisons.add(1, &[opentelemetry::KeyValue::new("niveau", liaison::nom(client.liaison.niveau()))]);
            if let Some(a) = client.liaison.attente(Instant::now()) {
                i.retard.record(a.as_secs_f64(), &[]);
            }
            mesure = Instant::now();
        }
    }
}

/// Attente au plus de l'adieu d'un joueur exclu : fermer avant qu'il ait tout lu pourrait lui coûter la raison.
const ATTENTE_ADIEU: Duration = Duration::from_secs(2);

/// Dit à un joueur que l'administrateur l'a exclu, et raccroche.
fn congedier(ws: &mut tungstenite::WebSocket<TcpStream>) -> Result<(), Box<dyn std::error::Error>> {
    emettre(ws, ServerMessage::Rejected { reason: RejectReason::Exclu }.encode().into())?;
    ws.close(None)?;
    ws.get_mut().set_read_timeout(Some(ATTENTE_ADIEU))?;
    let debut = Instant::now();
    while debut.elapsed() < ATTENTE_ADIEU && ws.read().is_ok() {}
    Ok(())
}

/// Accueille une connexion : répond à une route HTTP, ou fait la poignée de main WebSocket et
/// le handshake du jeu. Rend le WebSocket d'un joueur accepté, son adresse et sa place (rendue
/// à sa déconnexion) ; rien s'il est refusé ou si c'était une route HTTP.
#[allow(clippy::type_complexity)]
fn accueillir(
    stream: TcpStream,
    shared: &Shared,
) -> Result<Option<(tungstenite::WebSocket<TcpStream>, String, Place<'_>)>, Box<dyn std::error::Error>> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(ATTENTE_REQUETE))?;
    stream.set_write_timeout(Some(ATTENTE_ECRITURE))?;
    if let Some(route) = http::route(&stream)? {
        http::repondre(stream, route, shared)?;
        return Ok(None);
    }
    // tungstenite remet tout son tampon à zéro avant chaque lecture : ses 128 Kio d'office, pour des messages de quelques
    // octets lus vingt fois par seconde, prennent à mille joueurs plus du tiers du processeur, et son cache à la simulation.
    let config = WebSocketConfig::default()
        .read_buffer_size(MAX_CLIENT_MESSAGE)
        .max_message_size(Some(MAX_CLIENT_MESSAGE))
        .max_frame_size(Some(MAX_CLIENT_MESSAGE));
    let pair = stream.peer_addr()?.ip();
    // L'adresse du client : celle que donne le proxy de confiance, s'il est configuré.
    let lue = Arc::new(Mutex::new(Lecture::Pair));
    let (proxy, ecrite) = (shared.proxy.clone(), lue.clone());
    #[allow(clippy::result_large_err)]
    let lire_adresse = move |req: &tungstenite::handshake::server::Request, rep| {
        if let Some(p) = &proxy {
            *ecrite.lock().unwrap_or_else(PoisonError::into_inner) =
                p.lire(|nom| req.headers().get(nom).map(|v| v.as_bytes()));
        }
        Ok(rep)
    };
    let mut ws = tungstenite::accept_hdr_with_config(stream, lire_adresse, Some(config))?;
    let lue = *lue.lock().unwrap_or_else(PoisonError::into_inner);
    let adresse = identite::votant(match lue {
        Lecture::Client(ip) => ip,
        Lecture::Pair => pair,
        Lecture::SansPreuve => {
            shared.dire_sans_preuve();
            pair
        }
    });
    let first = match ws.read()? {
        Message::Binary(b) => b,
        _ => return Ok(None),
    };
    JAUGES.recu(&first);
    let tick = shared.tick.load(Ordering::Relaxed);
    let reply = handshake(
        &first,
        tick,
        shared.horloge().heure(tick),
        shared.vitesse.load(Ordering::Relaxed).max(1),
        shared.camera(),
        &shared.depart(),
        &shared.catalogue,
        &shared.affichage,
    );
    let accepted = matches!(reply, ServerMessage::Welcome { .. });
    let exclu = accepted && shared.exclusions.vise(&adresse);
    // La place est prise avant le Welcome et rendue à la déconnexion.
    let place = if accepted && !exclu { shared.prendre_place() } else { None };
    let (reply, issue) = match (accepted, &place) {
        (true, Some(_)) => (reply, "accepte"),
        (true, None) if exclu => (ServerMessage::Rejected { reason: RejectReason::Exclu }, "exclu"),
        (true, None) => (ServerMessage::Rejected { reason: RejectReason::Full }, "plein"),
        (false, _) => (reply, "refuse"),
    };
    instruments().connexions.add(1, &[opentelemetry::KeyValue::new("issue", issue)]);
    if place.is_none() {
        info!(joueur = au_journal(&adresse), issue, "joueur refusé");
    }
    emettre(&mut ws, reply.encode().into())?;
    ws.flush()?;
    match place {
        Some(p) => Ok(Some((ws, adresse, p))),
        None => {
            ws.close(None)?;
            Ok(None)
        }
    }
}

/// Plugin réseau : en phase Entrees, reçoit les ordres ; en phase Sortie,
/// publie le tick, l'état et l'instantané des zombies.
pub struct ReseauPlugin(pub Arc<Shared>);

impl Plugin for ReseauPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(SharedRes(self.0.clone()))
            .add_systems(
                FixedUpdate,
                recevoir_ordres
                    .in_set(Phase::Entrees)
                    .in_set(ReceptionOrdres)
                    .after(crate::commandement::OrdresDuDepart)
                    .before(crate::commandement::Decomposition),
            )
            .add_systems(FixedUpdate, recevoir_requetes.in_set(Phase::Entrees).before(crate::dissuasion::RequetesLues))
            .add_systems(
                FixedUpdate,
                (
                    publier_meteo,
                    publier_controle.after(crate::controle::Calcul),
                    accuser_poses,
                    repondre_demandes,
                    refus::dire,
                )
                    .in_set(Phase::Sortie),
            );
        etat::brancher(app);
    }
}

/// Accusés des poses de ce tick ([`crate::constructions::PoseJugee`]) : chacun à son seul auteur.
fn accuser_poses(shared: Res<SharedRes>, mut lues: MessageReader<crate::constructions::PoseJugee>) {
    for p in lues.read().filter(|p| p.origine != 0) {
        let m = ServerMessage::AccusePose { jeton: p.jeton, elements: p.elements, refus: p.refus.clone() };
        shared.0.envoyer_a(p.origine, m.encode());
    }
}

/// Demandes et voix arrivées depuis le tick précédent, et les adresses connectées (H-04).
fn recevoir_requetes(
    shared: Res<SharedRes>,
    mut requetes: MessageWriter<crate::dissuasion::RequeteRecue>,
    (mut connectes, mut envoyees): (MessageWriter<crate::dissuasion::Connectes>, Local<(u64, BTreeSet<String>)>),
) {
    requetes.write_batch(shared.0.prendre_requetes());
    // Lus avant les adresses : une arrivée entre les deux se voit au tick suivant.
    let mouvements = shared.0.mouvements();
    if envoyees.0 == mouvements {
        return;
    }
    envoyees.0 = mouvements;
    let a = shared.0.adresses();
    if envoyees.1 != a {
        connectes.write(crate::dissuasion::Connectes(a.clone()));
        envoyees.1 = a;
    }
}

/// Réponses aux demandes de ce tick : chacune à son seul auteur.
fn repondre_demandes(shared: Res<SharedRes>, mut lues: MessageReader<crate::dissuasion::ReponseDemande>) {
    for r in lues.read() {
        shared.0.envoyer_a(r.origine, ServerMessage::AccuseDemande { reponse: r.reponse }.encode());
    }
}

/// Ordres arrivés depuis le tick précédent : ils prennent effet à ce tick.
fn recevoir_ordres(shared: Res<SharedRes>, mut ordres: MessageWriter<OrdreRecu>) {
    ordres.write_batch(shared.0.prendre_ordres(ORDRES_PAR_TICK));
}

/// L'état partagé avec les threads des clients.
#[derive(Resource)]
pub struct SharedRes(Arc<Shared>);

impl SharedRes {
    /// Centres des vues des joueurs : ce qu'il faut préparer pour eux ; rien de simulé n'en dépend.
    pub fn vues(&self) -> Regards {
        self.0.vues()
    }
}

/// État des communes, quand il change : aux threads des clients.
fn publier_controle(shared: Res<SharedRes>, controle: Res<crate::controle::Controle>) {
    if controle.is_changed() {
        shared.0.publier_controle(controle.etat.clone());
    }
}

/// Horloge et prévision, quand elles changent : aux threads des clients.
fn publier_meteo(shared: Res<SharedRes>, horloge: Res<Horloge>, meteo: Res<Meteo>) {
    if horloge.is_changed() {
        shared.0.fixer_horloge(*horloge);
    }
    if meteo.is_changed() {
        shared.0.publier_meteo(meteo.prevision.clone());
    }
}

/// Tiles dont le niveau de population n'est plus celui du départ : compteurs
/// modifiés des tiles inertes, et tiles actives (compteur + zombies).
pub fn ecarts(donnees: &Donnees, stocks: &Stocks, actives: &TilesActives, zombies: &Query<&Zombies>) -> Ecarts {
    let mut e = Ecarts::new();
    let mut noter = |t: TileId, n: u32, depart: u32| {
        let (v, d) = (niveau(n), niveau(depart));
        if v != d {
            e.insert(t, (v, d));
        }
    };
    let index = donnees.0.as_ref().map(|p| &p.national);
    if let Some(x) = index {
        for k in stocks.ecarts() {
            let Some(info) = x.get(k) else { continue };
            if !actives.0.contains_key(&info.tile) {
                noter(info.tile, stocks.n(k), stocks.au_depart(k));
            }
        }
    }
    for (&t, &ent) in &actives.0 {
        let rang = index.and_then(|x| x.rank(t));
        let present = zombies.get(ent).map_or(0, Zombies::total);
        let stock = rang.map_or(0, |k| stocks.n(k));
        noter(t, present + stock, rang.map_or(0, |k| stocks.au_depart(k)));
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_bornees_et_rendues() {
        let shared = Shared { joueurs_max: 2, ..Default::default() };
        let a = shared.prendre_place();
        let b = shared.prendre_place();
        assert!(a.is_some() && b.is_some());
        assert!(shared.prendre_place().is_none(), "serveur plein");
        drop(a);
        assert!(shared.prendre_place().is_some(), "place rendue à la déconnexion");
    }

    #[test]
    fn un_jeu_ferme_n_est_pas_une_erreur() {
        use std::io::{Error, ErrorKind};
        use tungstenite::error::ProtocolError;
        let dit = |e: tungstenite::Error| rupture(&e);
        assert_eq!(dit(ProtocolError::ResetWithoutClosingHandshake.into()), "coupure");
        assert_eq!(dit(Error::from(ErrorKind::ConnectionReset).into()), "coupure");
        // Le délai d'écriture passé : un socket bloquant le dit ainsi.
        assert_eq!(dit(Error::from(ErrorKind::WouldBlock).into()), "lent");
        assert_eq!(dit(ProtocolError::UnmaskedFrameFromClient.into()), "erreur");
        assert_eq!(rupture(&Error::from(ErrorKind::NotConnected)), "erreur");
    }

    /// Des arrivées pendant que la simulation lit les votants et publie : aucune n'attend l'autre.
    #[test]
    fn des_arrivees_ne_bloquent_pas_la_simulation() {
        let shared = Arc::new(Shared::default());
        let (fini, attente) = bounded(2);
        for arrivee in [true, false] {
            let (s, fini) = (shared.clone(), fini.clone());
            thread::spawn(move || {
                for k in 0..20_000 {
                    if arrivee {
                        // Partie aussitôt : sa file est lâchée.
                        s.subscribe(format!("192.0.2.{}", k % 256));
                    } else {
                        s.adresses();
                        s.broadcast(Vec::new());
                    }
                }
                let _ = fini.send(());
            });
        }
        for _ in 0..2 {
            attente.recv_timeout(Duration::from_secs(60)).expect("arrivées et simulation se bloquent");
        }
        let (n, _file) = shared.subscribe("192.0.2.1".into());
        shared.broadcast(Vec::new());
        assert_eq!((n, shared.client_count()), (20_001, 1), "les connexions parties sont oubliées");
        assert_eq!(shared.adresses(), BTreeSet::from(["192.0.2.1".to_owned()]));
    }

    #[test]
    fn un_ordre_pese_ses_unites() {
        let mut q = Quota::new();
        // `depuis` reculé : le temps passe.
        let attendre = |q: &mut Quota, s: u64| {
            for seau in [&mut q.ordres, &mut q.unites] {
                seau.depuis = seau.depuis.checked_sub(Duration::from_secs(s)).unwrap();
            }
        };
        assert!(!q.ordre(256), "une connexion neuve n'a qu'une seconde de crédit");
        assert!(q.ordre(60));
        attendre(&mut q, 60);
        assert!(q.ordre(432) && q.ordre(432), "le plus grand régiment, deux fois de suite");
        assert!(!q.ordre(432));
        assert!(q.ordre(8) && q.ordre(0) && q.requete(), "les petits ordres passent encore");
        attendre(&mut q, 6);
        assert!(q.ordre(432));
        // Plus que la rafale (une formation d'un mod) : un seau plein suffit.
        attendre(&mut q, 60);
        assert!(q.ordre(5_000));
        assert!(!q.ordre(100));
    }

    #[test]
    fn unites_que_fait_marcher_un_ordre() {
        let formation = |numero, parent, membres: std::ops::Range<u32>| {
            let f = beta1_common::protocol::FormationVue {
                numero,
                modele: None,
                echelon: beta1_common::catalogue::Echelon::Groupe,
                parent,
                ordinal: 0,
                regiment: None,
                membres: beta1_common::protocol::Plages::depuis(membres),
                consigne: 0,
                but: None,
                propre: false,
                dissoute: false,
                navire: None,
            };
            (0, f)
        };
        // 3 commande 5, qui commande 4 et 9 ; 7 est à part.
        let formations = vec![
            formation(3, None, 0..6),
            formation(4, Some(5), 6..16),
            formation(5, Some(3), 16..18),
            formation(7, None, 18..50),
            formation(9, Some(5), 50..59),
        ];
        let vue = VueOrganigramme { generation: 1, formations };
        let marcher = Consigne::Rejoindre { but: Pos::new(146, 6837, 0.0, 0.0) };
        let poids = |cible, consigne: &Consigne| {
            unites_en_marche(&OrdreRecu { origine: 1, cible, consigne: consigne.clone() }, &vue)
        };
        assert_eq!(poids(Cible::Formation(3), &marcher), 6 + 10 + 2 + 9);
        assert_eq!(poids(Cible::Formation(5), &marcher), 10 + 2 + 9);
        assert_eq!(poids(Cible::Formation(7), &marcher), 32);
        assert_eq!(poids(Cible::Formation(8), &marcher), 0, "inconnue");
        assert_eq!(poids(Cible::Unites(vec![1, 2, 80]), &marcher), 3);
        assert_eq!(poids(Cible::Formation(3), &Consigne::Tenir), 0, "tenir passe toujours");
    }

    #[test]
    fn urgents_a_part_et_etats_en_retard_sautes() {
        let shared = Shared::default();
        let (n, files) = shared.subscribe("192.0.2.1".into());
        let lus = |files: &Files| {
            let (etats, sautes) = files.etats().expect("encore abonné");
            (etats.iter().map(|e| e.octets[0]).collect::<Vec<_>>(), sautes)
        };
        assert_eq!(lus(&files), (vec![], 0));
        (0..4).for_each(|k| shared.broadcast(vec![k]));
        assert_eq!(lus(&files), (vec![0, 1, 2, 3], 0), "un court retard se rattrape en entier");
        // Le client ne lit plus : sa file déborde, l'accusé de son ordre a quand même sa place.
        (0..40).for_each(|k| shared.broadcast(vec![k]));
        shared.envoyer_a(n, vec![200]);
        assert_eq!(files.urgents.try_iter().collect::<Vec<_>>(), vec![vec![200]]);
        assert_eq!(lus(&files), (vec![QUEUE_DEPTH as u8 - 1], QUEUE_DEPTH - 1), "le dernier état seul");
        shared.clients.lock().unwrap().clear();
        assert!(files.etats().is_none(), "retiré par la simulation");
    }

    #[test]
    fn sans_limite() {
        let shared = Shared::default();
        let places: Vec<_> = (0..100).map(|_| shared.prendre_place()).collect();
        assert!(places.iter().all(Option::is_some));
    }

    #[test]
    fn etat_donne_les_places() {
        let shared = Shared { joueurs_max: 1000, ..Default::default() };
        let v: serde_json::Value = serde_json::from_str(&shared.etat_json()).unwrap();
        assert_eq!(v["joueurs_max"], 1000);
        let v: serde_json::Value = serde_json::from_str(&Shared::default().etat_json()).unwrap();
        assert!(v["joueurs_max"].is_null());
    }
}
