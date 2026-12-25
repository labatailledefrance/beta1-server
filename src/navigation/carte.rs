//! Carte marine : où un navire passe, d'après les tiles de la publication (G-01, G-02).
//!
//! Les tiles côtières disent où est la mer, l'altitude du fond là où le relief la connaît et la
//! plus basse mer prédite. On en tire, au démarrage, la **sonde** de chaque maille de
//! [`MAILLE`] m : la profondeur à la plus basse mer de son point le moins profond, comme sur
//! une carte marine, dont les sondes sont réduites à la basse mer. Une route tracée dessus reste
//! praticable à toute heure de la marée. Faute de bathymétrie, une case de mer sans relief est
//! profonde (G-02).
//!
//! Au-delà des côtes, rien à détailler : une tile de pleine mer est **au large**, libre. Une
//! tile sans mer est **fermée**, comme les îles et les côtes étrangères (grisées, G-01), prises
//! au masque des terres du monde.

use std::collections::{HashMap, HashSet};

use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::geodesie;
use beta1_common::marees::Marees;
use beta1_common::monde::Monde;
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::passage::altitude_case;
use beta1_common::tile::sections::{self, GRID};
use beta1_common::tile::{self, SectionId, relief};

use crate::tiles::publication::Publication;

/// Mailles par côté de tile.
pub const COTE: usize = 20;
/// Côté d'une maille (m).
pub const MAILLE: f64 = TILE_SIZE as f64 / COTE as f64;
/// Cases de 2 m par côté de maille.
const CASES: usize = GRID / COTE;
/// Sonde d'une maille à terre, ou qui en touche.
pub const TERRE: u8 = 0;
/// Sonde d'une maille qui découvre à la plus basse mer.
pub const DECOUVRE: u8 = 1;
/// Sonde la plus grande : 25,4 m d'eau ou plus, ou un fond inconnu.
pub const PROFONDE: u8 = u8::MAX;
/// Écart aux dangers mesuré au plus (mailles) : 1,5 km. Au-delà, la mer est ouverte.
pub const LARGE: u8 = 30;
/// Un fond moins profond que cela à la plus basse mer est un danger dont un navire s'écarte (cm).
const FOND_DANGEREUX: i32 = 1000;
/// Une île étrangère est à plus de ce nombre de tiles de toute terre française : le masque du
/// monde, grossier, ne doit pas fermer la mer devant nos côtes.
const MARGE_ETRANGER: i32 = 3;

/// Mailles d'une tile côtière, ligne 0 au sud.
pub type Mailles = [u8; COTE * COTE];

/// Une tile côtière : la sonde de chaque maille, et son écart au danger le plus proche (terre,
/// estran, fond de moins de 10 m), en mailles, [`LARGE`] au plus.
#[derive(Debug, Clone, PartialEq)]
pub struct Cote {
    /// Sondes.
    pub sondes: Mailles,
    /// Écarts aux dangers.
    pub ecarts: Mailles,
}

/// Nature d'une tile pour la navigation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Nature<'a> {
    /// Pleine mer : libre, sans sonde.
    Large,
    /// Côtière.
    Cote(&'a Cote),
    /// À terre, ou étrangère.
    Fermee,
}

/// Carte marine de la publication.
#[derive(Debug, Default)]
pub struct CarteMarine {
    cotes: HashMap<TileId, Box<Cote>>,
    fermees: HashSet<TileId>,
    monde: Option<Monde>,
}

/// Sonde d'une profondeur à la plus basse mer (cm).
pub fn sonde(profondeur: i32) -> u8 {
    if profondeur <= 0 { DECOUVRE } else { (profondeur / 10 + 1).clamp(2, i32::from(PROFONDE)) as u8 }
}

/// Sonde qu'il faut à un tirant d'eau (m).
pub fn sonde_pour(tirant: f32) -> u8 {
    sonde((tirant * 100.0).ceil() as i32 + 9)
}

