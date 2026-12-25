//! Vue des coupures envoyée aux clients (B-05, C-02) : par tile, les cratères (et s'ils coupent
//! une route), les ponts endommagés ou détruits, les voies ferrées coupées, les épaves qui barrent une route et le rang de
//! celles qu'on a dégagées, chacune à sa version, comme la vue des constructions ; le réseau n'envoie à un client que les
//! tiles proches de sa vue qui ont changé.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::IMMOBILISE;
use beta1_common::geo::TileId;
use beta1_common::protocol::{
    CoupuresTile, CratereVue, MAX_CRATERES_TILE, MAX_EPAVES_TILE, MAX_PONTS_TILE, MAX_TABLIERS_PONT, MAX_VOIES_COUPEES,
    PONT_DETRUIT, PONT_ENDOMMAGE, PontVue,
};

use super::Routes;
use super::coupures::{Cause, Coupures};
use super::ponts::{Ponts, milieu, ponts_bdtopo};
use crate::app::Tick;
use crate::explosions::Crateres;
use crate::rails::VoiesCoupees;
use crate::tiles::Epaves;

/// Période de la vue (ticks) : 0,5 s.
pub const PERIODE_VUE: u64 = crate::app::fraction(1, 2);

/// Coupures de chaque tile qui en a, à leur version (tick de leur dernier changement).
#[derive(Resource, Default, Clone)]
pub struct VueCoupures(pub Arc<BTreeMap<TileId, (u64, Arc<CoupuresTile>)>>);

/// Refait la vue des coupures, deux fois par seconde, si les cratères, les ponts, les coupures, les voies ferrées ou
/// les épaves ont changé depuis.
pub fn publier(
    tick: Res<Tick>,
    routes: Res<Routes>,
    (crateres, ponts, coupures, voies): (Res<Crateres>, Res<Ponts>, Res<Coupures>, Res<VoiesCoupees>),
    epaves: Res<Epaves>,
    mut vue: ResMut<VueCoupures>,
    mut a_refaire: Local<bool>,
) {
    *a_refaire |= crateres.is_changed() || ponts.is_changed() || coupures.is_changed() || routes.is_changed();
    *a_refaire |= voies.is_changed() || epaves.is_changed();
    if !tick.0.is_multiple_of(PERIODE_VUE) || !std::mem::take(&mut *a_refaire) {
        return;
    }
    let mut par_tile: BTreeMap<TileId, CoupuresTile> = BTreeMap::new();
    for c in crateres.iter() {
        let coupe = !coupures.de(Cause::Cratere(c.id)).is_empty();
        let x = entree(&mut par_tile, c.pos.tile);
        if x.crateres.len() < MAX_CRATERES_TILE {
            x.crateres.push(CratereVue { local: c.pos.local, rayon: c.rayon.clamp(0.1, 500.0), coupe });
        }
    }
    for c in voies.iter() {
        let x = entree(&mut par_tile, c.pos.tile);
        if x.voies.len() < MAX_VOIES_COUPEES {
            x.voies.push(c.pos.local);
        }
    }
    for (&t, e) in &epaves.tiles {
        let x = entree(&mut par_tile, t);
        x.epaves_degagees = e.degagees.iter().copied().take(MAX_EPAVES_TILE).collect();
        x.barrages = e.barrages.values().map(|b| b.centre).take(MAX_EPAVES_TILE).collect();
    }
    if let Some(r) = routes.0.as_ref() {
        for t in ponts.0.values() {
            let etat = match t.perte {
                u8::MAX => PONT_DETRUIT,
                p if p >= IMMOBILISE => PONT_ENDOMMAGE,
                _ => continue,
            };
            let Some(p) = milieu(r, t).map(|p| p.normalized()) else { continue };
            let x = entree(&mut par_tile, p.tile);
            if x.ponts.len() < MAX_PONTS_TILE {
                let mut tabliers = ponts_bdtopo(r.graphe(), &t.aretes);
                tabliers.truncate(MAX_TABLIERS_PONT);
                x.ponts.push(PontVue { local: p.local, etat, tabliers });
            }
        }
    }
    let ancienne = vue.0.clone();
    // Une tile dont tout a été remis en état reste, vide : le client l'efface à son tour.
    for t in ancienne.keys() {
        entree(&mut par_tile, *t);
    }
    let mut nouvelle = BTreeMap::new();
    for (t, c) in par_tile {
        match ancienne.get(&t) {
            Some((v, x)) if **x == c => nouvelle.insert(t, (*v, x.clone())),
            _ => nouvelle.insert(t, (tick.0, Arc::new(c))),
        };
    }
    if nouvelle != *ancienne {
        vue.0 = Arc::new(nouvelle);
    }
}

/// Les coupures de la tile `t`, créées vides au besoin.
fn entree(v: &mut BTreeMap<TileId, CoupuresTile>, t: TileId) -> &mut CoupuresTile {
    v.entry(t).or_insert_with(|| CoupuresTile {
        tile: t,
        crateres: Vec::new(),
        ponts: Vec::new(),
        voies: Vec::new(),
        epaves_degagees: Vec::new(),
        barrages: Vec::new(),
    })
}
