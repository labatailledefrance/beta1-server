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

use beta1_common::graph::RoadGraph;
use cch::{Cch, Metric};

use super::classes::{self, INFINI};
use crate::catalogue::{ClasseItineraire, IdItineraire};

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
    cch: Cch,
    /// Par classe : poids de chaque arc (par numéro d'arc) et métrique personnalisée.
    metriques: Vec<(Vec<u32>, Metric)>,
}

impl Reseau {
    /// Construit la hiérarchie et une métrique par classe (`classes` dans l'ordre du catalogue).
    pub fn construire(graphe: RoadGraph, classes: &[ClasseItineraire]) -> Reseau {
        let (n, m) = (graphe.node_count(), graphe.edge_count());
        let mut debut = vec![0u32; n + 1];
        for e in 0..m {
            debut[graphe.u[e] as usize + 1] += 1;
            debut[graphe.v[e] as usize + 1] += 1;
        }
        for k in 0..n {
            debut[k + 1] += debut[k];
        }
        let mut curseur = debut.clone();
        let mut tete = vec![0u32; 2 * m];
        let mut arcs = vec![0u32; 2 * m];
        for a in 0..2 * m {
            let e = a / 2;
            let (q, t) = if a.is_multiple_of(2) { (graphe.u[e], graphe.v[e]) } else { (graphe.v[e], graphe.u[e]) };
            let p = curseur[q as usize] as usize;
            tete[p] = t;
            arcs[p] = a as u32;
            curseur[q as usize] += 1;
        }
        drop(curseur);
        let csr = cch::graph::Graph { first_out: debut.clone(), head: tete, weight: vec![1; 2 * m] };
        let cch = Cch::build(&csr, &graphe.order);
        drop(csr);
        let metriques = classes
            .iter()
            .map(|c| {
                let w = classes::metrique(&graphe, c);
                let par_position: Vec<u32> = arcs.iter().map(|&a| w[a as usize]).collect();
                let metrique = cch.customize(&par_position);
                (w, metrique)
            })
            .collect();
        Reseau { graphe, debut, arcs, cch, metriques }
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
        let noeuds = cch::path::node_path(&self.cch.view(), &metrique.view(), depart, arrivee)?;
        let mut arcs = Vec::with_capacity(noeuds.len().saturating_sub(1));
        let mut temps_ms = 0u64;
        for paire in noeuds.windows(2) {
            // Arc de poids minimal entre deux nœuds consécutifs ; à égalité, le plus petit numéro.
            let (q, t) = (paire[0] as usize, paire[1]);
            let a = self.arcs[self.debut[q] as usize..self.debut[q + 1] as usize]
                .iter()
                .copied()
                .filter(|&a| self.tete(a) == t && w[a as usize] < INFINI)
                .min_by_key(|&a| (w[a as usize], a))?;
            temps_ms += u64::from(w[a as usize]);
            arcs.push(a);
        }
        Some(Chemin { noeuds, arcs, temps_ms })
    }

    /// Nœud d'arrivée de l'arc `a`.
    pub fn tete(&self, a: u32) -> u32 {
        let e = (a / 2) as usize;
        if a.is_multiple_of(2) { self.graphe.v[e] } else { self.graphe.u[e] }
    }
}
