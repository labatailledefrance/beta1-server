//! Réseau routier en mémoire : graphe livré par la chaîne, hiérarchie CCH, une
//! métrique par classe d'itinéraire (A-07, P-09).
//!
//! La chaîne livre l'ordre de contraction (le calcul le plus long) ; ici, on
//! construit la structure une fois, puis on la personnalise par classe.
//! Analogie : la chaîne livre une table de routage agrégée, le serveur n'y
//! applique que ses métriques.
//!
//! France entière, mesurée sur srv : 14,9 M de nœuds, 18 M d'arêtes, 54 M
//! d'arcs CCH ; décodage 21 s, structure 20 s, 2,4 s par classe ; 8,8 Go.
//!
//! Depuis que la chaîne livre aussi la structure (`cch.bin`, format CCH_STRC
//! v1 de la crate `cch`, construite sur [`RoadGraph::csr`]), le serveur ne la
//! construit plus : il la lit le temps de personnaliser ses classes, puis ne
//! garde pour les requêtes qu'une projection en mémoire (mmap) du fichier,
//! hors du tas. Sans `cch.bin` (ancienne publication), il la construit.

use beta1_common::geo::Pos;
use beta1_common::graph::RoadGraph;
use std::path::Path;

use cch::bundle::{CchBundle, CchView};
use cch::{Cch, Metric};

use super::grille::{absolue, depuis_absolue};

use super::classes::{self, INFINI};
use crate::catalogue::{ClasseItineraire, IdItineraire};

/// Structure CCH des requêtes : construite dans le tas, ou projetée depuis `cch.bin`.
enum Structure {
    Tas(Box<Cch>),
    Fichier(CchBundle),
}

impl Structure {
    fn view(&self) -> CchView<'_> {
        match self {
            Structure::Tas(c) => c.view(),
            Structure::Fichier(b) => b.view(),
        }
    }
}

/// Lit `cch.bin` et vérifie qu'il est celui de `graphe` : nœuds, arcs d'entrée, ordre.
fn lire_structure(chemin: &Path, graphe: &RoadGraph) -> Result<Cch, String> {
    let c = Cch::load_struct(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
    if c.node_count() != graphe.node_count()
        || c.input_arc_to_cch_arc.len() != 2 * graphe.edge_count()
        || c.order != graphe.order
    {
        return Err(format!("{} : structure d'un autre graphe", chemin.display()));
    }
    Ok(c)
}

/// Chemin trouvé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chemin {
    /// Nœuds traversés, du départ à l'arrivée.
    pub noeuds: Vec<u32>,
    /// Arcs empruntés (`2e` : arête `e` dans le sens de numérisation, `2e + 1` : à rebours).
    pub arcs: Vec<u32>,
    /// Temps de parcours (ms).
    pub temps_ms: u64,
}

/// Réseau routier : immuable, partagé entre la simulation et les tâches de fond.
pub struct Reseau {
    /// Graphe livré.
    pub graphe: RoadGraph,
    /// Arcs sortants de chaque nœud (CSR) : `debut[n]..debut[n + 1]` dans `arcs`.
    debut: Vec<u32>,
    /// Arc (numéro `2e` ou `2e + 1`) à chaque position du CSR.
    arcs: Vec<u32>,
    cch: Structure,
    /// Par classe : poids de chaque arc (par numéro d'arc) et métrique personnalisée.
    metriques: Vec<(Vec<u32>, Metric)>,
    /// Arêtes par case de 250 m : (case, arête), triés (accroche d'une position).
    cases: Vec<(u64, u32)>,
    /// Composante connexe de chaque nœud (toutes routes, sans orientation).
    composante: Vec<u32>,
    /// Nœuds de chaque composante.
    taille: Vec<u32>,
}

/// Côté d'une case de l'index d'accroche, au 1/16 m.
const CELLULE: i64 = 250 * 16;

fn cle(i: i64, j: i64) -> u64 {
    ((i as i32 as u32 as u64) << 32) | (j as i32 as u32 as u64)
}

/// Point d'une arête le plus proche d'une position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Accroche {
    /// Arête.
    pub arete: u32,
    /// Segment de la géométrie (entre les points `segment` et `segment + 1`).
    pub segment: usize,
    /// Point accroché (1/16 m, global).
    pub point: [f64; 2],
    /// Distance parcourue depuis `u` le long de l'arête (m).
    pub abscisse: f64,
    /// Distance de la position au point (m).
    pub distance: f64,
}

