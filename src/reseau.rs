//! Réseau : WebSocket sans TLS (l'ingress Traefik porte TLS et les rate limits
//! par adresse IP, H-01), un thread par client. Ni compte ni identité (H-02) : un client
//! n'est qu'un numéro de connexion, et une adresse pour les votes (H-04).
//!
//! Chaque client a une **send queue bornée** : un client trop lent perd des
//! états au lieu de faire grossir la mémoire du serveur (P-24).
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
//! Alertes (D-04) : communes, chaque client reçoit la liste entière à la connexion
//! et quand elle change ([`crate::alertes`]).
//!
//! Tiles actives (A-01) : un bit par tile autour de la vue, quand elles changent
//! ([`actives_vues`]) ; le client met les autres sous le brouillard de guerre.
//!
//! Positions (C-02) : toutes les 2 s, la position de toutes les unités et de tous
//! les aéronefs, pour la carte et le globe ; le même message pour tous, encodé une
//! fois dans l'instantané ([`positions`]).

pub mod budgets;
pub mod comptes;
pub mod controle;
pub mod etat;
pub mod itineraires;
mod meteo;
pub mod recherche;
pub mod suivi;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use bevy::prelude::*;

use crossbeam_channel::{Receiver, Sender, TryRecvError, TrySendError, bounded};
use tungstenite::Message;
use tungstenite::protocol::WebSocketConfig;

use beta1_common::geo::{Pos, TileId};
use beta1_common::meteo::Prevision;
use beta1_common::protocol::{
    ActionVue, ActivesVues, AeronefVue, AlerteVue, BatimentVue, CASE_DENSITE, CASES_DENSITE, CargaisonVue,
    ClientMessage, Consigne, ConstructionsTile, CorpsTile, DensiteTile, Depart, DepotVue, ExplosionVue, FeuTile,
    MAX_ACTIONS, MAX_AERONEFS_VUS, MAX_BATIMENTS_VUS, MAX_CLIENT_MESSAGE, MAX_DEPOTS_VUS, MAX_EXPLOSIONS_VUES,
    MAX_FORMATIONS_VUES, MAX_MUNITIONS_VUES, MAX_NAVIRES_VUS, MAX_OCCUPANTS_VUS, MAX_PLATEFORMES_VUES, MAX_POSITIONS,
    MAX_TILES_CONSTRUCTIONS, MAX_TILES_CORPS, MAX_TILES_FEUX, MAX_TIRS_VUS, MAX_TRAINS_VUS, MAX_UNITES_VUES,
    MunitionVue, NavireVue, PassagerVue, PassagersVue, PlateformeVue, PositionVue, RAYON_CONSTRUCTIONS, RAYON_CORPS,
    RAYON_FEUX, RAYON_TIRS, RAYON_UNITES, RaisonPerdu, RejectReason, ServerMessage, Sorte, TirVue, TrainVue, UniteVue,
    ZoneActive, handshake, niveau,
};

pub use comptes::{Ecarts, SuiviComptes};
pub use controle::SuiviControle;
pub use itineraires::{Itineraires, SuiviItineraires};
pub use recherche::SuiviRecherche;
pub use suivi::Suivi;

use crate::app::Phase;
use crate::commandement::parcours::Suites;
use crate::commandement::{Cible, OrdreRecu, VueOrganigramme};
use crate::energie::EnergieVue;
use crate::identite::{self, Lecture, Proxy};
use crate::meteo::{Horloge, Meteo};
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

/// Profondeur de la send queue d'un client, en messages.
pub const QUEUE_DEPTH: usize = 16;
/// Attente maximale d'un message du client avant de vider sa send queue.
const ATTENTE_LECTURE: Duration = Duration::from_millis(5);
/// Période des densités (ticks) : toutes les 2 s.
pub const PERIODE_DENSITES: u64 = crate::app::secondes(2);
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
    /// Cap (radians).
    pub cap: f32,
    /// Vitesse lissée (m/s).
    pub vitesse: [f32; 2],
    /// Il chasse.
    pub chasse: bool,
}

