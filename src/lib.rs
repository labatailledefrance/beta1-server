//! La Bataille de France, beta 1 : serveur de simulation.
//!
//! Un plugin Bevy par domaine (F-01) : il possède ses composants et ses
//! messages, lit ceux des autres et n'écrit que les siens.
//!
//! - [`app`] : l'`App` sans rendu à 20 Hz et les phases d'un tick ;
//! - [`horaire`] : à quel tick de la seconde passe chaque travail périodique qui pèse (A-02) ;
//! - [`catalogue`] : mods, objets TOML, textes Fluent, validation, compilation (E-02, F-03) ;
//! - [`tiles`] : publication de tiles, terrain, activation à tick fixé ;
//! - [`lieux`] : ce qu'est chaque lieu de la carte, et la garnison qu'il lui faut (LOCATIONS) ;
//! - [`routes`] : réseau routier national, CCH, une métrique par classe d'itinéraire ;
//! - [`zombies`] : peuplement des tiles actives, errance, chasse, souffle et feu ;
//! - [`aeronefs`] : hélicoptères et avions, vol, transport, carburant, bombes ;
//! - [`frappes`] : bombes guidées en vol, explosions ;
//! - [`incendies`] : feu de la végétation, case par case (A-06) ;
//! - [`arbres`] : arbres abattus par le souffle, cases que barrent leurs troncs (G-05) ;
//! - [`constructions`] : chantiers, bâtisseurs, matériaux, cases fermées (B-05) ;
//! - [`sante`] : jauges, moral, usure, blessures, hôpitaux, maladies, expérience (A-16 à A-18) ;
//! - [`commandement`] : organigramme des formations, décomposition des ordres par le chef (D-01) ;
//! - [`securite`] : zones reprises, achevées et gardées par les formations qui les sécurisent (G-06) ;
//! - [`existants`] : les unités qui existent, pour qui tient une liste de ceux qu'il porte ;
//! - [`unites`] : unités amies, ordres (états désirés) et boucle de réconciliation (D-02) ;
//! - [`calculs`] : ouvriers des tâches de fond à tick fixé, file par ancienneté (A-12, H-02) ;
//! - [`paquets`] : boucles en parallèle sur les threads du tick, par paquets de poids égal ;
//! - [`etat`] : registre de l'état du monde, où chaque domaine inscrit le sien (A-13) ;
//! - [`determinisme`] : hash d'état ;
//! - [`sauvegarde`] : instantanés sur disque, reprise, archives ;
//! - [`identite`] : adresse d'un joueur derrière le proxy de confiance, votant (H-02, H-04) ;
//! - [`priorite`] : les threads des joueurs en retrait de la simulation (H-05) ;
//! - [`reseau`] : WebSocket, handshake, send queue bornée par client ;
//! - [`admin`] : panneau d'administration, une page web que seule la machine du serveur atteint ;
//! - [`telemetrie`] : journal et métriques en OpenTelemetry, éteinte par défaut (H-08) ;
//! - [`releve`] : ce que contient le monde, compté pour la télémétrie, en lecture seule (H-08) ;
//! - [`suivi`] : ce que fait une entité choisie, écrit au journal, en lecture seule (H-08).

/// Mesure une partie d'un système pour le profilage (`--profilage`) : un span éteint sans lui,
/// presque sans coût.
/// Donnée par le bilan des ticks, précédée de « · ».
#[macro_export]
macro_rules! mesure {
    ($nom:literal) => {
        bevy::log::tracing::trace_span!(target: "lbdf_mesure", $nom).entered()
    };
}

pub mod actions;
pub mod admin;
pub mod aeronefs;
pub mod alertes;
pub mod app;
pub mod arbres;
pub mod arret;
pub mod batiments;
pub mod calculs;
pub mod catalogue;
pub mod colonisation;
pub mod colons;
pub mod commandement;
pub mod constructions;
pub mod controle;
pub mod corps;
pub mod descente;
pub mod determinisme;
pub mod dissuasion;
pub mod emplois;
pub mod energie;
pub mod enregistrement;
pub mod etat;
pub mod existants;
pub mod explosions;
pub mod frappes;
pub mod fret;
pub mod groupements;
pub mod horaire;
pub mod identite;
pub mod incendies;
pub mod largages;
pub mod lieux;
pub mod logistique;
pub mod lumieres;
pub mod mairies;
pub mod mecaniciens;
pub mod meteo;
pub mod navigation;
pub mod navires;
pub mod paquets;
pub mod passagers;
pub mod passants;
pub mod poches;
pub mod priorite;
pub mod production;
pub mod profilage;
pub mod quais;
pub mod rails;
pub mod rampe;
pub mod refugies;
pub mod releve;
pub mod rembarquement;
pub mod reseau;
pub mod ressenti;
pub mod risque;
pub mod routes;
pub mod sante;
pub mod sauvegarde;
pub mod securite;
pub mod soutien;
pub mod suivi;
pub mod telemetrie;
pub mod tiles;
pub mod trains;
pub mod transports;
pub mod unites;
pub mod vehicules;
pub mod zombies;
