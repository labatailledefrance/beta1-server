//! Recherche par ressource (D-05) : où il reste, dans le monde entier, de celle qu'un client cherche
//! ([`ClientMessage::Chercher`]).
//!
//! Tant qu'il la cherche, le thread du client relève les dépôts, les cargaisons et les cales de l'instantané, et lui
//! envoie ce qu'il a trouvé quand cela change, une fois par [`PERIODE_RECHERCHE`] au plus. Rien n'est gardé dans la
//! simulation : comme une requête de lecture sur une copie, elle ne ralentit pas ceux qui écrivent.
//!
//! [`ClientMessage::Chercher`]: beta1_common::protocol::ClientMessage::Chercher

use std::collections::BTreeMap;

use beta1_common::geo::Pos;
use beta1_common::protocol::{ConteneurVue, EndroitVu, Garde, ServerMessage, Trouvailles};

use super::Instantane;

/// Période au plus courte des envois (ticks) : 2 s.
pub const PERIODE_RECHERCHE: u64 = crate::app::secondes(2);

/// Ce qu'un client cherche, et ce qu'on lui en a dit.
#[derive(Debug, Default)]
pub struct SuiviRecherche {
    /// Ressource cherchée (indice dans celles du catalogue).
    ressource: Option<u16>,
    /// Dernières trouvailles envoyées, et leur tick.
    envoyees: Option<(u64, Trouvailles)>,
}

impl SuiviRecherche {
    /// Ce que le client cherche maintenant ; `None` : plus rien.
    pub fn chercher(&mut self, ressource: Option<u16>) {
        if self.ressource != ressource {
            *self = SuiviRecherche { ressource, envoyees: None };
        }
    }

    /// Ce qu'il en reste, si cela a changé depuis le dernier envoi.
    pub fn maj(&mut self, inst: &Instantane) -> Option<ServerMessage> {
        let ressource = self.ressource?;
        if self.envoyees.as_ref().is_some_and(|(t, _)| inst.tick < t + PERIODE_RECHERCHE) {
            return None;
        }
        let trouvailles = trouver(inst, ressource)?;
        if self.envoyees.as_ref().is_some_and(|(_, x)| *x == trouvailles) {
            return None;
        }
        self.envoyees = Some((inst.tick, trouvailles.clone()));
        Some(ServerMessage::Trouvailles { tick: inst.tick, trouvailles })
    }
}

/// Quantité de `ressource` dans des lots et des conteneurs pleins.
fn quantite(lots: &[(u16, f32)], conteneurs: &[ConteneurVue], ressource: u16) -> f32 {
    let dans = |l: &[(u16, f32)]| l.binary_search_by_key(&ressource, |x| x.0).map_or(0.0, |k| l[k].1);
    conteneurs.iter().fold(dans(lots), |q, k| q + k.nombre as f32 * dans(&k.contenu))
}

/// Tout ce qu'il reste de `ressource` dans l'instantané ; `None` : il est sans les dépôts, que seul un tick par seconde
/// porte.
fn trouver(inst: &Instantane, ressource: u16) -> Option<Trouvailles> {
    let depots = inst.depots.as_ref()?;
    let mut endroits: BTreeMap<Garde, EndroitVu> = BTreeMap::new();
    let mut ajouter = |garde: Garde, pos: Option<Pos>, quantite: f32, ferme: bool| {
        if quantite > 0.0 {
            endroits.entry(garde).or_insert(EndroitVu { garde, pos, quantite: 0.0, ferme }).quantite += quantite;
        }
    };
    for d in depots.iter() {
        let q = quantite(&d.stocks, &d.conteneurs, ressource);
        match Garde::du_depot(d) {
            // La soute d'aviation d'un navire et ses cales font un seul endroit.
            garde @ Garde::Cale(n) => ajouter(garde, a_quai_ou_en_mer(inst, n), q, false),
            garde => ajouter(garde, Some(d.pos), q, d.ferme),
        }
    }
    for c in &inst.cales.1 {
        let q = quantite(&c.lots, &c.conteneurs, ressource);
        ajouter(Garde::Cale(c.numero), a_quai_ou_en_mer(inst, c.numero), q, false);
    }
    for (&n, c) in inst.cargaisons.iter() {
        let q = quantite(&c.lots, &c.conteneurs, ressource);
        if q > 0.0 {
            let (garde, pos) = porteur(inst, n);
            ajouter(garde, pos, q, false);
        }
    }
    Some(Trouvailles::nouvelles(ressource, endroits.into_values().collect()))
}

/// Où est le navire ou le train `n` ; `None` : en haute mer, hors de toute tile.
fn a_quai_ou_en_mer(inst: &Instantane, n: u32) -> Option<Pos> {
    if let Ok(k) = inst.navires.binary_search_by_key(&n, |x| x.numero) {
        return Some(inst.navires[k].pos);
    }
    let k = inst.trains.binary_search_by_key(&n, |x| x.numero).ok()?;
    Some(inst.trains[k].attaches.first()?.pos)
}

/// Le véhicule ou l'aéronef `n`, là où il est ; embarqué, le navire qui le porte.
fn porteur(inst: &Instantane, n: u32) -> (Garde, Option<Pos>) {
    if let Ok(k) = inst.unites.binary_search_by_key(&n, |x| x.numero) {
        return (Garde::Vehicule(n), Some(inst.unites[k].pos));
    }
    if let Ok(k) = inst.aeronefs.binary_search_by_key(&n, |x| x.numero) {
        return (Garde::Vehicule(n), Some(inst.aeronefs[k].pos));
    }
    // Dans un engin de débarquement, lui-même au radier d'un navire.
    let dans = |n: u32| inst.embarques.get(&n).copied();
    let Some(navire) = dans(n).map(|m| dans(m).unwrap_or(m)) else { return (Garde::Vehicule(n), None) };
    (Garde::Cale(navire), a_quai_ou_en_mer(inst, navire))
}
