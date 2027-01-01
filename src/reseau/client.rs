//! Un joueur connecté, vu de son thread : ce qu'il demande, et ce que chaque état lui apporte.

use std::collections::BTreeMap;
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bevy::log::debug;
use tungstenite::{Bytes, Message};

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    ActionVue, ActivesVues, CargaisonVue, ClientMessage, DepotVue, PassagerVue, RaisonPerdu, ServerMessage, VoteVue,
    ZoneActive,
};

use super::budgets::{Reste, budgets};
use super::liaison::{self, Liaison};
use super::meteo::SuiviMeteo;
use super::reveil::Reveil;
use super::verrous::Joueur;
use super::{
    Instantane, Quota, Shared, Suivi, SuiviComptes, SuiviControle, SuiviItineraires, SuiviOrganigramme, SuiviRecherche,
    SuiviTransports, SuiviUnites, actions_vues, actives_vues, alertes_vues, au_lointain, cargaisons_vues,
    constructions_vues, corps_vus, coupures_vues, degats_vus, densites_vues, depots_vus, emettre, feux_vus,
    habitants_vus, passagers_vus, passants_vus,
};
use crate::commandement::{Cible, OrdreRecu};
use crate::dissuasion::{Requete, RequeteRecue};

/// Ce que le thread d'un joueur sait de lui, et de ce qu'il lui a déjà envoyé : chaque état
/// ne lui apporte que ce qui a changé dans sa vue.
pub(super) struct Client {
    /// Numéro de connexion.
    connexion: u64,
    /// Adresse (sa voix aux votes).
    adresse: String,
    /// Vue : centre, rayon.
    pub(super) vue: Option<(Pos, f32)>,
    /// Ce que son lien supporte.
    pub(super) liaison: Liaison,
    /// Quand son thread se réveille.
    pub(super) reveil: Reveil,
    /// Ordres et requêtes permis.
    quota: Quota,
    /// Quand on lui a dit, la dernière fois, qu'un de ses ordres est perdu.
    perte_dite: Option<Instant>,
    /// Zombies envoyés.
    suivi: Suivi,
    /// Unités, aéronefs, navires et trains envoyés.
    unites: SuiviUnites,
    /// Ce qu'il lui reste du débit visé.
    reste: Reste,
    /// Unités suivies et leurs itinéraires.
    itineraires: SuiviItineraires,
    /// Ressource cherchée.
    recherche: SuiviRecherche,
    /// Transports du monde, s'il les regarde.
    transports: SuiviTransports,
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
    /// Numéro de la prochaine parole à lui envoyer.
    paroles: u32,
    /// Version des régiments pris envoyés ; rien tant qu'aucun ne l'a été (version 0).
    verrous: u64,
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
    pistes: u64,
    epaves: u64,
    consignes_tir: u64,
    /// Groupements tactiques envoyés.
    groupements: u64,
    /// Météo et prévisions.
    meteo: SuiviMeteo,
}

impl Client {
    pub(super) fn new(connexion: u64, adresse: String) -> Client {
        Client {
            connexion,
            adresse,
            vue: None,
            liaison: Liaison::new(Instant::now()),
            reveil: Reveil::default(),
            quota: Quota::new(),
            perte_dite: None,
            suivi: Suivi::default(),
            unites: SuiviUnites::default(),
            reste: Reste::default(),
            itineraires: SuiviItineraires::default(),
            recherche: SuiviRecherche::default(),
            transports: SuiviTransports::default(),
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
            paroles: 0,
            verrous: 0,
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
            pistes: 0,
            epaves: 0,
            consignes_tir: 0,
            groupements: 0,
            meteo: SuiviMeteo::default(),
        }
    }

