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
//!
//! Le réseau se coupe (ponts détruits, cratères, B-05) : la topologie ne change pas, seules les
//! métriques des classes concernées, par personnalisation partielle ([`super::partielle`]), sur
//! des poids en pages copiées sur écriture ([`super::poids`]) : une nouvelle version du réseau
//! partage presque tout avec l'ancienne, que les itinéraires en cours continuent de lire.

use beta1_common::geo::Pos;
use beta1_common::graph::RoadGraph;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use cch::Cch;
use cch::bundle::{CchBundle, CchView};

use super::grille::{absolue, depuis_absolue};

use super::classes::{self, INFINI};
use super::enclaves::Enclaves;
use super::poids::{Metrique, Pages};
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

/// Topologie du réseau : ce qu'aucune coupure ne change.
struct Topologie {
    /// Graphe livré.
    graphe: RoadGraph,
    /// Classes d'itinéraire, dans l'ordre du catalogue.
    classes: Vec<ClasseItineraire>,
    /// Arcs sortants de chaque nœud (CSR) : `debut[n]..debut[n + 1]` dans `arcs`.
    debut: Vec<u32>,
    /// Arc (numéro `2e` ou `2e + 1`) à chaque position du CSR.
    arcs: Vec<u32>,
    cch: Structure,
    /// Arêtes par case de 250 m : (case, arête), triés (accroche d'une position).
    cases: Vec<(u64, u32)>,
    /// Composante connexe de chaque nœud (toutes routes, sans orientation).
    composante: Vec<u32>,
    /// Nœuds de chaque composante.
    taille: Vec<u32>,
}

/// Réseau routier : une version immuable, partagée entre la simulation et les tâches de fond ;
/// une coupure en fait une nouvelle ([`Reseau::couper`]), qui partage presque tout avec elle.
#[derive(Clone)]
pub struct Reseau {
    topo: Arc<Topologie>,
    /// Métrique de chaque classe, coupures comprises.
    metriques: Vec<Metrique>,
}

/// Où un bout d'itinéraire peut s'accrocher au réseau.
#[derive(Clone, Copy)]
pub struct Portee<'a> {
    /// Classe d'itinéraire : seules les arêtes qu'elle emprunte.
    pub classe: IdItineraire,
    /// Distance au plus (m).
    pub rayon: f64,
    /// Un obstacle empêche d'aller à pied du bout de l'itinéraire à la route : elle ne l'accroche pas.
    pub separes: &'a dyn Fn(Pos, Pos) -> bool,
}

impl Portee<'_> {
    /// Rien ne sépare de la route.
    fn libre(classe: IdItineraire, rayon: f64) -> Portee<'static> {
        Portee { classe, rayon, separes: &|_, _| false }
    }
}

/// Accroches essayées au plus par itinéraire : chaque échec écarte l'enclave d'un bout.
const ENCLAVES: usize = 6;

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

impl Accroche {
    /// Position du point accroché.
    pub fn pos(&self) -> Pos {
        depuis_absolue(self.point[0] / 16.0, self.point[1] / 16.0)
    }
}