/// Point d'un itinéraire routier : position, vitesse permise jusqu'à lui (m/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointRoute {
    /// Position.
    pub pos: Pos,
    /// Vitesse permise sur le tronçon qui y mène (m/s).
    pub vitesse: f32,
}

impl Reseau {
    /// Construit la hiérarchie et une métrique par classe (`classes` dans l'ordre du catalogue).
    pub fn construire(graphe: RoadGraph, classes: &[ClasseItineraire]) -> Reseau {
        Reseau::charger(graphe, classes, None).0
    }

    /// Comme [`Reseau::construire`], avec la structure de `cch` (`cch.bin` de la publication)
    /// si elle est lisible et faite pour ce graphe ; sinon construite. Rend aussi ce qui a
    /// empêché de la lire.
    pub fn charger(graphe: RoadGraph, classes: &[ClasseItineraire], cch: Option<&Path>) -> (Reseau, Option<String>) {
        let m = graphe.edge_count();
        // Même rangement des arcs qu'à la chaîne (`cch.bin`) : arc d'entrée = position.
        let (debut, tete, arcs) = graphe.csr();
        let (lue, refus) = match cch.map(|c| (c, lire_structure(c, &graphe))) {
            Some((c, Ok(s))) => (Some((c, s)), None),
            Some((_, Err(e))) => (None, Some(e)),
            None => (None, None),
        };
        let (fichier, structure) = match lue {
            Some((c, s)) => (Some(c), s),
            None => {
                let csr = cch::graph::Graph { first_out: debut.clone(), head: tete, weight: vec![1; 2 * m] };
                (None, Cch::build(&csr, &graphe.order))
            }
        };
        let cch = structure;
        // Une personnalisation par classe ; la partition par niveaux, qui ne dépend pas des
        // poids, est calculée une fois pour toutes.
        let personnalisation = cch.customizer();
        let metriques = classes
            .iter()
            .map(|c| {
                let w = classes::metrique(&graphe, c);
                let par_position: Vec<u32> = arcs.iter().map(|&a| w[a as usize]).collect();
                let metrique = personnalisation.customize(&par_position);
                (w, metrique)
            })
            .collect();
        drop(personnalisation);
        // Lue du fichier : les requêtes n'ont besoin que de sa projection en mémoire.
        let (cch, refus) = match fichier.map(CchBundle::open) {
            Some(Ok(b)) => (Structure::Fichier(b), refus),
            Some(Err(e)) => (Structure::Tas(Box::new(cch)), Some(format!("projection de cch.bin : {e}"))),
            None => (Structure::Tas(Box::new(cch)), refus),
        };
        let cases = index_des_cases(&graphe);
        let (composante, taille) = composantes(&graphe);
        (Reseau { graphe, debut, arcs, cch, metriques, cases, composante, taille }, refus)
    }

    /// Nombre de classes personnalisées.
    pub fn classes(&self) -> usize {
        self.metriques.len()
    }

    /// Poids de l'arc `a` pour la classe `c`.
    pub fn poids(&self, c: IdItineraire, a: u32) -> u32 {
        self.metriques[c.0 as usize].0[a as usize]
    }

    /// Plus court chemin (en temps) de `depart` à `arrivee`, pour la classe `c` ; `None` s'il n'y en a pas.
    pub fn chemin(&self, c: IdItineraire, depart: u32, arrivee: u32) -> Option<Chemin> {
        let (w, metrique) = self.metriques.get(c.0 as usize)?;
        let n = self.graphe.node_count() as u32;
        if depart >= n || arrivee >= n {
            return None;
        }
        let noeuds = super::requete::noeuds(&self.cch.view(), &metrique.view(), &self.graphe.order, depart, arrivee)?;
        let (temps_ms, arcs) = self.arcs_du_chemin(w, &noeuds)?;
        Some(Chemin { noeuds, arcs, temps_ms })
    }

    /// Arête de la classe `c` la plus proche de `p`, à moins de `rayon` m ; à
    /// égalité, la plus petite. Seules les arêtes praticables dans un sens au moins.
    pub fn accrocher(&self, c: IdItineraire, p: Pos, rayon: f64) -> Option<Accroche> {
        self.accrocher_dans(c, p, rayon, None)
    }

    /// Composante connexe d'une arête.
    fn composante_de(&self, e: u32) -> u32 {
        self.composante[self.graphe.u[e as usize] as usize]
    }

