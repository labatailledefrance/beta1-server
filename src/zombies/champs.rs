//! Champs de distance : le chemin à pied des zombies vers leurs buts
//! (ZOMBIES.md, P-03, P-26).
//!
//! Un zombie qui court droit vers son but bute sur la première façade. Plutôt
//! qu'un A\* par zombie (des milliers par seconde), on calcule pour toute la
//! zone une **carte des distances à pied** jusqu'aux buts, sur la grille de
//! 2 m des tiles actives ; chaque zombie n'a plus qu'à descendre la pente,
//! comme l'eau qui suit le relief. C'est le principe d'une table de routage
//! calculée une fois pour tout le réseau, au lieu d'une recherche par paquet.
//!
//! Deux champs : un vers les buts des zombies **en chasse**, un vers ceux des
//! zombies **attirés** par un bruit, pour qu'un zombie attiré ne parte pas
//! vers une proie qu'il n'a pas vue. Les buts sont regroupés par cases de
//! [`REGROUPEMENT`] cases ; le champ s'arrête à [`PORTEE`]. Chaque champ est
//! recalculé toutes les secondes dans un thread, et repris au tick
//! `lancement + DELAI` (A-12) : le résultat ne dépend pas de la machine.
//!
//! **Obstacles** (A-05) : une construction ne ferme pas le champ, elle le rend plus long de son coût
//! de franchissement ([`crate::tiles::terrain::Obstacle::cout`]). La foule contourne quand le détour
//! est court ; sinon la pente la mène à l'obstacle, qu'elle frappe et franchit en s'entassant.
//!
//! Le champ mène au but le plus proche à pied, qui n'est pas toujours celui
//! du zombie ; à moins de [`DROIT`] de son but, ou hors du champ, le zombie va
//! droit. Les champs couvrent les tiles actives, dont la couronne : les 3 × 3
//! tiles autour de chaque unité sont actives, si bien qu'une proie est toujours à
//! plus d'un kilomètre d'une tile inactive, au-delà de [`PORTEE`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crossbeam_channel::{Receiver, bounded};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::TICKS_PER_SECOND;
use beta1_common::tile::sections::GRID;

use super::{Etat, Zombies};
use crate::app::Tick;
use crate::routes::grille::{Grille, case_globale, centre};
use crate::tiles::terrain::{CASE, P_ZOMBIE, Terrain};
use crate::tiles::{TileActive, TilesActives};

/// Distance infinie (case hors du champ ou infranchissable).
pub const INF: u16 = u16::MAX;
/// Portée d'un champ (m).
pub const PORTEE: f32 = 600.0;
/// Délai entre le lancement d'un champ et sa reprise (ticks) : 0,5 s.
pub const DELAI: u64 = TICKS_PER_SECOND as u64 / 2;
/// Période de recalcul (ticks) : 1 s ; les deux champs sont décalés d'une demi-période.
pub const PERIODE: u64 = TICKS_PER_SECOND as u64;
/// Buts regroupés par carrés de tant de cases (24 m).
pub const REGROUPEMENT: i32 = 12;
/// En deçà, le zombie va droit sur son but (m).
pub const DROIT: f32 = 15.0;
/// Rayon de recherche d'une case praticable pour un but (cases).
const ACCROCHE: i32 = 10;

const G: i32 = GRID as i32;
/// Coût d'un pas de 2 m, en ligne droite.
const PAS: u32 = 10;
/// Voisins : (di, dj, coût) ; [`PAS`] par pas de 2 m, soit 0,2 m par unité.
const VOISINS: [(i32, i32, u32); 8] =
    [(1, 0, PAS), (-1, 0, PAS), (0, 1, PAS), (0, -1, PAS), (1, 1, 14), (1, -1, 14), (-1, 1, 14), (-1, -1, 14)];
/// Mètres par unité de distance.
const UNITE: f32 = CASE / PAS as f32;

/// Champ de distance : une page de `GRID × GRID` distances par tile atteinte.
#[derive(Debug, Default, Clone)]
pub struct Champ {
    pages: BTreeMap<TileId, Arc<Vec<u16>>>,
}

