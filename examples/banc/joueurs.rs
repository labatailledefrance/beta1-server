//! Joueurs du banc : de vrais WebSockets, sur cette machine, qui regardent le combat et comptent ce qu'ils reçoivent
//! (H-05). Ils n'ordonnent rien : la partie reste la même.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use beta1_common::geo::Pos;
use beta1_common::messages::{self, SERVEUR};
use beta1_common::protocol::{ClientMessage, FINGERPRINT};
use beta1_server::meteo::Horloge;
use beta1_server::reseau::{self, Shared};
use tungstenite::{Message, connect};

use crate::Resultat;

/// Ce qu'ils regardent, à tour de rôle : tile et point (m) de la compagnie qui part, de son but, du centre sous les
/// obus, de la lisière.
const VUES: [(i32, i32, f32, f32); 4] =
    [(147, 6840, 0.0, 0.0), (146, 6837, 100.0, 300.0), (147, 6836, 0.0, -300.0), (148, 6839, 0.0, 300.0)];
/// Rayon de leur vue (m).
const RAYON: f32 = 800.0;
/// Ils sont tous connectés dans ce délai.
const ATTENTE: Duration = Duration::from_secs(30);

/// Octets reçus d'un joueur, par type de message.
type Recus = [AtomicU64; SERVEUR.len()];

/// Les joueurs connectés.
pub struct Joueurs {
    recus: Vec<Arc<Recus>>,
    fils: Vec<JoinHandle<()>>,
    depuis: Instant,
}

impl Joueurs {
    /// Ouvre le serveur sur un port libre de cette machine, et y connecte `n` joueurs.
    pub fn connecter(shared: &Arc<Shared>, n: usize) -> Resultat<Joueurs> {
        let ecoute = TcpListener::bind("127.0.0.1:0")?;
        let adresse = ecoute.local_addr()?;
        shared.fixer_horloge(Horloge::default());
        reseau::listen(ecoute, shared.clone());
        let recus: Vec<Arc<Recus>> = (0..n).map(|_| Arc::new(std::array::from_fn(|_| AtomicU64::default()))).collect();
        let fils = recus.iter().zip(VUES.into_iter().cycle()).map(|(r, vue)| {
            let r = r.clone();
            thread::spawn(move || {
                if let Err(e) = jouer(adresse, vue, &r) {
                    eprintln!("joueur parti : {e}");
                }
            })
        });
        let fils = fils.collect();
        let debut = Instant::now();
        while shared.client_count() < n {
            if debut.elapsed() > ATTENTE {
                return Err(format!("{} joueurs connectés sur {n}", shared.client_count()).into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(Joueurs { recus, fils, depuis: Instant::now() })
    }

    /// Le compte repart d'ici : le début (catalogue, première vue du monde) ne compte pas.
    pub fn remettre_a_zero(&mut self) {
        for r in self.recus.iter().flat_map(|r| r.iter()) {
            r.store(0, Ordering::Relaxed);
        }
        self.depuis = Instant::now();
    }

    /// Ce que chacun a reçu (ko/s) : moyenne et maximum. Un joueur parti en route fausserait le compte : une erreur.
    pub fn debits(&self) -> Resultat<(f64, f64)> {
        if self.fils.iter().any(JoinHandle::is_finished) {
            return Err("un joueur est parti en route".into());
        }
        let duree = self.depuis.elapsed().as_secs_f64();
        let total = |r: &Arc<Recus>| r.iter().map(|x| x.load(Ordering::Relaxed)).sum::<u64>() as f64;
        let debits: Vec<f64> = self.recus.iter().map(|r| total(r) / 1000.0 / duree).collect();
        Ok((debits.iter().sum::<f64>() / debits.len().max(1) as f64, debits.iter().copied().fold(0.0, f64::max)))
    }

    /// Ce que coûtent les `n` types de message les plus lourds (ko/s par joueur), le plus lourd d'abord.
    pub fn par_message(&self, n: usize) -> Vec<(&'static str, f64)> {
        let duree = self.depuis.elapsed().as_secs_f64() * self.recus.len().max(1) as f64;
        let octets = |k: usize| self.recus.iter().map(|r| r[k].load(Ordering::Relaxed)).sum::<u64>() as f64;
        let mut types: Vec<_> =
            SERVEUR.into_iter().enumerate().map(|(k, nom)| (nom, octets(k) / 1000.0 / duree)).collect();
        types.sort_by(|a, b| b.1.total_cmp(&a.1));
        types.truncate(n);
        types
    }
}

/// Un joueur : il se présente, dit ce qu'il regarde, puis lit tout ce qui vient.
fn jouer(adresse: SocketAddr, (ix, iy, x, y): (i32, i32, f32, f32), recus: &Recus) -> Resultat<()> {
    let (mut ws, _) = connect(format!("ws://{adresse}"))?;
    ws.send(Message::Binary(ClientMessage::Hello { fingerprint: FINGERPRINT }.encode().into()))?;
    let vue = ClientMessage::Vue { centre: Pos::new(ix, iy, x, y), rayon: RAYON };
    ws.send(Message::Binary(vue.encode().into()))?;
    loop {
        let m = ws.read()?.into_data();
        recus[messages::rang(&m, &SERVEUR)].fetch_add(m.len() as u64, Ordering::Relaxed);
    }
}
