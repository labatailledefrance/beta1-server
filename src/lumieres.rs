//! Lumières (A-11) : ce qu'éclairent la nuit les projecteurs allumés et les obus éclairants. On voit comme de jour qui
//! s'y trouve, tireurs et zombies, et les zombies y viennent comme à un bruit.
//!
//! Un obus éclairant s'ouvre au-dessus de son point visé : sa **fusée** y descend sous son parachute, et brûle
//! jusqu'au sol ([`FuseeOuverte`]).
//!
//! Module à part, qui n'appelle aucun domaine : celui qui allume le dit ([`Allumer`], [`Ouvrir`]), ceux qui regardent
//! lisent [`Lumieres`].

use bevy::prelude::*;

use beta1_common::catalogue::IdBombe;
use beta1_common::geo::Pos;
use beta1_common::vue::Conditions;

use crate::app::{Phase, Tick, secondes};
use crate::etat::Inscrire;

/// Période où une lumière attire les zombies (ticks) : une seconde.
const PERIODE_ATTIRANCE: u64 = secondes(1);

/// Sous cette part de la lumière du jour, on s'éclaire.
const PENOMBRE: f32 = 0.5;

/// Il fait assez sombre pour s'éclairer, ou se servir d'une optique de nuit.
pub fn nuit(c: Conditions) -> bool {
    c.jour < PENOMBRE
}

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

/// Tout ce qu'éclairent les projecteurs, à la place de ce qu'ils éclairaient (phase Logistique).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Allumer(pub Vec<Eclaire>);

/// La fusée d'un obus éclairant : ouverte, elle descend en brûlant, et s'éteint au sol.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuseeOuverte {
    /// Numéro de l'obus, dans la suite des unités.
    pub numero: u32,
    /// Obus, au catalogue des bombes.
    pub bombe: IdBombe,
    /// Unité qui l'a tiré.
    pub tireur: u32,
    /// Ce qu'elle éclaire.
    pub eclaire: Eclaire,
    /// Hauteur où elle s'est ouverte (m).
    pub hauteur: f32,
    /// Tick où elle s'est ouverte.
    pub ouverte: u64,
    /// Tick où elle s'éteint.
    pub eteinte: u64,
}

crate::etat::format::sauver_struct!(FuseeOuverte { numero, bombe, tireur, eclaire, hauteur, ouverte, eteinte });

impl FuseeOuverte {
    /// Sa hauteur au tick `t` (m).
    pub fn hauteur(&self, t: u64) -> f32 {
        let (reste, duree) = (self.eteinte.saturating_sub(t), self.eteinte.saturating_sub(self.ouverte).max(1));
        self.hauteur * (reste as f32 / duree as f32).min(1.0)
    }
}

/// Une fusée s'ouvre (phase Combat).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Ouvrir(pub FuseeOuverte);

/// Endroits éclairés.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Lumieres {
    projecteurs: Vec<Eclaire>,
    fusees: Vec<FuseeOuverte>,
}

crate::etat::format::sauver_struct!(Lumieres { projecteurs, fusees });

impl Lumieres {
    fn toutes(&self) -> impl Iterator<Item = &Eclaire> {
        self.projecteurs.iter().chain(self.fusees.iter().map(|x| &x.eclaire))
    }

    /// Rien n'est éclairé : ni projecteur, ni fusée.
    pub fn est_vide(&self) -> bool {
        self.projecteurs.is_empty() && self.fusees.is_empty()
    }

    /// `p` est éclairé.
    pub fn eclaire(&self, p: Pos) -> bool {
        self.toutes().any(|x| x.pos.distance(p) < x.rayon)
    }

    /// Fusées qui brûlent, dans l'ordre où elles se sont ouvertes.
    pub fn fusees(&self) -> &[FuseeOuverte] {
        &self.fusees
    }

    /// Ce qui attire les zombies au tick `t` : d'où, et jusqu'à quelle distance.
    pub fn attirances(&self, t: u64) -> impl Iterator<Item = (Pos, f32)> + '_ {
        self.toutes().filter(move |_| t.is_multiple_of(PERIODE_ATTIRANCE)).map(|x| (x.pos, x.attirance))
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
            .add_message::<Ouvrir>()
            .add_systems(FixedUpdate, allumer.in_set(Phase::Nettoyage));
    }
}

/// La dernière liste de projecteurs reçue remplace la précédente ; les fusées s'ouvrent, et s'éteignent.
fn allumer(
    tick: Res<Tick>,
    mut lus: MessageReader<Allumer>,
    mut ouvertes: MessageReader<Ouvrir>,
    mut lumieres: ResMut<Lumieres>,
) {
    if let Some(x) = lus.read().last()
        && lumieres.projecteurs != x.0
    {
        lumieres.projecteurs = x.0.clone();
    }
    if ouvertes.is_empty() && lumieres.fusees.is_empty() {
        return;
    }
    lumieres.fusees.extend(ouvertes.read().map(|x| x.0));
    lumieres.fusees.retain(|x| x.eteinte > tick.0);
}
