//! Réseau : WebSocket sans TLS (l'ingress Traefik porte TLS et les rate limits
//! par adresse IP, H-01), un thread par client.
//!
//! Chaque client a une **send queue bornée** : un client trop lent perd des
//! états au lieu de faire grossir la mémoire du serveur (P-24).
//!
//! À 10 Hz, la simulation publie l'état et un **instantané des zombies**
//! (partagé, jamais recopié par client). Le thread de chaque client en tire
//! lui-même ce que sa vue demande, par navigation à l'estime ([`Suivi`]) : il
//! n'envoie que les retraits, les poses et les corrections, dans le budget du
//! protocole. Le coût par client reste hors de la simulation, comme un proxy
//! qui filtre un flux commun pour chaque abonné.
//!
//! Les **ordres** des joueurs passent par un token bucket par client
//! ([`ORDRES_PAR_SECONDE`], rafale de [`RAFALE_ORDRES`]) puis par une file
//! commune bornée ([`FILE_ORDRES`]) ; la simulation la vide en phase Entrees.
//! Au-delà, les ordres sont perdus et comptés : comme un rate limit d'API, un
//! client bavard ne ralentit ni les autres ni la simulation.
//!
//! Toutes les 2 s, l'instantané porte aussi la densité des zombies par case de
//! 50 m ; chaque client reçoit celle des tiles à moins de 5 km de sa vue. Il
//! porte enfin les tiles de toute la France dont la population n'est plus
//! celle du départ ([`comptes`]) : chaque client n'en reçoit que les
//! différences avec ce qu'il croit.
//!
//! Météo (A-11) : chaque client reçoit celle du centre de sa vue, calculée
//! par son thread toutes les 5 s (ou quand sa vue saute de plus de 2 km), et
//! envoyée seulement quand elle change.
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
//! tous, quand l'un d'eux a changé depuis le dernier envoi.
//!
//! Itinéraires : chaque client reçoit ceux des unités qu'il suit
//! ([`itineraires`]), quand ils changent ; de même, la cargaison des véhicules
//! logistiques qu'il suit.
//!
//! Alertes (D-04) : communes, chaque client reçoit la liste entière à la connexion
//! et quand elle change ([`crate::alertes`]).
//!
//! Positions (C-02) : toutes les 2 s, la position de toutes les unités et de tous
//! les aéronefs, pour la carte et le globe ; le même message pour tous, encodé une
//! fois dans l'instantané ([`positions`]).

pub mod budgets;
pub mod comptes;
pub mod controle;
pub mod itineraires;
pub mod suivi;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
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
    ARMES_VUES, ActionVue, AeronefVue, AlerteVue, BatimentVue, CASE_DENSITE, CASES_DENSITE, CargaisonVue,
    ClientMessage, ConstructionsTile, CorpsTile, DensiteTile, Depart, DepotVue, EtapeFret, EtatVehicule, ExplosionVue,
    FeuTile, FretVue, MAX_ACTIONS, MAX_AERONEFS_VUS, MAX_BATIMENTS_VUS, MAX_CLIENT_MESSAGE, MAX_DEPOTS_VUS,
    MAX_EXPLOSIONS_VUES, MAX_FORMATIONS_VUES, MAX_LOTS, MAX_MUNITIONS_VUES, MAX_NAVIRES_VUS, MAX_OCCUPANTS_VUS,
    MAX_PASSAGERS_VUS, MAX_PLATEFORMES_VUES, MAX_POSITIONS, MAX_STOCKS_DEPOT, MAX_TILES_CONSTRUCTIONS, MAX_TILES_CORPS,
    MAX_TILES_FEUX, MAX_TIRS_VUS, MAX_UNITES_VUES, MeteoLocale, MunitionVue, NavireVue, PassagerVue, PassagersVue,
    PhaseVol, PlateformeVue, PositionVue, RAYON_CONSTRUCTIONS, RAYON_CORPS, RAYON_FEUX, RAYON_TIRS, RAYON_UNITES,
    RejectReason, ServerMessage, Sorte, TirVue, U_EN_MARCHE, U_MORDUE, U_TIRE, UniteVue, ZoneActive, cap_octet,
    handshake, niveau,
};

pub use comptes::{Ecarts, SuiviComptes};
pub use controle::SuiviControle;
pub use itineraires::{Itineraires, SuiviItineraires};
pub use suivi::Suivi;

use crate::aeronefs::avion::Avion;
use crate::aeronefs::navette::NavetteLargage;
use crate::aeronefs::pont::SurPont;
use crate::aeronefs::{Aeronef, Emport, MissionFret, OrdreVol, Reservoir, Soute, Vol};
use crate::alertes::Alertes;
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::commandement::{Cible, OrdreRecu, OrganigrammeVu, VueOrganigramme};
use crate::constructions::VueConstructions;
use crate::corps::Corps;
use crate::frappes::{BombesEnVol, Explosion};
use crate::incendies::Incendies;
use crate::logistique::{Cargaison, Depot};
use crate::meteo::{Horloge, Meteo, locale};
use crate::telemetrie::{JAUGES, Present, instruments};
use crate::tiles::{Donnees, TilesActives};
use crate::unites::{Dedans, Feu, Intention, Mobile, Mordue, Ordre, ReceptionOrdres, TirEffectue, Trajet, Unite};
use crate::vehicules::{Carburant, Passagers};
use crate::zombies::batiments::ZombiesDedans;
use crate::zombies::{Stocks, Zombies};

