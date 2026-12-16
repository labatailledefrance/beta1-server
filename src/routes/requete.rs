//! Plus court chemin dans la hiérarchie (CCH), à coût proportionnel à la recherche.
//!
//! `cch::path::node_path` réserve à chaque appel six tableaux de la taille du graphe et en
//! revérifie tous les arcs : sur la France (15 millions de nœuds, 54 millions d'arcs), 0,3 s par
//! requête, quatre par itinéraire, et un convoi en lance une par véhicule. Or une recherche ne
//! touche que les **ancêtres** de ses deux bouts dans l'arbre d'élimination, quelques milliers de
//! nœuds. Ici, les étiquettes sont rangées le long de cette chaîne : comme ne lire d'un annuaire
//! que la branche où l'on cherche.
//!
//! Même recherche et mêmes départages que `node_path` (algorithme de RoutingKit, repris de la
//! crate `cch`, licence MIT) : les chemins sont identiques, les tests le vérifient.

use cch::INF_WEIGHT;
use cch::bundle::{CchView, INVALID_ID, MetricView};

/// Montée depuis un bout : ses ancêtres, et le plus court accès à chacun.
struct Montee {
    /// Le bout, puis ses ancêtres, rangs strictement croissants.
    chaine: Vec<u32>,
    /// Temps depuis le bout ([`INF_WEIGHT`] : pas atteint).
    temps: Vec<u32>,
    /// Par où l'on y monte : place dans la chaîne, et arc montant.
    par: Vec<(usize, u32)>,
}

/// Pas de nœud précédent : c'est le bout.
const BOUT: usize = usize::MAX;

impl Montee {
    fn new(cch: &CchView, poids: &[u32], bout: u32) -> Montee {
        let mut chaine = vec![bout];
        let mut x = bout;
        while cch.elimination_tree_parent[x as usize] != INVALID_ID {
            x = cch.elimination_tree_parent[x as usize];
            chaine.push(x);
        }
        let mut temps = vec![INF_WEIGHT; chaine.len()];
        let mut par = vec![(BOUT, 0); chaine.len()];
        temps[0] = 0;
        for i in 0..chaine.len() {
            let t = temps[i];
            if t == INF_WEIGHT {
                continue;
            }
            let x = chaine[i] as usize;
            for arc in cch.up_first_out[x]..cch.up_first_out[x + 1] {
                // Les voisins montants d'un nœud sont de ses ancêtres.
                let Ok(j) = chaine.binary_search(&cch.up_head[arc as usize]) else { continue };
                let essai = t.saturating_add(poids[arc as usize]);
                if essai < temps[j] {
                    (temps[j], par[j]) = (essai, (i, arc));
                }
            }
        }
        Montee { chaine, temps, par }
    }
}

/// Sens de parcours d'un arc montant.
#[derive(Clone, Copy)]
enum Sens {
    Montant,
    Descendant,
}

/// Ce qu'il faut pour développer un raccourci.
struct Developpement<'a> {
    cch: &'a CchView<'a>,
    metrique: &'a MetricView<'a>,
    /// Nœud de chaque rang.
    ordre: &'a [u32],
    noeuds: Vec<u32>,
}

impl Developpement<'_> {
    /// Développe l'arc montant `arc` de `x` à `y` (rangs) : s'il passe par un nœud plus bas, ses
    /// deux moitiés ; sinon c'est une route, et l'on note son premier nœud.
    fn arc(&mut self, sens: Sens, x: u32, y: u32, arc: u32) {
        let (c, m) = (self.cch, self.metrique);
        let bas = |n: u32| c.down_first_out[n as usize]..c.down_first_out[n as usize + 1];
        let (mut a, mut b) = (bas(x), bas(y));
        while !a.is_empty() && !b.is_empty() {
            let (za, zb) = (c.down_head[a.start as usize], c.down_head[b.start as usize]);
            if za < zb {
                a.start += 1;
                continue;
            }
            if zb < za {
                b.start += 1;
                continue;
            }
            let (vers_x, vers_y) = (c.down_to_up[a.start as usize], c.down_to_up[b.start as usize]);
            let passe = match sens {
                Sens::Montant => {
                    m.forward[arc as usize] == m.backward[vers_x as usize].saturating_add(m.forward[vers_y as usize])
                }
                Sens::Descendant => {
                    m.backward[arc as usize] == m.forward[vers_x as usize].saturating_add(m.backward[vers_y as usize])
                }
            };
            if passe {
                match sens {
                    Sens::Montant => {
                        self.arc(Sens::Descendant, za, x, vers_x);
                        self.arc(Sens::Montant, za, y, vers_y);
                    }
                    Sens::Descendant => {
                        self.arc(Sens::Descendant, za, y, vers_y);
                        self.arc(Sens::Montant, za, x, vers_x);
                    }
                }
                return;
            }
            a.start += 1;
            b.start += 1;
        }
        let premier = match sens {
            Sens::Montant => x,
            Sens::Descendant => y,
        };
        self.noeuds.push(self.ordre[premier as usize]);
    }
}