    /// Comme [`Reseau::accrocher`], à une arête de la composante `dans` si elle est donnée.
    fn accrocher_dans(&self, c: IdItineraire, p: Pos, rayon: f64, dans: Option<u32>) -> Option<Accroche> {
        let (w, _) = self.metriques.get(c.0 as usize)?;
        let a = absolue(p);
        let q = [a[0] * 16.0, a[1] * 16.0];
        let (ci, cj) = ((q[0] as i64).div_euclid(CELLULE), (q[1] as i64).div_euclid(CELLULE));
        let r = (rayon / 250.0).ceil() as i64;
        let mut best: Option<Accroche> = None;
        for dj in -r..=r {
            for di in -r..=r {
                let k = cle(ci + di, cj + dj);
                let d = self.cases.partition_point(|x| x.0 < k);
                for &(_, e) in self.cases[d..].iter().take_while(|x| x.0 == k) {
                    let eu = e as usize;
                    if w[2 * eu] >= INFINI && w[2 * eu + 1] >= INFINI {
                        continue;
                    }
                    if dans.is_some_and(|k| self.composante_de(e) != k) {
                        continue;
                    }
                    let pts = self.graphe.edge_points(eu);
                    let mut s = 0.0;
                    for (k, seg) in pts.windows(2).enumerate() {
                        let (ax, ay) = (f64::from(seg[0][0]), f64::from(seg[0][1]));
                        let (dx, dy) = (f64::from(seg[1][0]) - ax, f64::from(seg[1][1]) - ay);
                        let l2 = dx * dx + dy * dy;
                        let t =
                            if l2 > 0.0 { (((q[0] - ax) * dx + (q[1] - ay) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                        let m = [ax + dx * t, ay + dy * t];
                        let dist = (m[0] - q[0]).hypot(m[1] - q[1]) / 16.0;
                        let l = l2.sqrt();
                        let mieux = best.is_none_or(|b| dist < b.distance || (dist == b.distance && e < b.arete));
                        if mieux {
                            best = Some(Accroche {
                                arete: e,
                                segment: k,
                                point: m,
                                abscisse: (s + l * t) / 16.0,
                                distance: dist,
                            });
                        }
                        s += l;
                    }
                }
            }
        }
        best.filter(|b| b.distance <= rayon)
    }

    /// Itinéraire routier de `a` à `b` (accrochés à moins de `rayon` m) pour la
    /// classe `c` : points de la géométrie, du point accroché au départ au point
    /// accroché à l'arrivée. Les quatre combinaisons d'extrémités des deux arêtes
    /// sont comparées (P-26).
    pub fn itineraire(&self, c: IdItineraire, a: Pos, b: Pos, rayon: f64) -> Option<Vec<PointRoute>> {
        let (w, metrique) = self.metriques.get(c.0 as usize)?;
        let (mut x, mut y) = (self.accrocher(c, a, rayon)?, self.accrocher(c, b, rayon)?);
        // Deux bouts sur des morceaux du réseau qui ne se rejoignent pas (une piste
        // isolée, un parking) : chacun est réaccroché dans le morceau de l'autre, et
        // l'on garde le plus grand morceau atteignable des deux bouts.
        let (kx, ky) = (self.composante_de(x.arete), self.composante_de(y.arete));
        if kx != ky {
            let mut options = Vec::new();
            if let Some(x2) = self.accrocher_dans(c, a, rayon, Some(ky)) {
                options.push((self.taille[ky as usize], x2, y));
            }
            if let Some(y2) = self.accrocher_dans(c, b, rayon, Some(kx)) {
                options.push((self.taille[kx as usize], x, y2));
            }
            let (_, x2, y2) = options.into_iter().max_by_key(|o| o.0)?;
            (x, y) = (x2, y2);
        }
        let (ex, ey) = (x.arete as usize, y.arete as usize);
        let long = |e: usize| (f64::from(self.graphe.length_mm[e]) / 1000.0).max(0.01);
        // Part du temps de l'arc `arc` pour la fraction `f` de son arête.
        let part = |arc: usize, f: f64| (w[arc] < INFINI).then(|| (f64::from(w[arc]) * f.clamp(0.0, 1.0)) as u64);
        // (temps, arcs, départ vers v, arrivée depuis u, même arête)
        let mut best: Option<(u64, Vec<u32>, bool, bool, bool)> = None;
        if ex == ey {
            let avant = y.abscisse >= x.abscisse;
            if let Some(t) = part(2 * ex + usize::from(!avant), (y.abscisse - x.abscisse).abs() / long(ex)) {
                best = Some((t, Vec::new(), avant, avant, true));
            }
        }
        for vers_v in [true, false] {
            let f0 = if vers_v { 1.0 - x.abscisse / long(ex) } else { x.abscisse / long(ex) };
            let Some(t0) = part(2 * ex + usize::from(!vers_v), f0) else { continue };
            let n0 = if vers_v { self.graphe.v[ex] } else { self.graphe.u[ex] };
            for depuis_u in [true, false] {
                let f1 = if depuis_u { y.abscisse / long(ey) } else { 1.0 - y.abscisse / long(ey) };
                let Some(t1) = part(2 * ey + usize::from(!depuis_u), f1) else { continue };
                let n1 = if depuis_u { self.graphe.u[ey] } else { self.graphe.v[ey] };
                let (temps, arcs) = if n0 == n1 {
                    (0, Vec::new())
                } else {
                    let noeuds = super::requete::noeuds(&self.cch.view(), &metrique.view(), &self.graphe.order, n0, n1);
                    let Some(noeuds) = noeuds else { continue };
                    let Some(ch) = self.arcs_du_chemin(w, &noeuds) else { continue };
                    ch
                };
                let t = t0 + t1 + temps;
                if best.as_ref().is_none_or(|b| t < b.0) {
                    best = Some((t, arcs, vers_v, depuis_u, false));
                }
            }
        }
        let (_, arcs, vers_v, depuis_u, direct) = best?;
        let mut out = Vec::new();
        let vitesse = |e: usize, arc: usize| (self.graphe.length_mm[e] as f32 / w[arc].max(1) as f32).clamp(0.5, 40.0);
        let mut pousser = |q: [f64; 2], v: f32| {
            let pos = depuis_absolue(q[0] / 16.0, q[1] / 16.0);
            out.push(PointRoute { pos, vitesse: v });
        };
        let pt = |q: &[i32; 2]| [f64::from(q[0]), f64::from(q[1])];
        let px = self.graphe.edge_points(ex);
        let vx = vitesse(ex, 2 * ex + usize::from(!vers_v));
        pousser(x.point, vx);
        if direct {
            if vers_v {
                px[x.segment + 1..=y.segment.max(x.segment)].iter().for_each(|q| pousser(pt(q), vx));
            } else {
                px[y.segment + 1..=x.segment.max(y.segment)].iter().rev().for_each(|q| pousser(pt(q), vx));
            }
        } else {
            if vers_v {
                px[x.segment + 1..].iter().for_each(|q| pousser(pt(q), vx));
            } else {
                px[..=x.segment].iter().rev().for_each(|q| pousser(pt(q), vx));
            }
            for arc in arcs {
                let e = arc as usize / 2;
                let v = vitesse(e, arc as usize);
                let p = self.graphe.edge_points(e);
                if arc % 2 == 0 {
                    p.iter().skip(1).for_each(|q| pousser(pt(q), v));
                } else {
                    p.iter().rev().skip(1).for_each(|q| pousser(pt(q), v));
                }
            }
            let py = self.graphe.edge_points(ey);
            let vy = vitesse(ey, 2 * ey + usize::from(!depuis_u));
            if depuis_u {
                py[1..=y.segment].iter().for_each(|q| pousser(pt(q), vy));
            } else {
                py[y.segment + 1..py.len().saturating_sub(1)].iter().rev().for_each(|q| pousser(pt(q), vy));
            }
        }
        let vy = vitesse(ey, 2 * ey + usize::from(!depuis_u));
        pousser(y.point, vy);
        Some(out)
    }

    /// Arcs d'un chemin de nœuds et son temps : arc de poids minimal entre deux
    /// nœuds consécutifs, à égalité le plus petit numéro.
    fn arcs_du_chemin(&self, w: &[u32], noeuds: &[u32]) -> Option<(u64, Vec<u32>)> {
        let mut arcs = Vec::with_capacity(noeuds.len().saturating_sub(1));
        let mut temps = 0u64;
        for paire in noeuds.windows(2) {
            let (q, t) = (paire[0] as usize, paire[1]);
            let a = self.arcs[self.debut[q] as usize..self.debut[q + 1] as usize]
                .iter()
                .copied()
                .filter(|&a| self.tete(a) == t && w[a as usize] < INFINI)
                .min_by_key(|&a| (w[a as usize], a))?;
            temps += u64::from(w[a as usize]);
            arcs.push(a);
        }
        Some((temps, arcs))
    }

    /// Nœud d'arrivée de l'arc `a`.
    pub fn tete(&self, a: u32) -> u32 {
        let e = (a / 2) as usize;
        if a.is_multiple_of(2) { self.graphe.v[e] } else { self.graphe.u[e] }
    }
}

/// Composantes connexes du graphe (union-find, sans orientation) : numéro de la
/// composante de chaque nœud, nombre de nœuds de chaque composante.
fn composantes(g: &RoadGraph) -> (Vec<u32>, Vec<u32>) {
    let n = g.node_count();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn racine(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for e in 0..g.edge_count() {
        let (a, b) = (racine(&mut parent, g.u[e]), racine(&mut parent, g.v[e]));
        if a != b {
            parent[a.max(b) as usize] = a.min(b);
        }
    }
    let mut numero = vec![u32::MAX; n];
    let (mut composante, mut taille) = (vec![0u32; n], Vec::new());
    for x in 0..n as u32 {
        let r = racine(&mut parent, x) as usize;
        if numero[r] == u32::MAX {
            numero[r] = taille.len() as u32;
            taille.push(0);
        }
        composante[x as usize] = numero[r];
        taille[numero[r] as usize] += 1;
    }
    (composante, taille)
}

/// Arêtes traitées d'un tenant par une tâche de [`index_des_cases`].
const ARETES_PAR_TACHE: usize = 1 << 14;

/// Arêtes par case de 250 m traversée par leur géométrie, triées. En parallèle (France :
/// 18 millions d'arêtes) ; le tri final rend le même index quel que soit le découpage.
fn index_des_cases(g: &RoadGraph) -> Vec<(u64, u32)> {
    use rayon::prelude::*;
    let morceaux: Vec<Vec<(u64, u32)>> = (0..g.edge_count())
        .into_par_iter()
        .with_min_len(ARETES_PAR_TACHE)
        .fold(
            || (Vec::new(), Vec::new()),
            |(mut cases, mut vues), e| {
                cases_de(g, e, &mut vues, &mut cases);
                (cases, vues)
            },
        )
        .map(|(cases, _)| cases)
        .collect();
    let mut cases = morceaux.concat();
    cases.par_sort_unstable();
    cases
}

/// Ajoute à `cases` les cases de 250 m que traverse l'arête `e` (`vues` : de la place).
fn cases_de(g: &RoadGraph, e: usize, vues: &mut Vec<(i64, i64)>, cases: &mut Vec<(u64, u32)>) {
    vues.clear();
    for s in g.edge_points(e).windows(2) {
        let (p, q) = (s[0].map(i64::from), s[1].map(i64::from));
        // Un échantillon tous les demi-côtés : aucune case traversée n'est sautée.
        let k = (q[0] - p[0]).abs().max((q[1] - p[1]).abs()) / (CELLULE / 2) + 1;
        for t in 0..=k {
            let x = p[0] + (q[0] - p[0]) * t / k;
            let y = p[1] + (q[1] - p[1]) * t / k;
            vues.push((x.div_euclid(CELLULE), y.div_euclid(CELLULE)));
        }
    }
    vues.sort_unstable();
    vues.dedup();
    cases.extend(vues.iter().map(|&(i, j)| (cle(i, j), e as u32)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chemin de `n` arêtes de 600 m en dents de scie, chacune avec un point au milieu : assez
    /// d'arêtes pour que l'index soit découpé en plusieurs tâches.
    fn dents_de_scie(n: usize) -> RoadGraph {
        let noeud = |k: usize| [k as i64 * 9_600, (k % 7) as i64 * 4_000];
        let nodes: Vec<[i64; 2]> = (0..=n).map(noeud).collect();
        let points = (0..n)
            .flat_map(|e| {
                let (p, q) = (nodes[e], nodes[e + 1]);
                let milieu = [(p[0] + q[0]) / 2, (p[1] + q[1]) / 2 + 3_000];
                [p, milieu, q].map(|x| [x[0] as i32, x[1] as i32])
            })
            .collect();
        RoadGraph {
            nodes,
            u: (0..n as u32).collect(),
            v: (1..=n as u32).collect(),
            length_mm: vec![600_000; n],
            ids: (0..n as u64).collect(),
            first_rank: vec![0; n],
            attrs: vec![Default::default(); n],
            structure_of: vec![None; n],
            structures: Vec::new(),
            geometry_start: (0..=n as u32).map(|e| 3 * e).collect(),
            points,
            order: (0..=n as u32).collect(),
        }
    }

    #[test]
    fn index_des_cases_comme_arete_par_arete() {
        let g = dents_de_scie(5 * ARETES_PAR_TACHE + 123);
        let (mut attendu, mut vues) = (Vec::new(), Vec::new());
        for e in 0..g.edge_count() {
            cases_de(&g, e, &mut vues, &mut attendu);
        }
        attendu.sort_unstable();
        assert!(attendu.len() > 2 * g.edge_count(), "plusieurs cases par arête");
        assert_eq!(index_des_cases(&g), attendu);
    }
}