    /// Un message du joueur ; `false` : il faut couper (Hello en double, octets invalides).
    pub(super) fn recevoir(&mut self, b: &[u8], shared: &Shared) -> bool {
        let (connexion, quota) = (self.connexion, &mut self.quota);
        let reveil = &mut self.reveil;
        let mut attendue = || reveil.demande(Instant::now());
        let requete = |requete| RequeteRecue { origine: connexion, ip: self.adresse.clone(), requete };
        let recu = match ClientMessage::decode(b) {
            Ok(ClientMessage::Vue { centre, rayon }) => {
                shared.poser_vue(connexion, centre);
                self.vue = Some((centre, rayon));
                Ok(())
            }
            Ok(ClientMessage::Ordre { unites, consigne }) => {
                attendue();
                let ordre = OrdreRecu { origine: connexion, cible: Cible::Unites(unites), consigne };
                shared.recevoir_ordre(quota, ordre)
            }
            Ok(ClientMessage::OrdreFormation { formation, consigne }) => {
                attendue();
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
            Ok(ClientMessage::VoirTransports { oui }) => {
                self.transports.voir(oui);
                Ok(())
            }
            Ok(ClientMessage::Demander(d)) => {
                attendue();
                shared.recevoir_requete(quota, requete(Requete::Demander(d)))
            }
            Ok(ClientMessage::Voter { vote, pour }) => {
                attendue();
                shared.recevoir_requete(quota, requete(Requete::Voter { vote, pour }))
            }
            Ok(ClientMessage::Parler { auteur, texte, lieu }) => {
                if quota.parole() {
                    // Exclu à l'instant : ce qu'il demande encore n'est plus à faire.
                    let Some(couleur) = shared.nommer(connexion, &auteur) else { return false };
                    shared.paroles.dire(shared.tick.load(Ordering::Relaxed), (auteur, couleur), texte, lieu);
                    Ok(())
                } else {
                    Err(RaisonPerdu::Debit)
                }
            }
            Ok(ClientMessage::Verrouiller { cible, auteur }) => {
                if quota.parole() {
                    // Exclu à l'instant : ce qu'il demande encore n'est plus à faire.
                    let Some(couleur) = shared.nommer(connexion, &auteur) else { return false };
                    let joueur = Joueur { connexion, auteur, couleur };
                    let pris = shared.verrous.prendre(cible, joueur, &shared.armee(), Instant::now());
                    if pris { Ok(()) } else { Err(RaisonPerdu::Verrou) }
                } else {
                    Err(RaisonPerdu::Debit)
                }
            }
            Ok(ClientMessage::Liberer { cible }) => {
                shared.verrous.rendre(cible, connexion);
                Ok(())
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

    /// Mesure le lien du joueur, et lui dit ce qu'il supporte quand cela change (H-05).
    pub(super) fn sonder(&mut self, ws: &mut tungstenite::WebSocket<TcpStream>) -> tungstenite::Result<()> {
        let t = Instant::now();
        if let Some(niveau) = self.liaison.juger(t) {
            let attente_ms = self.liaison.attente(t).unwrap_or_default().as_millis() as u64;
            debug!(connexion = self.connexion, niveau = liaison::nom(niveau), attente_ms, "liaison d'un joueur");
            emettre(ws, ServerMessage::Liaison { niveau }.encode().into())?;
        }
        match self.liaison.echo(t) {
            Some(e) => ws.write(Message::Ping(e.to_vec().into())),
            None => Ok(()),
        }
    }

    /// Ce que l'état `inst` apporte au joueur, vu de sa vue `(centre, rayon)` : ce qui ne souffre pas de retard,
    /// puis le proche et le lointain, chacun aussi souvent que son lien le supporte (H-05). Une part sautée n'est pas
    /// perdue : la suivante apporte tout ce qui a changé entre-temps. Rend les messages encodés, dans leur ordre.
    pub(super) fn etat(&mut self, inst: &Instantane, vue: (Pos, f32), shared: &Shared) -> Vec<Bytes> {
        let part = liaison::part(self.liaison.niveau(), inst.tick);
        let encoder =
            |messages: Vec<ServerMessage>| messages.iter().map(|m| Bytes::from(m.encode())).collect::<Vec<_>>();
        let urgents = encoder(self.urgent(inst, shared));
        let mut autres = encoder(if part.proche { self.proche(inst, vue.0) } else { Vec::new() });
        if part.lointain {
            autres.extend(encoder(self.lointain(inst, vue.0, shared)));
            // Positions : le même message pour tous, encodé une fois.
            autres.extend(inst.positions());
        }
        // Les zombies en dernier : ils prennent ce qui reste du débit visé.
        let b = budgets();
        self.reste.passer(b, inst.tick, urgents.iter().chain(&autres).map(Bytes::len).sum());
        let zombies: Option<Bytes> =
            part.proche.then(|| self.suivi.maj(inst, vue.0, vue.1, self.reste.zombies(b)).encode().into());
        self.reste.retirer(b, zombies.as_ref().map_or(0, Bytes::len));
        urgents.into_iter().chain(zombies).chain(autres).collect()
    }

    /// Ce qui part toujours, et d'abord : votes, alertes, paroles, contrôles pris, dissuasion, explosions nucléaires.
    fn urgent(&mut self, inst: &Instantane, shared: &Shared) -> Vec<ServerMessage> {
        let paroles = shared.paroles.nouvelles(&mut self.paroles);
        let verrous = shared.verrous.nouvelle(self.connexion, &mut self.verrous, Instant::now());
        let mut messages = vec![self.votes(inst), alertes_vues(inst, &mut self.alertes), paroles, verrous];
        if self.dissuasion != Some(inst.dissuasion.0) {
            messages.push(Some(ServerMessage::Dissuasion(inst.dissuasion.1.clone())));
            self.dissuasion = Some(inst.dissuasion.0);
        }
        if inst.nucleaires.len() != self.nucleaires {
            messages.push(Some(ServerMessage::Nucleaire { explosions: inst.nucleaires.to_vec() }));
            self.nucleaires = inst.nucleaires.len();
        }
        messages.into_iter().flatten().collect()
    }

    /// Ce qui est sous la caméra, zombies à part, et ce qui touche à la sélection.
    fn proche(&mut self, inst: &Instantane, centre: Pos) -> Vec<ServerMessage> {
        let mut messages = vec![
            Some(self.unites.maj(inst, centre)),
            constructions_vues(inst, centre, &mut self.constructions),
            coupures_vues(inst, centre, &mut self.coupures),
            depots_vus(inst, centre, &mut self.depots),
            self.itineraires.maj(inst.tick, &inst.itineraires, &inst.suites),
            actives_vues(inst, centre, &mut self.actives),
        ];
        let suivies = self.itineraires.suivies();
        messages.extend([
            cargaisons_vues(inst, suivies, &mut self.cargaisons),
            passagers_vus(inst, suivies, &mut self.passagers),
            self.recherche.maj(inst),
            self.transports.maj(inst),
            actions_vues(inst, centre, &mut self.actions),
            self.organigramme.maj(inst),
        ]);
        messages.into_iter().flatten().collect()
    }

    /// Le reste du monde : densités et couches autour de la vue, communes, lieux, haute mer, météo.
    fn lointain(&mut self, inst: &Instantane, centre: Pos, shared: &Shared) -> Vec<ServerMessage> {
        let mut messages = vec![
            densites_vues(inst, centre),
            inst.ecarts.as_ref().and_then(|e| self.comptes.maj(inst.tick, e, centre)),
            feux_vus(inst, centre, &mut self.feux),
            corps_vus(inst, centre, &mut self.corps),
            habitants_vus(inst, centre, &mut self.habitants),
            passants_vus(inst, centre, &mut self.passants),
        ];
        // Dégâts : toutes les 2 s, comme les feux (16 ko/s au plus).
        if au_lointain(inst.tick, 1) {
            messages.push(degats_vus(inst, centre, &mut self.degats));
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
        if self.pistes != inst.pistes.0 {
            messages.push(Some(ServerMessage::Pistes { pistes: inst.pistes.1.clone() }));
            self.pistes = inst.pistes.0;
        }
        if self.epaves != inst.epaves.0 {
            messages.push(Some(ServerMessage::Epaves { epaves: inst.epaves.1.clone() }));
            self.epaves = inst.epaves.0;
        }
        if self.consignes_tir != inst.consignes_tir.0 {
            messages.push(Some(ServerMessage::ConsignesTir { groupes: inst.consignes_tir.1.clone() }));
            self.consignes_tir = inst.consignes_tir.0;
        }
        if self.groupements != inst.groupements.0 {
            messages.push(Some(ServerMessage::Groupements { groupements: inst.groupements.1.clone() }));
            self.groupements = inst.groupements.0;
        }
        messages.push(shared.controle().and_then(|e| self.controle.maj(&e, centre, inst.tick)));
        messages.extend(self.meteo.maj(inst.tick, centre, shared));
        messages.into_iter().flatten().collect()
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
                VoteVue {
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
