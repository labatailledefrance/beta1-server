//! Calcul d'un champ de distance, sur plusieurs threads.
//!
//! Les buts sont rangés par blocs de [`BLOC`] tiles de côté. Chaque thread prend un bloc après l'autre et propage ses
//! buts sur ses propres pages ; à la fin, la plus petite distance l'emporte. La plus courte distance d'une case à un
//! but est unique : le champ est le même, au bit près, quels que soient le nombre de threads et l'ordre des blocs
//! (A-12).
//!
//! Les tiles sont numérotées dans l'ordre et connaissent leurs voisines. Un tableau de la boîte qui les entoure serait
//! immense : une tile de Bretagne et une de La Réunion sont à des milliers de tiles l'une de l'autre.
//!
//! Presque toutes les cases ont leurs huit voisines dans leur tile : là, une voisine est à un écart fixe dans le tableau,
//! sans chercher sa tile ni sa rangée ([`Zone::autour_dedans`]). Seul le bord passe par le cas général.
//!
//! Personne n'attend ce calcul avant une demi-seconde : ses threads sont en retrait de la simulation, mais devant ceux des
//! joueurs ([`crate::priorite`]).
//!
//! Les distances faites, il en reste ce que lisent les zombies : pour chaque case, sa voisine la plus basse. La chercher ici,
//! une fois par case, évite à chaque zombie en chasse d'en relire une quinzaine à chaque tick.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use beta1_common::geo::TileId;
use beta1_common::tile::sections::GRID;

use super::{AUCUNE, Champ, G, INF, PAS, PORTEE, UNITE, VOISINS};
use crate::routes::grille::Grille;
use crate::tiles::terrain::{P_ZOMBIE, Terrain};

/// Côté d'un bloc de buts (tiles). Un champ déborde du sien de [`PORTEE`] : trop petit, les blocs refont le même travail.
const BLOC: i32 = 4;
/// Threads d'un calcul au plus : la moitié des cœurs laissés aux threads en retrait sur le serveur de référence (F-02).
const FILS: usize = 4;
/// Écart de chaque voisine ([`VOISINS`]) dans le tableau d'une tile.
const ECARTS: [isize; VOISINS.len()] = {
    let mut ecarts = [0; VOISINS.len()];
    let mut v = 0;
    while v < VOISINS.len() {
        ecarts[v] = (VOISINS[v].1 * G + VOISINS[v].0) as isize;
        v += 1;
    }
    ecarts
};

/// Distances d'un thread, une page par tile ; vide : aucune case atteinte.
type Pages = Vec<Vec<u16>>;

/// Une tile et le rang de ses voisines, sur 3 × 3 de l'ouest à l'est puis du sud au nord.
struct Tile<'a> {
    terrain: &'a Terrain,
    voisines: [Option<usize>; 9],
}

/// Case : rang de sa tile, indice dans la tile.
type Case = (usize, usize);

/// Cases à visiter, une file par distance entière, chacune en deux u32 : elles y passent par millions.
struct Seaux(Vec<Vec<(u32, u32)>>);

impl Seaux {
    fn ajouter(&mut self, d: u32, (s, k): Case) {
        self.0[d as usize].push((s as u32, k as u32));
    }
}

/// Distance au plus d'un champ.
const LIMITE: u32 = (PORTEE / UNITE) as u32;

/// La case `k` a toutes ses voisines dans sa tile.
fn interieure(k: usize) -> bool {
    let dedans = |x: usize| (1..GRID - 1).contains(&x);
    dedans(k % GRID) && dedans(k / GRID)
}

/// Les tiles du calcul.
struct Zone<'a> {
    rangs: BTreeMap<TileId, usize>,
    tiles: Vec<Tile<'a>>,
}