/// Mailles d'une tile, d'après ses cases : `mer` et `altitude` (cm) de chacune, et les niveaux
/// (cm) de la plus haute et de la plus basse mer. La moins profonde de ses cases l'emporte.
pub fn mailles(
    mer: impl Fn(usize) -> bool,
    altitude: impl Fn(usize) -> Option<i32>,
    (haute, basse): (i32, i32),
) -> Mailles {
    let mut m = [PROFONDE; COTE * COTE];
    for (k, s) in m.iter_mut().enumerate() {
        let (x, y) = (k % COTE * CASES, k / COTE * CASES);
        'maille: for j in y..y + CASES {
            for i in x..x + CASES {
                let c = j * GRID + i;
                let ici = match (altitude(c), mer(c)) {
                    (Some(a), _) if a < haute => sonde(basse - a),
                    (None, true) => PROFONDE,
                    _ => TERRE,
                };
                *s = ici.min(*s);
                if *s == TERRE {
                    break 'maille;
                }
            }
        }
    }
    m
}

impl CarteMarine {
    /// Carte d'une publication : ses tiles côtières sont lues par `threads` threads. Une tile
    /// illisible est fermée (elle arrêterait le serveur à son activation).
    pub fn ouvrir(p: &Publication, threads: usize) -> CarteMarine {
        let monde = std::fs::read(p.racine.join("monde.bin")).ok().and_then(|b| Monde::decode(&b).ok());
        let (mut a_lire, mut fermees) = (Vec::new(), HashSet::new());
        for t in p.national.tiles() {
            match (t.flags & 2 != 0, t.flags & (1 | 4) != 0) {
                (false, _) => {
                    fermees.insert(t.tile);
                }
                (true, true) => a_lire.push(t.tile),
                (true, false) => {}
            }
        }
        // Îles étrangères : de la mer pour nos tiles, de la terre pour le masque du monde, loin
        // de toute terre française.
        if let Some(m) = &monde {
            let terres: HashSet<TileId> =
                p.national.tiles().iter().filter(|t| t.flags & 1 != 0).map(|t| t.tile).collect();
            let loin = |t: TileId| {
                (-MARGE_ETRANGER..=MARGE_ETRANGER).all(|i| {
                    (-MARGE_ETRANGER..=MARGE_ETRANGER).all(|j| !terres.contains(&TileId { ix: t.ix + i, iy: t.iy + j }))
                })
            };
            let etrangeres = p.national.tiles().iter().filter(|t| t.flags & 3 == 2 && etranger(m, t.tile));
            fermees.extend(etrangeres.filter(|t| loin(t.tile)).map(|t| t.tile));
        }
        let threads = threads.clamp(1, 64);
        let lues: Vec<(TileId, Option<Mailles>)> = std::thread::scope(|s| {
            let parts: Vec<_> = (0..threads)
                .map(|k| {
                    let a_lire = &a_lire;
                    s.spawn(move || {
                        let part = a_lire.iter().skip(k).step_by(threads);
                        part.map(|&t| (t, lire(p, t))).collect::<Vec<_>>()
                    })
                })
                .collect();
            parts.into_iter().flat_map(|x| x.join().unwrap_or_default()).collect()
        });
        let (mut cotes, mut rives) = (HashMap::with_capacity(lues.len()), Vec::new());
        for (t, m) in lues {
            match m {
                Some(m) if m.iter().all(|&s| s == PROFONDE) => {}
                Some(m) if m.iter().any(|&s| s != TERRE) => {
                    cotes.insert(t, Box::new(m));
                }
                _ => {
                    fermees.insert(t);
                    rives.push(t);
                }
            }
        }
        CarteMarine::finir(cotes, (fermees, &rives), monde, threads)
    }

