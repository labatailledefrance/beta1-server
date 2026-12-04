//! Terrain d'une tile pour la simulation : grille de passage de 500 × 500
//! cases de 2 m, occupation du sol, part de bâti (règles de P-26).
//!
//! Une tile ne dépend que de la publication : le moment où on la lit ne change
//! rien au résultat. Les modifications du terrain (cratères, murs, B-05)
//! viendront en différences, par-dessus.

use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::sections::{self, CELLS, GRID};
use beta1_common::tile::{self, SectionId};

/// Bits de passage d'une case, communs au serveur et au client (`beta1_common::tile::passage`).
pub use beta1_common::tile::passage::{P_BATI, P_EAU, P_PIETON, P_ZOMBIE};

/// Côté d'une case, en mètres.
pub const CASE: f32 = 2.0;

/// Une piste en dur d'aérodrome (BD TOPO) : un avion y décolle et y atterrit.
pub use beta1_common::piste::Piste;

/// Pistes en dur des 9 tiles autour de `p` qui sont lues, avec leur référence ; `terrain(t)` :
/// le terrain de la tile `t`, si elle est active.
pub fn pistes_autour<'a>(
    p: Pos,
    terrain: impl Fn(TileId) -> Option<&'a Terrain>,
) -> Vec<(beta1_common::piste::RefPiste, Piste)> {
    let mut v = Vec::new();
    for t in beta1_common::piste::tiles_autour(p.tile) {
        if let Some(x) = terrain(t) {
            v.extend(
                x.pistes
                    .iter()
                    .enumerate()
                    .map(|(k, q)| (beta1_common::piste::RefPiste { tile: t, rang: k as u16 }, *q)),
            );
        }
    }
    v
}

/// Terrain d'une tile, immuable.
#[derive(Debug, Clone, PartialEq)]
pub struct Terrain {
    /// Tile.
    pub id: TileId,
    /// La tile est dans les données ; sinon, mer.
    pub dans_les_donnees: bool,
    /// Passage de chaque case (bits `P_*`), indice `j * 500 + i`, j = 0 au sud.
    pub passage: Vec<u8>,
    /// Occupation du sol (`beta1_common::tile::sections::occupation`).
    pub occupation: Vec<u8>,
    /// Part de la tile couverte de bâti, de 0 à 1.
    pub part_bati: f32,
    /// Habitants initiaux.
    pub habitants: u32,
    /// Pistes en dur des aérodromes de la tile.
    pub pistes: Vec<Piste>,
}

/// Indice de la case d'une position locale (m, centrée sur la tile).
pub fn case(local: [f32; 2]) -> Option<usize> {
    let (i, j) = ((local[0] + 500.0) / CASE, (local[1] + 500.0) / CASE);
    let g = GRID as f32;
    ((0.0..g).contains(&i) && (0.0..g).contains(&j)).then(|| j as usize * GRID + i as usize)
}

impl Terrain {
    /// Tile hors des données : de la mer, où seul le zombie passe (jusqu'à l'estran, G-02).
    pub fn mer(id: TileId) -> Terrain {
        Terrain {
            id,
            dans_les_donnees: false,
            passage: vec![P_ZOMBIE | P_EAU; CELLS],
            occupation: vec![OCC_SEA; CELLS],
            part_bati: 0.0,
            habitants: 0,
            pistes: Vec::new(),
        }
    }

    /// Décode une tile ; vérifie son empreinte (un disque peut se corrompre).
    pub fn decoder(id: TileId, octets: &[u8]) -> Result<Terrain, String> {
        let t = tile::decode(octets, true).map_err(|_| "tile illisible ou empreinte fausse".to_owned())?;
        if t.header.tile() != Some(id) {
            return Err(format!("en-tête de la tile différent : {:?}", t.header.tile()));
        }
        let section = |s: SectionId| t.section(s).map_err(|_| format!("section {} illisible", s.name()));
        let occupation = match section(SectionId::Occupation)? {
            Some(b) => sections::occupation(&b).map_err(|_| "occupation invalide".to_owned())?.to_vec(),
            None => vec![OCC_SEA; CELLS],
        };
        let franchissable = match section(SectionId::Passable)? {
            Some(b) => Some(sections::passable(&b).map_err(|_| "franchissable invalide".to_owned())?),
            None => None,
        };
        let exclues = match section(SectionId::Zone)? {
            Some(b) => sections::zone(&b).map_err(|_| "zone invalide".to_owned())?.excluded,
            None => None,
        };
        let passage = beta1_common::tile::passage::calculer(&occupation, franchissable.as_ref(), exclues.as_ref());
        // Pistes en dur (lieux « Piste », nature « Piste en dur »), comme le client les voit.
        let pistes = match section(SectionId::Places)? {
            Some(b) => beta1_common::piste::pistes(&sections::places(&b).map_err(|_| "lieux invalides".to_owned())?),
            None => Vec::new(),
        };
        Ok(Terrain {
            id,
            dans_les_donnees: true,
            pistes,
            passage,
            occupation,
            part_bati: f32::from(t.header.built_share) / 65_535.0,
            habitants: t.header.inhabitants,
        })
    }

    /// Passage de la case (i, j).
    pub fn passage(&self, i: usize, j: usize) -> u8 {
        self.passage[j * GRID + i]
    }

    /// Nombre de cases qui ont tous les bits de `bits`.
    pub fn compter(&self, bits: u8) -> usize {
        self.passage.iter().filter(|p| *p & bits == bits).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases() {
        assert_eq!(case([-500.0, -500.0]), Some(0));
        assert_eq!(case([499.9, -500.0]), Some(499));
        assert_eq!(case([-500.0, -498.0]), Some(500));
        assert_eq!(case([499.9, 499.9]), Some(CELLS - 1));
        assert_eq!(case([500.0, 0.0]), None);
        assert_eq!(case([0.0, -500.1]), None);
    }

    #[test]
    fn mer() {
        let t = Terrain::mer(TileId { ix: 1, iy: 2 });
        assert_eq!(t.compter(P_ZOMBIE | P_EAU), CELLS);
        assert_eq!(t.compter(P_PIETON), 0);
    }
}