impl Champ {
    /// Distance (unités de 0,2 m) de la case globale `c` ; [`INF`] hors du champ.
    pub fn valeur(&self, c: [i32; 2]) -> u16 {
        let t = TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) };
        self.pages.get(&t).map_or(INF, |p| p[(c[1].rem_euclid(G) * G + c[0].rem_euclid(G)) as usize])
    }

    /// Aucune case atteinte.
    pub fn est_vide(&self) -> bool {
        self.pages.is_empty()
    }

    /// Direction (unitaire) vers la case voisine la plus basse ; `None` hors
    /// du champ ou au fond. Pas de diagonale qui coupe un coin.
    pub fn pente(&self, p: Pos) -> Option<[f32; 2]> {
        let c = case_globale(p);
        let v = self.valeur(c);
        if v == INF {
            return None;
        }
        // Page de la case gardée en main : on ne relit la table qu'au bord de la tile.
        let t = TileId { ix: c[0].div_euclid(G), iy: c[1].div_euclid(G) };
        let page = self.pages.get(&t);
        let valeur = |q: [i32; 2]| {
            let (i, j) = (q[0] - t.ix * G, q[1] - t.iy * G);
            match page {
                Some(p) if (0..G).contains(&i) && (0..G).contains(&j) => p[(j * G + i) as usize],
                _ => self.valeur(q),
            }
        };
        let mut meilleur = (v, 0, 0);
        for &(di, dj, _) in &VOISINS {
            let w = valeur([c[0] + di, c[1] + dj]);
            let coin = di == 0 || dj == 0 || (valeur([c[0] + di, c[1]]) != INF && valeur([c[0], c[1] + dj]) != INF);
            if w < meilleur.0 && coin {
                meilleur = (w, di, dj);
            }
        }
        if (meilleur.1, meilleur.2) == (0, 0) {
            return None;
        }
        let d = p.vector_to(centre([c[0] + meilleur.1, c[1] + meilleur.2]));
        let n = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-3);
        Some([d[0] / n, d[1] / n])
    }
}

