//! Population de toutes les tiles, par client (P-26 « comptes »).
//!
//! Le client calcule lui-même la population de départ de chaque tile, depuis
//! l'index national et le `Depart` du `Welcome`. Toutes les 2 s, la simulation
//! publie les tiles dont le niveau ([`niveau`]) n'est plus celui du départ
//! ([`Ecarts`]) ; le thread de chaque client compare à ce que son client croit
//! et n'envoie que les différences, les plus proches de la vue d'abord, dans
//! le budget du message ([`super::budgets`]). Une tile revenue au départ est renvoyée une fois, avec
//! son niveau de départ, puis oubliée.

use std::collections::BTreeMap;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::ServerMessage;

/// Tiles dont le niveau n'est plus celui du départ : tile → (niveau, niveau de départ).
pub type Ecarts = BTreeMap<TileId, (u8, u8)>;

/// Octets au plus d'une entrée de [`ServerMessage::Comptes`] : écart de colonne
/// (5), ligne (5), niveau (1).
const ENTREE_MAX: usize = 11;
/// En-tête : type, tick, nombre d'entrées (3 octets suffisent sous le budget).
const ENTETE: usize = 1 + 8 + 3;

/// Ce que croit un client, pour les tiles qui ne sont plus au départ.
#[derive(Debug, Default)]
pub struct SuiviComptes {
    /// Tile → (niveau cru, niveau de départ).
    cru: BTreeMap<TileId, (u8, u8)>,
}

impl SuiviComptes {
    /// Niveaux à envoyer pour que le client voie `ecarts` ; `None` si rien n'a changé.
    pub fn maj(&mut self, tick: u64, ecarts: &Ecarts, centre: Pos) -> Option<ServerMessage> {
        // (distance, tile, niveau à envoyer, niveau de départ)
        let mut candidats: Vec<(f32, TileId, u8, u8)> = Vec::new();
        let loin = |t: TileId| centre.distance(Pos { tile: t, local: [0.0, 0.0] });
        // Des milliers de tiles de part et d'autre, rangées pareil : on les suit ensemble au lieu d'y chercher chacune.
        let mut crues = self.cru.iter().peekable();
        for (&t, &(v, d)) in ecarts {
            // Revenues au départ : le client croit encore à l'écart.
            while let Some((&x, &(_, d))) = crues.next_if(|c| *c.0 < t) {
                candidats.push((loin(x), x, d, d));
            }
            let cru = crues.next_if(|c| *c.0 == t).map_or(d, |c| c.1.0);
            if cru != v {
                candidats.push((loin(t), t, v, d));
            }
        }
        candidats.extend(crues.map(|(&t, &(_, d))| (loin(t), t, d, d)));
        if candidats.is_empty() {
            return None;
        }
        candidats.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let pris = candidats.len().min(super::budgets::budgets().comptes.saturating_sub(ENTETE) / ENTREE_MAX).max(1);
        let mut tiles: Vec<(TileId, u8)> = Vec::with_capacity(pris);
        for &(_, t, v, d) in &candidats[..pris] {
            if v == d {
                self.cru.remove(&t);
            } else {
                self.cru.insert(t, (v, d));
            }
            tiles.push((t, v));
        }
        tiles.sort_by_key(|e| e.0);
        Some(ServerMessage::Comptes { tick, tiles })
    }

    /// Tiles que le client croit hors du départ.
    pub fn len(&self) -> usize {
        self.cru.len()
    }

    /// Le client croit toutes les tiles au départ.
    pub fn is_empty(&self) -> bool {
        self.cru.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICI: Pos = Pos { tile: TileId { ix: 145, iy: 6838 }, local: [0.0, 0.0] };

    #[test]
    fn differences_seules_puis_retour() {
        let t = |ix, iy| TileId { ix, iy };
        let mut s = SuiviComptes::default();
        let mut e = Ecarts::new();
        assert_eq!(s.maj(1, &e, ICI), None);
        e.insert(t(145, 6838), (0, 90));
        e.insert(t(146, 6838), (95, 90));
        let Some(ServerMessage::Comptes { tiles, .. }) = s.maj(2, &e, ICI) else { panic!("comptes attendus") };
        assert_eq!(tiles, [(t(145, 6838), 0), (t(146, 6838), 95)]);
        assert_eq!(s.maj(3, &e, ICI), None, "rien de neuf");
        // Une tile revient au départ : renvoyée une fois, puis oubliée.
        e.remove(&t(146, 6838));
        let Some(ServerMessage::Comptes { tiles, .. }) = s.maj(4, &e, ICI) else { panic!("retour attendu") };
        assert_eq!(tiles, [(t(146, 6838), 90)]);
        assert_eq!(s.len(), 1);
        assert_eq!(s.maj(5, &e, ICI), None);
    }

    /// Avant, entre et après celles qui s'écartent encore, chaque tile revenue au départ part une fois, et elle seule.
    #[test]
    fn retours_meles_aux_ecarts() {
        let t = |ix| TileId { ix, iy: 6838 };
        let mut s = SuiviComptes::default();
        let toutes: Ecarts = (140..150).map(|ix| (t(ix), (1, 9))).collect();
        s.maj(1, &toutes, ICI);
        let restent: Ecarts = [(t(142), (1, 9)), (t(145), (2, 9)), (t(147), (1, 9)), (t(160), (3, 9))].into();
        let Some(ServerMessage::Comptes { tiles, .. }) = s.maj(2, &restent, ICI) else { panic!("comptes attendus") };
        let revenues = [140, 141, 143, 144, 146, 148, 149].map(|ix| (t(ix), 9));
        let mut attendues: Vec<(TileId, u8)> = revenues.into_iter().chain([(t(145), 2), (t(160), 3)]).collect();
        attendues.sort_unstable();
        assert_eq!(tiles, attendues);
        assert_eq!((s.len(), s.maj(3, &restent, ICI)), (4, None));
    }

    #[test]
    fn budget_tenu_les_plus_proches_d_abord() {
        let mut e = Ecarts::new();
        for ix in 0..2000 {
            e.insert(TileId { ix, iy: 6838 }, (1, 0));
        }
        let mut s = SuiviComptes::default();
        let Some(m) = s.maj(1, &e, ICI) else { panic!("comptes attendus") };
        assert!(m.encode().len() <= super::super::budgets::budgets().comptes);
        let ServerMessage::Comptes { tiles, .. } = m else { panic!("comptes attendus") };
        assert!(tiles.iter().any(|(t, _)| t.ix == 145), "la plus proche d'abord");
        assert!(tiles.len() > 300);
        // Le reste suit aux envois suivants.
        let mut envoyes = tiles.len();
        while let Some(ServerMessage::Comptes { tiles, .. }) = s.maj(2, &e, ICI) {
            envoyes += tiles.len();
        }
        assert_eq!(envoyes, 2000);
    }
}
