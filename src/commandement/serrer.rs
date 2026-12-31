//! Dispositions serrées (D-01) : la forme que le joueur choisit pour qui va quelque part ([`Consigne::Former`]).
//!
//! Le dispositif réglementaire écarte les subordonnées d'un échelon de l'autre : un régiment y tient des kilomètres. Ici, tous
//! ses **groupes** (ceux qui ont des membres directs au sol, trois véhicules au plus à une place) se rangent ensemble autour du but, dans
//! l'ordre de commandement, d'après [`disposer`]. Chacun reçoit un `Rejoindre` ordinaire : rien, plus bas, ne connaît les
//! dispositions.
//!
//! La formation garde la sienne ([`Formation::disposition`]) : ses pertes ne la font pas se resserrer, elle l'est déjà, et les
//! points d'un parcours la gardent.
//!
//! [`Formation::disposition`]: super::Formation::disposition

use std::collections::{BTreeMap, BTreeSet};

use beta1_common::formation::{NORD, VEHICULES_PAR_PLACE, disposer};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, Disposition};

use super::{Membres, Organigramme, cap_de_marche};

/// Ce que le chef sait de ses troupes au sol.
pub(super) struct Terrain<'a> {
    /// Leur position.
    pub positions: &'a BTreeMap<u32, Pos>,
    /// Celles qui sont des véhicules.
    pub vehicules: &'a BTreeSet<u32>,
}

impl Terrain<'_> {
    /// Les groupes que font les membres `directs` d'une formation, chacun à sa place : trois véhicules au plus, ses hommes à
    /// pied avec le premier. Qui n'est pas au sol (à bord, en vol, en mer) va avec eux, sans prendre de place. `Err` : personne
    /// n'est au sol.
    fn groupes(&self, directs: Vec<u32>) -> Result<Vec<Vec<u32>>, Vec<u32>> {
        if !directs.iter().any(|u| self.positions.contains_key(u)) {
            return Err(directs);
        }
        let (roulants, mut autres): (Vec<u32>, Vec<u32>) =
            directs.into_iter().partition(|u| self.vehicules.contains(u) && self.positions.contains_key(u));
        let mut files = roulants.chunks(VEHICULES_PAR_PLACE).map(<[u32]>::to_vec);
        autres.extend(files.next().unwrap_or_default());
        let mut groupes: Vec<Vec<u32>> = std::iter::once(autres).chain(files).collect();
        groupes.iter_mut().for_each(|g| g.sort_unstable());
        Ok(groupes)
    }
}

/// Envoie les groupes de `troupes` (de chaque formation, ses membres) à `but`, en `disposition`, face au cap `cap` ; rend la
/// place de chaque formation : celle de son premier groupe, ou `but`.
fn envoyer(
    troupes: Vec<(u32, Vec<u32>)>,
    (but, cap, disposition): (Pos, u8, Disposition),
    terrain: &Terrain,
    sortie: &mut Vec<(Vec<u32>, Consigne)>,
) -> BTreeMap<u32, Pos> {
    let mut groupes = Vec::new();
    let mut places = BTreeMap::new();
    for (n, directs) in troupes {
        places.insert(n, but);
        match terrain.groupes(directs) {
            Ok(siens) => groupes.extend(siens.into_iter().map(|g| (n, g))),
            Err(ailleurs) if ailleurs.is_empty() => {}
            Err(ailleurs) => sortie.push((ailleurs, Consigne::Rejoindre { but })),
        }
    }
    let rangs = disposer(disposition, but, cap, groupes.len());
    for ((n, unites), place) in groupes.into_iter().zip(rangs).rev() {
        places.insert(n, place);
        sortie.push((unites, Consigne::Rejoindre { but: place }));
    }
    places
}