/// Ordres par seconde permis à un client, en régime.
pub const ORDRES_PAR_SECONDE: f32 = 5.0;
/// Rafale d'ordres permise à un client.
pub const RAFALE_ORDRES: f32 = 20.0;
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
/// Période du calcul de la météo d'un client (ticks) : toutes les 5 s.
pub const PERIODE_METEO: u64 = crate::app::secondes(5);
/// Saut de la vue qui recalcule la météo sans attendre (m).
pub const SAUT_METEO: f32 = 2000.0;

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
    pub unites: Vec<UniteVue>,
    /// Aéronefs, numéros croissants.
    pub aeronefs: Vec<AeronefVue>,
    /// Navires à flot, numéros croissants.
    pub navires: Vec<NavireVue>,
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
    pub itineraires: Itineraires,
    /// Cargaisons des véhicules logistiques : numéro → lots (plateau et citerne réunis).
    pub cargaisons: Arc<BTreeMap<u32, Vec<(u16, f32)>>>,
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
    /// Votes en cours et récents (H-04), à leur version.
    pub votes: Arc<crate::dissuasion::Votes>,
    /// Votants possibles : les adresses connectées.
    pub votants: u16,
    /// Dissuasion (G-05), à sa version.
    pub dissuasion: Arc<(u64, beta1_common::protocol::EtatDissuasion)>,
}

