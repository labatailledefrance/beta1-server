//! Un joueur : un vrai client, au bout d'un vrai socket, qui tient à jour ce que le serveur lui montre.

use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::prelude::App;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use beta1_common::geo::Pos;
use beta1_common::protocol::{
    AeronefVue, BatimentVue, ClientMessage, ExplosionVue, FINGERPRINT, MunitionVue, NavireVue, ServerMessage, TrainVue,
    UniteVue,
};
use beta1_server::app::{self, Monde, Tick};
use beta1_server::reseau::etat::PERIODE_ETAT;
use beta1_server::reseau::{ReseauPlugin, Shared, listen};

/// Attente au plus d'un message, et d'un état.
const ATTENTE: Duration = Duration::from_millis(500);

/// Ce qu'un joueur a sous sa caméra.
pub struct Joueur {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    /// Tick de ce qu'il voit ; `None` : rien encore.
    pub tick: Option<u64>,
    pub unites: Vec<UniteVue>,
    pub aeronefs: Vec<AeronefVue>,
    pub navires: Vec<NavireVue>,
    pub trains: Vec<TrainVue>,
    /// Munitions en vol.
    pub munitions: Vec<MunitionVue>,
    /// Bâtiments occupés.
    pub batiments: Vec<BatimentVue>,
    /// Explosions vues depuis le début.
    pub explosions: Vec<ExplosionVue>,
    /// Tous les autres messages, dans l'ordre.
    pub recus: Vec<ServerMessage>,
    /// Taille du dernier message de ce qu'il a sous sa caméra (octets).
    pub taille: usize,
}

/// Le monde `m`, servi sur un vrai socket, et un joueur qui y regarde `centre`, son premier état reçu.
pub fn en_ligne(m: Monde, centre: Pos) -> (App, Joueur) {
    let (catalogue, affichage) = (m.catalogue.octets().to_vec(), m.catalogue.affichage.octets().to_vec());
    let shared = Arc::new(Shared::new(m.camera(), m.depart(), catalogue, affichage));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    listen(l, shared.clone());
    let mut a = app::app(m, 1, false);
    a.add_plugins(ReseauPlugin(shared));
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, 40);
    let mut j = Joueur::connecter(&url, centre).unwrap();
    j.etat(&mut a);
    (a, j)
}

impl Joueur {
    /// Rejoint le serveur à `url` et y regarde `centre`.
    pub fn connecter(url: &str, centre: Pos) -> Result<Joueur, Box<tungstenite::Error>> {
        let (mut ws, _) = tungstenite::connect(url)?;
        if let MaybeTlsStream::Plain(s) = ws.get_mut() {
            s.set_read_timeout(Some(ATTENTE)).unwrap();
        }
        let mut j = Joueur {
            ws,
            tick: None,
            unites: vec![],
            aeronefs: vec![],
            navires: vec![],
            trains: vec![],
            munitions: vec![],
            batiments: vec![],
            explosions: vec![],
            recus: vec![],
            taille: 0,
        };
        j.envoyer(&ClientMessage::Hello { fingerprint: FINGERPRINT });
        j.envoyer(&ClientMessage::vue(centre, 500.0));
        Ok(j)
    }

    /// Envoie un message au serveur.
    pub fn envoyer(&mut self, m: &ClientMessage) {
        self.ws.send(Message::Binary(m.encode().into())).unwrap();
    }

    /// Avance le monde d'un état, et reçoit ce qu'il montre au joueur.
    pub fn etat(&mut self, a: &mut App) {
        // Tant que le serveur n'a pas lu la vue, il n'en envoie rien ; ses échos arrivent, eux, plus souvent que
        // l'attente d'un message : l'état a la sienne.
        for _ in 0..50 {
            app::avancer_de(a, PERIODE_ETAT);
            let tick = a.world().resource::<Tick>().0;
            let dernier = Some(tick - tick % PERIODE_ETAT);
            let limite = Instant::now() + ATTENTE;
            while self.tick != dernier && Instant::now() < limite && self.lire() {}
            if self.tick == dernier {
                return;
            }
        }
        panic!("aucun état reçu, au tick {:?}", self.tick);
    }

    /// Lit un message ; `false` : rien n'est venu à temps.
    pub fn lire(&mut self) -> bool {
        let Ok(m) = self.ws.read() else { return false };
        let Message::Binary(b) = m else { return true };
        match ServerMessage::decode(&b).unwrap() {
            ServerMessage::Unites {
                tick,
                unites,
                aeronefs,
                navires,
                trains,
                explosions,
                munitions,
                batiments,
                tirs: _,
                plateformes: _,
            } => {
                unites.recevoir(&mut self.unites);
                aeronefs.recevoir(&mut self.aeronefs);
                navires.recevoir(&mut self.navires);
                trains.recevoir(&mut self.trains);
                self.explosions.extend(explosions);
                self.munitions = munitions;
                // Absents : les mêmes qu'au message d'avant.
                self.batiments = batiments.unwrap_or_else(|| std::mem::take(&mut self.batiments));
                (self.tick, self.taille) = (Some(tick), b.len());
            }
            autre => self.recus.push(autre),
        }
        true
    }
}