impl Organigramme {
    /// `Former` : la formation `n` et ce qui la suit vont à `but`, leurs groupes en `disposition`, face à la marche.
    pub(super) fn serrer(
        &mut self,
        n: u32,
        (but, disposition): (Pos, Disposition),
        tick: u64,
        membres: &Membres,
        terrain: &Terrain,
        sortie: &mut Vec<(Vec<u32>, Consigne)>,
    ) {
        let suivent: Vec<u32> = self.sous(n).into_iter().filter(|&x| self.obeit(x, n)).collect();
        let marche = suivent.iter().flat_map(|&x| self.directs(x, membres));
        let cap = cap_de_marche(marche, terrain.positions, but);
        let cap = cap.unwrap_or_else(|| self.formations.get(&n).map_or(NORD, |f| f.cap));
        let troupes: Vec<_> = suivent.iter().map(|&x| (x, self.directs(x, membres))).collect();
        let mut places = envoyer(troupes, (but, cap, disposition), terrain, sortie);
        // Elle-même va au but : c'est de là qu'elle repartirait.
        places.insert(n, but);
        for (x, but) in places {
            if let Some(f) = self.formations.get_mut(&x) {
                (f.consigne, f.disposition) = (Consigne::Rejoindre { but }, disposition);
                (f.cap, f.depuis) = (cap, tick);
            }
        }
    }

