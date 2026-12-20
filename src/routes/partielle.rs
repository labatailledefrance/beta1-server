//! Personnalisation **partielle** de la CCH (A-07, P-09) : après une coupure, seuls les arcs CCH
//! qui en dépendent sont recalculés, avec le même résultat, bit à bit, qu'une personnalisation
//! complète.
//!
//! La personnalisation complète part du poids de chaque arc d'entrée, puis relâche, nœud par
//! nœud dans l'ordre de contraction, les triangles inférieurs : l'arc montant `x → z` vaut au
//! plus le détour par un nœud `y` plus bas que `x`. Ici, on ne reprend que les nœuds dont un arc
//! montant peut changer : d'abord le plus bas bout des arêtes changées, puis, quand un arc
//! `x → z` change, les nœuds qui s'en servent comme côté d'un triangle (ceux qui portent un arc
//! entre `z` et un autre voisin montant de `x`). Les nœuds sont repris par rang croissant :
//! chacun ne lit que des arcs de nœuds plus bas, déjà définitifs. Algorithme de P-09 et P-26
//! (Dibbelt, Strasser et Wagner, 2016).
//!
//! Le poids de départ d'un arc CCH se lit dans le graphe (arcs d'entrée entre ses deux bouts) :
//! la structure projetée de `cch.bin` n'a pas la table des arcs d'entrée, et la garder en
//! mémoire coûterait un gigaoctet sur la France.

use std::collections::BTreeSet;

use cch::bundle::CchView;

use super::poids::Pages;

/// Recalcule `avant` et `arriere` après un changement des poids d'entrée entre les paires de
/// nœuds (rangs dans la hiérarchie) dont le plus bas est dans `bas`. `base(x, z)` : poids
/// d'entrée de `x` vers `z` et de `z` vers `x` (rangs, `x < z`), le plus petit s'il y a plusieurs
/// arcs, [`cch::INF_WEIGHT`] s'il n'y en a pas. Rend le nombre de nœuds repris.
pub fn personnaliser(
    cch: &CchView,
    base: impl Fn(u32, u32) -> (u32, u32),
    avant: &mut Pages,
    arriere: &mut Pages,
    bas: impl IntoIterator<Item = u32>,
) -> usize {
    let mut file: BTreeSet<u32> = bas.into_iter().collect();
    let mut repris = 0;
    let mut ancien = Vec::new();
    while let Some(x) = file.pop_first() {
        repris += 1;
        let (d, f) = (cch.up_first_out[x as usize] as usize, cch.up_first_out[x as usize + 1] as usize);
        let hauts = &cch.up_head[d..f];
        ancien.clear();
        // Départ : les poids d'entrée.
        let mut neuf: Vec<(u32, u32)> = hauts.iter().map(|&z| base(x, z)).collect();
        for a in d..f {
            ancien.push((avant[a], arriere[a]));
        }
        // Triangles inférieurs : y plus bas que x, voisin de x et de z.
        for k in cch.down_first_out[x as usize]..cch.down_first_out[x as usize + 1] {
            let bas = cch.down_to_up[k as usize] as usize;
            let y = cch.down_head[k as usize] as usize;
            let (yd, yf) = (cch.up_first_out[y] as usize, cch.up_first_out[y + 1] as usize);
            for mil in (yd..yf).rev() {
                let z = cch.up_head[mil];
                if z <= x {
                    break;
                }
                // Les voisins montants de y au-dessus de x sont des voisins montants de x (cordal).
                let Ok(h) = hauts.binary_search(&z) else { continue };
                let n = &mut neuf[h];
                n.0 = n.0.min(arriere[bas].wrapping_add(avant[mil]));
                n.1 = n.1.min(avant[bas].wrapping_add(arriere[mil]));
            }
        }
        for (i, (&(f0, b0), &(f1, b1))) in ancien.iter().zip(&neuf).enumerate() {
            if (f0, b0) == (f1, b1) {
                continue;
            }
            avant.set(d + i, f1);
            arriere.set(d + i, b1);
            // L'arc x → z a changé : il est le côté bas des triangles (x, z, w), w autre voisin
            // montant de x ; l'arc entre z et w appartient au plus bas des deux.
            let z = hauts[i];
            if i + 1 < hauts.len() {
                file.insert(z);
            }
            file.extend(&hauts[..i]);
        }
    }
    repris
}

#[cfg(test)]
mod tests {
    use super::*;
    use cch::INF_WEIGHT;
    use cch::graph::Graph;

    /// Quadrillage de `n` × `n` nœuds, temps tirés au hasard ; quelques arcs en double.
    fn ville(n: u32, graine: &mut u64) -> Graph {
        let mut alea = |m: u64| {
            *graine = graine.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (*graine >> 33) % m
        };
        let mut arcs = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let a = j * n + i;
                for b in [(i + 1 < n).then(|| a + 1), (j + 1 < n).then(|| a + n)].into_iter().flatten() {
                    let t = 1 + alea(9) as u32;
                    arcs.push((a, b, t));
                    arcs.push((b, a, t + alea(2) as u32));
                    if alea(15) == 0 {
                        arcs.push((a, b, t + 1));
                    }
                }
            }
        }
        arcs.sort_unstable();
        let first_out = (0..=n * n).map(|v| arcs.partition_point(|a| a.0 < v) as u32).collect();
        Graph { first_out, head: arcs.iter().map(|a| a.1).collect(), weight: arcs.iter().map(|a| a.2).collect() }
    }

    /// Poids d'entrée entre deux rangs, lus dans le graphe comme le fait le réseau.
    fn base<'a>(g: &'a Graph, ordre: &'a [u32], w: &'a [u32]) -> impl Fn(u32, u32) -> (u32, u32) + 'a {
        move |x, z| {
            let (p, q) = (ordre[x as usize] as usize, ordre[z as usize]);
            let entre = |p: usize, q: u32| {
                (g.first_out[p]..g.first_out[p + 1])
                    .filter(|&a| g.head[a as usize] == q)
                    .map(|a| w[a as usize])
                    .min()
                    .unwrap_or(INF_WEIGHT)
            };
            (entre(p, q), entre(q as usize, ordre[x as usize]))
        }
    }

    #[test]
    fn comme_une_personnalisation_complete() {
        let mut graine = 7;
        for essai in 0..8 {
            let g = ville(14, &mut graine);
            let ordre = cch::degree_order(&g);
            let c = cch::Cch::build(&g, &ordre);
            let complete = c.customize(&g.weight);
            let (mut avant, mut arriere) = (Pages::new(&complete.forward), Pages::new(&complete.backward));
            let mut w = g.weight.clone();
            // Coupures, puis réouvertures, par lots : chaque fois identique au calcul complet.
            for lot in 0..6 {
                let mut bas = Vec::new();
                for k in 0..(1 + lot * 3) {
                    let a = (essai * 977 + lot * 131 + k * 37) % w.len();
                    let tete = g.head[a];
                    let queue = g.first_out.partition_point(|&d| d as usize <= a) as u32 - 1;
                    w[a] = if lot % 2 == 0 { INF_WEIGHT } else { g.weight[a] };
                    bas.push(c.rank[queue as usize].min(c.rank[tete as usize]));
                }
                personnaliser(&c.view(), base(&g, &ordre, &w), &mut avant, &mut arriere, bas);
                let attendu = c.customize(&w);
                assert_eq!(avant.to_vec(), attendu.forward, "essai {essai}, lot {lot}");
                assert_eq!(arriere.to_vec(), attendu.backward, "essai {essai}, lot {lot}");
            }
        }
    }
}