impl<'a> Zone<'a> {
    fn new(grille: &'a Grille) -> Zone<'a> {
        let rangs: BTreeMap<TileId, usize> = grille.terrains().keys().enumerate().map(|(s, &t)| (t, s)).collect();
        let tile = |(t, terrain): (&TileId, &'a std::sync::Arc<Terrain>)| {
            let voisine = |v: usize| TileId { ix: t.ix + v as i32 % 3 - 1, iy: t.iy + v as i32 / 3 - 1 };
            Tile { terrain, voisines: std::array::from_fn(|v| rangs.get(&voisine(v)).copied()) }
        };
        let tiles = grille.terrains().iter().map(tile).collect();
        Zone { rangs, tiles }
    }

    /// La case globale `c` ; aucune hors des tiles.
    fn case(&self, c: [i32; 2]) -> Option<Case> {
        let s = *self.rangs.get(&TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) })?;
        Some((s, (c[1].rem_euclid(G) * G + c[0].rem_euclid(G)) as usize))
    }

    /// La case à (`di`, `dj`) de `c`, un pas au plus.
    fn a_cote(&self, (s, k): Case, di: i32, dj: i32) -> Option<Case> {
        let (i, j) = ((k % GRID) as i32 + di, (k / GRID) as i32 + dj);
        if (0..G).contains(&i) && (0..G).contains(&j) {
            return Some((s, (j * G + i) as usize));
        }
        let v = (j.div_euclid(G) + 1) * 3 + i.div_euclid(G) + 1;
        Some((self.tiles[s].voisines[v as usize]?, (j.rem_euclid(G) * G + i.rem_euclid(G)) as usize))
    }

    fn passe(&self, (s, k): Case) -> bool {
        self.tiles[s].terrain.passage[k] & P_ZOMBIE != 0
    }

    /// Ce que coûte l'entrée sur une case, en plus du pas ; `None` : infranchissable.
    fn surcout(&self, (s, k): Case) -> Option<u32> {
        if self.passe((s, k)) {
            return Some(0);
        }
        let f = self.tiles[s].terrain.fermees.get(&(k as u32)).filter(|f| f.naturel & P_ZOMBIE != 0)?;
        Some(PAS * u32::from(f.obstacle.cout))
    }

    /// Propage les distances aux `sources` sur `pages`, qui en portent peut-être déjà d'autres (Dial : une file par
    /// distance entière).
    fn propager(&self, sources: &[Case], pages: &mut Pages) {
        let mut seaux = Seaux(vec![Vec::new(); LIMITE as usize + 1]);
        for &c in sources {
            if ecrire(pages, c, 0) {
                seaux.ajouter(0, c);
            }
        }
        for d in 0..=LIMITE {
            for (s, k) in std::mem::take(&mut seaux.0[d as usize]) {
                let c = (s as usize, k as usize);
                // Atteinte de plus près depuis qu'elle est en file.
                if u32::from(pages[c.0][c.1]) != d {
                    continue;
                }
                if interieure(c.1) {
                    self.autour_dedans(c, d, &mut pages[c.0], &mut seaux);
                } else {
                    self.autour_du_bord(c, d, pages, &mut seaux);
                }
            }
        }
    }

    /// Atteint les voisines de `c`, à la distance `d`, toutes dans sa tile, dont `page` porte les distances.
    fn autour_dedans(&self, (s, k): Case, d: u32, page: &mut [u16], seaux: &mut Seaux) {
        let passage = &self.tiles[s].terrain.passage;
        let ouverte = |ecart: i32| passage[k.wrapping_add_signed(ecart as isize)] & P_ZOMBIE != 0;
        for (&(di, dj, pas), &ecart) in VOISINS.iter().zip(&ECARTS) {
            let n = k.wrapping_add_signed(ecart);
            let au_mieux = d + pas;
            // D'abord ce qui écarte le plus de cases : trop loin, ou déjà atteinte d'aussi près.
            if au_mieux > LIMITE || u32::from(page[n]) <= au_mieux {
                continue;
            }
            // Pas de diagonale qui coupe un coin.
            if di != 0 && dj != 0 && !(ouverte(di) && ouverte(dj * G)) {
                continue;
            }
            let Some(nd) = self.surcout((s, n)).map(|plus| au_mieux + plus) else { continue };
            if nd <= LIMITE && nd < u32::from(page[n]) {
                page[n] = nd as u16;
                seaux.ajouter(nd, (s, n));
            }
        }
    }

    /// Le même, au bord de la tile : une voisine peut être dans une autre, ou dans aucune.
    fn autour_du_bord(&self, c: Case, d: u32, pages: &mut Pages, seaux: &mut Seaux) {
        for &(di, dj, pas) in &VOISINS {
            let Some(n) = self.a_cote(c, di, dj) else { continue };
            let au_mieux = d + pas;
            if au_mieux > LIMITE || pages[n.0].get(n.1).is_some_and(|&v| u32::from(v) <= au_mieux) {
                continue;
            }
            let ouverte = |di, dj| self.a_cote(c, di, dj).is_some_and(|c| self.passe(c));
            if di != 0 && dj != 0 && !(ouverte(di, 0) && ouverte(0, dj)) {
                continue;
            }
            let Some(nd) = self.surcout(n).map(|plus| au_mieux + plus).filter(|&nd| nd <= LIMITE) else { continue };
            if ecrire(pages, n, nd as u16) {
                seaux.ajouter(nd, n);
            }
        }
    }

    /// Distances des cases aux `sources` (cases globales), sur `fils` threads au plus.
    fn distances(&self, sources: &[[i32; 2]], fils: usize) -> Pages {
        let mut blocs: BTreeMap<[i32; 2], Vec<Case>> = BTreeMap::new();
        for &c in sources {
            if let Some(case) = self.case(c).filter(|&c| self.passe(c)) {
                blocs.entry(c.map(|x| x.div_euclid(BLOC * G))).or_default().push(case);
            }
        }
        let blocs: Vec<Vec<Case>> = blocs.into_values().collect();
        let suivant = AtomicUsize::new(0);
        let parts = repartir(fils.min(blocs.len()), || {
            let mut pages: Pages = vec![Vec::new(); self.tiles.len()];
            while let Some(b) = blocs.get(suivant.fetch_add(1, Ordering::Relaxed)) {
                self.propager(b, &mut pages);
            }
            pages
        });
        let mut parts = parts.into_iter();
        let mut pages = parts.next().unwrap_or_default();
        parts.for_each(|autres| fusionner(&mut pages, autres));
        pages
    }

    /// Le champ qui descend ces `distances`, sur `fils` threads au plus.
    fn descendre(&self, distances: &Pages, fils: usize) -> Champ {
        let tiles: Vec<(TileId, usize)> =
            self.rangs.iter().map(|(&t, &s)| (t, s)).filter(|&(_, s)| !distances[s].is_empty()).collect();
        let suivante = AtomicUsize::new(0);
        let parts = repartir(fils.min(tiles.len()), || {
            let mut pages = Vec::new();
            while let Some(&(t, s)) = tiles.get(suivante.fetch_add(1, Ordering::Relaxed)) {
                pages.push((t, self.page(distances, s).into()));
            }
            pages
        });
        Champ { pages: parts.into_iter().flatten().collect() }
    }

    /// Pour chaque case de la tile `s`, le rang de sa voisine la plus basse.
    fn page(&self, distances: &Pages, s: usize) -> Vec<u8> {
        let ici = &distances[s];
        let ailleurs = |(s, k): Case| distances[s].get(k).copied().unwrap_or(INF);
        let voisine = |(k, &d): (usize, &u16)| {
            if d == INF {
                AUCUNE
            } else if interieure(k) {
                plus_basse(d, |di, dj| ici[(k as i32 + dj * G + di) as usize])
            } else {
                plus_basse(d, |di, dj| self.a_cote((s, k), di, dj).map_or(INF, ailleurs))
            }
        };
        ici.iter().enumerate().map(voisine).collect()
    }
}

