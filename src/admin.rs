//! Panneau d'administration : une page web servie par le serveur lui-même, sur un second port qui n'écoute que la machine
//! où il tourne ([`Ecoute`]). On l'atteint par `kubectl port-forward`, et par rien d'autre.
//!
//! On y voit la partie et ses joueurs, on y exclut un joueur, on y change les stocks d'un dépôt, on y restaure un état de
//! toutes les unités, on y libère un régiment et on y parle à tous. Ce qui touche la partie, un stock ou un état, y entre
//! comme l'ordre d'un joueur : une file lue au début du tick, puis un message que fait le domaine concerné
//! ([`AjustementStock`], [`Restauration`]). Le reste ne regarde que le réseau
//! ([`crate::reseau::administration`]).
//!
//! - `http` : une requête par connexion, bornée ;
//! - `routes` : ce que répond chaque chemin, et ce qui prouve qu'une demande vient de la page ;
//! - `joueurs` : l'état, les joueurs, les régiments sous contrôle exclusif, les annonces ;
//! - `depots` : les dépôts et leurs stocks ;
//! - `unites` : les états qu'on restaure ;
//! - `noms` : les noms français des ressources, des régiments et des lieux.

mod depots;
mod http;
mod joueurs;
mod noms;
mod routes;
mod unites;

use std::net::{SocketAddr, TcpListener};
use std::str::FromStr;
use std::sync::Arc;

use bevy::prelude::*;
use crossbeam_channel::{Receiver, Sender, bounded};

use crate::app::Phase;
use crate::catalogue::Catalogue;
use crate::lieux::Lieux;
use crate::logistique::AjustementStock;
use crate::reseau::Shared;
use crate::sante::Restauration;
use noms::Noms;

pub use routes::ENTETE_JETON;

/// Ajustements, et restaurations, en attente du prochain tick au plus.
const FILE: usize = 64;

/// Où le panneau écoute (`--admin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ecoute {
    /// Pas de panneau.
    Eteinte,
    /// À cette adresse, de bouclage.
    Sur(SocketAddr),
}

impl FromStr for Ecoute {
    type Err = String;

    fn from_str(s: &str) -> Result<Ecoute, String> {
        if s == "off" {
            return Ok(Ecoute::Eteinte);
        }
        let adresse: SocketAddr = s.parse().map_err(|_| "attendu : une adresse et son port, ou « off »".to_owned())?;
        if !adresse.ip().is_loopback() {
            return Err("le panneau n'écoute que sur 127.0.0.1 ou [::1]".into());
        }
        Ok(Ecoute::Sur(adresse))
    }
}

/// Ce que le panneau voit et fait, partagé par ses connexions.
struct Administration {
    shared: Arc<Shared>,
    noms: Noms,
    /// Ajustements demandés, jusqu'au tick suivant.
    ajustements: Sender<AjustementStock>,
    /// Restaurations demandées, de même.
    restaurations: Sender<Restauration>,
}

/// Le panneau, du côté de la simulation.
#[derive(Resource)]
struct Panneau {
    admin: Arc<Administration>,
    ajustements: Receiver<AjustementStock>,
    restaurations: Receiver<Restauration>,
}

/// Plugin du panneau : après ceux de la partie, dont il lit le catalogue et les lieux. Il n'ouvre pas le port
/// ([`ouvrir`]).
pub struct AdminPlugin(pub Arc<Shared>);

impl Plugin for AdminPlugin {
    fn build(&self, app: &mut App) {
        let (envoi, ajustements) = bounded(FILE);
        let (envoi_restaurations, restaurations) = bounded(FILE);
        let noms = Noms::new(app.world().resource::<Catalogue>(), app.world().resource::<Lieux>());
        let admin = Arc::new(Administration {
            shared: self.0.clone(),
            noms,
            ajustements: envoi,
            restaurations: envoi_restaurations,
        });
        app.insert_resource(Panneau { admin, ajustements, restaurations })
            .add_systems(FixedUpdate, recevoir.in_set(Phase::Entrees));
    }
}

/// Ce qui est demandé depuis le tick précédent.
fn recevoir(
    panneau: Res<Panneau>,
    mut ajustements: MessageWriter<AjustementStock>,
    mut restaurations: MessageWriter<Restauration>,
) {
    // Au plus une file : une demande qui arrive pendant la lecture attend le tick suivant.
    ajustements.write_batch(panneau.ajustements.try_iter().take(FILE));
    restaurations.write_batch(panneau.restaurations.try_iter().take(FILE));
}

/// Ouvre le port du panneau de cette partie. La partie se joue aussi sans lui : un port déjà pris se dit au journal.
pub fn ouvrir(ecoute: Ecoute, app: &App) {
    let Ecoute::Sur(adresse) = ecoute else {
        info!("panneau d'administration éteint");
        return;
    };
    match TcpListener::bind(adresse) {
        Ok(l) => {
            if ecouter(l, app) {
                info!("panneau d'administration : http://{adresse}");
            }
        }
        Err(e) => warn!("pas de panneau d'administration sur {adresse} : {e}"),
    }
}

/// Sert le panneau de cette partie sur `ecoute` ; `false`, dit au journal : la partie n'en a pas, ou le système ne donne pas
/// de quoi tirer un jeton.
pub fn ecouter(ecoute: TcpListener, app: &App) -> bool {
    let poste = app.world().get_resource::<Panneau>().and_then(|p| routes::Poste::new(p.admin.clone()));
    let Some(poste) = poste else {
        warn!("pas de panneau d'administration : aucun jeton tiré");
        return false;
    };
    http::servir(ecoute, move |r| poste.repondre(r));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_panneau_n_ecoute_que_la_machine() {
        assert_eq!("off".parse::<Ecoute>(), Ok(Ecoute::Eteinte));
        for a in ["127.0.0.1:7426", "127.0.0.9:1", "[::1]:7426"] {
            assert_eq!(a.parse::<Ecoute>(), Ok(Ecoute::Sur(a.parse().unwrap())), "{a}");
        }
        for a in
            ["0.0.0.0:7426", "[::]:7426", "192.0.2.1:7426", "[::ffff:127.0.0.1]:7426", "localhost:7426", "7426", ""]
        {
            assert!(a.parse::<Ecoute>().is_err(), "{a}");
        }
    }
}