/// Calcule le champ des `sources` (case globale de départ) sur les cases
/// praticables par les zombies, jusqu'à [`PORTEE`] (Dial : une file par
/// distance entière, chaque case sortie une fois, dans un ordre fixe).
pub fn calculer(grille: &Grille, sources: &[[i32; 2]]) -> Champ {
    let terrains = grille.terrains();
    let (Some(x0), Some(x1)) = (terrains.keys().map(|t| t.ix).min(), terrains.keys().map(|t| t.ix).max()) else {
        return Champ::default();
    };
    let (y0, y1) = (terrains.keys().map(|t| t.iy).min().unwrap_or(0), terrains.keys().map(|t| t.iy).max().unwrap_or(0));
    // Tableau dense sur la boîte des tiles : des calculs d'indices, pas de recherche dans une table
    // (sauf devant une case fermée : est-ce un obstacle ?).
    let (l, h) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
    let mut tiles: Vec<Option<&Terrain>> = vec![None; l * h];
    for (t, te) in terrains {
        tiles[(t.iy - y0) as usize * l + (t.ix - x0) as usize] = Some(te);
    }
    let mut pages: Vec<Vec<u16>> = vec![Vec::new(); l * h];
    // (tile dans la boîte, case dans la tile) d'une case globale.
    let ou = |c: [i32; 2]| -> Option<(usize, usize)> {
        let (a, b) = (c[0].div_euclid(G) - x0, c[1].div_euclid(G) - y0);
        (a >= 0 && b >= 0 && (a as usize) < l && (b as usize) < h)
            .then(|| (b as usize * l + a as usize, (c[1].rem_euclid(G) * G + c[0].rem_euclid(G)) as usize))
    };
    let passe = |c: [i32; 2]| ou(c).is_some_and(|(s, k)| tiles[s].is_some_and(|t| t.passage[k] & P_ZOMBIE != 0));
    // Ce que coûte l'entrée sur une case, en plus du pas ; `None` : infranchissable.
    let surcout = |c: [i32; 2]| -> Option<u32> {
        let (s, k) = ou(c)?;
        let t = tiles[s]?;
        if t.passage[k] & P_ZOMBIE != 0 {
            return Some(0);
        }
        let f = t.fermees.get(&(k as u32)).filter(|f| f.naturel & P_ZOMBIE != 0)?;
        Some(PAS * u32::from(f.obstacle.cout))
    };
    let lim = (PORTEE / UNITE) as u32;
    let mut seaux: Vec<Vec<[i32; 2]>> = vec![Vec::new(); lim as usize + 15];
    let ecrire = |pages: &mut Vec<Vec<u16>>, c: [i32; 2], d: u16| -> bool {
        let Some((s, k)) = ou(c) else { return false };
        if pages[s].is_empty() {
            pages[s] = vec![INF; GRID * GRID];
        }
        if d < pages[s][k] {
            pages[s][k] = d;
            return true;
        }
        false
    };
    for &c in sources {
        if passe(c) && ecrire(&mut pages, c, 0) {
            seaux[0].push(c);
        }
    }
    for d in 0..=lim as usize {
        let seau = std::mem::take(&mut seaux[d]);
        for c in seau {
            let Some((s, k)) = ou(c) else { continue };
            if pages[s][k] as usize != d {
                continue;
            }
            for &(di, dj, cout) in &VOISINS {
                let n = [c[0] + di, c[1] + dj];
                let Some(plus) = surcout(n) else { continue };
                let nd = d as u32 + cout + plus;
                if nd > lim || (di != 0 && dj != 0 && (!passe([n[0], c[1]]) || !passe([c[0], n[1]]))) {
                    continue;
                }
                if ecrire(&mut pages, n, nd as u16) {
                    seaux[nd as usize].push(n);
                }
            }
        }
    }
    let mut champ = Champ::default();
    for (s, p) in pages.into_iter().enumerate() {
        if !p.is_empty() {
            let t = TileId { ix: x0 + (s % l) as i32, iy: y0 + (s / l) as i32 };
            champ.pages.insert(t, Arc::new(p));
        }
    }
    champ
}

/// Champ lancé, repris à son tick.
struct EnCours {
    pret_au: u64,
    recu: Receiver<Champ>,
    /// Cases des buts : de quoi le relancer à la reprise d'un instantané.
    sources: Vec<[i32; 2]>,
}

/// Ce qu'un instantané garde des champs : les cases des buts de ceux en service, et celles
/// des calculs en cours avec leur tick de reprise. Les champs se recalculent à l'identique
/// tant que le terrain n'a pas changé depuis leur lancement.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChampsSauves {
    /// Sources des deux champs en service (chasse, attirance) ; vide : champ vide.
    pub sources: [Vec<[i32; 2]>; 2],
    /// Calculs en cours : (tick de reprise, sources).
    pub en_cours: [Option<(u64, Vec<[i32; 2]>)>; 2],
}
crate::etat::format::sauver_struct!(ChampsSauves { sources, en_cours });

/// Les deux champs en service et ceux en cours de calcul.
#[derive(Resource, Default)]
pub struct Champs {
    /// Vers les buts des zombies en chasse.
    pub chasse: Arc<Champ>,
    /// Vers les buts des zombies attirés.
    pub attire: Arc<Champ>,
    en_cours: [Option<EnCours>; 2],
    /// Sources des deux champs en service.
    sources: [Vec<[i32; 2]>; 2],
}

impl Champs {
    /// Ce qu'un instantané en garde.
    pub fn sauver(&self) -> ChampsSauves {
        ChampsSauves {
            sources: self.sources.clone(),
            en_cours: [0, 1].map(|k| self.en_cours[k].as_ref().map(|c| (c.pret_au, c.sources.clone()))),
        }
    }