/// Rang dans [`VOISINS`] de la voisine la plus basse d'une case à la distance `d` ; [`AUCUNE`] au fond. `distance` : celle de
/// la case à (di, dj). Pas de diagonale qui coupe un coin.
fn plus_basse(d: u16, distance: impl Fn(i32, i32) -> u16) -> u8 {
    let mut meilleure = (d, AUCUNE);
    for (rang, &(di, dj, _)) in (0u8..).zip(&VOISINS) {
        let v = distance(di, dj);
        if v < meilleure.0 && (di == 0 || dj == 0 || (distance(di, 0) != INF && distance(0, dj) != INF)) {
            meilleure = (v, rang);
        }
    }
    meilleure.1
}

/// Fait `travailler` sur `fils` threads au plus, dont celui-ci, et rend la part de chacun. Un thread qui ne démarre pas
/// laisse la sienne aux autres.
fn repartir<T: Send>(fils: usize, travailler: impl Fn() -> T + Sync) -> Vec<T> {
    std::thread::scope(|s| {
        let aide = |_| std::thread::Builder::new().name("champ".into()).spawn_scoped(s, &travailler).ok();
        let aides: Vec<_> = (1..fils).filter_map(aide).collect();
        let mut parts = vec![travailler()];
        for a in aides {
            match a.join() {
                Ok(part) => parts.push(part),
                Err(e) => std::panic::resume_unwind(e),
            }
        }
        parts
    })
}

