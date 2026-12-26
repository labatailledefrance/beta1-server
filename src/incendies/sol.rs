//! **Le sol que lit le feu** (A-06) : le combustible de chaque case d'une tile, et sa pente, que le feu
//! monte bien plus vite qu'il ne la descend.
//!
//! Les flammes d'un front qui monte se couchent sur ce qui va brûler, et le sèchent : sa vitesse double
//! environ tous les 10° (règle de McArthur). En descente, elle baisse, sans passer sous la moitié
//! (Sullivan et coll., 2014, à vérifier). La pente est prise sur 20 m, l'échelle d'un front : ni un
//! talus ni un cratère n'y comptent.

use beta1_common::tile::sections::{CELLS, GRID};

use super::AUCUN;
use crate::tiles::terrain::{CASE, Terrain};

/// Côté d'une maille de pente (cases).
const COTE: usize = 10;
/// Mailles de pente par côté d'une tile.
const MAILLES: usize = GRID / COTE;
/// Pente (%) au-delà de laquelle la règle ne vaut plus : une falaise ne brûle pas dix fois plus vite.
const PENTE_MAX: f32 = 60.0;

/// Ce que le feu lit du sol d'une tile.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sol {
    /// Combustible de chaque case ([`AUCUN`] : rien ne brûle) ; vide tant que la tile n'est pas lue.
    combustible: Vec<u8>,
    /// Pente de chaque maille (%, vers l'est puis vers le nord) ; vide : tout est plat.
    pentes: Vec<[i8; 2]>,
}

impl Sol {
    /// Celui d'une tile qu'on n'a pas pu lire : rien n'y brûle.
    pub fn nu() -> Sol {
        Sol { combustible: vec![AUCUN; CELLS], pentes: Vec::new() }
    }

    /// Celui d'un terrain ; `table` : combustible de chaque classe de végétation.
    pub fn de(table: &[u8; 16], terrain: &Terrain) -> Sol {
        let combustible = beta1_common::allumage::combustibles(table, &terrain.occupation);
        Sol { combustible, pentes: if terrain.relief.is_some() { pentes(terrain) } else { Vec::new() } }
    }

    /// La tile est lue.
    pub fn lu(&self) -> bool {
        !self.combustible.is_empty()
    }

    /// Combustible de la case `k` ([`AUCUN`] tant que la tile n'est pas lue).
    pub fn combustible(&self, k: u32) -> u8 {
        self.combustible.get(k as usize).copied().unwrap_or(AUCUN)
    }

    /// Pente autour de la case `k` dans la direction `dir` (unitaire) : positive en montée.
    pub fn pente(&self, k: u32, dir: [f32; 2]) -> f32 {
        let (i, j) = (k as usize % GRID / COTE, k as usize / GRID / COTE);
        self.pentes.get(j * MAILLES + i).map_or(0.0, |p| (f32::from(p[0]) * dir[0] + f32::from(p[1]) * dir[1]) / 100.0)
    }
}

/// Pente de chaque maille, d'après l'altitude de ses quatre coins ; plate là où le relief manque.
fn pentes(terrain: &Terrain) -> Vec<[i8; 2]> {
    let pas = COTE as f32 * CASE;
    let coins: Vec<Option<f32>> = (0..=MAILLES)
        .flat_map(|j| (0..=MAILLES).map(move |i| [i as f32 * pas - 500.0, j as f32 * pas - 500.0]))
        .map(|p| terrain.altitude(p))
        .collect();
    let v: Vec<[i8; 2]> = (0..MAILLES * MAILLES)
        .map(|m| {
            let k = m / MAILLES * (MAILLES + 1) + m % MAILLES;
            let z = [coins[k], coins[k + 1], coins[k + MAILLES + 1], coins[k + MAILLES + 2]];
            let [Some(so), Some(se), Some(no), Some(ne)] = z else { return [0.0; 2] };
            [se + ne - so - no, no + ne - so - se].map(|x| (x / (2.0 * pas) * 100.0).round())
        })
        .map(|p| p.map(|x| x.clamp(-PENTE_MAX, PENTE_MAX) as i8))
        .collect();
    if v.iter().all(|p| *p == [0; 2]) { Vec::new() } else { v }
}

/// Ce que devient la vitesse du feu sur une pente, prise dans le sens où il va ; `facteur` : la règle du
/// catalogue.
pub(super) fn effet(facteur: f32, pente: f32) -> f32 {
    if pente == 0.0 {
        return 1.0;
    }
    let x = (facteur * pente.abs()).exp();
    if pente > 0.0 { x } else { x / (2.0 * x - 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_feu_monte_les_pentes() {
        // La règle de McArthur : deux fois plus vite tous les 10°.
        let degres = |x: f32| x.to_radians().tan();
        let montee = [0.0, 10.0, 20.0].map(|x| effet(3.9, degres(x)));
        assert!(montee[0] == 1.0 && (montee[1] - 2.0).abs() < 0.05 && (montee[2] - 4.0).abs() < 0.25, "{montee:?}");
        // En descente, moins vite, jamais moins de la moitié.
        let descente = [-1.0, -10.0, -30.0].map(|x| effet(3.9, degres(x)));
        assert!(descente.is_sorted_by(|a, b| a > b) && descente[0] < 1.0 && descente[2] > 0.5, "{descente:?}");
        assert_eq!(effet(0.0, 0.3), 1.0, "sans la règle, la pente ne change rien");
    }

    #[test]
    fn la_pente_selon_la_direction() {
        let mut pentes = vec![[0i8; 2]; MAILLES * MAILLES];
        pentes[MAILLES + 1] = [20, -10];
        let sol = Sol { combustible: vec![0; CELLS], pentes };
        let k = (15 * GRID + 12) as u32;
        assert_eq!(sol.pente(k, [1.0, 0.0]), 0.2);
        assert_eq!(sol.pente(k, [0.0, 1.0]), -0.1);
        assert_eq!(sol.pente(0, [1.0, 0.0]), 0.0, "la maille d'à côté est plate");
        assert_eq!(Sol::nu().pente(k, [1.0, 0.0]), 0.0);
        assert!(!Sol::default().lu() && Sol::nu().lu());
    }
}
