//! Installations (C-02) : les constructions bâties qui ont un rôle (hôpital de campagne, incinérateur, fosse commune,
//! atelier, dépôt), partout dans le monde, pour la carte des joueurs. Un mur ou une tente ne se voit que de près
//! ([`super::VueConstructions`]).
//!
//! Et ce que fait une installation électrique ([`Services`]) : un autre domaine le calcule, et le dit ([`EnService`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::IdConstruction;
use beta1_common::geo::Pos;
use beta1_common::protocol::{BATIE, InstallationVue, MAX_INSTALLATIONS};

use super::VueConstructions;
use crate::app::Tick;
use crate::catalogue::Catalogue;

/// Installations vues par les clients, numéros croissants, au tick de leur dernier changement (0 : il n'y en a jamais eu).
#[derive(Resource, Debug, Default, Clone)]
pub struct VueInstallations(pub Arc<(u64, Vec<InstallationVue>)>);

/// Ce que fait à présent une installation électrique bâtie (phase Logistique) : un drapeau de `C_INSTALLATION`, ou 0.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnService {
    /// Numéro de la construction.
    pub numero: u32,
    /// Ce qu'elle fait.
    pub etat: u8,
}

/// Ce que font les installations électriques, par numéro ; absente, elle n'a rien à faire.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct Services(pub BTreeMap<u32, u8>);

crate::etat::format::sauver_newtype!(Services);

/// Retient ce que font les installations (phase Nettoyage, avant leur vue par tile).
pub(super) fn retenir(mut lus: MessageReader<EnService>, mut services: ResMut<Services>) {
    for x in lus.read() {
        if x.etat == 0 {
            services.0.remove(&x.numero);
        } else {
            services.0.insert(x.numero, x.etat);
        }
    }
}

/// Relève les installations quand une construction change (phase Nettoyage, après leur vue par tile).
pub(super) fn relever(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    constructions: Res<VueConstructions>,
    mut vue: ResMut<VueInstallations>,
) {
    if !constructions.is_changed() {
        return;
    }
    let a_un_role = |genre| catalogue.construction(IdConstruction(genre)).is_some_and(|t| t.role().is_some());
    let mut liste: Vec<InstallationVue> = constructions
        .0
        .iter()
        .flat_map(|(tile, (_, t))| t.liste.iter().map(|c| (*tile, c)))
        .filter(|(_, c)| c.avancement == BATIE && a_un_role(c.genre))
        .map(|(tile, c)| InstallationVue { numero: c.numero, genre: c.genre, pos: Pos { tile, local: c.local } })
        .collect();
    liste.sort_unstable_by_key(|x| x.numero);
    liste.truncate(MAX_INSTALLATIONS);
    if liste != vue.0.1 {
        vue.0 = Arc::new((tick.0.max(1), liste));
    }
}