    /// Champs d'un instantané, sur la `grille` des tiles reprises : ceux en service sont
    /// recalculés tout de suite, ceux en cours relancés pour le même tick.
    pub fn reprendre(s: &ChampsSauves, grille: &Grille) -> Champs {
        let champ = |sources: &Vec<[i32; 2]>| {
            Arc::new(if sources.is_empty() { Champ::default() } else { calculer(grille, sources) })
        };
        Champs {
            chasse: champ(&s.sources[0]),
            attire: champ(&s.sources[1]),
            en_cours: [0, 1].map(|k| {
                s.en_cours[k].as_ref().map(|(pret_au, sources)| EnCours {
                    pret_au: *pret_au,
                    recu: lancer(grille.clone(), sources.clone()),
                    sources: sources.clone(),
                })
            }),
            sources: s.sources.clone(),
        }
    }

    /// Champ suivi par un zombie dans cet état.
    pub fn de(&self, etat: Etat) -> Option<&Champ> {
        match etat {
            Etat::Errance => None,
            Etat::Chasse => Some(&self.chasse),
            Etat::Attire => Some(&self.attire),
        }
    }
}

/// Lance le calcul hors de la simulation ; sur place si aucun thread ne démarre.
fn lancer(grille: Grille, sources: Vec<[i32; 2]>) -> Receiver<Champ> {
    let (envoi, recu) = bounded(1);
    let tache = {
        let envoi = envoi.clone();
        let (grille, sources) = (grille.clone(), sources.clone());
        move || {
            let _ = envoi.send(calculer(&grille, &sources));
        }
    };
    if let Err(e) = std::thread::Builder::new().name("champ".into()).spawn(tache) {
        warn!("champs : thread impossible ({e}), calcul sur place");
        let _ = envoi.send(calculer(&grille, &sources));
    }
    recu
}

