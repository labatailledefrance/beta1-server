//! Numéros des unités : une seule suite pour tout ce qui reçoit des ordres. Un autre domaine en demande
//! ([`DemandeNumeros`]) avant [`Numerotation`], et les lit après ([`Numeros`]), au même tick : seul ce plugin écrit
//! la suite.

use bevy::prelude::*;

use super::{Deploiement, ProchaineUnite};
use crate::app::Phase;

/// Il faut `nombre` numéros à la suite (phase Tiles, avant [`Numerotation`]).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemandeNumeros {
    /// Qui les demande : rendu dans la réponse.
    pub pour: &'static str,
    /// Combien.
    pub nombre: u32,
}

/// Des numéros sont donnés : `nombre`, à partir de `premier`.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numeros {
    /// Qui les a demandés.
    pub pour: &'static str,
    /// Le premier.
    pub premier: u32,
    /// Combien.
    pub nombre: u32,
}

/// Les numéros demandés sont donnés, après les déploiements du scénario.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Numerotation;

/// Ajoute la numérotation au plugin des unités.
pub(super) fn brancher(app: &mut App) {
    app.add_message::<DemandeNumeros>()
        .add_message::<Numeros>()
        .add_systems(FixedUpdate, numeroter.in_set(Phase::Tiles).in_set(Numerotation).after(Deploiement));
}

/// Donne les numéros demandés, dans l'ordre des demandes de chacun.
fn numeroter(
    mut lues: MessageReader<DemandeNumeros>,
    mut prochain: ResMut<ProchaineUnite>,
    mut donnes: MessageWriter<Numeros>,
) {
    let mut demandes: Vec<DemandeNumeros> = lues.read().copied().collect();
    demandes.sort_by_key(|d| d.pour);
    for d in demandes {
        donnes.write(Numeros { pour: d.pour, premier: prochain.0, nombre: d.nombre });
        prochain.0 += d.nombre;
    }
}
