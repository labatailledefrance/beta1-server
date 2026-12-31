//! Vue contrôle et bandeau, par client (C-02, D-04).
//!
//! Toutes les 5 s, la simulation publie l'état de toutes les communes et les totaux
//! ([`crate::controle`]), et dit depuis quand chacune est ainsi ([`ControlePublie`]). Le thread de chaque client
//! n'envoie que les communes qui ont changé depuis ce que son client croit, les plus proches de la vue d'abord, au plus
//! [`PAR_MESSAGE`] par message et un message par [`INTERVALLE`] : à la connexion, la
//! France entière arrive en une demi-minute environ, la commune où l'on regarde d'abord.

use std::sync::Arc;

use beta1_common::geo::Pos;
use beta1_common::protocol::{Bilan, EtatCommune, MAX_COMMUNES_CONTROLE, ServerMessage};

use crate::controle::EtatControle;

/// Communes au plus par message (environ 10 ko).
pub const PAR_MESSAGE: usize = 1500;
/// Ticks au moins entre deux messages à un même client : 1 s.
pub const INTERVALLE: u64 = crate::app::secondes(1);

const _: () = assert!(PAR_MESSAGE <= MAX_COMMUNES_CONTROLE);

/// L'état publié, et depuis quand chaque commune y est ainsi : la comparaison d'un état au suivant se fait une fois pour
/// tous, au lieu de trente-cinq mille communes gardées et comparées par chaque joueur.
#[derive(Debug)]
pub struct ControlePublie {
    /// L'état.
    pub etat: Arc<EtatControle>,
    /// Tick de l'état où chaque commune a pris sa valeur, dans leur ordre.
    changees: Vec<u64>,
}

impl ControlePublie {
    /// `etat`, publié après `avant`.
    pub fn suivant(avant: Option<&ControlePublie>, etat: Arc<EtatControle>) -> ControlePublie {
        let avant = avant.filter(|a| a.changees.len() == etat.communes.len());
        let changees = match avant {
            None => vec![etat.tick; etat.communes.len()],
            Some(a) => {
                let paires = a.etat.communes.iter().zip(&etat.communes).zip(&a.changees);
                paires.map(|((x, y), &t)| if x.0 == y.0 { t } else { etat.tick }).collect()
            }
        };
        ControlePublie { etat, changees }
    }
}

/// Ce que croit un client.
#[derive(Debug, Default)]
pub struct SuiviControle {
    /// Tick de l'état qu'il croit tout entier ; aucun tant que la France entière n'est pas arrivée.
    complet: Option<u64>,
    /// Tick de l'état d'où viennent les communes envoyées depuis, par rang, 0 pour les autres ; vide quand il croit tout.
    /// La France entière est parcourue à chaque message : à mille arrivées à la fois, une recherche par commune pèserait.
    depuis: Vec<u64>,
    /// Totaux crus.
    bilan: Option<Bilan>,
    /// Tick du dernier envoi.
    dernier: Option<u64>,
}