    /// Mesure les écarts aux dangers, une fois toutes les sondes connues. Les `rives` sont les tiles
    /// fermées qui ont de la mer, moins large qu'une maille : la grève suit leur bord, et la pleine mer
    /// commence dans la tile voisine.
    fn finir(
        sondes: HashMap<TileId, Box<Mailles>>,
        (fermees, rives): (HashSet<TileId>, &[TileId]),
        monde: Option<Monde>,
        threads: usize,
    ) -> CarteMarine {
        // Les tiles côtières, et celles de pleine mer à portée d'un danger : leur fond n'est pas
        // connu, mais on ne longe pas des cailloux comme on traverse un océan.
        let portee = (i32::from(LARGE) + COTE as i32 - 1) / COTE as i32;
        let voisines = sondes.keys().chain(rives).flat_map(|t| {
            (-portee..=portee).flat_map(move |i| (-portee..=portee).map(move |j| TileId { ix: t.ix + i, iy: t.iy + j }))
        });
        let mut tiles: Vec<TileId> = voisines.filter(|t| !fermees.contains(t)).collect();
        tiles.sort_unstable();
        tiles.dedup();
        let mesures: Vec<(TileId, Mailles)> = std::thread::scope(|s| {
            let parts: Vec<_> = (0..threads)
                .map(|k| {
                    let (tiles, sondes, fermees) = (&tiles, &sondes, &fermees);
                    s.spawn(move || {
                        let part = tiles.iter().skip(k).step_by(threads);
                        part.map(|&t| (t, ecarts(t, sondes, fermees))).collect::<Vec<_>>()
                    })
                })
                .collect();
            parts.into_iter().flat_map(|x| x.join().unwrap_or_default()).collect()
        });
        let mut sondes = sondes;
        let cotes = mesures
            .into_iter()
            .filter_map(|(t, ecarts)| {
                let sondes = match sondes.remove(&t) {
                    Some(s) => *s,
                    None if ecarts.iter().any(|&e| e < LARGE) => [PROFONDE; COTE * COTE],
                    None => return None,
                };
                Some((t, Box::new(Cote { sondes, ecarts })))
            })
            .collect();
        CarteMarine { cotes, fermees, monde }
    }

    /// Carte écrite à la main (essais) : tiles côtières et tiles fermées.
    pub fn a_la_main(cotes: impl IntoIterator<Item = (TileId, Mailles)>, fermees: &[TileId]) -> CarteMarine {
        let cotes = cotes.into_iter().map(|(t, m)| (t, Box::new(m))).collect();
        CarteMarine::finir(cotes, (fermees.iter().copied().collect(), &[]), None, 1)
    }

    /// Nombre de tiles côtières et de tiles fermées.
    pub fn taille(&self) -> (usize, usize) {
        (self.cotes.len(), self.fermees.len())
    }

    /// Nature de la tile `t`.
    pub fn nature(&self, t: TileId) -> Nature<'_> {
        if let Some(m) = self.cotes.get(&t) {
            return Nature::Cote(m);
        }
        if self.fermees.contains(&t) || self.monde.as_ref().is_some_and(|m| etranger(m, t)) && !self.proche(t) {
            return Nature::Fermee;
        }
        Nature::Large
    }

    /// Près d'une tile côtière : la mer y est la nôtre, quoi qu'en dise le masque du monde.
    fn proche(&self, t: TileId) -> bool {
        (-MARGE_ETRANGER..=MARGE_ETRANGER).any(|i| {
            (-MARGE_ETRANGER..=MARGE_ETRANGER).any(|j| self.cotes.contains_key(&TileId { ix: t.ix + i, iy: t.iy + j }))
        })
    }

    /// Un navire de ce gabarit flotte au point `p` à toute heure de la marée.
    pub fn sur(&self, p: Pos, g: super::Gabarit) -> bool {
        self.sonde(p) >= g.sonde()
    }

    /// Sonde au point `p`.
    pub fn sonde(&self, p: Pos) -> u8 {
        let p = p.normalized();
        match self.nature(p.tile) {
            Nature::Large => PROFONDE,
            Nature::Fermee => TERRE,
            Nature::Cote(m) => {
                let c = |x: f32| (((x + 500.0) / MAILLE as f32) as usize).min(COTE - 1);
                m.sondes[c(p.local[1]) * COTE + c(p.local[0])]
            }
        }
    }
}

