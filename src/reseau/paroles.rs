//! Ce que les joueurs se disent (H-03) : la discussion et les signaux de la carte, tels que le protocole les décrit
//! ([`Parole`]).
//!
//! Une parole va du thread de qui la dit à ceux de tous les autres sans passer par la simulation : ni le hash d'état, ni un
//! instantané, ni l'enregistrement d'une partie n'en savent rien, et un redémarrage les oublie. Chaque thread vient
//! chercher, à chaque état, celles que son joueur n'a pas encore : mille files n'ont pas à les recevoir, et un lien lent
//! n'en perd aucune, tant qu'elles sont parmi les dernières.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use beta1_common::geo::{Pos, TERRITOIRES};
use beta1_common::protocol::{MAX_PAROLES, Parole, ServerMessage};

/// Paroles par seconde et par connexion, et rafale : une conversation passe, pas un déluge.
pub(super) const PAR_SECONDE: f32 = 0.5;
pub(super) const RAFALE: f32 = 6.0;

/// Lignes de tiles des territoires (km vers le nord, dans leur projection).
const NORDS: std::ops::Range<i32> = 0..10_000;

/// Les dernières paroles, [`MAX_PAROLES`] au plus.
#[derive(Debug, Default)]
pub(super) struct Paroles {
    dernieres: Mutex<VecDeque<Parole>>,
    /// Numéro de la prochaine : il dit sans verrou s'il y a du nouveau.
    prochaine: AtomicU32,
}

impl Paroles {
    /// Un joueur, son pseudo et sa couleur, parle à tous, au tick `tick`. Un lieu hors des territoires ne se montre pas : il viendrait d'un message
    /// forgé.
    pub fn dire(&self, tick: u64, (auteur, couleur): (String, u16), texte: String, lieu: Option<Pos>) {
        let lieu =
            lieu.filter(|p| usize::from(p.tile.zone()) < TERRITOIRES && p.tile.ix >= 0 && NORDS.contains(&p.tile.iy));
        if texte.is_empty() && lieu.is_none() {
            return;
        }
        let mut dernieres = self.dernieres.lock().unwrap_or_else(PoisonError::into_inner);
        let numero = self.prochaine.load(Ordering::Relaxed);
        if dernieres.len() == MAX_PAROLES {
            dernieres.pop_front();
        }
        dernieres.push_back(Parole { numero, tick, auteur, couleur, texte, lieu });
        self.prochaine.store(numero.wrapping_add(1), Ordering::Release);
    }

    /// Celles qu'un joueur n'a pas encore : il attend la numéro `attendue`, et attendra la suivante.
    pub fn nouvelles(&self, attendue: &mut u32) -> Option<ServerMessage> {
        if self.prochaine.load(Ordering::Acquire) == *attendue {
            return None;
        }
        let dernieres = self.dernieres.lock().unwrap_or_else(PoisonError::into_inner);
        let paroles: Vec<Parole> = dernieres.iter().filter(|p| p.numero >= *attendue).cloned().collect();
        *attendue = self.prochaine.load(Ordering::Relaxed);
        (!paroles.is_empty()).then_some(ServerMessage::Paroles { paroles })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    const BREST: Pos = Pos { tile: TileId { ix: 146, iy: 6839 }, local: [0.0; 2] };

    fn dire(p: &Paroles, texte: &str, lieu: Option<Pos>) {
        p.dire(7, ("Marin".into(), 1), texte.into(), lieu);
    }

    fn textes(p: &Paroles, attendue: &mut u32) -> Vec<String> {
        match p.nouvelles(attendue) {
            Some(ServerMessage::Paroles { paroles }) => paroles.into_iter().map(|p| p.texte).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn chacun_les_recoit_une_fois_dans_l_ordre() {
        let (p, mut a, mut b) = (Paroles::default(), 0, 0);
        assert_eq!(p.nouvelles(&mut a), None, "personne n'a rien dit");
        dire(&p, "un", None);
        assert_eq!(textes(&p, &mut a), ["un"]);
        dire(&p, "deux", None);
        assert_eq!((textes(&p, &mut a), textes(&p, &mut b)), (vec!["deux".into()], vec!["un".into(), "deux".into()]));
        assert_eq!((p.nouvelles(&mut a), p.nouvelles(&mut b)), (None, None));
    }

    #[test]
    fn qui_arrive_n_a_que_les_dernieres() {
        let (p, mut a) = (Paroles::default(), 0);
        (0..MAX_PAROLES + 5).for_each(|k| dire(&p, &k.to_string(), None));
        let lues = textes(&p, &mut a);
        assert_eq!((lues.len(), lues[0].as_str()), (MAX_PAROLES, "5"));
    }

    #[test]
    fn un_lieu_forge_ne_se_montre_pas() {
        let (p, mut a) = (Paroles::default(), 0);
        let ailleurs =
            [(-1, 6839), (i32::MAX, 6839), (146, i32::MIN)].map(|(ix, iy)| Pos { tile: TileId { ix, iy }, ..BREST });
        dire(&p, "", Some(BREST));
        for lieu in ailleurs {
            dire(&p, "", Some(lieu));
            dire(&p, "ici", Some(lieu));
        }
        let Some(ServerMessage::Paroles { paroles }) = p.nouvelles(&mut a) else { panic!("rien") };
        let lues: Vec<_> = paroles.iter().map(|p| (p.texte.as_str(), p.lieu)).collect();
        assert_eq!(lues, [("", Some(BREST)), ("ici", None), ("ici", None), ("ici", None)]);
    }
}
