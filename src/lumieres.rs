//! Lumières des bases (A-11) : ce qu'éclairent la nuit les projecteurs allumés. On voit comme de jour qui s'y
//! trouve, tireurs et zombies, et les zombies y viennent comme à un bruit.
//!
//! Module à part, qui n'appelle aucun domaine : celui qui allume le dit ([`Allumer`]), ceux qui regardent lisent
//! [`Lumieres`].

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::vue::Conditions;

use crate::app::{Phase, secondes};
use crate::etat::Inscrire;

/// Période où une lumière attire les zombies (ticks) : une seconde.
const PERIODE_ATTIRANCE: u64 = secondes(1);

/// Un endroit éclairé.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eclaire {
    /// Son centre.
    pub pos: Pos,
    /// Son rayon (m).
    pub rayon: f32,
    /// Distance d'où il attire les zombies (m).
    pub attirance: f32,
}

crate::etat::format::sauver_struct!(Eclaire { pos, rayon, attirance });

/// Tout ce qui est éclairé, à la place de ce qui l'était (phase Logistique).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Allumer(pub Vec<Eclaire>);

/// Endroits éclairés.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Lumieres(Vec<Eclaire>);

crate::etat::format::sauver_newtype!(Lumieres);

impl Lumieres {
    /// Rien n'est éclairé : le jour, ou sans projecteur.
    pub fn est_vide(&self) -> bool {
        self.0.is_empty()
    }

    /// `p` est éclairé.
    pub fn eclaire(&self, p: Pos) -> bool {
        self.0.iter().any(|x| x.pos.distance(p) < x.rayon)
    }

    /// Ce qui attire les zombies au tick `t` : d'où, et jusqu'à quelle distance.
    pub fn attirances(&self, t: u64) -> impl Iterator<Item = (Pos, f32)> + '_ {
        self.0.iter().filter(move |_| t.is_multiple_of(PERIODE_ATTIRANCE)).map(|x| (x.pos, x.attirance))
    }
}

/// Conditions de vue de ce qui est éclairé : comme de jour, le brouillard et la pluie en plus.
pub fn eclairees(c: Conditions) -> Conditions {
    Conditions { jour: 1.0, ..c }
}

/// Plugin des lumières.
pub struct LumieresPlugin;

impl Plugin for LumieresPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Lumieres>("lumieres");
        app.init_resource::<Lumieres>()
            .add_message::<Allumer>()
            .add_systems(FixedUpdate, allumer.in_set(Phase::Nettoyage));
    }
}

/// La dernière liste reçue remplace la précédente.
fn allumer(mut lus: MessageReader<Allumer>, mut lumieres: ResMut<Lumieres>) {
    if let Some(x) = lus.read().last()
        && lumieres.0 != x.0
    {
        lumieres.0 = x.0.clone();
    }
}