/// Reprend les champs arrivés à leur tick, puis lance ceux de cette période.
pub fn mettre_a_jour(
    tick: Res<Tick>,
    actives: Res<TilesActives>,
    tiles: Query<(&TileActive, &Zombies)>,
    mut champs: ResMut<Champs>,
) {
    let t = tick.0;
    for k in 0..2 {
        if champs.en_cours[k].as_ref().is_some_and(|c| c.pret_au <= t)
            && let Some(c) = champs.en_cours[k].take()
        {
            // Un calcul perdu (thread paniqué) laisse un champ vide : les zombies vont droit.
            let champ = Arc::new(c.recu.recv().unwrap_or_default());
            champs.sources[k] = c.sources;
            if k == 0 {
                champs.chasse = champ;
            } else {
                champs.attire = champ;
            }
        }
        if t % PERIODE != k as u64 * PERIODE / 2 || champs.en_cours[k].is_some() {
            continue;
        }
        let etat = if k == 0 { Etat::Chasse } else { Etat::Attire };
        // Buts regroupés, dans l'ordre des tiles puis des zombies : (carré, but).
        let mut buts: BTreeMap<[i32; 2], Pos> = BTreeMap::new();
        for &e in actives.0.values() {
            let Ok((_, z)) = tiles.get(e) else { continue };
            for zombie in z.liste.iter().filter(|z| z.etat == etat) {
                let c = case_globale(zombie.but);
                buts.entry([c[0].div_euclid(REGROUPEMENT), c[1].div_euclid(REGROUPEMENT)]).or_insert(zombie.but);
            }
        }
        if buts.is_empty() {
            let vide = Arc::new(Champ::default());
            champs.sources[k] = Vec::new();
            if k == 0 {
                champs.chasse = vide;
            } else {
                champs.attire = vide;
            }
            continue;
        }
        let grille = Grille::new(
            actives.0.iter().filter_map(|(id, &e)| tiles.get(e).ok().map(|(a, _)| (*id, a.terrain.clone()))).collect(),
        );
        // Un but sur un mur ou dans un bâtiment : la case praticable la plus proche.
        let sources: BTreeSet<[i32; 2]> =
            buts.into_values().filter_map(|p| grille.case_proche(p, ACCROCHE, P_ZOMBIE)).map(case_globale).collect();
        let sources: Vec<[i32; 2]> = sources.into_iter().collect();
        let recu = lancer(grille, sources.clone());
        champs.en_cours[k] = Some(EnCours { pret_au: t + DELAI, recu, sources });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::terrain::{Obstacle, P_BATI, P_PIETON};

    const T: TileId = TileId { ix: 146, iy: 6837 };

    /// Mur nord-sud en i = 250, de j = 200 à j = 300 : on passe au nord ou au sud.
    fn grille_avec_mur() -> Grille {
        let mut te = Terrain::mer(T);
        for j in 0..GRID {
            for i in 0..GRID {
                te.passage[j * GRID + i] =
                    if i == 250 && (200..=300).contains(&j) { P_BATI } else { P_PIETON | P_ZOMBIE };
            }
        }
        Grille::new([(T, Arc::new(te))].into_iter().collect())
    }

    #[test]
    fn le_champ_contourne_le_mur() {
        let g = grille_avec_mur();
        let source = [T.ix * G + 260, T.iy * G + 250];
        let champ = calculer(&g, &[source]);
        assert_eq!(champ.valeur(source), 0);
        // Juste de l'autre côté du mur : le détour par un bout du mur (≈ 220 m) au lieu de 20 m.
        let derriere = [T.ix * G + 240, T.iy * G + 250];
        let d = f32::from(champ.valeur(derriere)) * UNITE;
        assert!(d > 200.0 && d < 250.0, "{d} m");
        // Le mur lui-même et ce qui est au-delà de la portée ne sont pas atteints.
        assert_eq!(champ.valeur([T.ix * G + 250, T.iy * G + 250]), INF);
        // La pente, au pied du mur, longe le mur (nord ou sud) au lieu d'y foncer.
        let p = centre(derriere);
        let dir = champ.pente(p).unwrap();
        assert!(dir[1].abs() > 0.7, "{dir:?}");
        // En descendant la pente, on arrive à la source.
        let mut q = p;
        for _ in 0..2000 {
            let Some(d) = champ.pente(q) else { break };
            q = q.offset([d[0] * 1.0, d[1] * 1.0]);
            assert!(g.passe(q, P_ZOMBIE), "dans le mur en {q:?}");
        }
        assert!(case_globale(q) == source || q.distance(centre(source)) < 3.0, "{q:?}");
    }

    #[test]
    fn la_foule_contourne_ou_attaque_selon_le_cout() {
        // Le même mur, bâti : 20 m tout droit ou 220 m de détour.
        let champ = |cout: u16| {
            let mut te = Terrain::mer(T);
            te.passage.fill(P_PIETON | P_ZOMBIE);
            let mur: Vec<u32> = (200..=300).map(|j| j * GRID as u32 + 250).collect();
            te.fermer(&mur, Obstacle { vue: false, hauteur: 110, cout, allure: 0 });
            calculer(&Grille::new([(T, Arc::new(te))].into_iter().collect()), &[[T.ix * G + 260, T.iy * G + 250]])
        };
        let derriere = [T.ix * G + 240, T.iy * G + 250];
        // Quarante cases de rue (80 m) : on y va tout droit.
        let court = champ(40);
        assert!((f32::from(court.valeur(derriere)) * UNITE - 120.0).abs() < 0.1, "20 cases et 40 de plus");
        let dir = court.pente(centre(derriere)).unwrap();
        assert!(dir[0] > 0.9, "{dir:?}");
        // Deux cents cases (400 m) : le détour est plus court.
        let long = champ(200);
        let d = f32::from(long.valeur(derriere)) * UNITE;
        assert!(d > 200.0 && d < 250.0, "{d} m");
        assert!(long.pente(centre(derriere)).unwrap()[1].abs() > 0.7);
    }

    #[test]
    fn sans_source_ou_hors_des_tiles() {
        let g = grille_avec_mur();
        assert!(calculer(&g, &[]).est_vide());
        // Source hors des tiles actives : rien.
        assert!(calculer(&g, &[[0, 0]]).est_vide());
        assert_eq!(Champ::default().pente(centre([T.ix * G, T.iy * G])), None);
    }
}
