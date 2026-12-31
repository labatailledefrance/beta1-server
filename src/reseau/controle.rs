//! Vue contrôle et bandeau, par client (C-02, D-04).
//!
//! Toutes les 5 s, la simulation publie l'état de toutes les communes et les totaux
//! ([`crate::controle`]). Le thread de chaque client compare à ce que son client croit et
//! n'envoie que les communes qui ont changé, les plus proches de la vue d'abord, au plus
//! [`PAR_MESSAGE`] par message et un message par [`INTERVALLE`] : à la connexion, la
//! France entière arrive en une demi-minute environ, la commune où l'on regarde d'abord.

use std::collections::BTreeMap;

use beta1_common::geo::Pos;
use beta1_common::protocol::{Bilan, EtatCommune, MAX_COMMUNES_CONTROLE, ServerMessage};

use crate::controle::EtatControle;

/// Communes au plus par message (environ 10 ko).
pub const PAR_MESSAGE: usize = 1500;
/// Ticks au moins entre deux messages à un même client : 1 s.
pub const INTERVALLE: u64 = crate::app::secondes(1);

const _: () = assert!(PAR_MESSAGE <= MAX_COMMUNES_CONTROLE);

/// Ce que croit un client.
#[derive(Debug, Default)]
pub struct SuiviControle {
    /// Code → état cru.
    cru: BTreeMap<u32, EtatCommune>,
    /// Totaux crus.
    bilan: Option<Bilan>,
    /// Tick du dernier envoi.
    dernier: Option<u64>,
    /// Tick du dernier état qu'il croit tout entier : rien à y chercher jusqu'au suivant.
    a_jour: Option<u64>,
}

impl SuiviControle {
    /// Message à envoyer à ce client au tick `tick`, sa vue en `centre` ; `None` : rien de
    /// neuf, ou trop tôt depuis le dernier.
    pub fn maj(&mut self, etat: &EtatControle, centre: Pos, tick: u64) -> Option<ServerMessage> {
        if self.a_jour == Some(etat.tick) || self.dernier.is_some_and(|d| tick < d + INTERVALLE) {
            return None;
        }
        let mut candidats: Vec<(f32, usize)> = etat
            .communes
            .iter()
            .enumerate()
            .filter(|(_, (e, _))| self.cru.get(&e.code) != Some(e))
            .map(|(k, (_, ancre))| (ancre.distance(centre), k))
            .collect();
        if candidats.len() <= PAR_MESSAGE {
            self.a_jour = Some(etat.tick);
        }
        if candidats.is_empty() && self.bilan == Some(etat.bilan) {
            return None;
        }
        candidats.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        candidats.truncate(PAR_MESSAGE);
        let mut pris: Vec<usize> = candidats.into_iter().map(|(_, k)| k).collect();
        pris.sort_unstable();
        let communes: Vec<EtatCommune> = pris.into_iter().map(|k| etat.communes[k].0).collect();
        for e in &communes {
            self.cru.insert(e.code, *e);
        }
        self.bilan = Some(etat.bilan);
        self.dernier = Some(tick);
        Some(ServerMessage::Controle { tick: etat.tick, bilan: etat.bilan, communes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;
    use beta1_common::protocol::Hygiene;

    fn etat(n: u32, zombies: u32, tick: u64) -> EtatControle {
        let communes = (0..n)
            .map(|k| {
                let e = EtatCommune {
                    code: 29_000 + k,
                    zombies,
                    corps: 0,
                    mairie: false,
                    incinerateur: false,
                    colons: 0,
                    malades: 0,
                    travaillent: 0,
                    hygiene: Hygiene::default(),
                };
                (e, Pos { tile: TileId { ix: 100 + k as i32, iy: 6800 }, local: [0.0, 0.0] })
            })
            .collect();
        EtatControle { tick, bilan: Bilan { restants: u64::from(n * zombies), ..Bilan::default() }, communes }
    }

    fn codes(m: &ServerMessage) -> Vec<u32> {
        match m {
            ServerMessage::Controle { communes, .. } => communes.iter().map(|c| c.code).collect(),
            _ => panic!("{m:?}"),
        }
    }

    #[test]
    fn les_plus_proches_d_abord_puis_les_differences() {
        let mut s = SuiviControle::default();
        let e = etat(4000, 10, 100);
        // Vue sur la commune de rang 3000 : les 1 500 plus proches, codes croissants.
        let centre = Pos { tile: TileId { ix: 3100, iy: 6800 }, local: [0.0, 0.0] };
        let m = s.maj(&e, centre, 100).unwrap();
        let c = codes(&m);
        assert_eq!(c.len(), PAR_MESSAGE);
        assert!(c.contains(&32_000) && c.windows(2).all(|w| w[0] < w[1]));
        // Trop tôt : rien ; une seconde après, la suite.
        assert!(s.maj(&e, centre, 110).is_none());
        assert_eq!(codes(&s.maj(&e, centre, 120).unwrap()).len(), PAR_MESSAGE);
        assert_eq!(codes(&s.maj(&e, centre, 140).unwrap()).len(), 1000);
        // Tout est cru : plus rien, jusqu'à ce qu'une commune change.
        assert!(s.maj(&e, centre, 160).is_none());
        let mut e2 = EtatControle { tick: 180, ..e.clone() };
        e2.communes[7].0.zombies = 0;
        e2.bilan.elimines = 10;
        assert_eq!(codes(&s.maj(&e2, centre, 180).unwrap()), vec![29_007]);
        assert!(s.maj(&e2, centre, 200).is_none(), "le même état : il le croit déjà tout entier");
        // Les totaux seuls ont changé : un message sans commune.
        let mut e3 = EtatControle { tick: 280, ..e2.clone() };
        e3.bilan.elimines = 11;
        assert!(codes(&s.maj(&e3, centre, 280).unwrap()).is_empty());
    }
}
