//! Routes HTTP du port du jeu, à côté du WebSocket : `GET /etat` et `GET /catalogue`, lues par
//! le menu du client sans rejoindre la partie ; le site y prend son tableau public (H-08).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use super::{ATTENTE_REQUETE, Shared, instruments};
use crate::controle::EtatControle;

/// Format de la réponse de `GET /etat`.
pub const FORMAT_ETAT: u32 = 2;
/// Octets lus au plus d'une requête HTTP (ligne et en-têtes), qu'on jette.
const MAX_REQUETE_ETAT: usize = 8 * 1024;

/// Routes HTTP du port du jeu, à côté du WebSocket : lues par le menu du client sans
/// rejoindre la partie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Route {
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
pub(super) fn route(stream: &TcpStream) -> std::io::Result<Option<Route>> {
    const ROUTES: [(&[u8], Route); 2] = [(b"GET /etat", Route::Etat), (b"GET /catalogue", Route::Catalogue)];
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
pub(super) fn repondre(mut stream: TcpStream, route: Route, shared: &Shared) -> std::io::Result<()> {
    let (mut lu, mut buf) = (Vec::new(), [0u8; 1024]);
    while !lu.windows(4).any(|w| w == b"\r\n\r\n") && lu.len() < MAX_REQUETE_ETAT {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        lu.extend_from_slice(&buf[..n]);
    }
    let nom = match route {
        Route::Etat => "etat",
        Route::Catalogue => "catalogue",
    };
    instruments().http.add(1, &[opentelemetry::KeyValue::new("route", nom)]);
    // Le site lit l'état depuis son propre domaine : tout y est public.
    let (corps, type_, ouverte) = match route {
        Route::Etat => (shared.etat_json().into_bytes(), "application/json", "Access-Control-Allow-Origin: *\r\n"),
        Route::Catalogue => (shared.catalogue_http(), "application/octet-stream", ""),
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {type_}\r\nCache-Control: no-store\r\n{ouverte}\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        corps.len()
    )?;
    stream.write_all(&corps)?;
    stream.flush()
}

impl Shared {
    /// Réponse de `GET /etat` (H-01) : un JSON au format stable d'une version à l'autre, que
    /// le menu du client lit sans rejoindre la partie. `empreinte` : les 8 premiers octets du
    /// fingerprint du protocole, en hexadécimal ; `joueurs_max` : les places (absent : sans
    /// limite) ; `cadence` : celle du temps, en pour cent (A-02) ; `tiles_actives` : la charge
    /// du monde ; `partie` : où en est la guerre, pour le tableau public du site (H-08 ; absente
    /// sans données de communes). `format` ne change qu'avec le sens de ses champs ; un champ
    /// ajouté le garde.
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
            "partie": self.controle().map(|c| self.partie(&c.etat)),
        })
        .to_string()
    }
    /// Où en est la guerre : depuis quand (ms UTC du tick 0), les zombies, les communes de métropole.
    fn partie(&self, c: &EtatControle) -> serde_json::Value {
        let (reprises, communes) = c.reprises();
        serde_json::json!({
            "debut": self.heure_depart.load(Ordering::Relaxed),
            "zombies": { "elimines": c.bilan.elimines, "incineres": c.bilan.incineres, "restants": c.bilan.restants },
            "communes": { "reprises": reprises, "total": communes },
        })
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
}