/// Point d'un itinéraire routier : position, vitesse permise jusqu'à lui (m/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointRoute {
    /// Position.
    pub pos: Pos,
    /// Vitesse permise sur le tronçon qui y mène (m/s).
    pub vitesse: f32,
    /// Le tronçon qui y mène a une chaussée revêtue.
    pub revetue: bool,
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
                let m = personnalisation.customize(&par_position);
                Metrique { poids: Pages::new(&w), avant: Pages::new(&m.forward), arriere: Pages::new(&m.backward) }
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
        let classes = classes.to_vec();
        let topo = Topologie { graphe, classes, debut, arcs, cch, cases, composante, taille };
        (Reseau { topo: Arc::new(topo), metriques }, refus)
    }

    /// Graphe livré.
    pub fn graphe(&self) -> &RoadGraph {
        &self.topo.graphe
    }

    /// Nombre de classes personnalisées.
    pub fn classes(&self) -> usize {
        self.metriques.len()
    }

    /// Poids de l'arc `a` pour la classe `c` ; [`INFINI`] s'il est interdit ou coupé.
    pub fn poids(&self, c: IdItineraire, a: u32) -> u32 {
        self.metriques.get(c.0 as usize).map_or(INFINI, |m| m.poids[a as usize])
    }

    /// Métrique d'une classe (essais : comparaison avec une personnalisation complète).
    pub fn metrique(&self, c: IdItineraire) -> Option<&Metrique> {
        self.metriques.get(c.0 as usize)
    }

    /// Coupe ou rouvre des arêtes : `(arête, classes coupées)`, un bit par classe d'itinéraire
    /// (bit `k` : la classe `k` du catalogue) ; `0` rouvre l'arête à toutes. Les poids des arcs
    /// changés sont repris de la classe, puis chaque métrique touchée est repersonnalisée en
    /// partie. Rend le nombre de nœuds de la hiérarchie repris, toutes classes comprises.
    pub fn couper(&mut self, changes: &[(u32, u64)]) -> usize {
        let topo = &*self.topo;
        let (g, vue) = (&topo.graphe, topo.cch.view());
        let mut repris = 0;
        for (k, (c, m)) in topo.classes.iter().zip(&mut self.metriques).enumerate() {
            let mut bas = Vec::new();
            for &(e, masque) in changes {
                let eu = e as usize;
                let coupee = k < 64 && masque >> k & 1 == 1;
                let voulu = if coupee { (INFINI, INFINI) } else { classes::poids_arete(g, c, eu) };
                if (m.poids[2 * eu], m.poids[2 * eu + 1]) == voulu {
                    continue;
                }
                m.poids.set(2 * eu, voulu.0);
                m.poids.set(2 * eu + 1, voulu.1);
                let (ru, rv) = (vue.rank[g.u[eu] as usize], vue.rank[g.v[eu] as usize]);
                if ru != rv {
                    bas.push(ru.min(rv));
                }
            }
            if bas.is_empty() {
                continue;
            }
            let Metrique { poids, avant, arriere } = m;
            let base = |x: u32, z: u32| topo.poids_entre(poids, g.order[x as usize], g.order[z as usize]);
            repris += super::partielle::personnaliser(&vue, base, avant, arriere, bas);
        }
        repris
    }

    /// Plus court chemin (en temps) de `depart` à `arrivee`, pour la classe `c` ; `None` s'il n'y en a pas.
    pub fn chemin(&self, c: IdItineraire, depart: u32, arrivee: u32) -> Option<Chemin> {
        let m = self.metriques.get(c.0 as usize)?;
        let g = &self.topo.graphe;
        let n = g.node_count() as u32;
        if depart >= n || arrivee >= n {
            return None;
        }
        let noeuds = super::requete::noeuds(&self.topo.cch.view(), m, &g.order, depart, arrivee)?;
        let (temps_ms, arcs) = self.topo.arcs_du_chemin(&m.poids, &noeuds)?;
        Some(Chemin { noeuds, arcs, temps_ms })
    }

    /// Arête de la classe `c` la plus proche de `p`, à moins de `rayon` m ; à
    /// égalité, la plus petite. Seules les arêtes praticables dans un sens au moins.
    pub fn accrocher(&self, c: IdItineraire, p: Pos, rayon: f64) -> Option<Accroche> {
        self.accrocher_dans(&Portee::libre(c, rayon), p, None, |_| false)
    }

    /// Arêtes dont la géométrie passe à moins de `rayon` m de `p`, avec leur distance (m), par
    /// numéro croissant ; toutes, praticables ou non.
    pub fn aretes_pres(&self, p: Pos, rayon: f64) -> Vec<(u32, f64)> {
        let q = point_global(p);
        let mut v: Vec<u32> = self.topo.autour(q, rayon).collect();
        v.sort_unstable();
        v.dedup();
        v.into_iter()
            .filter_map(|e| {
                let a = self.topo.plus_proche(e, q);
                (a.distance <= rayon).then_some((e, a.distance))
            })
            .collect()
    }

    /// Composante connexe d'une arête.
    fn composante_de(&self, e: u32) -> u32 {
        self.topo.composante[self.topo.graphe.u[e as usize] as usize]
    }

    /// On va de `a` à `b` par la route, coupures à part : des arêtes d'une même composante passent à moins
    /// de `rayon` m de l'un et de l'autre (une île sans pont n'est reliée qu'à elle-même).
    pub fn relies(&self, a: Pos, b: Pos, rayon: f64) -> bool {
        let pres = |p: Pos| -> BTreeSet<u32> {
            self.aretes_pres(p, rayon).into_iter().map(|(e, _)| self.composante_de(e)).collect()
        };
        !pres(a).is_disjoint(&pres(b))
    }

    /// Comme [`Reseau::accrocher`], sans obstacle entre les deux, à une arête de la composante `dans` si
    /// elle est donnée, et jamais à une arête `exclue`.
    fn accrocher_dans(
        &self,
        ou: &Portee<'_>,
        p: Pos,
        dans: Option<u32>,
        exclue: impl Fn(u32) -> bool,
    ) -> Option<Accroche> {
        let (rayon, w) = (ou.rayon, &self.metriques.get(ou.classe.0 as usize)?.poids);
        let q = point_global(p);
        let mut best: Option<Accroche> = None;
        for e in self.topo.autour(q, rayon) {
            let eu = e as usize;
            if w[2 * eu] >= INFINI && w[2 * eu + 1] >= INFINI {
                continue;
            }
            if dans.is_some_and(|k| self.composante_de(e) != k) {
                continue;
            }
            let a = self.topo.plus_proche(e, q);
            let mieux = best.is_none_or(|b| a.distance < b.distance || (a.distance == b.distance && e < b.arete));
            if mieux && a.distance <= rayon && !exclue(e) && !(ou.separes)(p, a.pos()) {
                best = Some(a);
            }
        }
        best
    }

    /// Itinéraire routier de `a` à `b` (accrochés à moins de `rayon` m) pour la
    /// classe `c` : points de la géométrie, du point accroché au départ au point
    /// accroché à l'arrivée, et les arcs empruntés, ceux des deux bouts compris. Les quatre
    /// combinaisons d'extrémités des deux arêtes sont comparées (P-26).
    pub fn itineraire(&self, c: IdItineraire, a: Pos, b: Pos, rayon: f64) -> Option<(Vec<PointRoute>, Vec<u32>)> {
        self.itineraire_depuis(&Portee::libre(c, rayon), a, b)
    }

    /// Comme [`Reseau::itineraire`], ses deux bouts accrochés là où on peut aller à pied, et hors des enclaves de la classe :
    /// au pire, un bout de chemin hors de la route.
    pub fn itineraire_depuis(&self, ou: &Portee<'_>, a: Pos, b: Pos) -> Option<(Vec<PointRoute>, Vec<u32>)> {
        let mut enclaves = Enclaves::default();
        for _ in 0..ENCLAVES {
            let (x, y) = self.bouts(ou, &enclaves, a, b)?;
            let trouve = self.entre(ou.classe, x, y);
            if trouve.is_some() || !enclaves.chercher(self, ou.classe, x.arete, y.arete) {
                return trouve;
            }
        }
        None
    }

    /// Itinéraire d'un point accroché à un autre.
    fn entre(&self, c: IdItineraire, x: Accroche, y: Accroche) -> Option<(Vec<PointRoute>, Vec<u32>)> {
        let m = self.metriques.get(c.0 as usize)?;
        let (g, w) = (&self.topo.graphe, &m.poids);
        let (ex, ey) = (x.arete as usize, y.arete as usize);
        let long = |e: usize| (f64::from(g.length_mm[e]) / 1000.0).max(0.01);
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
            let n0 = if vers_v { g.v[ex] } else { g.u[ex] };
            for depuis_u in [true, false] {
                let f1 = if depuis_u { y.abscisse / long(ey) } else { 1.0 - y.abscisse / long(ey) };
                let Some(t1) = part(2 * ey + usize::from(!depuis_u), f1) else { continue };
                let n1 = if depuis_u { g.u[ey] } else { g.v[ey] };
                let (temps, arcs) = if n0 == n1 {
                    (0, Vec::new())
                } else {
                    let noeuds = super::requete::noeuds(&self.topo.cch.view(), m, &g.order, n0, n1);
                    let Some(noeuds) = noeuds else { continue };
                    let Some(ch) = self.topo.arcs_du_chemin(w, &noeuds) else { continue };
                    ch
                };
                let t = t0 + t1 + temps;
                if best.as_ref().is_none_or(|b| t < b.0) {
                    best = Some((t, arcs, vers_v, depuis_u, false));
                }
            }
        }
        let (_, arcs, vers_v, depuis_u, direct) = best?;
        let points = self.topo.points(w, (&x, vers_v), (&y, depuis_u), &arcs, direct);
        // Arcs des deux bouts, partiels, autour de ceux du milieu.
        let premier = (2 * ex + usize::from(!vers_v)) as u32;
        let dernier = (2 * ey + usize::from(!depuis_u)) as u32;
        let mut tous = Vec::with_capacity(arcs.len() + 2);
        tous.push(premier);
        if !direct {
            tous.extend(arcs);
            tous.push(dernier);
        }
        Some((points, tous))
    }

    /// Points d'accroche des deux bouts d'un itinéraire : dans un même morceau du réseau, hors des `enclaves`.
    fn bouts(&self, ou: &Portee<'_>, enclaves: &Enclaves, a: Pos, b: Pos) -> Option<(Accroche, Accroche)> {
        let depart = |dans| self.accrocher_dans(ou, a, dans, |e| enclaves.sans_sortie(self, ou.classe, e));
        let arrivee = |dans| self.accrocher_dans(ou, b, dans, |e| enclaves.sans_entree(self, ou.classe, e));
        let (x, y) = (depart(None)?, arrivee(None)?);
        // Deux bouts sur des morceaux du réseau qui ne se rejoignent pas (une piste
        // isolée, un parking) : chacun est réaccroché dans le morceau de l'autre, et
        // l'on garde le plus grand morceau atteignable des deux bouts.
        let (kx, ky) = (self.composante_de(x.arete), self.composante_de(y.arete));
        if kx == ky {
            return Some((x, y));
        }
        let mut options = Vec::new();
        if let Some(x2) = depart(Some(ky)) {
            options.push((self.topo.taille[ky as usize], x2, y));
        }
        if let Some(y2) = arrivee(Some(kx)) {
            options.push((self.topo.taille[kx as usize], x, y2));
        }
        options.into_iter().max_by_key(|o| o.0).map(|o| (o.1, o.2))
    }

    /// Nœud d'arrivée de l'arc `a`.
    pub fn tete(&self, a: u32) -> u32 {
        self.topo.tete(a)
    }

    /// Arcs qui partent du nœud `n`, interdits compris.
    pub(super) fn sortants(&self, n: u32) -> &[u32] {
        self.topo.sortants(n)
    }
}