/// Écrit `d` sur la case si c'est mieux.
fn ecrire(pages: &mut Pages, (s, k): Case, d: u16) -> bool {
    let page = &mut pages[s];
    if page.is_empty() {
        *page = vec![INF; GRID * GRID];
    }
    let mieux = d < page[k];
    if mieux {
        page[k] = d;
    }
    mieux
}

/// Garde dans `pages` la plus petite distance de chaque case.
fn fusionner(pages: &mut Pages, autres: Pages) {
    for (p, a) in pages.iter_mut().zip(autres) {
        if p.is_empty() {
            *p = a;
        } else {
            p.iter_mut().zip(&a).for_each(|(v, &w)| *v = w.min(*v));
        }
    }
}

/// Champ des `sources` (cases globales de départ) sur les cases praticables par les zombies, jusqu'à [`PORTEE`].
pub fn calculer(grille: &Grille, sources: &[[i32; 2]]) -> Champ {
    calculer_avec(grille, sources, std::thread::available_parallelism().map_or(1, |n| n.get().min(FILS)))
}

/// Le même, sur `fils` threads au plus.
fn calculer_avec(grille: &Grille, sources: &[[i32; 2]], fils: usize) -> Champ {
    let zone = Zone::new(grille);
    zone.descendre(&zone.distances(sources, fils), fils)
}

/// Distance (unités de 0,2 m) de la case globale `c` aux `sources` ; [`INF`] : hors du champ.
#[cfg(test)]
pub(super) fn distance(grille: &Grille, sources: &[[i32; 2]], c: [i32; 2]) -> u16 {
    let zone = Zone::new(grille);
    let pages = zone.distances(sources, 1);
    zone.case(c).and_then(|(s, k)| pages[s].get(k).copied()).unwrap_or(INF)
}

#[cfg(test)]
mod tests {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    use std::sync::Arc;

    use super::*;
    use crate::tiles::terrain::{Obstacle, P_BATI, P_PIETON};

    /// Tiles à cheval sur quatre blocs, et une de La Réunion.
    const TILES: [TileId; 5] = [
        TileId { ix: 147, iy: 6_839 },
        TileId { ix: 148, iy: 6_839 },
        TileId { ix: 147, iy: 6_840 },
        TileId { ix: 148, iy: 6_840 },
        TileId { ix: 6_480, iy: 7_670 },
    ];

