//! Placement des zombies d'une tile à son activation (P-04, P-26) : ceux de son compteur,
//! par lots de rangs ([`poser_rangs`]).
//!
//! Chaque essai est un hachage de (graine de la tile, rang du zombie, essai) :
//! le résultat ne dépend que de la tile, jamais de l'ordre ni du moment de
//! l'activation. Les zombies se placent de préférence près du bâti (12 m),
//! là où vivaient les habitants, et toujours sur une case de terre ouverte
//! aux piétons : jamais en mer ni dans une cour fermée (P-26 l'acceptait dans
//! ses derniers essais).
//!
//! Ceux qui viennent d'une tile inerte voisine ([`super::migration`]) se placent dans une bande le
//! long du bord par lequel ils entrent ([`au_bord`]).

use beta1_common::rng::{hash3, uniform};
use beta1_common::tile::sections::GRID;

use super::PAR_CASE;
use crate::tiles::terrain::{self, P_BATI, P_PIETON, P_ZOMBIE, Terrain};

/// Essais par zombie ; les premiers exigent la proximité du bâti.
const ESSAIS: u64 = 300;
const ESSAIS_PRES_DU_BATI: u64 = 200;
/// Proximité du bâti, en cases (6 cases = 12 m).
const PRES: i32 = 6;

/// Bords d'une tile : vers sa voisine de l'ouest, de l'est, du sud, du nord. En face du bord `b` : `b ^ 1`.
pub const BORDS: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
/// Largeur de la bande où se placent les zombies qui entrent par un bord (m, P-04).
const BANDE: f32 = 20.0;
/// Essais par zombie qui entre par un bord.
const ESSAIS_AU_BORD: u64 = 32;

/// Point à `fond` m du centre de la tile vers le bord `bord`, à `long` m de son milieu.
pub fn point_du_bord(bord: usize, long: f32, fond: f32) -> [f32; 2] {
    let (x, y) = BORDS[bord];
    if x != 0 { [x as f32 * fond, long] } else { [long, y as f32 * fond] }
}

/// Place d'un zombie qui entre par `bord` : (position locale, cap vers l'intérieur, case), sur la terre
/// ouverte, dans une case libre ; `None` s'il n'en trouve pas.
pub fn au_bord(terrain: &Terrain, occupation: &[u8], bord: usize, graine: u64) -> Option<([f32; 2], f32, usize)> {
    let (x, y) = BORDS[bord];
    (0..ESSAIS_AU_BORD).find_map(|essai| {
        let h = hash3(graine, bord as u64, essai);
        let long = (h & 0xFFFF) as f32 / 65_536.0 * 1000.0 - 500.0;
        // Jamais sur le bord même : il est à la voisine.
        let local = point_du_bord(bord, long, 500.0 - ((h >> 16 & 0xFFFF) + 1) as f32 / 65_536.0 * BANDE);
        let case = terrain::case(local)?;
        let ouverte = terrain.passage[case] & (P_ZOMBIE | P_PIETON) == P_ZOMBIE | P_PIETON;
        (ouverte && occupation[case] < PAR_CASE).then(|| (local, (-y as f32).atan2(-x as f32), case))
    })
}

/// Zombies placés : (position locale, cap), occupation des cases, zombies sans place.
pub struct Places {
    /// Position locale (m) et cap (radians) de chaque zombie placé, dans l'ordre des rangs.
    pub zombies: Vec<([f32; 2], f32)>,
    /// Zombies par case.
    pub occupation: Vec<u8>,
    /// Zombies sans place (comptés, jamais perdus).
    pub sans_place: u32,
}

/// Place `n` zombies sur `terrain`, hors des disques `degages` ((centre local, rayon) en m).
pub fn poser(terrain: &Terrain, n: u32, graine_tile: u64, degages: &[([f32; 2], f32)]) -> Places {
    let mut p = Places { zombies: Vec::with_capacity(n as usize), occupation: vec![0; GRID * GRID], sans_place: 0 };
    p.sans_place = poser_rangs(terrain, &mut p.occupation, &mut p.zombies, 0..u64::from(n), graine_tile, degages);
    p
}

