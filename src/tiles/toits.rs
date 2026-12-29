//! Hauteur des bâtiments, case par case (B-02) : par-dessus quoi une ligne de vue passe.
//!
//! Le passage d'une tile dit qu'un bâtiment ferme une case, pas jusqu'où il monte. Du haut d'une colline ou d'un
//! aéronef, on voit par-dessus une maison, pas à travers une tour.

use beta1_common::batiment;
use beta1_common::tile::sections::{Building, GRID, Polygon};

use super::terrain::CASE;

/// Hauteur (m) comptée pour ce qui ferme la vue sans être un bâtiment décrit, ou pour le bord d'un bâtiment de la tile
/// voisine : un étage et son toit.
pub const HAUTEUR_BATI: f32 = 8.0;

/// Mètres entiers par case (`j * 500 + i`), toit compris ; 0 : aucun bâtiment décrit n'y a son emprise. Vide sans
/// bâtiment.
pub(super) fn calculer(batiments: &[Building]) -> Vec<u8> {
    if batiments.is_empty() {
        return Vec::new();
    }
    let mut toits = vec![0u8; GRID * GRID];
    for b in batiments {
        let toit = b.roof_dm.map_or(0.0, |h| h as f32 / 10.0);
        // La conversion plafonne à 255 m : plus haut que tout immeuble du pays.
        let hauteur = (batiment::hauteur(b) + toit).round().max(1.0) as u8;
        b.polygons.iter().for_each(|p| couvrir(&mut toits, p, hauteur));
    }
    toits
}

/// Monte à `hauteur` les cases dont le centre est dans l'emprise, cours exclues : rangée par rangée, entre deux
/// traversées de son contour.
fn couvrir(toits: &mut [u8], emprise: &Polygon, hauteur: u8) {
    let centre = |k: usize| (k as f32 + 0.5) * CASE - 500.0;
    // Première case dont le centre est à `v` ou au-delà.
    let des = |v: f32| ((v + 500.0) / CASE - 0.5).ceil().clamp(0.0, GRID as f32) as usize;
    let ys = || emprise.iter().flatten().map(|p| p[1]);
    let (bas, haut) = (ys().fold(f32::INFINITY, f32::min), ys().fold(f32::NEG_INFINITY, f32::max));
    let mut traversees = Vec::new();
    for j in des(bas)..des(haut) {
        let y = centre(j);
        traversees.clear();
        for anneau in emprise {
            for (k, a) in anneau.iter().enumerate() {
                let b = anneau[(k + 1) % anneau.len()];
                if (a[1] > y) != (b[1] > y) {
                    traversees.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
        }
        traversees.sort_unstable_by(f32::total_cmp);
        for paire in traversees.as_chunks::<2>().0 {
            let [i0, i1] = paire.map(des);
            toits[j * GRID + i0..j * GRID + i1.max(i0)].iter_mut().for_each(|t| *t = hauteur.max(*t));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_immeuble_et_sa_cour() {
        let carre = |d: f32| vec![[-d, -d], [d, -d], [d, d], [-d, d]];
        let mut toits = vec![0u8; GRID * GRID];
        couvrir(&mut toits, &vec![carre(20.0), carre(6.0)], 18);
        let en = |x: f32, y: f32| toits[super::super::terrain::case([x, y]).unwrap()];
        assert_eq!([en(-15.0, 1.0), en(15.0, 1.0), en(1.0, 15.0)], [18; 3]);
        assert_eq!([en(1.0, 1.0), en(-25.0, 1.0), en(1.0, 25.0)], [0; 3], "la cour, puis dehors");
        // Une remise contre l'immeuble ne l'abaisse pas ; ce qui déborde de la tile est coupé.
        couvrir(&mut toits, &vec![carre(600.0)], 3);
        assert_eq!([toits[0], toits[GRID * GRID - 1]], [3, 3]);
        assert_eq!(toits[super::super::terrain::case([15.0, 1.0]).unwrap()], 18);
        assert!(calculer(&[]).is_empty());
    }
}