/// Cargaisons des véhicules suivis qui ont changé depuis l'envoi au client (`envoyees`).
pub fn cargaisons_vues(
    inst: &Instantane,
    suivies: &[u32],
    envoyees: &mut BTreeMap<u32, Vec<(u16, f32)>>,
) -> Option<ServerMessage> {
    envoyees.retain(|n, _| suivies.binary_search(n).is_ok());
    let mut cargaisons = Vec::new();
    for n in suivies {
        let Some(lots) = inst.cargaisons.get(n) else { continue };
        if envoyees.get(n) != Some(lots) {
            envoyees.insert(*n, lots.clone());
            cargaisons.push(CargaisonVue { numero: *n, lots: lots.clone() });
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
        tirs,
        explosions,
        munitions,
        plateformes,
        batiments,
    }
}

/// Toutes les unités, tous les aéronefs et tous les navires à flot de l'instantané,
/// (tile, numéro) croissants, [`MAX_POSITIONS`] au plus.
pub fn positions(tick: u64, unites: &[UniteVue], aeronefs: &[AeronefVue], navires: &[NavireVue]) -> ServerMessage {
    let mut positions: Vec<PositionVue> = unites
        .iter()
        .map(|u| PositionVue::new(u.numero, u.genre, Sorte::Unite, u.pos))
        .chain(aeronefs.iter().map(|a| PositionVue::new(a.numero, a.genre, Sorte::Aeronef, a.pos)))
        .chain(navires.iter().map(|n| PositionVue::new(n.numero, n.genre, Sorte::Navire, n.pos)))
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

/// Ce que la simulation envoie à chaque client.
#[derive(Clone)]
struct Envoi {
    octets: Arc<Vec<u8>>,
    zombies: Option<Arc<Instantane>>,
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

/// Token bucket d'un client.
struct Seau {
    jetons: f32,
    depuis: Instant,
}

impl Seau {
    fn new() -> Seau {
        Seau { jetons: RAFALE_ORDRES, depuis: Instant::now() }
    }
    /// Prend un jeton s'il y en a.
    fn prendre(&mut self) -> bool {
        let maintenant = Instant::now();
        let dt = maintenant.duration_since(self.depuis).as_secs_f32();
        self.depuis = maintenant;
        self.jetons = (self.jetons + dt * ORDRES_PAR_SECONDE).min(RAFALE_ORDRES);
        if self.jetons >= 1.0 {
            self.jetons -= 1.0;
            true
        } else {
            false
        }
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
    /// Files d'envoi des clients, avec leur numéro de connexion.
    clients: Mutex<Vec<(u64, Sender<Envoi>)>>,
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
    /// Adresse de chaque connexion : les votants.
    adresses: Mutex<BTreeMap<u64, String>>,
    /// En-tête HTTP qui porte l'adresse du client, posé par le proxy de confiance (Traefik :
    /// `x-real-ip`) ; sans lui, l'adresse du pair TCP.
    pub entete_ip: Option<String>,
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
    /// Météo en `p` au tick `tick`.
    pub fn meteo_en(&self, p: Pos, tick: u64) -> MeteoLocale {
        let prevision = self.meteo.lock().unwrap_or_else(PoisonError::into_inner).clone();
        locale(prevision.as_deref(), p, self.horloge().heure(tick))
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
        self.envoyer(Envoi { octets: Arc::new(bytes), zombies: Some(zombies) });
    }
    fn envoyer(&self, e: Envoi) {
        let mut c = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        c.retain(|(_, s)| match s.try_send(e.clone()) {
            Err(TrySendError::Disconnected(_)) => false,
            Err(TrySendError::Full(_)) => {
                JAUGES.envois_perdus.fetch_add(1, Ordering::Relaxed);
                true
            }
            Ok(()) => true,
        });
        let mut v = self.vues.lock().unwrap_or_else(PoisonError::into_inner);
        v.retain(|n, _| c.iter().any(|(m, _)| m == n));
    }
    fn poser_vue(&self, client: u64, centre: Pos) {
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
        if let Some((_, s)) = c.iter().find(|(n, _)| *n == client)
            && let Err(TrySendError::Full(_)) = s.try_send(Envoi { octets: Arc::new(bytes), zombies: None })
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
    fn recevoir_requete(&self, seau: &mut Seau, r: crate::dissuasion::RequeteRecue) {
        let mut v = self.requetes.lock().unwrap_or_else(PoisonError::into_inner);
        // Bornées comme les ordres ; la file ne grossit pas sans fin.
        if seau.prendre() && v.len() < ORDRES_PAR_TICK {
            v.push(r);
        } else {
            self.ordres_perdus.fetch_add(1, Ordering::Relaxed);
            JAUGES.ordres_perdus.fetch_add(1, Ordering::Relaxed);
        }
    }
    /// Retire les demandes et les voix reçues, dans l'ordre d'arrivée.
    pub fn prendre_requetes(&self) -> Vec<crate::dissuasion::RequeteRecue> {
        std::mem::take(&mut *self.requetes.lock().unwrap_or_else(PoisonError::into_inner))
    }
    /// Adresses des clients connectés, sans doublon.
    pub fn adresses(&self) -> std::collections::BTreeSet<String> {
        let c = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        let a = self.adresses.lock().unwrap_or_else(PoisonError::into_inner);
        c.iter().filter_map(|(n, _)| a.get(n).cloned()).collect()
    }
    fn recevoir_ordre(&self, seau: &mut Seau, ordre: OrdreRecu) {
        if !seau.prendre() || self.ordres.envoi.try_send(ordre).is_err() {
            self.ordres_perdus.fetch_add(1, Ordering::Relaxed);
            JAUGES.ordres_perdus.fetch_add(1, Ordering::Relaxed);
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
        let (s, r) = bounded(QUEUE_DEPTH);
        let n = self.connexions.fetch_add(1, Ordering::Relaxed) + 1;
        self.clients.lock().unwrap_or_else(PoisonError::into_inner).push((n, s));
        let mut a = self.adresses.lock().unwrap_or_else(PoisonError::into_inner);
        a.insert(n, adresse);
        // Les adresses des connexions parties : oubliées.
        let c = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        a.retain(|k, _| c.iter().any(|(m, _)| m == k));
        (n, r)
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
/// Une connexion qui ne dit pas ce qu'elle veut dans ce délai est fermée.
const ATTENTE_REQUETE: Duration = Duration::from_secs(5);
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

fn serve(stream: TcpStream, shared: &Shared) -> Result<(), Box<dyn std::error::Error>> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(ATTENTE_REQUETE))?;
    if let Some(route) = route_http(&stream)? {
        return Ok(repondre_http(stream, route, shared)?);
    }
    stream.set_read_timeout(None)?;
    let config =
        WebSocketConfig::default().max_message_size(Some(MAX_CLIENT_MESSAGE)).max_frame_size(Some(MAX_CLIENT_MESSAGE));
    let pair = stream.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
    // L'adresse du client : celle de l'en-tête du proxy de confiance, s'il est configuré.
    let lue: Arc<Mutex<Option<String>>> = Arc::default();
    let (entete, ecrite) = (shared.entete_ip.clone(), lue.clone());
    #[allow(clippy::result_large_err)]
    let lire_adresse = move |req: &tungstenite::handshake::server::Request, rep| {
        if let Some(nom) = &entete
            && let Some(v) = req.headers().get(nom.as_str()).and_then(|v| v.to_str().ok())
            && let Some(ip) = v.split(',').next_back().map(str::trim).filter(|x| x.parse::<std::net::IpAddr>().is_ok())
        {
            *ecrite.lock().unwrap_or_else(PoisonError::into_inner) = Some(ip.to_string());
        }
        Ok(rep)
    };
    let mut ws = tungstenite::accept_hdr_with_config(stream, lire_adresse, Some(config))?;
    let adresse = lue.lock().unwrap_or_else(PoisonError::into_inner).take().unwrap_or(pair);
    let first = match ws.read()? {
        Message::Binary(b) => b,
        _ => return Ok(()),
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
    let mut accepted = matches!(reply, ServerMessage::Welcome { .. });
    // La place est prise avant le Welcome et rendue à la déconnexion (fin de cette fonction).
    let place = if accepted { shared.prendre_place() } else { None };
    let mut issue = if accepted { "accepte" } else { "refuse" };
    let reply = if accepted && place.is_none() {
        accepted = false;
        issue = "plein";
        ServerMessage::Rejected { reason: RejectReason::Full }
    } else {
        reply
    };
    instruments().connexions.add(1, &[opentelemetry::KeyValue::new("issue", issue)]);
    emettre(&mut ws, reply.encode())?;
    if !accepted {
        ws.close(None)?;
        return Ok(());
    }
    let _place = place;
    let (connexion, file) = shared.subscribe(adresse.clone());
    let mut present = Present::arrive();
    // Le débit se mesure hors du Welcome (catalogue compris), envoyé une fois.
    ENVOYES.with(|n| n.set(0));
    let mut mesure = Instant::now();
    // Rien à la connexion tant qu'il n'y a ni vote ni dissuasion (version 0).
    let mut votes_envoyes: Option<(u64, usize)> = Some((0, 0));
    let mut dissuasion_envoyee: Option<u64> = Some(0);
    ws.get_mut().set_read_timeout(Some(ATTENTE_LECTURE))?;
    let mut vue: Option<(Pos, f32)> = None;
    let mut suivi = Suivi::default();
    let mut itineraires = SuiviItineraires::default();
    let mut comptes = SuiviComptes::default();
    let mut controle = SuiviControle::default();
    let mut feux_envoyes: BTreeMap<TileId, u64> = BTreeMap::new();
    let mut corps_envoyes: BTreeMap<TileId, u64> = BTreeMap::new();
    let mut constructions_envoyees: BTreeMap<TileId, u64> = BTreeMap::new();
    let mut depots_envoyes: Option<Vec<DepotVue>> = None;
    let mut nucleaires_envoyes = 0usize;
    let mut degats_envoyes: BTreeMap<TileId, u64> = BTreeMap::new();
    let mut cargaisons_envoyees: BTreeMap<u32, Vec<(u16, f32)>> = BTreeMap::new();
    let mut passagers_envoyes: BTreeMap<u32, Vec<PassagerVue>> = BTreeMap::new();
    let mut alertes_envoyee: Option<u64> = None;
    let mut actions_envoyees = (Vec::new(), Vec::new());
    let mut organigramme = SuiviOrganigramme::default();
    let mut seau = Seau::new();
    // Dernière météo envoyée, tick et lieu de son calcul.
    let mut meteo: Option<(MeteoLocale, u64, Pos)> = None;
    loop {
        let lu = ws.read();
        if let Ok(Message::Binary(b)) = &lu {
            JAUGES.recu(b);
        }
        match lu {
            Ok(Message::Binary(b)) => match ClientMessage::decode(&b) {
                Ok(ClientMessage::Vue { centre, rayon }) => {
                    shared.poser_vue(connexion, centre);
                    vue = Some((centre, rayon))
                }
                Ok(ClientMessage::Ordre { unites, consigne }) => shared.recevoir_ordre(
                    &mut seau,
                    OrdreRecu { origine: connexion, cible: Cible::Unites(unites), consigne },
                ),
                Ok(ClientMessage::OrdreFormation { formation, consigne }) => shared.recevoir_ordre(
                    &mut seau,
                    OrdreRecu { origine: connexion, cible: Cible::Formation(formation), consigne },
                ),
                Ok(ClientMessage::Suivre { unites }) => itineraires.suivre(unites),
                Ok(ClientMessage::Demander(d)) => shared.recevoir_requete(
                    &mut seau,
                    crate::dissuasion::RequeteRecue {
                        origine: connexion,
                        ip: adresse.clone(),
                        requete: crate::dissuasion::Requete::Demander(d),
                    },
                ),
                Ok(ClientMessage::Voter { vote, pour }) => shared.recevoir_requete(
                    &mut seau,
                    crate::dissuasion::RequeteRecue {
                        origine: connexion,
                        ip: adresse.clone(),
                        requete: crate::dissuasion::Requete::Voter { vote, pour },
                    },
                ),
                // Hello en double ou octets invalides : on coupe.
                Ok(ClientMessage::Hello { .. }) | Err(_) => {
                    present.raison = "protocole";
                    ws.close(None)?;
                    return Ok(());
                }
            },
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
                    if let (Some(inst), Some((centre, rayon))) = (&envoi.zombies, vue) {
                        emettre(&mut ws, suivi.maj(inst, centre, rayon).encode())?;
                        emettre(&mut ws, unites_vues(inst, centre).encode())?;
                        if let Some(d) = densites_vues(inst, centre) {
                            emettre(&mut ws, d.encode())?;
                        }
                        if let Some(c) = inst.ecarts.as_ref().and_then(|e| comptes.maj(inst.tick, e, centre)) {
                            emettre(&mut ws, c.encode())?;
                        }
                        if let Some(f) = feux_vus(inst, centre, &mut feux_envoyes) {
                            emettre(&mut ws, f.encode())?;
                        }
                        if let Some(c) = corps_vus(inst, centre, &mut corps_envoyes) {
                            emettre(&mut ws, c.encode())?;
                        }
                        if let Some(c) = constructions_vues(inst, centre, &mut constructions_envoyees) {
                            emettre(&mut ws, c.encode())?;
                        }
                        if let Some(d) = depots_vus(inst, centre, &mut depots_envoyes) {
                            emettre(&mut ws, d.encode())?;
                        }
                        // Dégâts : toutes les 2 s, comme les feux (16 ko/s au plus).
                        if inst.tick.is_multiple_of(PERIODE_DENSITES)
                            && let Some(d) = degats_vus(inst, centre, &mut degats_envoyes)
                        {
                            emettre(&mut ws, d.encode())?;
                        }
                        let v = (inst.votes.version, inst.votes.liste.len());
                        if votes_envoyes != Some(v) {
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
                                        voix: x.voix.get(&adresse).copied(),
                                    }
                                })
                                .collect();
                            let m = ServerMessage::Votes { tick: inst.tick, votes };
                            emettre(&mut ws, m.encode())?;
                            votes_envoyes = Some(v);
                        }
                        if dissuasion_envoyee != Some(inst.dissuasion.0) {
                            let m = ServerMessage::Dissuasion(inst.dissuasion.1.clone());
                            emettre(&mut ws, m.encode())?;
                            dissuasion_envoyee = Some(inst.dissuasion.0);
                        }
                        if inst.nucleaires.len() != nucleaires_envoyes {
                            let m = ServerMessage::Nucleaire { explosions: inst.nucleaires.to_vec() };
                            emettre(&mut ws, m.encode())?;
                            nucleaires_envoyes = inst.nucleaires.len();
                        }
                        if let Some(i) = itineraires.maj(inst.tick, &inst.itineraires) {
                            emettre(&mut ws, i.encode())?;
                        }
                        if let Some(p) = &inst.positions {
                            emettre(&mut ws, p.as_ref().clone())?;
                        }
                        if let Some(c) = cargaisons_vues(inst, itineraires.suivies(), &mut cargaisons_envoyees) {
                            emettre(&mut ws, c.encode())?;
                        }
                        if let Some(p) = passagers_vus(inst, itineraires.suivies(), &mut passagers_envoyes) {
                            emettre(&mut ws, p.encode())?;
                        }
                        if let Some(a) = actions_vues(inst, centre, &mut actions_envoyees) {
                            emettre(&mut ws, a.encode())?;
                        }
                        if let Some(a) = alertes_vues(inst, &mut alertes_envoyee) {
                            emettre(&mut ws, a.encode())?;
                        }
                        if let Some(o) = organigramme.maj(inst) {
                            emettre(&mut ws, o.encode())?;
                        }
                        if let Some(c) = shared.controle().and_then(|e| controle.maj(&e, centre, inst.tick)) {
                            emettre(&mut ws, c.encode())?;
                        }
                        let a_calculer = meteo
                            .is_none_or(|(_, t, p)| inst.tick >= t + PERIODE_METEO || p.distance(centre) > SAUT_METEO);
                        if a_calculer {
                            let m = shared.meteo_en(centre, inst.tick);
                            if meteo.is_none_or(|(x, ..)| x != m) {
                                emettre(&mut ws, ServerMessage::Meteo { tick: inst.tick, meteo: m }.encode())?;
                            }
                            meteo = Some((m, inst.tick, centre));
                        }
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
                (
                    broadcast_state.after(crate::commandement::VueSet).after(crate::actions::Observation),
                    publier_meteo,
                    publier_controle.after(crate::controle::Calcul),
                    accuser_poses,
                    repondre_demandes,
                )
                    .in_set(Phase::Sortie),
            );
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
    mut votants: ResMut<crate::dissuasion::Votants>,
) {
    requetes.write_batch(shared.0.prendre_requetes());
    let a = shared.0.adresses();
    if votants.0 != a {
        votants.0 = a;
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

#[derive(Resource)]
struct SharedRes(Arc<Shared>);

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

/// Ce que l'instantané lit d'une unité.
type VueUnite = (
    &'static Unite,
    &'static Mobile,
    &'static Ordre,
    &'static Intention,
    Option<&'static Mordue>,
    Option<&'static Feu>,
    Option<(&'static Carburant, &'static Passagers)>,
    &'static Trajet,
    Option<&'static crate::sante::Sante>,
);

/// Ce que l'instantané lit d'un aéronef.
type VueAeronef = (
    &'static Aeronef,
    &'static Vol,
    &'static Reservoir,
    &'static Soute,
    &'static OrdreVol,
    &'static Emport,
    Option<&'static Avion>,
    (&'static SurPont, &'static MissionFret, &'static NavetteLargage, Option<&'static Feu>),
);

/// Un aéronef tel que le client le voit.
fn aeronef_vu(
    catalogue: &Catalogue,
    (a, v, r, s, o, e, avion, (pont, mission, navette, feu)): <VueAeronef as bevy::ecs::query::QueryData>::Item<'_, '_>,
) -> AeronefVue {
    let plein = catalogue.aeronef(a.genre).map_or(1.0, |t| t.reservoir);
    let dotation: u32 = catalogue.aeronef(a.genre).map_or(0, |t| t.armes.iter().map(|x| x.dotation.total()).sum());
    let munitions = feu
        .filter(|_| dotation > 0)
        .map_or(0, |f| (f.munitions() as f32 / dotation as f32 * 255.0).ceil().clamp(0.0, 255.0) as u8);
    let fret = match (&navette.0, mission.0) {
        (Some(r), _) => Some(FretVue { etape: r.vue(), navette: true }),
        (None, Some(m)) => Some(FretVue {
            etape: match m.etape {
                crate::unites::Etape::VersA => EtapeFret::VersDepot,
                crate::unites::Etape::Chargement => EtapeFret::Chargement,
                crate::unites::Etape::VersB => EtapeFret::VersDestination,
                crate::unites::Etape::Dechargement => EtapeFret::Dechargement,
            },
            navette: false,
        }),
        (None, None) => None,
    };
    // Un avion posé qui a un point où aller attend la piste : le client le montre.
    let but = match *o {
        OrdreVol::Poser { but } if v.phase != PhaseVol::Pose || avion.is_some() => {
            Some(v.poser.map_or(but, |(c, _)| c))
        }
        _ => None,
    };
    let patrouille = match *o {
        OrdreVol::Patrouiller { circuit, .. } => Some(circuit),
        _ => None,
    };
    AeronefVue {
        numero: a.numero,
        genre: a.genre.0,
        pos: v.pos,
        hauteur: (v.hauteur * 10.0).round().clamp(0.0, f32::from(u16::MAX)) as u16,
        cap: cap_octet(v.cap),
        phase: v.phase,
        carburant: (r.0 / plein * 255.0).round().clamp(0.0, 255.0) as u8,
        passagers: s.0.len().min(255) as u8,
        but,
        patrouille,
        emport: e.nombre.min(255) as u8,
        chargement: e.voulu,
        // L'axe d'une navette de largage se voit pendant toute la rotation.
        frappe: match (*o, &navette.0) {
            (OrdreVol::Frapper { de, a } | OrdreVol::Larguer { de, a }, _) => Some((de, a)),
            (_, Some(r)) => Some((r.de, r.a)),
            _ => None,
        },
        emplacement: avion.and_then(|x| x.emplacement),
        // Posé sur un pont, ou en route vers lui.
        pont: match *o {
            OrdreVol::Apponter { navire } => Some(navire),
            _ => pont.0.map(|p| p.navire),
        },
        munitions,
        fret,
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn broadcast_state(
    (tick, cadence): (Res<Tick>, Res<crate::app::Cadence>),
    catalogue: Res<Catalogue>,
    shared: Res<SharedRes>,
    donnees: Res<Donnees>,
    stocks: Res<Stocks>,
    actives: Res<TilesActives>,
    zombies: Query<&Zombies>,
    unites: Query<VueUnite>,
    (aeronefs, flotte): (
        Query<VueAeronef>,
        (
            Query<crate::navires::VueNavire>,
            Query<(&crate::navires::Navire, &crate::navires::OrdreNavire, &crate::navigation::RouteMer)>,
            Query<&crate::navires::Embarquee>,
            Query<(&crate::unites::Unite, &crate::unites::ABord)>,
        ),
    ),
    mut tirs_lus: MessageReader<TirEffectue>,
    mut tirs: Local<Vec<TirVue>>,
    (bombes, plateformes_en_vol): (Res<BombesEnVol>, Res<crate::largages::PlateformesEnVol>),
    (mut explosions_lues, mut explosions, incendies, mut feux): (
        MessageReader<Explosion>,
        Local<Vec<ExplosionVue>>,
        Res<Incendies>,
        Local<Feux>,
    ),
    (
        constructions,
        depots,
        mut cache,
        (nucleaires, degats, mut degats_vus, (votes, mut votes_vus, dissuasion, mut dissuasion_vue, votants)),
    ): (
        Res<VueConstructions>,
        Query<&Depot>,
        Local<itineraires::Cache>,
        (
            Res<crate::nucleaire::Nucleaires>,
            Res<crate::nucleaire::Degats>,
            Local<(u64, Arc<ParTile<beta1_common::protocol::DegatsTile>>)>,
            (
                Res<crate::dissuasion::Votes>,
                Local<Arc<crate::dissuasion::Votes>>,
                Res<crate::dissuasion::Dissuasion>,
                Local<Arc<(u64, beta1_common::protocol::EtatDissuasion)>>,
                Res<crate::dissuasion::Votants>,
            ),
        ),
    ),
    (corps, mut corps_vus, (occupants, zombies_dedans)): (
        Res<Corps>,
        Local<CorpsVus>,
        (Query<(&Unite, &Mobile, &Dedans)>, Res<ZombiesDedans>),
    ),
    (cargaisons, alertes, mut alertes_vues, organigramme, actions, (mut passagers_vus, listes, soutes, a_bord)): (
        (Query<(&Unite, &Cargaison)>, Query<(&Aeronef, &Cargaison)>),
        Res<Alertes>,
        Local<Arc<(u64, Vec<AlerteVue>)>>,
        Res<OrganigrammeVu>,
        Res<crate::actions::ActionsEnCours>,
        (
            Local<Arc<BTreeMap<u32, Vec<PassagerVue>>>>,
            Query<(&Unite, &crate::vehicules::Passagers)>,
            Query<(&Aeronef, &Soute)>,
            Query<(&Unite, &crate::unites::ABord, Option<&crate::sante::Sante>)>,
        ),
    ),
) {
    shared.0.publish_tick(tick.0);
    // Tirs et explosions de chaque tick, gardés jusqu'à l'état suivant.
    tirs.extend(tirs_lus.read().filter_map(|t| TirVue::new(t.de, t.hauteur, t.vers, t.abat, t.arme.0, t.munition)));
    explosions.extend(explosions_lues.read().map(|x| {
        let b = catalogue.bombe(x.bombe);
        ExplosionVue {
            pos: x.pos,
            rayon: b.map_or(0.0, |b| b.rayon_souffle).round().clamp(0.0, f32::from(u16::MAX)) as u16,
            incendiaire: b.is_some_and(|b| b.rayon_feu > 0.0),
        }
    }));
    // État à 10 Hz.
    if !tick.0.is_multiple_of(2) {
        return;
    }
    // Passagers des véhicules et des aéronefs, deux fois par seconde : leurs listes changent
    // rarement, et les unités à bord des navires sont des milliers.
    if tick.0.is_multiple_of(10) {
        let mut contenants: BTreeMap<u32, &[u32]> = BTreeMap::new();
        contenants.extend(listes.iter().filter(|(_, p)| !p.liste.is_empty()).map(|(u, p)| (u.numero, &p.liste[..])));
        contenants.extend(soutes.iter().filter(|(_, s)| !s.0.is_empty()).map(|(a, s)| (a.numero, &s.0[..])));
        let infos: BTreeMap<u32, (u16, u8)> = match contenants.is_empty() {
            true => BTreeMap::new(),
            false => a_bord
                .iter()
                .filter(|(_, b, _)| contenants.contains_key(&b.vehicule))
                .map(|(u, _, s)| (u.numero, (u.genre.0, s.map_or(0, |s| s.vue().etat))))
                .collect(),
        };
        let nouveaux: BTreeMap<u32, Vec<PassagerVue>> = contenants
            .into_iter()
            .map(|(v, liste)| {
                let mut unites: Vec<PassagerVue> = liste
                    .iter()
                    .filter_map(|n| infos.get(n).map(|&(genre, etat)| PassagerVue { numero: *n, genre, etat }))
                    .collect();
                unites.sort_unstable_by_key(|p| p.numero);
                unites.truncate(MAX_PASSAGERS_VUS);
                (v, unites)
            })
            .collect();
        if **passagers_vus != nouveaux {
            *passagers_vus = Arc::new(nouveaux);
        }
    }
    let mut chemins = Itineraires::new();
    let mut vues: Vec<UniteVue> = unites
        .iter()
        .map(|(u, m, o, i, mordue, feu, vehicule, trajet, sante)| {
            let mut drapeaux = 0;
            if mordue.is_some() {
                drapeaux |= U_MORDUE;
            }
            if i.vitesse != [0.0; 2] {
                drapeaux |= U_EN_MARCHE;
            }
            if feu.is_some_and(|f| f.armes.iter().any(|a| a.dernier + 2 > tick.0 && a.total > 0)) {
                drapeaux |= U_TIRE;
            }
            let but = crate::sante::but_voulu(o, sante);
            chemins.insert(u.numero, cache.itineraire(u.numero, but, trajet));
            let vehicule = vehicule.map(|(c, p)| {
                let plein = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).map_or(1.0, |v| v.reservoir);
                EtatVehicule {
                    carburant: (c.litres / plein * 255.0).round().clamp(0.0, 255.0) as u8,
                    passagers: p.liste.len().min(255) as u8,
                }
            });
            // Munitions de chaque arme : en 1/255 de sa dotation ; tourelle, s'il en a une.
            let ty = catalogue.unite(u.genre);
            let mut munitions = [None; ARMES_VUES];
            if let (Some(f), Some(ty)) = (feu, ty) {
                for ((m, d), a) in munitions.iter_mut().zip(&ty.armes).zip(&f.armes) {
                    let part = if d.total() > 0 { a.restant() as f32 / d.total() as f32 } else { 0.0 };
                    *m = Some((part * 255.0).round().clamp(0.0, 255.0) as u8);
                }
            }
            let tourelle = feu
                .filter(|_| ty.and_then(|t| t.vehicule.as_ref()).is_some_and(|v| v.vitesse_tourelle > 0.0))
                .map(|f| cap_octet(f.tourelle));
            UniteVue {
                numero: u.numero,
                genre: u.genre.0,
                pos: m.pos,
                cap: cap_octet(m.cap),
                drapeaux,
                but,
                vehicule,
                munitions,
                tourelle,
                sante: sante.map(crate::sante::Sante::vue),
            }
        })
        .collect();
    vues.sort_unstable_by_key(|u| u.numero);
    // Routes des navires, montrées comme les itinéraires des unités.
    let (navires, routes_mer, embarquees, a_bord) = flotte;
    for (n, o, trajet) in &routes_mer {
        let but = crate::navires::but_de_route(o, trajet);
        chemins.insert(n.numero, cache.itineraire(n.numero, but, trajet));
    }
    cache.garder(&chemins);
    let mut vus: Vec<AeronefVue> = aeronefs.iter().map(|x| aeronef_vu(&catalogue, x)).collect();
    vus.sort_unstable_by_key(|a| a.numero);
    // Navires à flot : ce qu'ils ont à bord (unités, embarcations).
    let mut charges: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    for (_, b) in &a_bord {
        charges.entry(b.vehicule).or_default().0 += 1;
    }
    for e in &embarquees {
        charges.entry(e.0).or_default().1 += 1;
    }
    let mut flotte_vue: Vec<NavireVue> = navires
        .iter()
        .map(|x| crate::navires::navire_vu(&catalogue, x, charges.get(&x.0.numero).copied().unwrap_or_default()))
        .collect();
    flotte_vue.sort_unstable_by_key(|n| n.numero);
    // Bombes en vol : position au tick de l'état, déduite du largage.
    let mut munitions: Vec<MunitionVue> = bombes
        .0
        .iter()
        .map(|b| {
            let (pos, h, cap) = b.position(tick.0);
            MunitionVue {
                numero: b.numero,
                bombe: b.bombe.0,
                pos,
                hauteur: (h * 10.0).round().clamp(0.0, f32::from(u16::MAX)) as u16,
                cap: cap_octet(cap),
                tireur: b.tireur,
                but: b.pos,
                reste: b.impact.saturating_sub(tick.0).min(u64::from(u16::MAX)) as u16,
            }
        })
        .collect();
    munitions.sort_unstable_by_key(|m| m.numero);
    let mut plateformes: Vec<PlateformeVue> = plateformes_en_vol.0.iter().map(|p| p.vue(tick.0)).collect();
    plateformes.sort_unstable_by_key(|p| p.numero);
    // Bâtiments occupés : leurs occupants, leurs zombies, devant la porte.
    let mut batiments: BTreeMap<(TileId, u64), (Pos, BatimentVue)> = BTreeMap::new();
    for (u, m, d) in &occupants {
        let (_, b) = batiments.entry((d.tile, d.batiment)).or_insert_with(|| {
            (
                m.pos,
                BatimentVue {
                    tile: d.tile,
                    batiment: d.batiment,
                    occupants: Vec::new(),
                    zombies: zombies_dedans.nombre(d.tile, d.batiment),
                },
            )
        });
        b.occupants.push(u.numero);
    }
    let batiments: Vec<(Pos, BatimentVue)> = batiments
        .into_values()
        .map(|(p, mut b)| {
            b.occupants.sort_unstable();
            (p, b)
        })
        .collect();
    let mut inst = Instantane {
        tick: tick.0,
        tiles: BTreeMap::new(),
        densites: None,
        ecarts: None,
        unites: vues,
        aeronefs: vus,
        navires: flotte_vue,
        tirs: std::mem::take(&mut *tirs),
        explosions: std::mem::take(&mut *explosions),
        munitions,
        plateformes,
        batiments,
        feux: None,
        corps: None,
        constructions: constructions.0.clone(),
        depots: None,
        itineraires: chemins,
        cargaisons: Arc::new(
            (cargaisons.0.iter().map(|(u, c)| (u.numero, c)))
                .chain(cargaisons.1.iter().map(|(a, c)| (a.numero, c)))
                .map(|(numero, c)| {
                    (
                        numero,
                        c.tout()
                            .into_iter()
                            .take(MAX_LOTS)
                            .map(|(r, q)| (r.0, if q > 0.0 { q } else { 0.0 }))
                            .collect(),
                    )
                })
                .collect(),
        ),
        passagers: passagers_vus.clone(),
        alertes: {
            if alertes_vues.0 != alertes.version {
                *alertes_vues = Arc::new((alertes.version, alertes.liste.clone()));
            }
            alertes_vues.clone()
        },
        organigramme: organigramme.0.clone(),
        actions: actions.0.clone(),
        positions: None,
        nucleaires: Arc::new(nucleaires.0.clone()),
        votants: votants.0.len().min(usize::from(u16::MAX)) as u16,
        votes: {
            if votes_vus.version != votes.version || votes_vus.liste.len() != votes.liste.len() {
                *votes_vus = Arc::new(votes.clone());
            }
            votes_vus.clone()
        },
        dissuasion: {
            if dissuasion_vue.0 != dissuasion.version || dissuasion_vue.1.missiles.len() != dissuasion.missiles.len() {
                *dissuasion_vue = Arc::new((dissuasion.version, dissuasion.vue()));
            }
            dissuasion_vue.clone()
        },
        degats: {
            // Par version, pas `is_changed` : ce système sort tout de suite aux ticks impairs.
            if degats.version != degats_vus.0 {
                degats_vus.0 = degats.version;
                degats_vus.1 = Arc::new(
                    degats
                        .tiles
                        .iter()
                        .map(|(t, e)| {
                            let d = beta1_common::protocol::DegatsTile {
                                tile: *t,
                                etats: e.etats.clone(),
                                feux: e.feux.clone(),
                            };
                            (*t, (e.version, Arc::new(d)))
                        })
                        .collect(),
                );
            }
            degats_vus.1.clone()
        },
    };
    if tick.0.is_multiple_of(PERIODE_DEPOTS) {
        let mut d: Vec<DepotVue> = depots
            .iter()
            .map(|d| DepotVue {
                numero: d.numero,
                // Une soute d'aviation bouge avec son navire : le client la trouve par celui-ci,
                // et sa tile suffit (la liste ne change pas à chaque seconde de route).
                pos: if d.navire.is_some() { Pos { tile: d.pos.tile, local: [0.0; 2] } } else { d.pos },
                rayon: d.rayon,
                mairie: d.mairie,
                navire: d.navire,
                stocks: d
                    .stocks
                    .iter()
                    .take(MAX_STOCKS_DEPOT)
                    .map(|(r, q)| (r.0, if *q > 0.0 { *q } else { 0.0 }))
                    .collect(),
            })
            .collect();
        d.sort_unstable_by_key(|d| d.numero);
        inst.depots = Some(Arc::new(d));
    }
    for (t, &e) in &actives.0 {
        if let Ok(z) = zombies.get(e) {
            let liste = z.liste.iter().map(|z| ZombieInst {
                id: z.id,
                local: z.local,
                cap: z.cap,
                vitesse: z.vitesse,
                chasse: z.etat != crate::zombies::Etat::Errance,
            });
            inst.tiles.insert(*t, liste.collect());
        }
    }
    if tick.0.is_multiple_of(PERIODE_DENSITES) {
        // Feux : seules les tiles qui ont changé, à portée d'une vue, sont recodées.
        let vues = shared.0.vues();
        for (t, f) in incendies.iter() {
            if f.nb_brulees == 0 && f.nb_en_feu == 0 {
                continue;
            }
            let c = Pos { tile: t, local: [0.0; 2] };
            if !vues.iter().any(|v| v.distance(c) <= RAYON_FEUX + 1500.0) {
                continue;
            }
            if feux.get(&t).is_none_or(|(v, _)| *v != f.version) {
                let etat = FeuTile { tile: t, en_feu: f.en_feu.plages(), brulees: f.brulees.plages() };
                feux.insert(t, (f.version, Arc::new(etat)));
            }
        }
        if !feux.is_empty() {
            inst.feux = Some(Arc::new(feux.clone()));
        }
        // Corps : seules les tiles qui ont changé sont recodées.
        for (t, c) in &corps.tiles {
            if corps_vus.get(t).is_none_or(|(v, _)| *v != c.version) {
                let etat = CorpsTile { tile: *t, cases: c.cases.iter().map(|(&k, &n)| (k, n)).collect() };
                corps_vus.insert(*t, (c.version, Arc::new(etat)));
            }
        }
        if !corps_vus.is_empty() {
            inst.corps = Some(Arc::new(corps_vus.clone()));
        }
        inst.densites = Some(inst.tiles.iter().map(|(t, z)| (*t, densite(*t, z))).collect());
        inst.positions = Some(Arc::new(positions(tick.0, &inst.unites, &inst.aeronefs, &inst.navires).encode()));
        inst.ecarts = Some(ecarts(&donnees, &stocks, &actives, &zombies));
    }
    let joueurs = shared.0.client_count().min(usize::from(u16::MAX)) as u16;
    shared.0.publier_charge(cadence.pourcent(), actives.0.len());
    let etat = ServerMessage::State { tick: tick.0, joueurs, cadence: cadence.pourcent() };
    shared.0.broadcast_etat(etat.encode(), Arc::new(inst));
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