impl SuiviControle {
    /// Message à envoyer à ce client au tick `tick`, sa vue en `centre` ; `None` : rien de
    /// neuf, ou trop tôt depuis le dernier.
    pub fn maj(&mut self, publie: &ControlePublie, centre: Pos, tick: u64) -> Option<ServerMessage> {
        let etat = &*publie.etat;
        if self.complet == Some(etat.tick) || self.dernier.is_some_and(|d| tick < d + INTERVALLE) {
            return None;
        }
        // Ce qu'il en croit date d'avant son dernier changement.
        let croit = |k: usize| self.depuis.get(k).copied().filter(|t| *t > 0).or(self.complet);
        let mut candidats: Vec<(f32, usize)> = publie
            .changees
            .iter()
            .enumerate()
            .filter(|&(k, t)| croit(k).is_none_or(|cru| cru < *t))
            .map(|(k, _)| (etat.communes[k].1.distance(centre), k))
            .collect();
        if candidats.len() > PAR_MESSAGE {
            candidats.select_nth_unstable_by(PAR_MESSAGE, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            candidats.truncate(PAR_MESSAGE);
            self.depuis.resize(etat.communes.len(), 0);
            candidats.iter().for_each(|&(_, k)| self.depuis[k] = etat.tick);
        } else {
            self.complet = Some(etat.tick);
            self.depuis = Vec::new();
        }
        if candidats.is_empty() && self.bilan == Some(etat.bilan) {
            return None;
        }
        let mut pris: Vec<usize> = candidats.into_iter().map(|(_, k)| k).collect();
        pris.sort_unstable();
        let communes: Vec<EtatCommune> = pris.into_iter().map(|k| etat.communes[k].0).collect();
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

    /// Publie `etat` après `avant`.
    fn publier(avant: Option<&ControlePublie>, etat: &EtatControle) -> ControlePublie {
        ControlePublie::suivant(avant, Arc::new(etat.clone()))
    }

    #[test]
    fn les_plus_proches_d_abord_puis_les_differences() {
        let mut s = SuiviControle::default();
        let e = etat(4000, 10, 100);
        let p = publier(None, &e);
        // Vue sur la commune de rang 3000 : les 1 500 plus proches, codes croissants.
        let centre = Pos { tile: TileId { ix: 3100, iy: 6800 }, local: [0.0, 0.0] };
        let m = s.maj(&p, centre, 100).unwrap();
        let c = codes(&m);
        assert_eq!(c.len(), PAR_MESSAGE);
        assert!(c.contains(&32_000) && c.windows(2).all(|w| w[0] < w[1]));
        // Trop tôt : rien ; une seconde après, la suite.
        assert!(s.maj(&p, centre, 110).is_none());
        assert_eq!(codes(&s.maj(&p, centre, 120).unwrap()).len(), PAR_MESSAGE);
        assert_eq!(codes(&s.maj(&p, centre, 140).unwrap()).len(), 1000);
        // Tout est cru : plus rien, jusqu'à ce qu'une commune change.
        assert!(s.maj(&p, centre, 160).is_none());
        let mut e2 = EtatControle { tick: 180, ..e.clone() };
        e2.communes[7].0.zombies = 0;
        e2.bilan.elimines = 10;
        let p2 = publier(Some(&p), &e2);
        assert_eq!(codes(&s.maj(&p2, centre, 180).unwrap()), vec![29_007]);
        assert!(s.maj(&p2, centre, 200).is_none(), "le même état : il le croit déjà tout entier");
        // Les totaux seuls ont changé : un message sans commune.
        let mut e3 = EtatControle { tick: 280, ..e2.clone() };
        e3.bilan.elimines = 11;
        assert!(codes(&s.maj(&publier(Some(&p2), &e3), centre, 280).unwrap()).is_empty());
    }

    /// Une commune qui change pendant que la France arrive : renvoyée si elle était partie, une seule fois sinon.
    #[test]
    fn un_changement_pendant_l_arrivee_n_est_pas_perdu() {
        let mut s = SuiviControle::default();
        let e = etat(2000, 10, 100);
        let p = publier(None, &e);
        let centre = e.communes[0].1;
        let premier = codes(&s.maj(&p, centre, 100).unwrap());
        assert!(premier.contains(&29_000) && !premier.contains(&30_999));
        let mut e2 = EtatControle { tick: 200, ..e.clone() };
        for k in [0, 1999] {
            e2.communes[k].0.zombies = 3;
        }
        let p2 = publier(Some(&p), &e2);
        let suite = codes(&s.maj(&p2, centre, 200).unwrap());
        assert_eq!(suite.len(), 501, "les 500 qui manquaient et celle qui a changé");
        assert!(suite.contains(&29_000) && suite.contains(&30_999));
        assert!(s.maj(&p2, centre, 220).is_none());
    }
}
