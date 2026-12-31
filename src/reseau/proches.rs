//! Ce qui se déplace sous la caméra d'un joueur : unités, aéronefs, navires, trains, et ce qui part ou tombe.
//!
//! Les premiers sont envoyés en différences (H-05) : le thread du joueur garde ce que son client sait déjà
//! ([`Ecarts::suivre`]) et ne lui dit que ce qui change. Une unité immobile ne coûte rien.

use std::sync::OnceLock;

use beta1_common::geo::Pos;
use beta1_common::protocol::{
    ActionVue, AeronefVue, BatimentVue, Ecarts, MAX_AERONEFS_VUS, MAX_BATIMENTS_VUS, MAX_EXPLOSIONS_VUES,
    MAX_MUNITIONS_VUES, MAX_NAVIRES_VUS, MAX_OCCUPANTS_VUS, MAX_PLATEFORMES_VUES, MAX_TIRS_VUS, MAX_TRAINS_VUS,
    MAX_UNITES_VUES, NavireVue, RAYON_TIRS, RAYON_UNITES, ServerMessage, TrainVue, UniteVue,
};

use super::Instantane;
use crate::logistique::ParTile;

/// Unités et actions d'un instantané, rangées par tile : la vue d'un joueur ne regarde que celles de sa portée, pas
/// toutes celles du monde. Rangées une fois pour tous, par le thread du premier qui les cherche : la simulation n'attend
/// pas.
#[derive(Debug, Default)]
pub struct Rangs {
    unites: OnceLock<ParTile>,
    actions: OnceLock<ParTile>,
}

impl Rangs {
    /// Les unités de `inst` autour de `centre`, numéros croissants, et d'autres un peu plus loin.
    fn unites<'a>(&self, inst: &'a Instantane, centre: Pos) -> impl Iterator<Item = &'a UniteVue> + use<'a> {
        let par_tile = self.unites.get_or_init(|| ParTile::new(inst.unites.iter().map(|u| u.pos)));
        par_tile.autour(centre, RAYON_UNITES).into_iter().map(move |k| &inst.unites[k])
    }

    /// De même, les actions des unités.
    pub(super) fn actions<'a>(
        &self,
        inst: &'a Instantane,
        centre: Pos,
    ) -> impl Iterator<Item = &'a (Pos, ActionVue)> + use<'a> {
        let par_tile = self.actions.get_or_init(|| ParTile::new(inst.actions.unites.iter().map(|x| x.0)));
        par_tile.autour(centre, RAYON_UNITES).into_iter().map(move |k| &inst.actions.unites[k])
    }
}

/// Ce que le client croit de ce qui l'entoure.
#[derive(Debug, Default)]
pub struct SuiviUnites {
    unites: Vec<UniteVue>,
    aeronefs: Vec<AeronefVue>,
    navires: Vec<NavireVue>,
    trains: Vec<TrainVue>,
    batiments: Vec<BatimentVue>,
}

impl SuiviUnites {
    /// Ce qui a changé autour de `centre` depuis le message précédent, dans les bornes du protocole.
    pub fn maj(&mut self, inst: &Instantane, centre: Pos) -> ServerMessage {
        let vu = |p: Pos| p.distance(centre) <= RAYON_UNITES;
        let unites = inst.rangs.unites(inst, centre).filter(|u| vu(u.pos)).take(MAX_UNITES_VUES);
        let aeronefs = inst.aeronefs.iter().filter(|a| vu(a.pos)).take(MAX_AERONEFS_VUS);
        let navires = inst.navires.iter().filter(|n| vu(n.pos)).take(MAX_NAVIRES_VUS);
        let trains = inst.trains.iter().filter(|t| vu(t.pos())).take(MAX_TRAINS_VUS);
        let tirs = inst.tirs.iter().filter(|t| t.de.distance(centre).min(t.vers().distance(centre)) <= RAYON_TIRS);
        let explosions = inst.explosions.iter().filter(|x| vu(x.pos)).take(MAX_EXPLOSIONS_VUES);
        let munitions = inst.munitions.iter().filter(|m| vu(m.pos)).take(MAX_MUNITIONS_VUES);
        let plateformes = inst.plateformes.iter().filter(|p| vu(p.pos)).take(MAX_PLATEFORMES_VUES);
        ServerMessage::Unites {
            tick: inst.tick,
            unites: Ecarts::suivre(&mut self.unites, unites),
            aeronefs: Ecarts::suivre(&mut self.aeronefs, aeronefs),
            navires: Ecarts::suivre(&mut self.navires, navires),
            trains: Ecarts::suivre(&mut self.trains, trains),
            tirs: tirs.take(MAX_TIRS_VUS).copied().collect(),
            explosions: explosions.copied().collect(),
            munitions: munitions.copied().collect(),
            plateformes: plateformes.copied().collect(),
            batiments: self.batiments(inst, vu),
        }
    }

    /// Les bâtiments occupés que voit le client ; `None` : les mêmes.
    fn batiments(&mut self, inst: &Instantane, vu: impl Fn(Pos) -> bool) -> Option<Vec<BatimentVue>> {
        let vus = inst.batiments.iter().filter(|(p, _)| vu(*p)).take(MAX_BATIMENTS_VUS);
        let batiments: Vec<BatimentVue> = vus
            .map(|(_, b)| BatimentVue {
                occupants: b.occupants.iter().take(MAX_OCCUPANTS_VUS).copied().collect(),
                ..b.clone()
            })
            .collect();
        if batiments == self.batiments {
            return None;
        }
        self.batiments.clone_from(&batiments);
        Some(batiments)
    }
}