    /// Les unités `liste` vont à `but` en `disposition`, ceux d'une même formation ensemble.
    pub(super) fn serrer_unites(
        &self,
        liste: &[u32],
        (but, disposition): (Pos, Disposition),
        membres: &Membres,
        terrain: &Terrain,
        sortie: &mut Vec<(Vec<u32>, Consigne)>,
    ) {
        let voulues: BTreeSet<u32> = liste.iter().copied().collect();
        let mut troupes: Vec<(u32, Vec<u32>)> = Vec::new();
        for (&n, m) in membres {
            let siennes: Vec<u32> = m.iter().map(|&(_, u)| u).filter(|u| voulues.contains(u)).collect();
            if !siennes.is_empty() {
                troupes.push((n, siennes));
            }
        }
        let cap = cap_de_marche(voulues.iter().copied(), terrain.positions, but).unwrap_or(NORD);
        // Un navire ou un aéronef d'aucune formation n'a qu'à y aller.
        let rangees: BTreeSet<u32> = troupes.iter().flat_map(|(_, v)| v.iter().copied()).collect();
        let seules: Vec<u32> = voulues.difference(&rangees).copied().collect();
        if !seules.is_empty() {
            sortie.push((seules, Consigne::Rejoindre { but }));
        }
        envoyer(troupes, (but, cap, disposition), terrain, sortie);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commandement::Formation;
    use beta1_common::catalogue::Echelon;
    use beta1_common::geo::TileId;

    const BUT: Pos = Pos { tile: TileId { ix: 100, iy: 6800 }, local: [0.0, 400.0] };

    /// Un régiment (0) de trois compagnies de quatre groupes de neuf hommes et deux véhicules, écartées d'un kilomètre ;
    /// son commandement a cinq véhicules. Les véhicules ont un numéro à partir de 1 000.
    fn regiment() -> (Organigramme, Membres, BTreeMap<u32, Pos>, BTreeSet<u32>) {
        let mut o = Organigramme::default();
        let mut membres = Membres::new();
        o.creer(Formation::neuve(None, Echelon::Regiment, None, 1, 1000.0));
        membres.insert(0, (0..5).map(|k| (k, 1000 + u32::from(k))).collect());
        let (mut hommes, mut roulants) = (0..1000u32, 1005..);
        for c in 0..3u8 {
            let cie = o.creer(Formation::neuve(None, Echelon::Compagnie, Some(0), c + 1, 300.0));
            o.formations.get_mut(&0).unwrap().subordonnees.push(cie);
            for g in 0..4u8 {
                let groupe = o.creer(Formation::neuve(None, Echelon::Groupe, Some(cie), g + 1, 30.0));
                o.formations.get_mut(&cie).unwrap().subordonnees.push(groupe);
                let siens = hommes.by_ref().take(9).chain(roulants.by_ref().take(2));
                membres.insert(groupe, siens.enumerate().map(|(rang, u)| (rang as u16, u)).collect());
            }
        }
        let depart = BUT.offset([0.0, -5000.0]);
        let tous: BTreeSet<u32> = membres.values().flatten().map(|x| x.1).collect();
        let positions = tous.iter().map(|&u| (u, depart)).collect();
        (o, membres, positions, tous.range(1000..).copied().collect())
    }

    fn places(sortie: &[(Vec<u32>, Consigne)]) -> Vec<Pos> {
        sortie.iter().filter_map(|(_, c)| c.but()).collect()
    }

    #[test]
    fn un_regiment_tient_ensemble_et_chacun_a_sa_place() {
        let (mut o, membres, positions, vehicules) = regiment();
        let terrain = Terrain { positions: &positions, vehicules: &vehicules };
        for disposition in [Disposition::Groupee, Disposition::Ligne, Disposition::Colonne, Disposition::Cercle] {
            let mut sortie = Vec::new();
            o.serrer(0, (BUT, disposition), 7, &membres, &terrain, &mut sortie);
            // Le commandement prend deux places, chaque groupe une.
            assert_eq!(sortie.len(), 14, "{disposition:?}");
            let recus: BTreeSet<u32> = sortie.iter().flat_map(|(u, _)| u.iter().copied()).collect();
            assert_eq!(recus.len(), positions.len(), "chacun a son ordre");
            for (unites, _) in &sortie {
                assert!(unites.is_sorted(), "{unites:?}");
                assert!(unites.iter().filter(|u| vehicules.contains(u)).count() <= VEHICULES_PAR_PLACE);
            }
            let places = places(&sortie);
            assert!(places.iter().all(|p| p.distance(BUT) < 400.0), "{disposition:?} : {places:?}");
            for (k, p) in places.iter().enumerate() {
                assert!(
                    places[..k].iter().all(|q| q.distance(*p) > 25.0),
                    "{disposition:?} : deux groupes l'un sur l'autre"
                );
            }
            let (chef, groupe) = (&o.formations[&0], &o.formations[&2]);
            assert_eq!((&chef.consigne, chef.cap, chef.depuis), (&Consigne::Rejoindre { but: BUT }, NORD, 7));
            let sien = sortie.iter().find(|(u, _)| u.contains(&0)).unwrap();
            assert_eq!((&groupe.consigne, groupe.disposition), (&sien.1, disposition));
        }
    }

    #[test]
    fn qui_n_est_pas_au_sol_ne_prend_pas_de_place() {
        let (mut o, membres, mut positions, vehicules) = regiment();
        // Les hommes sont à bord de leurs véhicules, sauf ceux du premier groupe, dont les véhicules ont disparu.
        positions.retain(|u, _| *u < 9 || (*u >= 1000 && ![1005, 1006].contains(u)));
        let terrain = Terrain { positions: &positions, vehicules: &vehicules };
        let mut sortie = Vec::new();
        o.serrer(0, (BUT, Disposition::Groupee), 1, &membres, &terrain, &mut sortie);
        assert_eq!(sortie.len(), 14);
        // Une compagnie dont personne n'est au sol va au but, sans place à elle.
        let compagnie: Vec<u32> = o.unites(1, &membres);
        positions.retain(|u, _| !compagnie.contains(u));
        let terrain = Terrain { positions: &positions, vehicules: &vehicules };
        sortie.clear();
        o.serrer(0, (BUT, Disposition::Groupee), 2, &membres, &terrain, &mut sortie);
        let au_but = sortie.iter().filter(|(u, _)| u.iter().all(|x| compagnie.contains(x)));
        assert!(au_but.clone().count() == 4 && au_but.clone().all(|(_, c)| c.but() == Some(BUT)), "{sortie:?}");
    }

    #[test]
    fn des_unites_choisies_se_rangent_par_formation() {
        let (o, membres, positions, vehicules) = regiment();
        let terrain = Terrain { positions: &positions, vehicules: &vehicules };
        let mut sortie = Vec::new();
        // Deux hommes du premier groupe, un véhicule du deuxième, et un navire qui n'est d'aucune formation.
        o.serrer_unites(&[0, 1, 1007, 5000], (BUT, Disposition::Ligne), &membres, &terrain, &mut sortie);
        let mut groupes: Vec<Vec<u32>> = sortie.iter().map(|x| x.0.clone()).collect();
        groupes.sort();
        assert_eq!(groupes, [vec![0, 1], vec![1007], vec![5000]]);
        assert_eq!(sortie.iter().find(|x| x.0 == [5000]).unwrap().1, Consigne::Rejoindre { but: BUT });
    }
}
