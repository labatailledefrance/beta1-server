//! Un joueur : un vrai client, au bout d'un vrai socket, qui tient à jour ce que le serveur lui montre.

use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::prelude::App;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use beta1_common::geo::Pos;
use beta1_common::protocol::{AeronefVue, ClientMessage, FINGERPRINT, NavireVue, ServerMessage, TrainVue, UniteVue};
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
    let (mut ws, _) = tungstenite::connect(url).unwrap();
    if let MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_read_timeout(Some(ATTENTE)).unwrap();
    }
    for m in [ClientMessage::Hello { fingerprint: FINGERPRINT }, ClientMessage::vue(centre, 500.0)] {
        ws.send(Message::Binary(m.encode().into())).unwrap();
    }
    let (unites, aeronefs, navires, trains) = Default::default();
    let mut j = Joueur { ws, tick: None, unites, aeronefs, navires, trains, taille: 0 };
    j.etat(&mut a);
    (a, j)
}

impl Joueur {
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
    fn lire(&mut self) -> bool {
        let Ok(m) = self.ws.read() else { return false };
        let Message::Binary(b) = m else { return true };
        if let ServerMessage::Unites { tick, unites, aeronefs, navires, trains, .. } =
            ServerMessage::decode(&b).unwrap()
        {
            unites.recevoir(&mut self.unites);
            aeronefs.recevoir(&mut self.aeronefs);
            navires.recevoir(&mut self.navires);
            trains.recevoir(&mut self.trains);
            (self.tick, self.taille) = (Some(tick), b.len());
        }
        true
    }
}