/// Écart de chaque maille de la tile `t` au danger le plus proche, en mailles (distance de
/// Tchebychev) : deux passes sur la tile et une marge de [`LARGE`] mailles de ses voisines.
fn ecarts(t: TileId, sondes: &HashMap<TileId, Box<Mailles>>, fermees: &HashSet<TileId>) -> Mailles {
    const M: usize = LARGE as usize;
    const N: usize = COTE + 2 * M;
    let seuil = sonde(FOND_DANGEREUX);
    let mut d = [LARGE; N * N];
    const V: i32 = (M as i32 + COTE as i32 - 1) / COTE as i32;
    for dy in -V..=V {
        for dx in -V..=V {
            let v = TileId { ix: t.ix + dx, iy: t.iy + dy };
            let (cote, fermee) = (sondes.get(&v), fermees.contains(&v));
            if cote.is_none() && !fermee {
                continue;
            }
            for k in 0..COTE * COTE {
                let x = (dx * COTE as i32 + (k % COTE) as i32) + M as i32;
                let y = (dy * COTE as i32 + (k / COTE) as i32) + M as i32;
                let dedans = (0..N as i32).contains(&x) && (0..N as i32).contains(&y);
                if dedans && (fermee || cote.is_some_and(|c| c[k] < seuil)) {
                    d[y as usize * N + x as usize] = 0;
                }
            }
        }
    }
    let voisin = |d: &[u8; N * N], x: usize, y: usize, dx: i32, dy: i32| {
        let (x, y) = (x as i32 + dx, y as i32 + dy);
        let dedans = (0..N as i32).contains(&x) && (0..N as i32).contains(&y);
        if dedans { d[y as usize * N + x as usize].saturating_add(1) } else { LARGE }
    };
    for k in 0..N * N {
        let (x, y) = (k % N, k / N);
        for (dx, dy) in [(-1, 0), (-1, -1), (0, -1), (1, -1)] {
            d[k] = d[k].min(voisin(&d, x, y, dx, dy));
        }
    }
    for k in (0..N * N).rev() {
        let (x, y) = (k % N, k / N);
        for (dx, dy) in [(1, 0), (1, 1), (0, 1), (-1, 1)] {
            d[k] = d[k].min(voisin(&d, x, y, dx, dy));
        }
    }
    let mut m = [LARGE; COTE * COTE];
    for (k, e) in m.iter_mut().enumerate() {
        *e = d[(k / COTE + M) * N + k % COTE + M];
    }
    m
}

/// Terre étrangère au milieu de la tile, selon le masque du monde.
fn etranger(m: &Monde, t: TileId) -> bool {
    geodesie::geo_de(Pos { tile: t, local: [0.0; 2] }).is_some_and(|g| m.terre(g))
}

