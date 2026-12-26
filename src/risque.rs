//! Carte de **risque sanitaire** (A-17) : ce qui, là où l'on se tient, rend malade.
//!
//! Par tile active, une valeur par case de 100 m, recalculée chaque minute ([`cartographier`]) : les corps au sol et
//! en tas, les eaux usées des colonies sans eau courante, avec un léger flou qui fait déborder chaque source. Un
//! champ grossier et lent, comme une carte de chaleur refaite d'après l'inventaire plutôt qu'à chaque événement. La
//! santé des soldats ([`crate::sante`]) la lit ; les colons, qui vivent surtout dans des tiles inertes, comptent les
//! mêmes sources pour leur seul logement ([`crate::colons`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{CASE_CORPS, CASES_CORPS};

use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::colons::Recensement;
use crate::corps::Corps;
use crate::etat::Inscrire;
use crate::logistique::Depot;
use crate::tiles::TilesActives;
use crate::tiles::terrain::{HECTARE, HECTARES, hectare};

/// Période de la carte (ticks) : 1 min de jeu.
pub const PERIODE: u64 = secondes(60);
/// Tick de la carte dans sa période : à l'écart des autres tâches à la minute.
const PHASE: u64 = secondes(30);

/// Carte de risque sanitaire (A-17) : par tile active, une valeur par case de 100 m (indice `j * 10 + i`),
/// recalculée chaque minute.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct CarteSanitaire {
    /// Par tile.
    pub tiles: BTreeMap<TileId, Vec<f32>>,
}

crate::etat::format::sauver_struct!(CarteSanitaire { tiles });

impl CarteSanitaire {
    /// Risque local en `p` (sans le fond) ; 0 hors des tiles de la carte.
    pub fn en(&self, p: Pos) -> f32 {
        let Some(c) = hectare(p.local) else { return 0.0 };
        self.tiles.get(&p.tile).and_then(|v| v.get(c)).copied().unwrap_or(0.0)
    }
}

/// Plugin de la carte de risque.
pub struct RisquePlugin;

impl Plugin for RisquePlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<CarteSanitaire>("risque.carte")
            .init_resource::<CarteSanitaire>()
            .add_systems(FixedUpdate, cartographier.in_set(Phase::Perception));
    }
}

/// Recalcule la carte, une fois par minute.
fn cartographier(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    actives: Res<TilesActives>,
    (corps, recensement): (Res<Corps>, Res<Recensement>),
    depots: Query<&Depot>,
    mut carte: ResMut<CarteSanitaire>,
) {
    if tick.0 % PERIODE != PHASE {
        return;
    }
    let Some(r) = catalogue.sante() else { return };
    let mut tiles: BTreeMap<TileId, Vec<f32>> = BTreeMap::new();
    let rapport = (HECTARE / CASE_CORPS) as usize;
    for &t in actives.0.keys() {
        let mut v = vec![0.0f32; HECTARES * HECTARES];
        if let Some(c) = corps.tiles.get(&t) {
            for (&k, &nombre) in &c.cases {
                let (i, j) = (usize::from(k) % CASES_CORPS, usize::from(k) / CASES_CORPS);
                v[(j / rapport) * HECTARES + i / rapport] += f32::from(nombre) * r.risque_corps;
            }
        }
        for (&k, &habitants) in recensement.eaux_usees.get(&t).into_iter().flatten() {
            if let Some(x) = v.get_mut(usize::from(k)) {
                *x += habitants as f32 * r.risque_eaux_usees;
            }
        }
        tiles.insert(t, v);
    }
    let mut liste: Vec<&Depot> = depots.iter().collect();
    liste.sort_unstable_by_key(|d| d.numero);
    for d in liste {
        let q = d.quantite(r.corps);
        if q > 0.0
            && let (Some(v), Some(c)) = (tiles.get_mut(&d.pos.tile), hectare(d.pos.local))
        {
            v[c] += q * r.risque_corps;
        }
    }
    for v in tiles.values_mut() {
        *v = flouter(v, r.flou);
    }
    if carte.tiles != tiles {
        carte.tiles = tiles;
    }
}

/// Les cases `brut` d'une tile, dont chacune déborde d'une part `flou` sur chacune de ses quatre voisines.
fn flouter(brut: &[f32], flou: f32) -> Vec<f32> {
    let dedans = 0..HECTARES as i32;
    let case = |k: usize| {
        let (i, j) = ((k % HECTARES) as i32, (k / HECTARES) as i32);
        let voisines = [(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)].into_iter();
        let bordent = voisines.filter(|(a, b)| dedans.contains(a) && dedans.contains(b));
        let deborde: f32 = bordent.map(|(a, b)| flou * brut[b as usize * HECTARES + a as usize]).sum();
        (brut[k] * (1.0 - 4.0 * flou) + deborde).max(0.0)
    };
    (0..brut.len()).map(case).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hectares() {
        assert_eq!(hectare([-500.0, -500.0]), Some(0));
        assert_eq!(hectare([-399.0, -500.0]), Some(1));
        assert_eq!(hectare([499.9, 499.9]), Some(99));
        assert_eq!(hectare([500.0, 0.0]), None);
    }

    #[test]
    fn une_source_deborde_sur_ses_voisines() {
        let mut brut = vec![0.0; HECTARES * HECTARES];
        brut[0] = 1.0;
        let v = flouter(&brut, 0.1);
        assert!((v[0] - 0.6).abs() < 1e-6, "elle en garde le reste, bord de tile compris");
        assert_eq!([v[1], v[HECTARES]], [0.1; 2]);
        assert_eq!(v[HECTARES + 1], 0.0, "pas en diagonale");
    }
}
