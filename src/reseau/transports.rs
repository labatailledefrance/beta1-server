//! Transports du monde ([`crate::transports`]) pour un client qui les regarde
//! ([`ClientMessage::VoirTransports`](beta1_common::protocol::ClientMessage::VoirTransports)) : tant qu'il les regarde,
//! le dernier relevé, quand il a changé.

use beta1_common::protocol::ServerMessage;

use super::Instantane;

/// Ce qu'un client en regarde, et ce qu'on lui en a dit.
#[derive(Debug, Default)]
pub struct SuiviTransports {
    /// Il les regarde.
    voir: bool,
    /// Version du dernier relevé envoyé.
    envoyee: Option<u64>,
}

impl SuiviTransports {
    /// Il les regarde, ou plus.
    pub fn voir(&mut self, oui: bool) {
        if self.voir != oui {
            *self = SuiviTransports { voir: oui, envoyee: None };
        }
    }

    /// Le relevé, s'il a changé depuis le dernier envoi.
    pub fn maj(&mut self, inst: &Instantane) -> Option<ServerMessage> {
        let (version, transports) = &*inst.transports;
        if !self.voir || self.envoyee == Some(*version) {
            return None;
        }
        self.envoyee = Some(*version);
        Some(ServerMessage::Transports { tick: inst.tick, transports: transports.clone() })
    }
}
