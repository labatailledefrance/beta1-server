//! Épaves des aéronefs (G-05) : ce qui reste, là où il est, d'un aéronef écrasé ou détruit au sol.
//!
//! Un décor : elle ne barre rien, et personne n'a à la dégager. Elle s'en va quand sa place sert de nouveau : un aéronef
//! s'y pose ou y stationne, on y bâtit. Dans l'eau, il n'en reste rien.

use bevy::prelude::*;

use beta1_common::catalogue::IdAeronef;
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, cap_octet};
use beta1_common::protocol::{EpaveVue, MAX_EPAVES, PhaseVol};

use super::avaries::rayon;
use super::{Aeronef, PERIODE, Vol};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::tiles::terrain::{P_EAU, case};
use crate::tiles::{TileActive, TilesActives};

/// Un aéronef n'est plus qu'une épave : il s'est écrasé, ou il est détruit au sol.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Ecrase {
    /// Son numéro.
    pub numero: u32,
    /// Son type.
    pub genre: IdAeronef,
    /// Où il est.
    pub pos: Pos,
    /// Son cap (rad).
    pub cap: f32,
}

/// L'épave d'un aéronef.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Epave {
    /// Le numéro qu'il avait.
    pub numero: u32,
    /// Son type.
    pub genre: IdAeronef,
    /// Où elle est.
    pub pos: Pos,
    /// Son cap (1/256 de tour).
    pub cap: u8,
    /// Tick où il s'est écrasé, ou a été détruit.
    pub depuis: u64,
}

/// Les épaves, par numéro croissant, [`MAX_EPAVES`] au plus.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Epaves(pub Vec<Epave>);

impl Epaves {
    /// Telles que les clients les voient.
    pub fn vues(&self) -> Vec<EpaveVue> {
        self.0.iter().map(|e| EpaveVue { numero: e.numero, genre: e.genre.0, pos: e.pos, cap: e.cap }).collect()
    }

    /// Une de plus ; au-delà de [`MAX_EPAVES`], la plus ancienne s'en va.
    fn ajouter(&mut self, e: Epave) {
        let Err(k) = self.0.binary_search_by_key(&e.numero, |x| x.numero) else { return };
        self.0.insert(k, e);
        if self.0.len() > MAX_EPAVES
            && let Some(vieille) = (0..self.0.len()).min_by_key(|&k| (self.0[k].depuis, self.0[k].numero))
        {
            self.0.remove(vieille);
        }
    }
}

/// Les aéronefs perdus depuis la dernière fois laissent leur épave, sauf dans l'eau (phase Mouvement, après les vols).
pub(super) fn recueillir(
    (tick, actives): (Res<Tick>, Res<TilesActives>),
    tiles: Query<&TileActive>,
    mut lus: MessageReader<Ecrase>,
    mut epaves: ResMut<Epaves>,
) {
    for x in lus.read() {
        let terrain = actives.0.get(&x.pos.tile).and_then(|&e| tiles.get(e).ok());
        let au_sec = terrain.zip(case(x.pos.local)).is_some_and(|(t, k)| t.terrain.passage[k] & P_EAU == 0);
        if au_sec {
            let (numero, genre, pos) = (x.numero, x.genre, x.pos);
            epaves.ajouter(Epave { numero, genre, pos, cap: cap_octet(x.cap), depuis: tick.0 });
        }
    }
}

/// Une fois par seconde, les épaves dont la place sert à un aéronef ou à une construction s'en vont (phase Mouvement).
pub(super) fn degager(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    aeronefs: Query<(&Aeronef, &Vol)>,
    constructions: Query<&Construction>,
    mut epaves: ResMut<Epaves>,
) {
    if !tick.0.is_multiple_of(PERIODE) || epaves.0.is_empty() {
        return;
    }
    let place = |genre| catalogue.aeronef(genre).map_or(0.0, rayon);
    let au_sol: Vec<(Pos, f32)> = aeronefs
        .iter()
        .filter(|(_, v)| matches!(v.phase, PhaseVol::Pose | PhaseVol::Taxi | PhaseVol::Roulage))
        .map(|(a, v)| (v.pos, place(a.genre)))
        .collect();
    let batie = |e: &Epave| {
        constructions.iter().filter(|c| c.pos.distance(e.pos) < PRES).any(|c| {
            let t = catalogue.construction(c.genre).filter(|t| t.ferme_le_passage());
            t.is_some_and(|t| Emprise::de(t, c.pos, c.cap).contient(e.pos, place(e.genre) / 2.0))
        })
    };
    let genee = |e: &Epave| au_sol.iter().any(|&(p, r)| p.distance(e.pos) < r + place(e.genre)) || batie(e);
    if epaves.0.iter().any(genee) {
        epaves.0.retain(|e| !genee(e));
    }
}

/// Au-delà (m), une construction ne touche pas une épave.
const PRES: f32 = 150.0;

crate::etat::format::sauver_struct!(Epave { numero, genre, pos, cap, depuis });
crate::etat::format::sauver_newtype!(Epaves);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_plus_ancienne_epave_cede_sa_place() {
        let e =
            |numero, depuis| Epave { numero, genre: IdAeronef(0), pos: Pos::new(100, 6800, 0.0, 0.0), cap: 0, depuis };
        let mut epaves = Epaves::default();
        (0..MAX_EPAVES as u32).rev().for_each(|n| epaves.ajouter(e(n, u64::from(n) % 7 + 1)));
        assert!(epaves.0.is_sorted_by_key(|x| x.numero) && epaves.0.len() == MAX_EPAVES);
        // Deux fois la même : une seule.
        epaves.ajouter(e(3, 900));
        assert_eq!(epaves.0.len(), MAX_EPAVES);
        epaves.ajouter(e(5000, 900));
        assert_eq!(epaves.0.len(), MAX_EPAVES);
        assert_eq!((epaves.0[0].numero, epaves.0[MAX_EPAVES - 1].numero), (1, 5000));
    }
}
