//! Budgets d'envoi par client (H-05) : les octets visés par message, à l'échelle du débit par
//! client choisi par l'administrateur (`--debit-client`). Au débit de référence, ce sont ceux du
//! protocole. Les bornes du protocole (tiles par message, unités suivies…) ne changent pas : le
//! client les vérifie.
//!
//! Fixés une fois au démarrage, lus par les threads des clients : hors de la simulation, ils ne
//! touchent pas au hash d'état.

use std::sync::OnceLock;

use beta1_common::protocol::{
    BUDGET_COMPTES, BUDGET_CONSTRUCTIONS, BUDGET_CORPS, BUDGET_COUPURES, BUDGET_DEGATS, BUDGET_DENSITES, BUDGET_FEUX,
    BUDGET_HABITANTS, BUDGET_ITINERAIRES, BUDGET_PASSANTS, BUDGET_ZOMBIES,
};

use super::etat::PERIODE_ETAT;
use crate::app::DT;

/// Débit par client des budgets du protocole (octets/s) : 6 ko de zombies par état, à 10 Hz.
pub const DEBIT_REFERENCE: u32 = 60_000;

/// Octets visés par message, pour un débit par client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    /// Débit visé, tous messages compris (octets/s).
    pub debit: usize,
    /// Message `Zombies`, à chaque état, au plus ([`Reste`]).
    pub zombies: usize,
    /// Message `Densites`.
    pub densites: usize,
    /// Message `Comptes`.
    pub comptes: usize,
    /// Message `Feux`.
    pub feux: usize,
    /// Message `Corps`.
    pub corps: usize,
    /// Message `Degats`.
    pub degats: usize,
    /// Message `Coupures`.
    pub coupures: usize,
    /// Message `Habitants`.
    pub habitants: usize,
    /// Message `Passants`.
    pub passants: usize,
    /// Message `Constructions`.
    pub constructions: usize,
    /// Message `Itineraires`.
    pub itineraires: usize,
}

impl Budgets {
    /// Budgets du protocole mis à l'échelle de `debit` (octets/s) sur [`DEBIT_REFERENCE`].
    pub fn pour(debit: u32) -> Budgets {
        let e = |b: usize| (b as u64 * u64::from(debit) / u64::from(DEBIT_REFERENCE)) as usize;
        Budgets {
            debit: debit as usize,
            zombies: e(BUDGET_ZOMBIES),
            densites: e(BUDGET_DENSITES),
            comptes: e(BUDGET_COMPTES),
            feux: e(BUDGET_FEUX),
            corps: e(BUDGET_CORPS),
            degats: e(BUDGET_DEGATS),
            coupures: e(BUDGET_COUPURES),
            habitants: e(BUDGET_HABITANTS),
            passants: e(BUDGET_PASSANTS),
            constructions: e(BUDGET_CONSTRUCTIONS),
            itineraires: e(BUDGET_ITINERAIRES),
        }
    }
}

static BUDGETS: OnceLock<Budgets> = OnceLock::new();

/// Fixe le débit par client (octets/s), au démarrage, avant le premier client ; `false` s'il
/// l'était déjà.
pub fn fixer(debit: u32) -> bool {
    BUDGETS.set(Budgets::pour(debit)).is_ok()
}

/// Budgets en vigueur : ceux du débit fixé, sinon ceux du protocole.
pub fn budgets() -> &'static Budgets {
    BUDGETS.get_or_init(|| Budgets::pour(DEBIT_REFERENCE))
}

/// Ce qu'il reste à un client du débit visé (H-05), comme un token bucket : chaque état le remplit, chaque message le
/// vide. Les zombies, qui savent se contenter de moins (les plus proches et les plus faux d'abord), prennent ce que
/// les autres messages laissent.
#[derive(Debug, Default)]
pub struct Reste {
    /// Octets d'avance, ou de retard.
    octets: f32,
    /// Tick du dernier état.
    tick: Option<u64>,
}

/// Avance et retard gardés, en secondes de débit : une rafale (arrivée, vue qui saute) s'oublie vite.
const MEMOIRE: f32 = 1.0;
/// Part du budget des zombies qu'ils gardent quoi qu'il arrive.
const PLANCHER: f32 = 0.25;

impl Reste {
    /// Remplit le seau de ce qui s'est écoulé jusqu'à `tick`, puis en retire les `octets` des messages autres que les
    /// zombies.
    pub fn passer(&mut self, b: &Budgets, tick: u64, octets: usize) {
        let debit = b.debit as f32;
        let ecoule = self.tick.map_or(PERIODE_ETAT, |t| tick.saturating_sub(t)) as f32 * DT;
        self.tick = Some(tick);
        self.octets = (self.octets + debit * ecoule).min(debit * MEMOIRE);
        self.retirer(b, octets);
    }

    /// Octets que les zombies peuvent prendre dans cet état.
    pub fn zombies(&self, b: &Budgets) -> usize {
        let max = b.zombies as f32;
        self.octets.clamp(max * PLANCHER, max) as usize
    }

    /// Retire `octets` envoyés.
    pub fn retirer(&mut self, b: &Budgets, octets: usize) {
        self.octets = (self.octets - octets as f32).max(-(b.debit as f32) * MEMOIRE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une foule sans fin, et `autres` octets par état : ce qui part par seconde, sur deux cents états.
    fn debit(autres: usize) -> f32 {
        const ETATS: u64 = 200;
        let (b, mut reste, mut total) = (Budgets::pour(DEBIT_REFERENCE), Reste::default(), 0);
        for k in 0..ETATS {
            reste.passer(&b, k * PERIODE_ETAT, autres);
            let zombies = reste.zombies(&b);
            reste.retirer(&b, zombies);
            total += autres + zombies;
        }
        total as f32 / ((ETATS * PERIODE_ETAT) as f32 * DT)
    }

    #[test]
    fn les_zombies_prennent_ce_qui_reste() {
        let vise = DEBIT_REFERENCE as f32;
        for autres in [0, 1_000, 3_000, 4_400] {
            assert!((debit(autres) / vise - 1.0).abs() < 0.03, "{autres} : {}", debit(autres));
        }
        // Au-delà, les zombies gardent leur plancher.
        assert!((debit(10_000) - 115_000.0).abs() < 1_000.0, "{}", debit(10_000));
    }

    /// Une rafale ne prive pas longtemps de zombies : deux secondes au plus.
    #[test]
    fn une_rafale_s_oublie() {
        let (b, mut reste) = (Budgets::pour(DEBIT_REFERENCE), Reste::default());
        reste.passer(&b, 0, 2_000_000);
        assert_eq!(reste.zombies(&b), BUDGET_ZOMBIES / 4);
        for k in 1..=20 {
            reste.passer(&b, k * PERIODE_ETAT, 0);
        }
        assert_eq!(reste.zombies(&b), BUDGET_ZOMBIES);
    }

    #[test]
    fn reference_egale_protocole() {
        let b = Budgets::pour(DEBIT_REFERENCE);
        assert_eq!(b.zombies, BUDGET_ZOMBIES);
        assert_eq!(b.comptes, BUDGET_COMPTES);
        assert_eq!(b.itineraires, BUDGET_ITINERAIRES);
    }

    #[test]
    fn proportionnel_au_debit() {
        let b = Budgets::pour(2 * DEBIT_REFERENCE);
        assert_eq!(b.zombies, 2 * BUDGET_ZOMBIES);
        assert_eq!(b.degats, 2 * BUDGET_DEGATS);
        assert_eq!(Budgets::pour(DEBIT_REFERENCE / 2).densites, BUDGET_DENSITES / 2);
    }
}
