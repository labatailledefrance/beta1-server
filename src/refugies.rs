//! Réfugiés de l'outre-mer (A-14) : ceux que les navires viennent chercher dans ses ports pour en faire les colons de
//! la métropole (A-15, [`crate::colonisation`]).
//!
//! **Ce n'est qu'un compte** par territoire, fixé par le scénario : l'économie de l'outre-mer, abstraite, les loge et les
//! nourrit. Chacun a son dossier quand il descend en métropole ([`crate::colons`]). L'état ne garde que ceux qui sont
//! partis ([`Partis`]) : le reste s'en déduit.

use bevy::prelude::*;

use beta1_common::catalogue::Scenario;
use beta1_common::geo::TERRITOIRES;

use crate::app::Phase;
use crate::etat::Inscrire;

/// Réfugiés partis de chaque territoire depuis le début de la partie.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Partis([u32; TERRITOIRES]);

crate::etat::format::sauver_newtype!(Partis);

/// Des réfugiés montent à bord d'un navire (phase Logistique) : comptés au même tick.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Embarquent {
    /// Leur territoire, par sa zone de projection.
    pub territoire: usize,
    /// Combien, au plus ceux qui y restent.
    pub nombre: u32,
}

/// Plugin des réfugiés.
pub struct RefugiesPlugin;

impl Plugin for RefugiesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Partis>("refugies.partis");
        app.init_resource::<Partis>()
            .add_message::<Embarquent>()
            .add_systems(FixedUpdate, compter.in_set(Phase::Nettoyage));
    }
}

impl Partis {
    /// Ceux qui restent dans chaque territoire.
    pub fn restants(&self, scenario: Option<&Scenario>) -> [u32; TERRITOIRES] {
        let au_depart = scenario.map_or([0; TERRITOIRES], |s| s.refugies);
        std::array::from_fn(|k| au_depart[k].saturating_sub(self.0[k]))
    }
}

/// Compte ceux qui partent.
fn compter(mut lus: MessageReader<Embarquent>, mut partis: ResMut<Partis>) {
    for e in lus.read() {
        if let Some(n) = partis.0.get_mut(e.territoire) {
            *n += e.nombre;
        }
    }
}
