//! Recensement des colonies : combien ils sont, combien sont malades, et pourquoi (A-17).
//!
//! Relevé toutes les 10 s ([`relever`]), comme un tableau de bord tiré des dossiers plutôt que tenu à chaque
//! événement. Il sert aussi à qui en a besoin case par case : là où l'eau courante n'arrive pas, les **eaux usées**
//! restent dans la rue, d'autant plus que les logements y sont serrés.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Hygiene;

use super::{Colonies, PERIODE};
use crate::app::{Tick, secondes};
use crate::energie::Courant;
use crate::tiles::terrain::hectare;

/// Tick du relevé dans sa période.
const PHASE: u64 = secondes(3);

/// Les colons d'une commune.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colonie {
    /// Colons présents.
    pub colons: u32,
    /// Malades parmi eux, soignés ou non.
    pub malades: u32,
    /// Ceux qui ont un travail.
    pub travaillent: u32,
    /// Ce qui les rend malades, corps et froid à part.
    pub hygiene: Hygiene,
    /// Devant la porte d'un logement où quelqu'un est malade ; sinon, d'un logement.
    pub ou: Pos,
}

/// Dernier relevé des colonies.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Recensement {
    /// Par code de commune.
    pub communes: BTreeMap<u32, Colonie>,
    /// Colons sans eau courante, par tile et par case de 100 m ([`hectare`]).
    pub eaux_usees: BTreeMap<TileId, BTreeMap<u8, u32>>,
}

crate::etat::format::sauver_struct!(Colonie { colons, malades, travaillent, hygiene, ou });
crate::etat::format::sauver_struct!(Recensement { communes, eaux_usees });

impl Recensement {
    /// Communes dont une part `part` au moins des colons est malade, et où.
    pub fn epidemies(&self, part: f32) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let malades = self.communes.iter().filter(move |(_, c)| c.malades as f32 >= part * c.colons as f32);
        malades.map(|(commune, c)| (*commune, c.ou))
    }

    /// Colons dont les eaux usées restent dans la case de 100 m de `p`.
    pub(super) fn sans_egout(&self, p: Pos) -> u32 {
        let case = hectare(p.local).and_then(|k| self.eaux_usees.get(&p.tile)?.get(&(k as u8)));
        case.copied().unwrap_or(0)
    }
}

/// Relève les colonies (phase Tiles, avant qui les lit).
pub(super) fn relever(
    tick: Res<Tick>,
    (colonies, courant): (Res<Colonies>, Courant),
    mut recensement: ResMut<Recensement>,
) {
    if tick.0 % PERIODE != PHASE || colonies.est_vide() && recensement.communes.is_empty() {
        return;
    }
    let mut r = Recensement::default();
    for (t, h) in colonies.tiles() {
        for (_, f) in h.habites() {
            let ou = f.devant(t);
            let neuve = Colonie { colons: 0, malades: 0, travaillent: 0, hygiene: Hygiene::default(), ou };
            let c = r.communes.entry(f.commune).or_insert(neuve);
            if c.malades == 0 && f.malades > 0 {
                c.ou = ou;
            }
            c.colons += f.presents;
            c.malades += f.malades;
            c.travaillent += f.travaillent;
            c.hygiene = c.hygiene.avec(f.hygiene);
            if !courant.eau(f.commune)
                && let Some(k) = hectare(f.porte)
            {
                *r.eaux_usees.entry(t).or_default().entry(k as u8).or_insert(0) += f.presents;
            }
        }
    }
    recensement.set_if_neq(r);
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: TileId = TileId { ix: 146, iy: 6837 };

    #[test]
    fn les_communes_malades_et_les_rues_sans_egout() {
        let ou = |x: f32| Pos { tile: T, local: [x, 0.0] };
        let colonie =
            |colons, malades, x| Colonie { colons, malades, travaillent: 0, hygiene: Hygiene::default(), ou: ou(x) };
        let r = Recensement {
            communes: BTreeMap::from([(1, colonie(100, 9, 0.0)), (2, colonie(100, 10, 5.0)), (3, colonie(4, 0, 9.0))]),
            eaux_usees: BTreeMap::from([(T, BTreeMap::from([(55, 40)]))]),
        };
        assert_eq!(r.epidemies(0.1).collect::<Vec<_>>(), [(2, ou(5.0))]);
        assert_eq!([ou(50.0), ou(-50.0), ou(900.0)].map(|p| r.sans_egout(p)), [40, 0, 0]);
    }
}
