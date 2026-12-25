//! Rampe arrière d'un avion de transport posé : où les véhicules attendent d'y monter, et où ils en descendent
//! (SYSTEMES, véhicules).
//!
//! Géométrie pure, commune à celui qui va monter (`unites`, qui y prend sa place dans la file) et à l'avion qui le prend
//! (`aeronefs::soute`).

use beta1_common::geo::Pos;

/// Du bout de la queue au pied de la rampe (m).
const RAMPE: f32 = 6.0;
/// Véhicules qui attendent en file derrière elle, au plus, et leur écart (m).
const FILE: usize = 5;
const ECART_FILE: f32 = 12.0;

/// La rampe d'un avion posé, derrière sa queue.
#[derive(Debug, Clone, Copy)]
pub struct Rampe {
    /// Son pied.
    pub pied: Pos,
    /// Vers l'arrière de l'avion (vecteur unitaire).
    arriere: [f32; 2],
}

impl Rampe {
    /// Celle d'un avion long de `longueur` m, posé en `pos` au cap `cap`.
    pub fn de(pos: Pos, cap: f32, longueur: f32) -> Rampe {
        let arriere = [-cap.cos(), -cap.sin()];
        let d = longueur / 2.0 + RAMPE;
        Rampe { pied: pos.offset([arriere[0] * d, arriere[1] * d]).normalized(), arriere }
    }

    /// Où attend le véhicule de ce rang : en file derrière elle.
    pub fn place(&self, rang: usize) -> Pos {
        let d = rang.min(FILE - 1) as f32 * ECART_FILE;
        self.pied.offset([self.arriere[0] * d, self.arriere[1] * d]).normalized()
    }

    /// Du centre d'un avion long de `longueur` m au bout de la file (m).
    pub fn portee(longueur: f32) -> f32 {
        longueur / 2.0 + RAMPE + FILE as f32 * ECART_FILE
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::TileId;

    use super::*;

    #[test]
    fn la_file_part_du_pied_de_la_rampe() {
        let avion = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0, 0.0] };
        // Cap à l'est : la rampe est à l'ouest.
        let r = Rampe::de(avion, 0.0, 40.0);
        let ecart = |rang| avion.vector_to(r.place(rang));
        assert!((ecart(0)[0] + 26.0).abs() < 1e-3 && ecart(0)[1].abs() < 1e-3);
        assert!((ecart(1)[0] + 38.0).abs() < 1e-3);
        // Au-delà de la file, on attend à sa queue ; elle est à portée de l'avion.
        assert_eq!(r.place(4), r.place(9));
        assert!(avion.distance(r.place(9)) < Rampe::portee(40.0));
    }
}
