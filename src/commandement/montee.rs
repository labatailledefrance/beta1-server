//! Monter dans ses véhicules (D-01, [`Consigne::Monter`]) : chaque homme à pied va à une place libre d'un véhicule de sa
//! formation ; s'il n'y en a plus, à un véhicule de la formation au-dessus, et ainsi de suite jusqu'à la compagnie, ou jusqu'à la
//! formation qui a reçu l'ordre si elle est plus grande. Une compagnie se serre dans ses véhicules, elle ne prend pas ceux
//! d'une autre.
//!
//! Il y reste : seul un ordre de débarquer, ou un autre ordre à lui une fois à terre, l'en fait descendre
//! (contrairement à la marche motorisée, [`crate::unites`], qui le dépose à l'arrivée). Les véhicules qui prennent quelqu'un
//! s'arrêtent, et l'attendent.
//!
//! [`Consigne::Monter`]: beta1_common::protocol::Consigne::Monter

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::Echelon;
use beta1_common::geo::Pos;

use super::Organigramme;
use crate::catalogue::Catalogue;
use crate::unites::{AuSol, Mobile, Unite};
use crate::vehicules::{Avaries, Passagers};

/// Un homme à pied, ou un véhicule et ses places libres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Presente {
    pub numero: u32,
    pub formation: u32,
    pub pos: Pos,
    /// Places libres ; un homme à pied n'en a pas.
    pub libres: usize,
}

/// Les véhicules en état et les hommes à pied, au sol.
#[derive(SystemParam)]
pub(super) struct Sieges<'w, 's> {
    catalogue: Res<'w, Catalogue>,
    avaries: Res<'w, Avaries>,
    unites: Query<'w, 's, (&'static Unite, &'static Mobile, Option<&'static Passagers>), AuSol>,
}

impl Sieges<'_, '_> {
    /// Numéros des véhicules.
    pub fn vehicules(&self) -> impl Iterator<Item = u32> {
        self.unites.iter().filter(|(u, ..)| self.catalogue.est_vehicule(u.genre)).map(|(u, ..)| u.numero)
    }

    /// (hommes à pied, véhicules qui ont une place), numéros croissants.
    pub fn relever(&self) -> (Vec<Presente>, Vec<Presente>) {
        let (mut a_pied, mut vehicules) = (Vec::new(), Vec::new());
        for (u, m, passagers) in &self.unites {
            let Some(t) = self.catalogue.unite(u.genre) else { continue };
            let mut x = Presente { numero: u.numero, formation: u.formation, pos: m.pos, libres: 0 };
            match &t.vehicule {
                None if !t.civil => a_pied.push(x),
                None => {}
                Some(v) => {
                    x.libres = usize::from(v.places).saturating_sub(passagers.map_or(0, |p| p.liste.len()));
                    if x.libres > 0 && !self.avaries.immobilise(u.numero) {
                        vehicules.push(x);
                    }
                }
            }
        }
        a_pied.sort_unstable_by_key(|x| x.numero);
        vehicules.sort_unstable_by_key(|x| x.numero);
        (a_pied, vehicules)
    }
}

impl Organigramme {
    /// `n`, puis les formations au-dessus d'elle.
    fn lignee(&self, n: u32) -> impl Iterator<Item = u32> {
        // Bornée, comme [`Self::sommet`].
        std::iter::successors(Some(n), |x| self.formations.get(x)?.parent).take(self.formations.len() + 1)
    }

    /// La formation `n`, puis celles au-dessus d'elle dont elle partage les véhicules : jusqu'à la compagnie.
    pub(crate) fn cadres(&self, n: u32) -> Vec<u32> {
        let partage = |x: &u32| self.formations.get(x).is_some_and(|f| f.echelon <= Echelon::Compagnie);
        self.lignee(n).enumerate().filter(|(k, x)| *k == 0 || partage(x)).map(|x| x.1).collect()
    }

    /// La formation d'`echelon` dont est `n`, si elle partage ses véhicules : une compagnie au plus, ou sous `chef`, qui a
    /// reçu l'ordre.
    fn cadre(&self, n: u32, echelon: Echelon, chef: Option<u32>) -> Option<u32> {
        let x = self.lignee(n).find(|x| self.formations.get(x).is_some_and(|f| f.echelon == echelon))?;
        (echelon <= Echelon::Compagnie || self.lignee(x).any(|y| Some(y) == chef)).then_some(x)
    }