/// Place les zombies de rangs `rangs` sur `terrain`, dans les cases libres d'`occupation`,
/// hors des disques `degages` ; les ajoute à `zombies` et rend le nombre de ceux qui n'ont
/// pas trouvé de place. Un lot de rangs donne le même placement qu'un seul appel sur tous
/// les rangs : l'activation se découpe en lots sans changer le résultat.
pub fn poser_rangs(
    terrain: &Terrain,
    occupation: &mut [u8],
    zombies: &mut Vec<([f32; 2], f32)>,
    rangs: std::ops::Range<u64>,
    graine_tile: u64,
    degages: &[([f32; 2], f32)],
) -> u32 {
    let mut sans_place = 0;
    let bati = |i: i32, j: i32| {
        (0..GRID as i32).contains(&i)
            && (0..GRID as i32).contains(&j)
            && terrain.passage(i as usize, j as usize) & P_BATI != 0
    };
    for rang in rangs {
        let mut place = None;
        for essai in 0..ESSAIS {
            let h = hash3(graine_tile, rang, essai);
            let a = (h & 0xFFFF) as f32 / 65_536.0;
            let b = (h >> 16 & 0xFFFF) as f32 / 65_536.0;
            let local = [a * 1000.0 - 500.0, b * 1000.0 - 500.0];
            let Some(c) = terrain::case(local) else { continue };
            let passage = terrain.passage[c];
            if passage & (P_ZOMBIE | P_PIETON) != P_ZOMBIE | P_PIETON || occupation[c] >= PAR_CASE {
                continue;
            }
            let degage = |&(o, r): &([f32; 2], f32)| (local[0] - o[0]).powi(2) + (local[1] - o[1]).powi(2) < r * r;
            if degages.iter().any(degage) {
                continue;
            }
            if essai < ESSAIS_PRES_DU_BATI {
                let (i, j) = ((c % GRID) as i32, (c / GRID) as i32);
                let pres = (-PRES..=PRES).any(|d| bati(i + d, j) || bati(i, j + d));
                // Loin du bâti : un essai sur 32 seulement est retenu.
                if !pres && h >> 32 & 31 != 0 {
                    continue;
                }
            }
            place = Some((local, uniform(h.rotate_left(17)) * std::f32::consts::TAU, c));
            break;
        }
        match place {
            Some((local, cap, c)) => {
                occupation[c] += 1;
                zombies.push((local, cap));
            }
            None => sans_place += 1,
        }
    }
    sans_place
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    #[test]
    fn jamais_en_mer() {
        let p = poser(&Terrain::mer(TileId { ix: 0, iy: 0 }), 100, 7, &[]);
        assert!(p.zombies.is_empty());
        assert_eq!(p.sans_place, 100);
    }

    #[test]
    fn capacite_des_cases_respectee() {
        // Une bande de terre de 2 cases sur 500 : 3 000 places, 5 000 zombies.
        let mut t = Terrain::mer(TileId { ix: 0, iy: 0 });
        t.passage[..2 * GRID].iter_mut().for_each(|p| *p = P_ZOMBIE | P_PIETON);
        let p = poser(&t, 5000, 7, &[]);
        assert!(p.occupation.iter().all(|o| *o <= PAR_CASE));
        assert_eq!(p.occupation.iter().map(|o| *o as usize).sum::<usize>(), p.zombies.len());
        assert_eq!(p.zombies.len() as u32 + p.sans_place, 5000);
        assert!(p.sans_place >= 2000);
    }

    #[test]
    fn meme_graine_meme_placement() {
        let mut t = Terrain::mer(TileId { ix: 0, iy: 0 });
        t.passage.iter_mut().for_each(|p| *p = P_ZOMBIE | P_PIETON);
        let (a, b) = (poser(&t, 50, 1, &[]), poser(&t, 50, 1, &[]));
        assert_eq!(a.zombies.len(), 50);
        assert_eq!(a.zombies, b.zombies);
        assert_ne!(a.zombies, poser(&t, 50, 2, &[]).zombies);
    }

    #[test]
    fn par_lots_comme_d_un_coup() {
        let mut t = Terrain::mer(TileId { ix: 0, iy: 0 });
        t.passage[..40 * GRID].iter_mut().for_each(|p| *p = P_ZOMBIE | P_PIETON);
        let entier = poser(&t, 1000, 9, &[]);
        let (mut occupation, mut zombies) = (vec![0; GRID * GRID], Vec::new());
        let mut sans_place = 0;
        for lot in [0..300, 300..301, 301..1000] {
            sans_place += poser_rangs(&t, &mut occupation, &mut zombies, lot, 9, &[]);
        }
        assert_eq!(zombies, entier.zombies);
        assert_eq!(occupation, entier.occupation);
        assert_eq!(sans_place, entier.sans_place);
    }

    #[test]
    fn le_long_du_bord() {
        let mut t = Terrain::mer(TileId { ix: 0, iy: 0 });
        assert_eq!(au_bord(&t, &vec![0; GRID * GRID], 0, 7), None, "en mer");
        t.passage.iter_mut().for_each(|p| *p = P_ZOMBIE | P_PIETON);
        for (bord, &(x, y)) in BORDS.iter().enumerate() {
            let mut occupation = vec![0; GRID * GRID];
            let mut colonnes = std::collections::BTreeSet::new();
            for k in 0..2000 {
                let (l, cap, case) = au_bord(&t, &occupation, bord, k).unwrap();
                occupation[case] += 1;
                let (fond, long) = if x != 0 { (l[0] * x as f32, l[1]) } else { (l[1] * y as f32, l[0]) };
                assert!((480.0..500.0).contains(&fond), "{l:?}");
                assert!(cap.cos() * (x as f32) + cap.sin() * (y as f32) < -0.99, "tourné vers l'intérieur");
                colonnes.insert((long / 100.0).floor() as i32);
            }
            assert_eq!(colonnes.len(), 10, "tout le long");
            assert!(occupation.iter().all(|o| *o <= PAR_CASE));
        }
    }

    #[test]
    fn disque_degage() {
        let mut t = Terrain::mer(TileId { ix: 0, iy: 0 });
        t.passage.iter_mut().for_each(|p| *p = P_ZOMBIE | P_PIETON);
        let p = poser(&t, 2000, 3, &[([100.0, -50.0], 80.0)]);
        assert_eq!(p.zombies.len(), 2000);
        assert!(p.zombies.iter().all(|(l, _)| (l[0] - 100.0).hypot(l[1] + 50.0) >= 80.0));
    }
}
