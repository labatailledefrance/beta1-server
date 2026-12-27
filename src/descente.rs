//! Mettre à terre ceux que porte un navire, un engin de débarquement ou un train : chacun sur une case découverte et libre
//! près du bord ([`Greve`]), jamais à la place d'un autre. Qui descend, et quand, chaque domaine en décide ; faute de
//! place, une unité reste à bord.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::Pos;

use crate::aeronefs::Debarque;
use crate::catalogue::Catalogue;
use crate::quais::MiseATerre;
use crate::tiles::greve::Greve;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{Mobile, Unite};

/// Ce qui est au sol à ce tick (position, véhicule), ceux qui viennent de descendre compris ; relevé au premier qui descend.
#[derive(Default)]
pub struct Occupees(Option<Vec<(Pos, bool)>>);

/// De quoi mettre des unités à terre.
#[derive(SystemParam)]
pub struct Descente<'w, 's> {
    catalogue: Res<'w, Catalogue>,
    actives: Res<'w, TilesActives>,
    tiles: Query<'w, 's, &'static TileActive>,
    au_sol: Query<'w, 's, (&'static Unite, &'static Mobile)>,
    debarques: MessageWriter<'w, Debarque>,
    a_terre: MessageWriter<'w, MiseATerre>,
}

impl<'w, 's> Descente<'w, 's> {
    /// Le sol autour.
    pub fn greve(&self) -> Greve<'_, 'w, 's> {
        Greve { actives: &self.actives, tiles: &self.tiles }
    }

    /// Met à terre celles d'`unites` (numéro, véhicule) qui trouvent une place devant `bord`, vers `cap` ; les rend, et où.
    pub fn descendre(
        &mut self,
        (bord, cap): (Pos, f32),
        unites: &[(u32, bool)],
        occupees: &mut Occupees,
    ) -> Vec<(u32, Pos)> {
        let au_sol = || self.au_sol.iter().map(|(u, m)| (m.pos, self.catalogue.est_vehicule(u.genre))).collect();
        let pris = occupees.0.get_or_insert_with(au_sol);
        let places = self.greve().places(bord, cap, unites, pris);
        for &(unite, pos) in &places {
            // Le contenant d'à côté ne prend pas la même place.
            pris.push((pos, unites.iter().any(|&(u, v)| u == unite && v)));
            self.debarques.write(Debarque { unite, pos });
            self.a_terre.write(MiseATerre { unite });
        }
        places
    }
}