/// Mailles d'une tile de la publication ; `None` si elle est illisible.
fn lire(p: &Publication, t: TileId) -> Option<Mailles> {
    let octets = p.lire(t).ok()??;
    let d = tile::decode(&octets, true).ok()?;
    let occupation = d.section(SectionId::Occupation).ok()?;
    let occupation = match &occupation {
        Some(b) => Some(sections::occupation(b).ok()?.to_vec()),
        None => None,
    };
    let relief = match d.section(SectionId::Relief).ok()? {
        Some(b) => Some(relief::decode(&b, 2).ok()?),
        None => None,
    };
    let niveaux = p
        .marees
        .as_ref()
        .and_then(|m: &Marees| m.constantes(t))
        .map_or((0, 0), |c| (c.plus_haute_mer(), i32::from(c.niveau_moyen) + i32::from(c.plus_basse)));
    Some(mailles(
        |k| occupation.as_ref().is_none_or(|o| o[k] & OCC_SEA != 0),
        |k| relief.as_ref().and_then(|r| altitude_case(r, k)),
        niveaux,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sondes() {
        assert_eq!((sonde(-50), sonde(0), sonde(5), sonde(130)), (DECOUVRE, DECOUVRE, 2, 14));
        assert_eq!(sonde(100_000), PROFONDE);
        // Un tirant d'eau de 6,3 m ne passe pas sur 6,2 m d'eau, et passe sur 6,5 m.
        assert!(sonde(620) < sonde_pour(6.3) && sonde(650) >= sonde_pour(6.3));
    }

    #[test]
    fn la_moins_profonde_des_cases_l_emporte() {
        // De la mer sans relief, un rocher d'une case, un haut-fond, une terre basse que la
        // mer couvre à marée haute seulement.
        let altitude = |k: usize| match (k % GRID, k / GRID) {
            (10, 10) => Some(900),
            (60..75, 0..25) => Some(-500),
            (100..125, 0..25) => Some(200),
            _ => None,
        };
        let terre = |k: usize| (100..125).contains(&(k % GRID)) && k / GRID < 25 || k % GRID == 499;
        let m = mailles(|k| !terre(k), altitude, (350, -350));
        assert_eq!((m[0], m[1], m[2]), (TERRE, PROFONDE, sonde(150)));
        assert_eq!((m[4], m[19]), (DECOUVRE, TERRE), "l'estran découvre, la terre sans relief ferme");
        assert_eq!(m[COTE], PROFONDE);
    }

    #[test]
    fn ecarts_aux_dangers() {
        // Un rocher au coin sud-ouest d'une tile profonde ; à l'est, une tile fermée.
        let t = |ix| TileId { ix, iy: 6800 };
        let mut m = [PROFONDE; COTE * COTE];
        m[0] = TERRE;
        let c = CarteMarine::a_la_main([(t(100), m)], &[t(101)]);
        let Nature::Cote(x) = c.nature(t(100)) else { panic!() };
        assert_eq!((x.ecarts[0], x.ecarts[3], x.ecarts[5 * COTE + 2]), (0, 3, 5));
        assert_eq!((x.ecarts[COTE - 1], x.ecarts[10 * COTE + 12]), (1, 8), "la tile fermée compte aussi");
        assert_eq!(x.ecarts[19 * COTE + 5], 15);
        // La tile d'à côté, de pleine mer, est mesurée aussi ; celle qui est loin, non.
        let Nature::Cote(y) = c.nature(t(99)) else { panic!() };
        assert_eq!((y.sondes[0], y.ecarts[COTE - 1], y.ecarts[0]), (PROFONDE, 1, 20));
        assert_eq!(c.nature(t(95)), Nature::Large);
    }

    /// La grève suit le bord d'une tile : fermée, elle n'a pas de sonde, mais la mer qui la touche se
    /// sait près de la terre.
    #[test]
    fn une_rive_sans_sonde_est_un_danger() {
        let t = |iy| TileId { ix: 100, iy };
        let rive = t(6800);
        let c = CarteMarine::finir(HashMap::new(), (HashSet::from([rive]), &[rive]), None, 1);
        assert_eq!(c.nature(rive), Nature::Fermee);
        let Nature::Cote(x) = c.nature(t(6799)) else { panic!("la mer au sud longe la rive") };
        assert_eq!((x.sondes[0], x.ecarts[19 * COTE], x.ecarts[0]), (PROFONDE, 1, 20));
        assert_eq!(c.nature(t(6797)), Nature::Large);
    }

    #[test]
    fn natures() {
        let t = |ix, iy| TileId { ix, iy };
        let c = CarteMarine::a_la_main([(t(100, 6800), [DECOUVRE; COTE * COTE])], &[t(101, 6800)]);
        assert_eq!(c.nature(t(90, 6800)), Nature::Large);
        assert!(matches!(c.nature(t(99, 6800)), Nature::Cote(_)), "à portée d'un danger");
        assert_eq!(c.nature(t(101, 6800)), Nature::Fermee);
        assert_eq!(c.sonde(Pos::new(100, 6800, 499.0, -499.0)), DECOUVRE);
        assert_eq!(c.sonde(Pos::new(100, 6800, 501.0, 0.0)), TERRE);
        assert_eq!(c.sonde(Pos::new(100, 6800, -501.0, 0.0)), PROFONDE);
    }
}
