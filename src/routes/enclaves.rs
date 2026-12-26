//! Enclaves du réseau (A-07) : un morceau de route d'où une classe ne sort pas, ou bien où elle n'entre pas. Un pont trop
//! faible, une hauteur limitée ou une coupure en font une au milieu du réseau ; elles changent d'une classe à l'autre et
//! d'une coupure à l'autre. Elles ne sont donc pas rangées d'avance : on ne les cherche qu'autour des deux bouts d'un
//! itinéraire qui n'aboutit pas, pour l'accrocher ailleurs.

use std::collections::BTreeSet;

use super::classes::INFINI;
use super::reseau::Reseau;
use crate::catalogue::IdItineraire;

/// Au-delà de ce nombre de nœuds, ce n'est plus une enclave : autant le tiennent d'un seul tenant.
const NOEUDS: usize = 20_000;

/// Bout d'un itinéraire.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bout {
    Depart,
    Arrivee,
}

/// Nœuds des enclaves reconnues, par bout.
#[derive(Default)]
pub(super) struct Enclaves {
    /// D'où l'on ne sort pas.
    depart: BTreeSet<u32>,
    /// Où l'on n'entre pas.
    arrivee: BTreeSet<u32>,
}

impl Enclaves {
    /// Partir de l'arête `e` ne mène nulle part.
    pub(super) fn sans_sortie(&self, r: &Reseau, c: IdItineraire, e: u32) -> bool {
        dedans(r, c, e, Bout::Depart, &self.depart)
    }

    /// Rien ne mène à l'arête `e`.
    pub(super) fn sans_entree(&self, r: &Reseau, c: IdItineraire, e: u32) -> bool {
        dedans(r, c, e, Bout::Arrivee, &self.arrivee)
    }

    /// Aucun chemin ne va de l'arête `de` à l'arête `vers` : l'enclave est le plus petit des deux morceaux qui les portent (sur
    /// une île, l'autre est tout le reste du réseau). Faux si l'un et l'autre sont trop grands pour en être une.
    pub(super) fn chercher(&mut self, r: &Reseau, c: IdItineraire, de: u32, vers: u32) -> bool {
        let depart = enclave(r, c, de, Bout::Depart, NOEUDS);
        let arrivee = enclave(r, c, vers, Bout::Arrivee, depart.as_ref().map_or(NOEUDS, BTreeSet::len));
        match (depart, arrivee) {
            (_, Some(p)) => self.arrivee.extend(p),
            (Some(p), None) => self.depart.extend(p),
            (None, None) => return false,
        }
        true
    }
}

/// Par où l'arc `a` prolonge le chemin : là où il mène au départ, d'où il vient à l'arrivée.
fn suite(r: &Reseau, a: u32, bout: Bout) -> u32 {
    r.tete(if bout == Bout::Depart { a } else { a ^ 1 })
}

/// Les suites de l'arête `e`, par ses arcs ouverts à la classe.
fn suites(r: &Reseau, c: IdItineraire, e: u32, bout: Bout) -> impl Iterator<Item = u32> + '_ {
    [2 * e, 2 * e + 1].into_iter().filter(move |&a| r.poids(c, a) < INFINI).map(move |a| suite(r, a, bout))
}

fn dedans(r: &Reseau, c: IdItineraire, e: u32, bout: Bout, enclave: &BTreeSet<u32>) -> bool {
    !enclave.is_empty() && suites(r, c, e, bout).all(|n| enclave.contains(&n))
}

/// Tous les nœuds qu'on atteint depuis l'arête `e`, ou d'où on l'atteint ; `None` s'il y en a plus de `max`.
fn enclave(r: &Reseau, c: IdItineraire, e: u32, bout: Bout, max: usize) -> Option<BTreeSet<u32>> {
    let mut vus: BTreeSet<u32> = suites(r, c, e, bout).collect();
    let mut file: Vec<u32> = vus.iter().copied().collect();
    while let Some(n) = file.pop() {
        for &a in r.sortants(n) {
            // L'arc dans le sens où l'on roule : du nœud vers la suite au départ, de la suite vers lui à l'arrivée.
            let roule = if bout == Bout::Depart { a } else { a ^ 1 };
            if r.poids(c, roule) >= INFINI {
                continue;
            }
            let suivant = r.tete(a);
            if vus.insert(suivant) {
                file.push(suivant);
            }
        }
        if vus.len() > max {
            return None;
        }
    }
    (vus.len() <= max).then_some(vus)
}
