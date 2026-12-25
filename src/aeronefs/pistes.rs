//! Pistes que les cratères laissent aux avions (B-05, B-07).
//!
//! Un cratère ne supprime pas une piste, il la raccourcit : il en reste le plus long tronçon intact, avec
//! ses propres seuils. S'il ne suffit plus au roulage d'un avion, la piste est **coupée** pour lui : il
//! ne décolle ni ne se pose tant que le génie ne l'a pas comblée. Un chasseur repart donc d'une piste où
//! un gros porteur attend encore.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::piste::{MARGE, RefPiste};

use crate::catalogue::Catalogue;
use crate::explosions::Crateres;
use crate::tiles::terrain::Piste;
use crate::tiles::{TileActive, TilesActives};

/// Les pistes des tiles actives, telles que les cratères les laissent.
#[derive(SystemParam)]
pub struct Pistes<'w, 's> {
    /// Tiles actives.
    pub actives: Res<'w, TilesActives>,
    tiles: Query<'w, 's, &'static TileActive>,
    crateres: Res<'w, Crateres>,
    catalogue: Res<'w, Catalogue>,
}

/// Une piste, pour un avion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EtatPiste {
    /// Ce qu'il en utilise ; coupée, la piste entière, pour savoir où l'attendre.
    pub piste: Piste,
    /// Des cratères ne lui en laissent pas assez pour rouler.
    pub coupee: bool,
}

impl EtatPiste {
    /// La piste `entiere`, dont il `reste` un tronçon, pour un avion qui y roule `roulage` m. Intacte,
    /// elle n'est jamais coupée, même courte : son emplacement l'a acceptée.
    fn new(entiere: Piste, reste: Option<Piste>, roulage: f32) -> EtatPiste {
        let besoin = (roulage * MARGE).min(entiere.longueur);
        match reste.filter(|r| r.longueur >= besoin) {
            Some(piste) => EtatPiste { piste, coupee: false },
            None => EtatPiste { piste: entiere, coupee: true },
        }
    }
}

impl Pistes<'_, '_> {
    /// La piste `r` pour un avion qui y roule `roulage` m ; `None` si sa tile n'est pas lue.
    pub fn pour(&self, r: RefPiste, roulage: f32) -> Option<EtatPiste> {
        let tile = self.actives.0.get(&r.tile).and_then(|&e| self.tiles.get(e).ok())?;
        let p = *tile.terrain.pistes.get(usize::from(r.rang))?;
        Some(EtatPiste::new(p, self.reste(r, p), roulage))
    }

    /// Ce que les cratères laissent de ces pistes, sans celles qui n'en sont plus.
    pub fn entamees(&self, pistes: Vec<(RefPiste, Piste)>) -> Vec<(RefPiste, Piste)> {
        pistes.into_iter().filter_map(|(r, p)| Some((r, self.reste(r, p)?))).collect()
    }

    /// Le plus long tronçon intact de la piste `p`, rangée sous la référence `r`.
    fn reste(&self, r: RefPiste, p: Piste) -> Option<Piste> {
        let Some(regles) = self.catalogue.crateres() else { return Some(p) };
        let crateres = self.crateres.autour(p.milieu(r.tile), p.longueur).map(|c| (c.pos, c.rayon));
        p.utilisable(r.tile, crateres, regles.bande)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coupee_pour_un_gros_porteur_pas_pour_un_chasseur() {
        let p = Piste { centre: [0.0, 0.0], axe: [1.0, 0.0], longueur: 2000.0 };
        let reste = Piste { centre: [-400.0, 0.0], longueur: 1200.0, ..p };
        assert_eq!(EtatPiste::new(p, Some(reste), 1000.0), EtatPiste { piste: reste, coupee: false });
        assert_eq!(EtatPiste::new(p, Some(reste), 1100.0), EtatPiste { piste: p, coupee: true });
        assert_eq!(EtatPiste::new(p, None, 100.0), EtatPiste { piste: p, coupee: true });
        // Intacte, mais plus courte que ce que demande la marge : elle sert.
        assert_eq!(EtatPiste::new(p, Some(p), 1900.0), EtatPiste { piste: p, coupee: false });
    }
}