/// Nœuds du plus court chemin de `depart` à `arrivee` ; `None` s'il n'y en a pas. `ordre` : le
/// nœud de chaque rang (`RoadGraph::order`).
pub fn noeuds(cch: &CchView, metrique: &MetricView, ordre: &[u32], depart: u32, arrivee: u32) -> Option<Vec<u32>> {
    if depart == arrivee {
        return Some(vec![depart]);
    }
    let s = Montee::new(cch, metrique.forward, cch.rank[depart as usize]);
    let t = Montee::new(cch, metrique.backward, cch.rank[arrivee as usize]);
    // Les deux chaînes se rejoignent une fois pour toutes : leur fin commune. La rencontre y est
    // au plus court ; à égalité, au plus bas.
    let communs = s.chaine.iter().rev().zip(t.chaine.iter().rev()).take_while(|(a, b)| a == b).count();
    let (ds, dt) = (s.chaine.len() - communs, t.chaine.len() - communs);
    let (_, k) = (0..communs)
        .filter(|&k| s.temps[ds + k] != INF_WEIGHT && t.temps[dt + k] != INF_WEIGHT)
        .map(|k| (s.temps[ds + k].saturating_add(t.temps[dt + k]), k))
        .min()
        .filter(|x| x.0 < INF_WEIGHT)?;
    let mut d = Developpement { cch, metrique, ordre, noeuds: Vec::new() };
    // Du départ à la rencontre : la montée, remise à l'endroit.
    let mut montee = Vec::new();
    let mut i = ds + k;
    while s.par[i].0 != BOUT {
        let (avant, arc) = s.par[i];
        montee.push((s.chaine[avant], s.chaine[i], arc));
        i = avant;
    }
    for (x, y, arc) in montee.into_iter().rev() {
        d.arc(Sens::Montant, x, y, arc);
    }
    // De la rencontre à l'arrivée.
    let mut i = dt + k;
    while t.par[i].0 != BOUT {
        let (avant, arc) = t.par[i];
        d.arc(Sens::Descendant, t.chaine[avant], t.chaine[i], arc);
        i = avant;
    }
    d.noeuds.push(arrivee);
    Some(d.noeuds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cch::graph::Graph;

    /// Quadrillage de `n` × `n` nœuds, temps tirés au hasard, une rue sur six à sens unique et
    /// une sur dix coupée ; un nœud à l'écart.
    fn ville(n: u32, mut graine: u64) -> Graph {
        let mut alea = |m: u64| {
            graine = graine.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (graine >> 33) % m
        };
        let mut arcs = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let a = j * n + i;
                for b in [(i + 1 < n).then(|| a + 1), (j + 1 < n).then(|| a + n)].into_iter().flatten() {
                    // Peu de temps différents : beaucoup d'égalités à départager.
                    let t = 1 + alea(4) as u32;
                    let (coupee, unique) = (alea(10) == 0, alea(6) == 0);
                    arcs.push((a, b, if coupee { INF_WEIGHT } else { t }));
                    arcs.push((b, a, if coupee || unique { INF_WEIGHT } else { t }));
                }
            }
        }
        arcs.sort_unstable();
        let noeuds = n * n + 1;
        let first_out = (0..=noeuds).map(|v| arcs.partition_point(|a| a.0 < v) as u32).collect();
        Graph { first_out, head: arcs.iter().map(|a| a.1).collect(), weight: arcs.iter().map(|a| a.2).collect() }
    }

    #[test]
    fn memes_chemins_que_la_bibliotheque() {
        for graine in 0..6 {
            let g = ville(12, graine);
            let ordre = cch::degree_order(&g);
            let cch = cch::Cch::build(&g, &ordre);
            let metrique = cch.customize(&g.weight);
            let (c, m) = (cch.view(), metrique.view());
            let (mut trouves, mut sans) = (0, 0);
            for depart in (0..145).step_by(3) {
                for arrivee in 0..145 {
                    let attendu = cch::path::node_path(&c, &m, depart, arrivee);
                    assert_eq!(noeuds(&c, &m, &ordre, depart, arrivee), attendu, "{depart} → {arrivee}");
                    if attendu.is_some() { trouves += 1 } else { sans += 1 }
                }
            }
            assert!(trouves > 1000 && sans > 40, "{trouves} chemins, {sans} sans");
        }
    }
}
