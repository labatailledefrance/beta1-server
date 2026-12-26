//! Un bâtiment qui s'effondre, par le souffle ou par le feu, laisse des **gravats** sur son emprise et
//! autour (B-02, P-08) : ni humain ni véhicule n'y passe, les zombies les franchissent en s'entassant,
//! le génie les dégage.
//!
//! Ses cases se calculent depuis son emprise, relue dans la publication en tâche de fond : elles se
//! ferment à un tick fixé ([`ATTENTE`], le temps que la poussière retombe), que la simulation attend
//! au besoin. Le domaine des tiles les retient ([`crate::tiles::Gravats`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::geo::TileId;
use beta1_common::gravats;

use super::BatimentPerdu;
use super::souffle::lire_batiments;
use crate::app::{Tick, secondes};
use crate::catalogue::Catalogue;
use crate::tiles::publication::Publication;
use crate::tiles::terrain::Obstacle;
use crate::tiles::{Bloquer, Donnees, Fermeture};

/// Délai entre un effondrement et la fermeture de ses cases (ticks).
const ATTENTE: u64 = secondes(2);
/// Tiles dont les gravats tombent au même tick, au plus : une explosion nucléaire en touche des
/// centaines, qui changent de terrain et recoupent leurs routes.
const PAR_TICK: usize = 4;

/// Cases de gravats, par tile.
type Cases = BTreeMap<TileId, Vec<u32>>;

/// Gravats à venir : tick de leur chute et tile, bâtiments effondrés (identifiants).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Chutes(BTreeMap<(u64, TileId), BTreeSet<u64>>);

/// Leurs calculs en cours (hors de l'état sauvé : un calcul perdu se refait au tick de sa chute).
#[derive(Resource, Default)]
pub struct Calculs(BTreeMap<(u64, TileId), Task<Cases>>);

/// Fait tomber les gravats dont le tick est venu ; lance le calcul de ceux des bâtiments qui viennent
/// de s'effondrer.
pub fn tomber(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    mut perdus: MessageReader<BatimentPerdu>,
    mut chutes: ResMut<Chutes>,
    mut calculs: ResMut<Calculs>,
    mut bloquer: MessageWriter<Bloquer>,
) {
    let mut effondres: BTreeMap<TileId, BTreeSet<u64>> = BTreeMap::new();
    for p in perdus.read().filter(|p| p.effondre) {
        effondres.entry(p.tile).or_default().insert(p.batiment);
    }
    let Some(regles) = catalogue.gravats().copied() else { return };
    for (rang, (tile, ids)) in effondres.into_iter().enumerate() {
        let cle = (tick.0 + ATTENTE + (rang / PAR_TICK) as u64, tile);
        // D'un autre tick, des gravats peuvent déjà y tomber à celui-là : tous ensemble.
        let tous = chutes.0.entry(cle).or_default();
        tous.extend(ids);
        let (publication, tous) = (donnees.0.clone(), tous.clone());
        let tache = async move { calculer(publication.as_deref(), tile, &tous, regles.etalement) };
        calculs.0.insert(cle, AsyncComputeTaskPool::get().spawn(tache));
    }
    while chutes.0.first_key_value().is_some_and(|((quand, _), _)| *quand <= tick.0) {
        let Some((cle, ids)) = chutes.0.pop_first() else { break };
        let cases = match calculs.0.remove(&cle) {
            Some(tache) => crate::telemetrie::attendre("gravats", tache),
            None => calculer(donnees.0.as_deref(), cle.1, &ids, regles.etalement),
        };
        info!(ix = cle.1.ix, iy = cle.1.iy, "tile : gravats de {} bâtiments effondrés", ids.len());
        let par = Fermeture::Gravats(Obstacle::des_gravats(&regles));
        bloquer.write_batch(cases.into_iter().map(|(tile, cases)| Bloquer { tile, cases, par }));
    }
}

/// Cases que couvrent les gravats des bâtiments `ids` de la tile `t`, tiles voisines comprises.
fn calculer(publication: Option<&Publication>, t: TileId, ids: &BTreeSet<u64>, etalement: f32) -> Cases {
    let bats = lire_batiments(publication, t);
    let mut v = Cases::new();
    for rang in (0..bats.len()).filter(|&k| ids.contains(&bats[k].id)) {
        for (tile, case) in gravats::cases(t, &bats, rang, etalement) {
            v.entry(tile).or_default().push(case);
        }
    }
    v
}

crate::etat::format::sauver_newtype!(Chutes);