/// Position en coordonnées globales au 1/16 m.
fn point_global(p: Pos) -> [f64; 2] {
    let a = absolue(p);
    [a[0] * 16.0, a[1] * 16.0]
}

impl Topologie {
    /// Arêtes des cases de 250 m à moins de `rayon` m du point `q` (1/16 m) ; une arête
    /// peut revenir plusieurs fois.
    fn autour(&self, q: [f64; 2], rayon: f64) -> impl Iterator<Item = u32> + '_ {
        let (ci, cj) = ((q[0] as i64).div_euclid(CELLULE), (q[1] as i64).div_euclid(CELLULE));
        let r = (rayon / 250.0).ceil() as i64;
        (-r..=r).flat_map(move |dj| {
            (-r..=r).flat_map(move |di| {
                let k = cle(ci + di, cj + dj);
                let d = self.cases.partition_point(|x| x.0 < k);
                self.cases[d..].iter().take_while(move |x| x.0 == k).map(|x| x.1)
            })
        })
    }

    /// Point de l'arête `e` le plus proche du point `q` (1/16 m).
    fn plus_proche(&self, e: u32, q: [f64; 2]) -> Accroche {
        let pts = self.graphe.edge_points(e as usize);
        let mut s = 0.0;
        let mut best: Option<Accroche> = None;
        for (k, seg) in pts.windows(2).enumerate() {
            let (ax, ay) = (f64::from(seg[0][0]), f64::from(seg[0][1]));
            let (dx, dy) = (f64::from(seg[1][0]) - ax, f64::from(seg[1][1]) - ay);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 { (((q[0] - ax) * dx + (q[1] - ay) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let m = [ax + dx * t, ay + dy * t];
            let distance = (m[0] - q[0]).hypot(m[1] - q[1]) / 16.0;
            let l = l2.sqrt();
            if best.is_none_or(|b| distance < b.distance) {
                best = Some(Accroche { arete: e, segment: k, point: m, abscisse: (s + l * t) / 16.0, distance });
            }
            s += l;
        }
        best.unwrap_or(Accroche { arete: e, segment: 0, point: q, abscisse: 0.0, distance: f64::INFINITY })
    }

    /// Points d'un itinéraire : du point accroché `x` (vers `v` ou non) au point accroché `y`
    /// (depuis `u` ou non), par les `arcs` du milieu ; `direct` : sur la même arête.
    fn points(
        &self,
        w: &Pages,
        (x, vers_v): (&Accroche, bool),
        (y, depuis_u): (&Accroche, bool),
        arcs: &[u32],
        direct: bool,
    ) -> Vec<PointRoute> {
        let g = &self.graphe;
        let (ex, ey) = (x.arete as usize, y.arete as usize);
        let mut out = Vec::new();
        let voie = |e: usize, arc: usize| {
            let v = (g.length_mm[e] as f32 / w[arc].max(1) as f32).clamp(0.5, 40.0);
            (v, classes::revetue(g.attrs[e].nature))
        };
        let mut pousser = |q: [f64; 2], (vitesse, revetue): (f32, bool)| {
            let pos = depuis_absolue(q[0] / 16.0, q[1] / 16.0);
            out.push(PointRoute { pos, vitesse, revetue });
        };
        let pt = |q: &[i32; 2]| [f64::from(q[0]), f64::from(q[1])];
        let px = g.edge_points(ex);
        let vx = voie(ex, 2 * ex + usize::from(!vers_v));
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
            for &arc in arcs {
                let e = arc as usize / 2;
                let v = voie(e, arc as usize);
                let p = g.edge_points(e);
                if arc % 2 == 0 {
                    p.iter().skip(1).for_each(|q| pousser(pt(q), v));
                } else {
                    p.iter().rev().skip(1).for_each(|q| pousser(pt(q), v));
                }
            }
            let py = g.edge_points(ey);
            let vy = voie(ey, 2 * ey + usize::from(!depuis_u));
            if depuis_u {
                py[1..=y.segment].iter().for_each(|q| pousser(pt(q), vy));
            } else {
                py[y.segment + 1..py.len().saturating_sub(1)].iter().rev().for_each(|q| pousser(pt(q), vy));
            }
        }
        let vy = voie(ey, 2 * ey + usize::from(!depuis_u));
        pousser(y.point, vy);
        out
    }

    /// Arcs d'un chemin de nœuds et son temps : arc de poids minimal entre deux
    /// nœuds consécutifs, à égalité le plus petit numéro.
    fn arcs_du_chemin(&self, w: &Pages, noeuds: &[u32]) -> Option<(u64, Vec<u32>)> {
        let mut arcs = Vec::with_capacity(noeuds.len().saturating_sub(1));
        let mut temps = 0u64;
        for paire in noeuds.windows(2) {
            let (q, t) = (paire[0], paire[1]);
            let a = self
                .sortants(q)
                .iter()
                .copied()
                .filter(|&a| self.tete(a) == t && w[a as usize] < INFINI)
                .min_by_key(|&a| (w[a as usize], a))?;
            temps += u64::from(w[a as usize]);
            arcs.push(a);
        }
        Some((temps, arcs))
    }

    /// Poids d'entrée de `p` vers `q` et de `q` vers `p` (nœuds du graphe) : le plus petit des
    /// arcs entre eux, [`INFINI`] s'il n'y en a pas (personnalisation partielle).
    fn poids_entre(&self, w: &Pages, p: u32, q: u32) -> (u32, u32) {
        let de = |p: u32, q: u32| {
            self.sortants(p).iter().filter(|&&a| self.tete(a) == q).map(|&a| w[a as usize]).min().unwrap_or(INFINI)
        };
        (de(p, q), de(q, p))
    }

    /// Arcs qui partent du nœud `n`.
    fn sortants(&self, n: u32) -> &[u32] {
        &self.arcs[self.debut[n as usize] as usize..self.debut[n as usize + 1] as usize]
    }

    /// Nœud d'arrivée de l'arc `a`.
    fn tete(&self, a: u32) -> u32 {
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