/// Zombies des tiles actives à un tick.
#[derive(Debug, Default)]
pub struct Instantane {
    /// Tick.
    pub tick: u64,
    /// Zombies, par tile.
    pub tiles: BTreeMap<TileId, Vec<ZombieInst>>,
    /// Densité par case de 50 m, les ticks où elle est envoyée.
    pub densites: Option<BTreeMap<TileId, DensiteTile>>,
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
    /// Dépôts, numéros croissants, les ticks où ils sont envoyés.
    pub depots: Option<Arc<Vec<DepotVue>>>,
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
    /// Actions en cours, avec leur avancement.
    pub actions: Arc<crate::actions::Actions>,
    /// Alertes communes, avec leur version.
    pub alertes: Arc<(u64, Vec<AlerteVue>)>,
    /// Organigramme (D-01), chaque formation avec sa version.
    pub organigramme: Arc<VueOrganigramme>,
    /// Positions de toutes les unités et de tous les aéronefs, encodées une fois, les
    /// ticks où elles sont envoyées.
    pub positions: Option<Arc<Vec<u8>>>,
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
        let actuels = inst.passagers.get(n).unwrap_or(&vide);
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
    let mut proches: Vec<(f32, TileId, u64, &Arc<T>)> = etats
        .iter()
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

/// Dépôts de l'instantané à portée de la vue (`centre`), s'ils diffèrent de ceux déjà envoyés.
pub fn depots_vus(inst: &Instantane, centre: Pos, envoyes: &mut Option<Vec<DepotVue>>) -> Option<ServerMessage> {
    let depots = inst.depots.as_ref()?;
    let proches: Vec<DepotVue> = depots
        .iter()
        .filter(|d| centre.distance(d.pos) <= RAYON_UNITES + d.rayon)
        .take(MAX_DEPOTS_VUS)
        .cloned()
        .collect();
    if envoyes.as_ref() == Some(&proches) {
        return None;
    }
    *envoyes = Some(proches.clone());
    Some(ServerMessage::Depots { tick: inst.tick, depots: proches })
}

/// Actions en cours à portée de la vue (`centre`), si elles diffèrent de celles déjà envoyées :
/// les [`MAX_ACTIONS`] plus proches.
pub fn actions_vues(
    inst: &Instantane,
    centre: Pos,
    envoyees: &mut (Vec<ActionVue>, Vec<ZoneActive>),
) -> Option<ServerMessage> {
    let mut unites: Vec<(f32, ActionVue)> =
        inst.actions.unites.iter().map(|(p, a)| (centre.distance(*p), *a)).filter(|x| x.0 <= RAYON_UNITES).collect();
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

/// Unités, aéronefs et tirs de l'instantané proches de `centre`, dans les bornes du protocole.
pub fn unites_vues(inst: &Instantane, centre: Pos) -> ServerMessage {
    let unites =
        inst.unites.iter().filter(|u| u.pos.distance(centre) <= RAYON_UNITES).take(MAX_UNITES_VUES).copied().collect();
    let tirs = inst
        .tirs
        .iter()
        .filter(|t| t.de.distance(centre).min(t.vers().distance(centre)) <= RAYON_TIRS)
        .take(MAX_TIRS_VUS)
        .copied()
        .collect();
    let aeronefs = inst
        .aeronefs
        .iter()
        .filter(|a| a.pos.distance(centre) <= RAYON_UNITES)
        .take(MAX_AERONEFS_VUS)
        .copied()
        .collect();
    let navires =
        inst.navires.iter().filter(|n| n.pos.distance(centre) <= RAYON_UNITES).take(MAX_NAVIRES_VUS).copied().collect();
    let trains =
        inst.trains.iter().filter(|t| t.pos().distance(centre) <= RAYON_UNITES).take(MAX_TRAINS_VUS).cloned().collect();
    let explosions = inst
        .explosions
        .iter()
        .filter(|x| x.pos.distance(centre) <= RAYON_UNITES)
        .take(MAX_EXPLOSIONS_VUES)
        .copied()
        .collect();
    let munitions = inst
        .munitions
        .iter()
        .filter(|m| m.pos.distance(centre) <= RAYON_UNITES)
        .take(MAX_MUNITIONS_VUES)
        .copied()
        .collect();
    let batiments = inst
        .batiments
        .iter()
        .filter(|(p, _)| p.distance(centre) <= RAYON_UNITES)
        .take(MAX_BATIMENTS_VUS)
        .map(|(_, b)| BatimentVue {
            occupants: b.occupants.iter().take(MAX_OCCUPANTS_VUS).copied().collect(),
            ..b.clone()
        })
        .collect();
    let plateformes = inst
        .plateformes
        .iter()
        .filter(|p| p.pos.distance(centre) <= RAYON_UNITES)
        .take(MAX_PLATEFORMES_VUES)
        .copied()
        .collect();
    ServerMessage::Unites {
        tick: inst.tick,
        unites,
        aeronefs,
        navires,
        trains,
        tirs,
        explosions,
        munitions,
        plateformes,
        batiments,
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
    let densites = inst.densites.as_ref()?;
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
    octets: Arc<Vec<u8>>,
    zombies: Option<Arc<Instantane>>,
}

/// Un client connecté. Tout ce que la simulation en lit est sous un seul verrou : deux verrous pris
/// dans des ordres différents par la simulation et par une arrivée gèleraient la partie.
struct Abonne {
    /// Numéro de connexion.
    connexion: u64,
    /// Adresse (sa voix aux votes, H-04).
    adresse: String,
    /// File d'envoi.
    file: Sender<Envoi>,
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

/// Ce qu'un client peut demander (H-02) : des ordres et des requêtes, des unités à faire marcher.
struct Quota {
    ordres: Seau,
    unites: Seau,
}

impl Quota {
    /// Quota d'une nouvelle connexion. Ses unités ne sont qu'à une seconde de crédit, qui se
    /// remplit ensuite : se reconnecter ne le remplit pas plus vite.
    fn new() -> Quota {
        Quota {
            ordres: Seau::new(ORDRES_PAR_SECONDE, RAFALE_ORDRES, RAFALE_ORDRES),
            unites: Seau::new(UNITES_PAR_SECONDE, RAFALE_UNITES, UNITES_PAR_SECONDE),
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
}

/// Unités que `ordre` fait marcher, d'après l'organigramme `vue` : `Tenir` les arrête, sans
/// itinéraire ; il passe toujours.
fn unites_en_marche(ordre: &OrdreRecu, vue: &VueOrganigramme) -> usize {
    match (&ordre.consigne, &ordre.cible) {
        (Consigne::Tenir, _) => 0,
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
    /// Dernier organigramme publié : l'effectif des formations, que pèse le quota des ordres.
    organigramme: Mutex<Arc<VueOrganigramme>>,
    /// Clients connectés.
    clients: Mutex<Vec<Abonne>>,
    /// Dernier numéro de connexion donné (0 : aucun ; l'auteur d'un ordre interne).
    connexions: AtomicU64,
    ordres: FileOrdres,
    /// Ordres perdus : rate limit d'un client, ou file pleine.
    ordres_perdus: AtomicU64,
    /// Heure UTC du tick 0 (ms).
    heure_depart: AtomicI64,
    /// Vitesse du temps (1 hors essai local), envoyée au `Welcome` ; 0 : pas encore fixée (1).
    vitesse: std::sync::atomic::AtomicU8,
    /// Prévision météo en vigueur.
    meteo: Mutex<Option<Arc<Prevision>>>,
    /// Vue contrôle : dernier état des communes et totaux.
    controle: Mutex<Option<Arc<crate::controle::EtatControle>>>,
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
    /// Réponse de `GET /etat` (H-01) : un JSON au format stable d'une version à l'autre, que
    /// le menu du client lit sans rejoindre la partie. `empreinte` : les 8 premiers octets du
    /// fingerprint du protocole, en hexadécimal ; `joueurs_max` : les places (absent : sans
    /// limite) ; `cadence` : celle du temps, en pour cent (A-02) ; `tiles_actives` : la charge
    /// du monde. `format` ne change qu'avec le sens de ses champs ; un champ ajouté le garde.
    pub fn etat_json(&self) -> String {
        let empreinte: String = beta1_common::protocol::FINGERPRINT[..8].iter().map(|o| format!("{o:02x}")).collect();
        let scenario = self.scenario.lock().unwrap_or_else(PoisonError::into_inner).clone();
        serde_json::json!({
            "format": FORMAT_ETAT,
            "empreinte": empreinte,
            "serveur": env!("CARGO_PKG_VERSION"),
            "scenario": scenario,
            "joueurs": self.client_count(),
            "joueurs_max": (self.joueurs_max > 0).then_some(self.joueurs_max),
            "cadence": self.cadence(),
            "tiles_actives": self.tiles_actives.load(Ordering::Relaxed),
        })
        .to_string()
    }
    /// Réponse de `GET /catalogue` : [`MAGIQUE_CATALOGUE`], puis le catalogue et l'affichage
    /// encodés (ceux du `Welcome`), chacun précédé de sa taille (u32, petit-boutiste).
    pub fn catalogue_http(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(16 + self.catalogue.len() + self.affichage.len());
        v.extend_from_slice(MAGIQUE_CATALOGUE);
        for b in [&self.catalogue, &self.affichage] {
            v.extend_from_slice(&(b.len() as u32).to_le_bytes());
            v.extend_from_slice(b);
        }
        v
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
        *self.controle.lock().unwrap_or_else(PoisonError::into_inner) = c;
    }
    /// Dernier état des communes publié.
    pub fn controle(&self) -> Option<Arc<crate::controle::EtatControle>> {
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
        self.envoyer(Envoi { octets: Arc::new(bytes), zombies: None });
    }
    /// Envoie l'état et l'instantané des zombies, que chaque client filtre selon sa vue.
    pub fn broadcast_etat(&self, bytes: Vec<u8>, zombies: Arc<Instantane>) {
        *self.organigramme.lock().unwrap_or_else(PoisonError::into_inner) = zombies.organigramme.clone();
        self.envoyer(Envoi { octets: Arc::new(bytes), zombies: Some(zombies) });
    }
    fn envoyer(&self, e: Envoi) {
        let mut c = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        c.retain(|a| match a.file.try_send(e.clone()) {
            Err(TrySendError::Disconnected(_)) => false,
            Err(TrySendError::Full(_)) => {
                JAUGES.envois_perdus.fetch_add(1, Ordering::Relaxed);
                true
            }
            Ok(()) => true,
        });
        let mut v = self.vues.lock().unwrap_or_else(PoisonError::into_inner);
        v.retain(|n, _| c.iter().any(|a| a.connexion == *n));
    }
    /// Centre de la vue du client de la connexion `client`.
    pub fn poser_vue(&self, client: u64, centre: Pos) {
        self.vues.lock().unwrap_or_else(PoisonError::into_inner).insert(client, centre);
    }
    /// Centres des vues des clients connectés.
    pub fn vues(&self) -> Vec<Pos> {
        self.vues.lock().unwrap_or_else(PoisonError::into_inner).values().copied().collect()
    }
    /// Envoie un message au seul client de la connexion `client` (l'auteur d'un ordre), s'il est
    /// encore là ; une file pleine le perd, comme un état.
    pub fn envoyer_a(&self, client: u64, bytes: Vec<u8>) {
        let c = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(a) = c.iter().find(|a| a.connexion == client)
            && let Err(TrySendError::Full(_)) = a.file.try_send(Envoi { octets: Arc::new(bytes), zombies: None })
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
    /// Adresses des clients connectés, sans doublon.
    pub fn adresses(&self) -> std::collections::BTreeSet<String> {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|a| a.adresse.clone()).collect()
    }
    fn recevoir_ordre(&self, quota: &mut Quota, ordre: OrdreRecu) -> Result<(), RaisonPerdu> {
        let organigramme = self.organigramme.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if !quota.ordre(unites_en_marche(&ordre, &organigramme)) {
            return Err(self.perdre(RaisonPerdu::Debit));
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
    /// Abonne un nouveau client : son numéro de connexion, sa file d'envoi.
    fn subscribe(&self, adresse: String) -> (u64, Receiver<Envoi>) {
        let (file, r) = bounded(QUEUE_DEPTH);
        let connexion = self.connexions.fetch_add(1, Ordering::Relaxed) + 1;
        self.clients.lock().unwrap_or_else(PoisonError::into_inner).push(Abonne { connexion, adresse, file });
        (connexion, r)
    }
}

thread_local! {
    /// Octets envoyés au client de ce thread (un thread par client) depuis la dernière mesure
    /// de son débit (télémétrie, H-08).
    static ENVOYES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Envoie un message encodé au client, compté par type de message (télémétrie, H-08).
fn emettre(ws: &mut tungstenite::WebSocket<TcpStream>, octets: Vec<u8>) -> tungstenite::Result<()> {
    JAUGES.emis(&octets);
    ENVOYES.with(|n| n.set(n.get() + octets.len() as u64));
    ws.send(Message::Binary(octets.into()))
}

/// Période de la mesure du débit et de la file d'envoi de chaque client.
const MESURE_CLIENT: Duration = Duration::from_secs(1);

/// Accepte les connexions en tâche de fond.
pub fn listen(listener: TcpListener, shared: Arc<Shared>) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let s = shared.clone();
            thread::spawn(move || {
                if let Err(e) = serve(stream, &s) {
                    debug!("client : {e}");
                }
            });
        }
    });
}

/// Format de la réponse de `GET /etat`.
pub const FORMAT_ETAT: u32 = 2;
/// Une connexion qui ne dit pas ce qu'elle veut dans ce délai est fermée : requête HTTP, poignée
/// de main WebSocket, premier message.
const ATTENTE_REQUETE: Duration = Duration::from_secs(5);
/// Un client qui ne lit plus rien pendant ce délai est déconnecté : il rend sa place et son thread.
const ATTENTE_ECRITURE: Duration = Duration::from_secs(30);
/// Octets lus au plus d'une requête HTTP (ligne et en-têtes), qu'on jette.
const MAX_REQUETE_ETAT: usize = 8 * 1024;

/// Routes HTTP du port du jeu, à côté du WebSocket : lues par le menu du client sans
/// rejoindre la partie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteHttp {
    /// `GET /etat` : l'état du serveur (H-01).
    Etat,
    /// `GET /catalogue` : le catalogue et l'affichage, ceux du `Welcome`, pour la scène du
    /// fond du menu (F-04).
    Catalogue,
}

/// Début de la réponse de `GET /catalogue`, suivi du catalogue et de l'affichage, chacun
/// précédé de sa taille (u32, petit-boutiste).
pub const MAGIQUE_CATALOGUE: &[u8; 8] = b"LBDFCATA";

/// La connexion demande-t-elle une route HTTP ? Lit le début de la requête sans le
/// consommer : une poignée de main WebSocket reste entière pour tungstenite.
fn route_http(stream: &TcpStream) -> std::io::Result<Option<RouteHttp>> {
    const ROUTES: [(&[u8], RouteHttp); 2] =
        [(b"GET /etat", RouteHttp::Etat), (b"GET /catalogue", RouteHttp::Catalogue)];
    let mut buf = [0u8; 24];
    let debut = Instant::now();
    loop {
        let n = stream.peek(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        let mut possible = false;
        for (chemin, route) in ROUTES {
            if n > chemin.len() {
                if buf.starts_with(chemin) && matches!(buf[chemin.len()], b' ' | b'?') {
                    return Ok(Some(route));
                }
            } else if chemin.starts_with(&buf[..n]) {
                possible = true;
            }
        }
        if !possible || debut.elapsed() > ATTENTE_REQUETE {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Répond à une route HTTP, puis ferme : la requête est lue (bornée) et jetée.
fn repondre_http(mut stream: TcpStream, route: RouteHttp, shared: &Shared) -> std::io::Result<()> {
    let (mut lu, mut buf) = (Vec::new(), [0u8; 1024]);
    while !lu.windows(4).any(|w| w == b"\r\n\r\n") && lu.len() < MAX_REQUETE_ETAT {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        lu.extend_from_slice(&buf[..n]);
    }
    let nom = match route {
        RouteHttp::Etat => "etat",
        RouteHttp::Catalogue => "catalogue",
    };
    instruments().http.add(1, &[opentelemetry::KeyValue::new("route", nom)]);
    let (corps, type_) = match route {
        RouteHttp::Etat => (shared.etat_json().into_bytes(), "application/json"),
        RouteHttp::Catalogue => (shared.catalogue_http(), "application/octet-stream"),
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {type_}\r\nCache-Control: no-store\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        corps.len()
    )?;
    stream.write_all(&corps)?;
    stream.flush()
}

/// Le joueur de cette adresse, tel que le journal le nomme : son pseudonyme du jour.
fn au_journal(adresse: &str) -> String {
    identite::pseudonyme(adresse, crate::telemetrie::maintenant_s() / 86_400)
}

/// Une connexion : une route HTTP, ou un joueur, servi jusqu'à son départ.
fn serve(stream: TcpStream, shared: &Shared) -> Result<(), Box<dyn std::error::Error>> {
    let Some((mut ws, adresse, _place)) = accueillir(stream, shared)? else { return Ok(()) };
    let (connexion, file) = shared.subscribe(adresse.clone());
    let mut present = Present::arrive(au_journal(&adresse));
    // Le débit se mesure hors du Welcome (catalogue compris), envoyé une fois.
    ENVOYES.with(|n| n.set(0));
    let mut mesure = Instant::now();
    ws.get_mut().set_read_timeout(Some(ATTENTE_LECTURE))?;
    let mut client = Client::new(connexion, adresse);
    loop {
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
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.into()),
        }
        loop {
            match file.try_recv() {
                Ok(envoi) => {
                    emettre(&mut ws, envoi.octets.as_ref().clone())?;
                    if let (Some(inst), Some((centre, rayon))) = (&envoi.zombies, client.vue) {
                        client.etat(&mut ws, inst, (centre, rayon), shared)?;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    present.raison = "retire";
                    return Ok(());
                }
            }
        }
        let duree = mesure.elapsed();
        if duree >= MESURE_CLIENT {
            let i = instruments();
            i.debit.record(ENVOYES.with(|n| n.replace(0)) as f64 / duree.as_secs_f64(), &[]);
            i.file.record(file.len() as u64, &[]);
            mesure = Instant::now();
        }
    }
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
    if let Some(route) = route_http(&stream)? {
        repondre_http(stream, route, shared)?;
        return Ok(None);
    }
    let config =
        WebSocketConfig::default().max_message_size(Some(MAX_CLIENT_MESSAGE)).max_frame_size(Some(MAX_CLIENT_MESSAGE));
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
    // La place est prise avant le Welcome et rendue à la déconnexion.
    let place = if accepted { shared.prendre_place() } else { None };
    let (reply, issue) = match (accepted, &place) {
        (true, Some(_)) => (reply, "accepte"),
        (true, None) => (ServerMessage::Rejected { reason: RejectReason::Full }, "plein"),
        (false, _) => (reply, "refuse"),
    };
    instruments().connexions.add(1, &[opentelemetry::KeyValue::new("issue", issue)]);
    if place.is_none() {
        info!(joueur = au_journal(&adresse), issue, "joueur refusé");
    }
    emettre(&mut ws, reply.encode())?;
    match place {
        Some(p) => Ok(Some((ws, adresse, p))),
        None => {
            ws.close(None)?;
            Ok(None)
        }
    }
}

/// Ce que le thread d'un joueur sait de lui, et de ce qu'il lui a déjà envoyé : chaque état
/// ne lui apporte que ce qui a changé dans sa vue.
struct Client {
    /// Numéro de connexion.
    connexion: u64,
    /// Adresse (sa voix aux votes).
    adresse: String,
    /// Vue : centre, rayon.
    vue: Option<(Pos, f32)>,
    /// Ordres et requêtes permis.
    quota: Quota,
    /// Quand on lui a dit, la dernière fois, qu'un de ses ordres est perdu.
    perte_dite: Option<Instant>,
    /// Zombies envoyés.
    suivi: Suivi,
    /// Unités suivies et leurs itinéraires.
    itineraires: SuiviItineraires,
    /// Ressource cherchée.
    recherche: SuiviRecherche,
    /// Population des tiles.
    comptes: SuiviComptes,
    /// Tiles actives envoyées, et la tile de la vue d'alors.
    actives: Option<(TileId, ActivesVues)>,
    /// Vue contrôle.
    controle: SuiviControle,
    /// Organigramme.
    organigramme: SuiviOrganigramme,
    /// Versions envoyées, par tile : feu, corps, constructions, dégâts, coupures, logements.
    feux: BTreeMap<TileId, u64>,
    corps: BTreeMap<TileId, u64>,
    constructions: BTreeMap<TileId, u64>,
    degats: BTreeMap<TileId, u64>,
    coupures: BTreeMap<TileId, u64>,
    habitants: BTreeMap<TileId, u64>,
    passants: BTreeMap<TileId, u64>,
    /// Dépôts envoyés.
    depots: Option<Vec<DepotVue>>,
    /// Explosions nucléaires envoyées.
    nucleaires: usize,
    /// Cargaisons et passagers envoyés, des véhicules suivis.
    cargaisons: BTreeMap<u32, CargaisonVue>,
    passagers: BTreeMap<u32, Vec<PassagerVue>>,
    /// Version des alertes envoyées.
    alertes: Option<u64>,
    /// Actions et zones actives envoyées.
    actions: (Vec<ActionVue>, Vec<ZoneActive>),
    /// Votes (version, nombre), dissuasion, poches de survivants, garnisons et électricité (versions) envoyés ;
    /// rien à la connexion tant qu'il n'y en a pas (version 0).
    votes: Option<(u64, usize)>,
    dissuasion: Option<u64>,
    poches: u64,
    garnisons: u64,
    energie: u64,
    production: u64,
    traversees: u64,
    cales: u64,
    installations: u64,
    /// Météo et prévisions.
    meteo: meteo::SuiviMeteo,
}

impl Client {
    fn new(connexion: u64, adresse: String) -> Client {
        Client {
            connexion,
            adresse,
            vue: None,
            quota: Quota::new(),
            perte_dite: None,
            suivi: Suivi::default(),
            itineraires: SuiviItineraires::default(),
            recherche: SuiviRecherche::default(),
            comptes: SuiviComptes::default(),
            actives: None,
            controle: SuiviControle::default(),
            organigramme: SuiviOrganigramme::default(),
            feux: BTreeMap::new(),
            corps: BTreeMap::new(),
            constructions: BTreeMap::new(),
            degats: BTreeMap::new(),
            coupures: BTreeMap::new(),
            habitants: BTreeMap::new(),
            passants: BTreeMap::new(),
            depots: None,
            nucleaires: 0,
            cargaisons: BTreeMap::new(),
            passagers: BTreeMap::new(),
            alertes: None,
            actions: (Vec::new(), Vec::new()),
            votes: Some((0, 0)),
            dissuasion: Some(0),
            poches: 0,
            garnisons: 0,
            energie: 0,
            production: 0,
            traversees: 0,
            cales: 0,
            installations: 0,
            meteo: meteo::SuiviMeteo::default(),
        }
    }

    /// Un message du joueur ; `false` : il faut couper (Hello en double, octets invalides).
    fn recevoir(&mut self, b: &[u8], shared: &Shared) -> bool {
        let (connexion, quota) = (self.connexion, &mut self.quota);
        let requete =
            |requete| crate::dissuasion::RequeteRecue { origine: connexion, ip: self.adresse.clone(), requete };
        let recu = match ClientMessage::decode(b) {
            Ok(ClientMessage::Vue { centre, rayon }) => {
                shared.poser_vue(connexion, centre);
                self.vue = Some((centre, rayon));
                Ok(())
            }
            Ok(ClientMessage::Ordre { unites, consigne }) => {
                let ordre = OrdreRecu { origine: connexion, cible: Cible::Unites(unites), consigne };
                shared.recevoir_ordre(quota, ordre)
            }
            Ok(ClientMessage::OrdreFormation { formation, consigne }) => {
                let ordre = OrdreRecu { origine: connexion, cible: Cible::Formation(formation), consigne };
                shared.recevoir_ordre(quota, ordre)
            }
            Ok(ClientMessage::Suivre { unites }) => {
                self.itineraires.suivre(unites);
                Ok(())
            }
            Ok(ClientMessage::Chercher { ressource }) => {
                self.recherche.chercher(ressource);
                Ok(())
            }
            Ok(ClientMessage::Demander(d)) => {
                shared.recevoir_requete(quota, requete(crate::dissuasion::Requete::Demander(d)))
            }
            Ok(ClientMessage::Voter { vote, pour }) => {
                shared.recevoir_requete(quota, requete(crate::dissuasion::Requete::Voter { vote, pour }))
            }
            Ok(ClientMessage::Hello { .. }) | Err(_) => return false,
        };
        // Dit au joueur (H-02), sans le noyer : une fois par seconde au plus.
        if let Err(raison) = recu
            && self.perte_dite.is_none_or(|d| d.elapsed() >= Duration::from_secs(1))
        {
            self.perte_dite = Some(Instant::now());
            shared.envoyer_a(connexion, ServerMessage::OrdrePerdu { raison }.encode());
        }
        true
    }

    /// Ce que l'état `inst` apporte au joueur, vu de sa vue `(centre, rayon)`.
    fn etat(
        &mut self,
        ws: &mut tungstenite::WebSocket<TcpStream>,
        inst: &Instantane,
        (centre, rayon): (Pos, f32),
        shared: &Shared,
    ) -> tungstenite::Result<()> {
        emettre(ws, self.suivi.maj(inst, centre, rayon).encode())?;
        emettre(ws, unites_vues(inst, centre).encode())?;
        let mut messages = vec![densites_vues(inst, centre)];
        messages.push(inst.ecarts.as_ref().and_then(|e| self.comptes.maj(inst.tick, e, centre)));
        messages.push(feux_vus(inst, centre, &mut self.feux));
        messages.push(corps_vus(inst, centre, &mut self.corps));
        messages.push(constructions_vues(inst, centre, &mut self.constructions));
        messages.push(coupures_vues(inst, centre, &mut self.coupures));
        messages.push(habitants_vus(inst, centre, &mut self.habitants));
        messages.push(passants_vus(inst, centre, &mut self.passants));
        messages.push(depots_vus(inst, centre, &mut self.depots));
        // Dégâts : toutes les 2 s, comme les feux (16 ko/s au plus).
        if inst.tick.is_multiple_of(PERIODE_DENSITES) {
            messages.push(degats_vus(inst, centre, &mut self.degats));
        }
        messages.push(self.votes(inst));
        if self.dissuasion != Some(inst.dissuasion.0) {
            messages.push(Some(ServerMessage::Dissuasion(inst.dissuasion.1.clone())));
            self.dissuasion = Some(inst.dissuasion.0);
        }
        if self.poches != inst.poches.0 {
            messages.push(Some(ServerMessage::Poches { tick: inst.tick, poches: inst.poches.1.clone() }));
            self.poches = inst.poches.0;
        }
        if self.garnisons != inst.garnisons.0 {
            messages.push(Some(ServerMessage::Garnisons { tick: inst.tick, lieux: inst.garnisons.1.clone() }));
            self.garnisons = inst.garnisons.0;
        }
        if self.energie != inst.energie.0 {
            let (centrales, secours) = inst.energie.1.clone();
            messages.push(Some(ServerMessage::Energie { tick: inst.tick, centrales, secours }));
            self.energie = inst.energie.0;
        }
        if self.production != inst.production.0 {
            messages.push(Some(ServerMessage::Production { tick: inst.tick, sites: inst.production.1.clone() }));
            self.production = inst.production.0;
        }
        if self.traversees != inst.traversees.0 {
            // Au tick du relevé : le client fait avancer les navires depuis.
            let (tick, navires) = (inst.traversees.0, inst.traversees.1.clone());
            messages.push(Some(ServerMessage::Traversees { tick, navires }));
            self.traversees = inst.traversees.0;
        }
        if self.cales != inst.cales.0 {
            messages.push(Some(ServerMessage::Cales { tick: inst.cales.0, navires: inst.cales.1.clone() }));
            self.cales = inst.cales.0;
        }
        if self.installations != inst.installations.0 {
            let (tick, installations) = (inst.tick, inst.installations.1.clone());
            messages.push(Some(ServerMessage::Installations { tick, installations }));
            self.installations = inst.installations.0;
        }
        if inst.nucleaires.len() != self.nucleaires {
            messages.push(Some(ServerMessage::Nucleaire { explosions: inst.nucleaires.to_vec() }));
            self.nucleaires = inst.nucleaires.len();
        }
        messages.push(self.itineraires.maj(inst.tick, &inst.itineraires, &inst.suites));
        for m in messages.into_iter().flatten() {
            emettre(ws, m.encode())?;
        }
        // Positions : le même message pour tous, encodé une fois.
        if let Some(p) = &inst.positions {
            emettre(ws, p.as_ref().clone())?;
        }
        let suivies = self.itineraires.suivies();
        let messages = [
            actives_vues(inst, centre, &mut self.actives),
            cargaisons_vues(inst, suivies, &mut self.cargaisons),
            passagers_vus(inst, suivies, &mut self.passagers),
            self.recherche.maj(inst),
            actions_vues(inst, centre, &mut self.actions),
            alertes_vues(inst, &mut self.alertes),
            self.organigramme.maj(inst),
            shared.controle().and_then(|e| self.controle.maj(&e, centre, inst.tick)),
        ];
        for m in messages.into_iter().chain(self.meteo.maj(inst.tick, centre, shared)).flatten() {
            emettre(ws, m.encode())?;
        }
        Ok(())
    }

    /// Les votes, quand leur version ou leur nombre a changé, avec la voix du joueur.
    fn votes(&mut self, inst: &Instantane) -> Option<ServerMessage> {
        let v = (inst.votes.version, inst.votes.liste.len());
        if self.votes == Some(v) {
            return None;
        }
        self.votes = Some(v);
        let votes = inst
            .votes
            .liste
            .iter()
            .map(|x| {
                let (pour, contre) = x.compte();
                beta1_common::protocol::VoteVue {
                    numero: x.numero,
                    demande: x.demande.clone(),
                    fin: x.fin,
                    pour,
                    contre,
                    votants: inst.votants,
                    etat: x.etat,
                    voix: x.voix.get(&self.adresse).copied(),
                }
            })
            .collect();
        Some(ServerMessage::Votes { tick: inst.tick, votes })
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
                    .before(crate::commandement::Decomposition),
            )
            .add_systems(FixedUpdate, recevoir_requetes.in_set(Phase::Entrees).before(crate::dissuasion::RequetesLues))
            .add_systems(
                FixedUpdate,
                (publier_meteo, publier_controle.after(crate::controle::Calcul), accuser_poses, repondre_demandes)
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
    (mut connectes, mut envoyees): (MessageWriter<crate::dissuasion::Connectes>, Local<BTreeSet<String>>),
) {
    requetes.write_batch(shared.0.prendre_requetes());
    let a = shared.0.adresses();
    if *envoyees != a {
        connectes.write(crate::dissuasion::Connectes(a.clone()));
        *envoyees = a;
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
    pub fn vues(&self) -> Vec<Pos> {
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
