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

/// Débit par client des budgets du protocole (octets/s) : 6 ko de zombies par état, à 10 Hz.
pub const DEBIT_REFERENCE: u32 = 60_000;

/// Octets visés par message, pour un débit par client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    /// Message `Zombies`, à chaque état.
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

#[cfg(test)]
mod tests {
    use super::*;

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
