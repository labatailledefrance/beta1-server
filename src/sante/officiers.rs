//! Présence des officiers (D-01, A-18) : un chef de section, un commandant d'unité ou un chef de corps fait, sur tout
//! soldat au sol à sa portée ([`TypeUnite::commandement`]), ce que le chef d'un groupe fait sur les siens. Peu importe
//! de quelle formation ils sont : dans la confusion d'un combat, on suit l'officier qu'on voit. Deux chefs n'aident pas
//! plus qu'un.
//!
//! [`TypeUnite::commandement`]: beta1_common::catalogue::TypeUnite::commandement

use std::collections::HashMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};

use super::{Lue, Personne, Registre, SUR_PLACE};
use crate::catalogue::Catalogue;
use crate::paquets::relever;

/// Un officier au sol, en état de commander.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Officier {
    numero: u32,
    pos: Pos,
    /// À quelle distance on le suit (m).
    portee: f32,
}

/// Officiers au sol, par tile : leur portée ne dépasse pas une demi-tile, on ne les cherche que dans les voisines.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Officiers(HashMap<TileId, Vec<Officier>>);

impl Officiers {
    /// Ceux du `registre`, s'il y a quelqu'un au sol parmi les personnes lues (`lues`) pour les voir.
    pub(super) fn presents(
        catalogue: &Catalogue,
        registre: &Registre,
        personnes: &Query<Personne>,
        lues: &[Lue],
    ) -> Officiers {
        let mut v = Officiers::default();
        if lues.iter().all(|l| l.mobile.is_none()) {
            return v;
        }
        let entites: Vec<Entity> = registre.officiers.values().copied().collect();
        let present = |&e: &Entity| {
            let (.., u, m, _, _, _, _, s) = personnes.get(e).ok()?;
            let portee = catalogue.unite(u.genre)?.commandement;
            let m = m.filter(|_| portee > 0.0 && s.peut_travailler())?;
            Some(Officier { numero: u.numero, pos: m.pos, portee })
        };
        for o in relever(&entites, SUR_PLACE, present) {
            v.ajouter(o);
        }
        v
    }

    fn ajouter(&mut self, o: Officier) {
        self.0.entry(o.pos.tile).or_default().push(o);
    }

    /// Un autre officier que `numero` est à portée de `pos`.
    pub(super) fn a_portee(&self, numero: u32, pos: Pos) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let TileId { ix, iy } = pos.tile;
        let voisines = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| TileId { ix: ix + dx, iy: iy + dy }));
        voisines.filter_map(|t| self.0.get(&t)).flatten().any(|o| o.numero != numero && o.pos.distance(pos) <= o.portee)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sa_portee_meme_d_une_tile_a_l_autre_mais_pas_lui_meme() {
        let bord = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [480.0, 0.0] };
        let mut o = Officiers::default();
        assert!(!o.a_portee(1, bord));
        o.ajouter(Officier { numero: 7, pos: bord, portee: 100.0 });
        let a = |d: f32| bord.offset([d, 0.0]).normalized();
        assert_ne!(a(90.0).tile, bord.tile);
        assert!(o.a_portee(1, a(90.0)) && o.a_portee(1, a(-90.0)));
        assert!(!o.a_portee(1, a(110.0)));
        assert!(!o.a_portee(7, bord), "il ne se commande pas lui-même");
        o.ajouter(Officier { numero: 8, pos: a(20.0), portee: 50.0 });
        assert!(o.a_portee(7, bord), "un autre officier le commande");
    }
}