    /// Répartit les hommes `a_pied` dans les `vehicules`, le plus proche d'abord ; `chef` : la formation qui a reçu l'ordre.
    /// Rend, pour chaque véhicule, ceux qui y montent, numéros croissants.
    pub(super) fn repartir_a_bord(
        &self,
        mut a_pied: Vec<Presente>,
        vehicules: &mut [Presente],
        chef: Option<u32>,
    ) -> BTreeMap<u32, Vec<u32>> {
        let mut montent: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        // Chacun avec les siens, puis chaque formation, de la plus petite à la plus grande, ses subordonnées comprises : un
        // groupe est à bord avant que le commandement de sa compagnie ne prenne les places qui restent.
        for echelon in std::iter::once(None).chain(Echelon::TOUS.map(Some)) {
            let cadre = |n: u32| echelon.map_or(Some(n), |e| self.cadre(n, e, chef));
            let mut parcs: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
            for (k, v) in vehicules.iter().enumerate() {
                if let Some(n) = cadre(v.formation) {
                    parcs.entry(n).or_default().push(k);
                }
            }
            a_pied.retain(|x| {
                let parc = cadre(x.formation).and_then(|n| parcs.get(&n));
                let libres = parc.into_iter().flatten().filter(|&&k| vehicules[k].libres > 0);
                let distance = |k: &&usize| vehicules[**k].pos.distance(x.pos);
                let Some(&k) = libres.min_by(|a, b| distance(a).total_cmp(&distance(b)).then(a.cmp(b))) else {
                    return true;
                };
                vehicules[k].libres -= 1;
                montent.entry(vehicules[k].numero).or_default().push(x.numero);
                false
            });
            if a_pied.is_empty() {
                break;
            }
        }
        montent.values_mut().for_each(|v| v.sort_unstable());
        montent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commandement::Formation;
    use beta1_common::geo::TileId;

    /// `x` mètres à l'est.
    fn en(numero: u32, formation: u32, x: f32, libres: usize) -> Presente {
        let ici = Pos { tile: TileId { ix: 100, iy: 6800 }, local: [0.0; 2] };
        Presente { numero, formation, pos: ici.offset([x, 0.0]), libres }
    }

    /// Un régiment (0) de deux compagnies (1, 2), la première de deux groupes (3, 4).
    fn regiment() -> Organigramme {
        let mut o = Organigramme::default();
        for (echelon, parent) in [
            (Echelon::Regiment, None),
            (Echelon::Compagnie, Some(0)),
            (Echelon::Compagnie, Some(0)),
            (Echelon::Groupe, Some(1)),
            (Echelon::Groupe, Some(1)),
        ] {
            let n = o.creer(Formation::neuve(None, echelon, parent, 0, 30.0));
            if let Some(p) = parent {
                o.formations.get_mut(&p).unwrap().subordonnees.push(n);
            }
        }
        o
    }

    #[test]
    fn son_vehicule_d_abord_puis_ceux_de_sa_compagnie() {
        let o = regiment();
        // Le groupe 3 a deux hommes et une place loin de lui ; celle du groupe 4, tout près, est à prendre par qui n'en a pas.
        let hommes = vec![en(10, 3, 0.0, 0), en(11, 3, 0.0, 0), en(12, 3, 0.0, 0)];
        let mut vehicules = [en(100, 3, 90.0, 1), en(101, 4, 5.0, 1), en(102, 2, 1.0, 8)];
        let montent = o.repartir_a_bord(hommes.clone(), &mut vehicules, None);
        assert_eq!(
            montent,
            BTreeMap::from([(100, vec![10]), (101, vec![11])]),
            "pas le véhicule d'une autre compagnie"
        );
        // Ordre donné au régiment : la place qui reste ailleurs sert.
        let mut vehicules = [en(100, 3, 90.0, 1), en(101, 4, 5.0, 1), en(102, 2, 1.0, 8)];
        let montent = o.repartir_a_bord(hommes.clone(), &mut vehicules, Some(0));
        assert_eq!(montent, BTreeMap::from([(100, vec![10]), (101, vec![11]), (102, vec![12])]));
        // Donné au seul groupe : ceux de sa compagnie servent aussi.
        let mut vehicules = [en(101, 4, 5.0, 1), en(102, 2, 1.0, 8)];
        assert_eq!(o.repartir_a_bord(hommes, &mut vehicules, Some(3)), BTreeMap::from([(101, vec![10])]));
    }

    #[test]
    fn le_commandement_prend_les_places_qui_restent() {
        let o = regiment();
        // Le chef de la compagnie est contre le véhicule du groupe 3, qui a une place de trop.
        let hommes = vec![en(1, 1, 0.0, 0), en(10, 3, 50.0, 0), en(11, 3, 50.0, 0)];
        let mut vehicules = [en(100, 3, 0.0, 3)];
        assert_eq!(
            o.repartir_a_bord(hommes.clone(), &mut vehicules, Some(1)),
            BTreeMap::from([(100, vec![1, 10, 11])])
        );
        let mut vehicules = [en(100, 3, 0.0, 2)];
        assert_eq!(o.repartir_a_bord(hommes, &mut vehicules, Some(1)), BTreeMap::from([(100, vec![10, 11])]));
    }

    #[test]
    fn personne_au_dela_des_places() {
        let o = regiment();
        let hommes = (0..20).map(|k| en(k, 3, k as f32, 0)).collect();
        let mut vehicules = [en(100, 3, 0.0, 8), en(101, 3, 50.0, 6)];
        let montent = o.repartir_a_bord(hommes, &mut vehicules, None);
        assert_eq!(montent.iter().map(|(n, v)| (*n, v.len())).collect::<Vec<_>>(), [(100, 8), (101, 6)]);
        assert!(vehicules.iter().all(|v| v.libres == 0));
    }
}