    /// Des murs semés partout, dont un bâti que la foule peut franchir.
    fn grille() -> Grille {
        let terrain = |t: &TileId| {
            let mut te = Terrain::mer(*t);
            for (k, p) in te.passage.iter_mut().enumerate() {
                let (i, j) = (k % GRID, k / GRID);
                let mur = (i / 7 + 3 * (j / 11) + t.ix as usize).is_multiple_of(4) && (i % 7 == 0 || j % 11 == 0);
                *p = if mur { P_BATI } else { P_PIETON | P_ZOMBIE };
            }
            let barricade: Vec<u32> = (0..GRID as u32).map(|j| j * GRID as u32 + 40).collect();
            te.fermer(&barricade, Obstacle { vue: false, hauteur: 110, cout: 12, allure: 0, porte: false });
            (*t, Arc::new(te))
        };
        Grille::new(TILES.iter().map(terrain).collect())
    }

    /// Dijkstra sans astuce, sur des cases globales.
    fn reference(g: &Grille, sources: &[[i32; 2]]) -> BTreeMap<[i32; 2], u32> {
        let passe = |c: [i32; 2]| g.passage(c) & P_ZOMBIE != 0;
        let mut file: BinaryHeap<_> = sources.iter().filter(|&&c| passe(c)).map(|&c| Reverse((0, c))).collect();
        let mut faites = BTreeMap::new();
        while let Some(Reverse((d, c))) = file.pop() {
            if faites.contains_key(&c) {
                continue;
            }
            faites.insert(c, d);
            for &(di, dj, pas) in &VOISINS {
                let n = [c[0] + di, c[1] + dj];
                let t = TileId { ix: n[0].div_euclid(G), iy: n[1].div_euclid(G) };
                let Some(te) = g.terrains().get(&t) else { continue };
                let k = (n[1].rem_euclid(G) * G + n[0].rem_euclid(G)) as u32;
                let plus = match te.fermees.get(&k) {
                    _ if passe(n) => 0,
                    Some(f) if f.naturel & P_ZOMBIE != 0 => PAS * u32::from(f.obstacle.cout),
                    _ => continue,
                };
                let coupe = di != 0 && dj != 0 && !(passe([n[0], c[1]]) && passe([c[0], n[1]]));
                if d + pas + plus <= (PORTEE / UNITE) as u32 && !coupe {
                    file.push(Reverse((d + pas + plus, n)));
                }
            }
        }
        faites
    }

    #[test]
    fn le_champ_ne_depend_pas_du_nombre_de_threads() {
        let g = grille();
        let case = |t: TileId, i: i32, j: i32| [t.ix * G + i, t.iy * G + j];
        let sources = [
            case(TILES[0], 480, 490),
            case(TILES[1], 30, 250),
            case(TILES[2], 200, 20),
            case(TILES[3], 5, 5),
            case(TILES[4], 250, 250),
        ];
        let attendu = reference(&g, &sources);
        let attendue = |c: [i32; 2]| attendu.get(&c).map_or(INF, |&d| d as u16);
        let zone = Zone::new(&g);
        for fils in [1, 2, 8] {
            let distances = zone.distances(&sources, fils);
            let champ = calculer_avec(&g, &sources, fils);
            assert_eq!(champ.pages.len(), TILES.len(), "{fils} threads");
            for ((&t, page), distances) in champ.pages.iter().zip(&distances) {
                for (k, (&d, &voisine)) in distances.iter().zip(page.iter()).enumerate() {
                    let c = case(t, (k % GRID) as i32, (k / GRID) as i32);
                    assert_eq!(d, attendue(c), "{fils} threads, case {c:?}");
                    let basse =
                        if d == INF { AUCUNE } else { plus_basse(d, |di, dj| attendue([c[0] + di, c[1] + dj])) };
                    assert_eq!(voisine, basse, "{fils} threads, case {c:?}");
                }
            }
        }
    }
}
