//! Où regardent les joueurs. Le monde ne prépare pour eux que ce qui est près d'une vue : la question se pose pour chaque
//! tile en feu ou habitée, et mille joueurs la rendraient chère s'il fallait la leur poser un par un.

use std::collections::HashMap;

use beta1_common::geo::{Pos, TileId};

/// Côté d'une cellule (tiles) : de l'ordre des portées demandées, pour n'en lire que quelques-unes.
const CELLULE: i32 = 8;

/// Centres des vues des joueurs connectés, rangés par cellules.
#[derive(Debug, Default)]
pub struct Regards {
    centres: Vec<Pos>,
    cellules: HashMap<(i32, i32), Vec<Pos>>,
}

/// La cellule de la tile `(ix, iy)`.
fn cellule(ix: i32, iy: i32) -> (i32, i32) {
    (ix.div_euclid(CELLULE), iy.div_euclid(CELLULE))
}

impl Regards {
    /// Celles de ces centres.
    pub fn new(centres: Vec<Pos>) -> Regards {
        let mut cellules: HashMap<(i32, i32), Vec<Pos>> = HashMap::new();
        for c in &centres {
            cellules.entry(cellule(c.tile.ix, c.tile.iy)).or_default().push(*c);
        }
        Regards { centres, cellules }
    }

    /// Centres de toutes les vues.
    pub fn centres(&self) -> &[Pos] {
        &self.centres
    }

    /// Une vue au moins est à moins de `rayon` du centre de `tile`.
    pub fn autour(&self, tile: TileId, rayon: f32) -> bool {
        let centre = Pos { tile, local: [0.0; 2] };
        // Une vue est à une demi-tile au plus du centre de la sienne.
        let n = (rayon / beta1_common::geo::TILE_SIZE).ceil() as i32 + 1;
        let (a, b) = (cellule(tile.ix - n, tile.iy - n), cellule(tile.ix + n, tile.iy + n));
        (a.0..=b.0)
            .flat_map(|x| (a.1..=b.1).map(move |y| (x, y)))
            .filter_map(|c| self.cellules.get(&c))
            .flatten()
            .any(|v| v.distance(centre) <= rayon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La même réponse qu'en regardant chaque vue, de part et d'autre des cellules et de l'origine.
    #[test]
    fn autour_comme_une_par_une() {
        let centres: Vec<Pos> = (0..40)
            .map(|k| Pos {
                tile: TileId { ix: (k * 37) % 61 - 30, iy: (k * 23) % 47 - 23 },
                local: [(k * 91 % 1000) as f32 - 500.0, (k * 57 % 1000) as f32 - 500.0],
            })
            .collect();
        let vues = Regards::new(centres.clone());
        assert_eq!(vues.centres(), centres);
        let mut pres = 0;
        for rayon in [600.0, 2_000.0, 6_500.0] {
            for (ix, iy) in (-36..36).flat_map(|x| (-28..28).map(move |y| (x, y))) {
                let tile = TileId { ix, iy };
                let attendu = centres.iter().any(|v| v.distance(Pos { tile, local: [0.0; 2] }) <= rayon);
                assert_eq!(vues.autour(tile, rayon), attendu, "{tile:?} à {rayon} m");
                pres += usize::from(attendu);
            }
        }
        assert!(pres > 100, "{pres}");
        assert!(!Regards::default().autour(TileId { ix: 0, iy: 0 }, 1e6));
    }
}
