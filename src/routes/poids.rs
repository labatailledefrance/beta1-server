//! Poids des arcs en **pages copiées sur écriture** (A-07, B-05).
//!
//! Une métrique de la France compte 54 millions d'arcs CCH par sens, 430 Mo par classe
//! d'itinéraire. Une coupure n'en change que quelques milliers ; la copier en entier à chaque
//! coupure, pendant que les itinéraires en cours lisent l'ancienne, coûterait deux gigaoctets
//! à recopier par lot. Les poids sont donc rangés en pages de [`TAILLE`] entiers partagées : une
//! nouvelle version de la métrique ne copie que les pages qu'elle modifie, les autres restent
//! communes avec l'ancienne. Analogie : un clone par reflink (copie sur écriture) d'un volume
//! XFS, instantané, qui ne prend de place que pour ce qui change.

use std::sync::Arc;

use cch::bundle::MetricView;

/// Bits de l'indice dans une page.
const BITS: u32 = 14;
/// Entiers par page : 64 ko.
pub const TAILLE: usize = 1 << BITS;
const MASQUE: usize = TAILLE - 1;

/// Tableau d'entiers en pages partagées : cloner ne copie que la table des pages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pages {
    pages: Vec<Arc<Vec<u32>>>,
    len: usize,
}

impl Pages {
    /// Pages d'un tableau.
    pub fn new(v: &[u32]) -> Pages {
        Pages { pages: v.chunks(TAILLE).map(|c| Arc::new(c.to_vec())).collect(), len: v.len() }
    }

    /// Nombre d'entiers.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Aucun entier.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Change l'entier `i` : sa page est copiée si elle est partagée.
    pub fn set(&mut self, i: usize, v: u32) {
        if self[i] != v {
            Arc::make_mut(&mut self.pages[i >> BITS])[i & MASQUE] = v;
        }
    }

    /// Pages partagées avec `autre` : celles qu'aucun des deux n'a modifiées depuis leur clone.
    pub fn partagees(&self, autre: &Pages) -> usize {
        self.pages.iter().zip(&autre.pages).filter(|(a, b)| Arc::ptr_eq(a, b)).count()
    }

    /// Recopie en un seul tableau (essais).
    pub fn to_vec(&self) -> Vec<u32> {
        self.pages.iter().flat_map(|p| p.iter().copied()).collect()
    }
}

impl std::ops::Index<usize> for Pages {
    type Output = u32;
    #[inline]
    fn index(&self, i: usize) -> &u32 {
        &self.pages[i >> BITS][i & MASQUE]
    }
}

/// Poids personnalisés des arcs CCH, dans les deux sens, que lit la recherche de chemin.
pub trait Poids {
    /// Poids de l'arc montant `a` parcouru vers le haut.
    fn avant(&self, a: usize) -> u32;
    /// Poids de l'arc montant `a` parcouru vers le bas.
    fn arriere(&self, a: usize) -> u32;
}

impl Poids for MetricView<'_> {
    #[inline]
    fn avant(&self, a: usize) -> u32 {
        self.forward[a]
    }
    #[inline]
    fn arriere(&self, a: usize) -> u32 {
        self.backward[a]
    }
}

/// Métrique d'une classe d'itinéraire : poids des arcs d'entrée (coupures comprises) et leur
/// personnalisation, en pages partagées entre les versions du réseau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metrique {
    /// Poids de chaque arc d'entrée, par numéro d'arc (`2e` : sens de numérisation de l'arête
    /// `e`, `2e + 1` : à rebours) ; [`super::classes::INFINI`] s'il est interdit ou coupé.
    pub poids: Pages,
    /// Poids personnalisé de chaque arc CCH, vers le haut.
    pub avant: Pages,
    /// Poids personnalisé de chaque arc CCH, vers le bas.
    pub arriere: Pages,
}

impl Poids for Metrique {
    #[inline]
    fn avant(&self, a: usize) -> u32 {
        self.avant[a]
    }
    #[inline]
    fn arriere(&self, a: usize) -> u32 {
        self.arriere[a]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copie_sur_ecriture() {
        let v: Vec<u32> = (0..3 * TAILLE as u32 + 17).collect();
        let a = Pages::new(&v);
        let mut b = a.clone();
        assert_eq!(b.partagees(&a), 4);
        b.set(TAILLE + 5, 0);
        b.set(7, 7); // inchangé : la page reste partagée
        assert_eq!(b.partagees(&a), 3);
        assert_eq!((a[TAILLE + 5], b[TAILLE + 5]), (TAILLE as u32 + 5, 0));
        assert_eq!(a.to_vec(), v);
        assert_eq!(b.len(), v.len());
    }
}
