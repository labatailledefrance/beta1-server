//! Habitants de l'outre-mer (A-14) : ceux qu'on voit dans ses rues, comme les colons dans les leurs.
//!
//! La partie n'en garde qu'un compte par territoire ([`crate::refugies`]) : ici, chacun se déduit du bâtiment où il
//! habite, tous les logements étant pleins. Les mêmes gens, au même endroit, pour tous les joueurs, sans qu'aucun ait de
//! dossier : la tile se lit et leurs départs se tirent en tâche de fond, là où l'on regarde.

use std::sync::Arc;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::RAYON_PASSANTS;
use beta1_common::rng::{hash3, uniform};

use super::COIN;
use super::departs::{But, Depart, Fenetre, Habitant, Rythme};
use super::journee;
use crate::calculs::{Calcul, Ouvriers};
use crate::colons::{Cle, Logement};
use crate::tiles::{Publication, charger};

/// Habitants au plus d'une tile parmi lesquels on tire ceux qui sortent : un centre-ville en a dix mille, dont on ne
/// montre qu'une partie, prise dans toutes ses maisons.
const FOULE: u64 = 4_000;
/// Part d'entre eux qui travaille à côté de chez soi, dans un bâtiment qui n'est pas un logement.
const EMPLOYES: f32 = 0.2;
/// Sels des tirages.
const SEL_NUMERO: u64 = 0x6e75_6d65_726f;
const SEL_EMPLOI: u64 = 0x656d_706c_6f69;

/// La tile `t` est outre-mer.
pub(super) fn outre_mer(t: TileId) -> bool {
    t.zone() != 0
}

/// Tiles d'outre-mer dont une vue voit les passants.
pub(super) fn regardees(vues: &[Pos]) -> impl Iterator<Item = TileId> + '_ {
    const AUTOUR: i32 = 2;
    let autour = || (-AUTOUR..=AUTOUR).flat_map(|dx| (-AUTOUR..=AUTOUR).map(move |dy| (dx, dy)));
    vues.iter().filter(|v| outre_mer(v.tile)).flat_map(move |v| {
        let tiles = autour().map(move |(dx, dy)| TileId { ix: v.tile.ix + dx, iy: v.tile.iy + dy });
        tiles.filter(move |t| v.distance(Pos { tile: *t, local: [0.0; 2] }) <= RAYON_PASSANTS + COIN)
    })
}

/// Ceux d'une tile qui peuvent sortir.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Quartier {
    /// Leur numéro, leur logement, et la mairie de leur commune.
    habitants: Vec<(u32, Logement, Option<Pos>)>,
    /// Là où l'on travaille.
    ateliers: Vec<(Cle, Pos)>,
}

/// De quoi lire les habitants d'une tile.
pub(super) struct Recensement {
    pub(super) publication: Arc<Publication>,
    pub(super) tile: TileId,
    /// Plancher d'un habitant (m²).
    pub(super) surface: f32,
    /// Mairies du territoire, par le code de leur commune.
    pub(super) mairies: Vec<(u32, Pos)>,
}

impl Recensement {
    fn lire(&self) -> Quartier {
        // Une tile illisible : le domaine des tiles le dit déjà.
        let Ok(terrain) = charger(Some(&self.publication), self.tile, None) else { return Quartier::default() };
        let logements = Logement::de(self.tile, &terrain, self.surface);
        let ateliers = terrain.batiments.iter().filter(|b| b.plancher == 0);
        let ateliers = ateliers.map(|b| ((self.tile, b.id), Pos { tile: self.tile, local: b.porte })).collect();
        let mairie = |l: &Logement| self.mairies.iter().find(|m| m.0 == l.commune).map(|m| m.1);
        let montres = repartir(&logements, FOULE).into_iter().zip(&logements);
        let habitants = montres
            .flat_map(|(n, l)| (0..n).map(move |k| (numero(l.cle, k), *l)))
            .map(|(n, l)| (n, l, mairie(&l)))
            .collect();
        Quartier { habitants, ateliers }
    }
}

/// Combien de personnes on tire de chaque logement, plein : `foule` en tout au plus, réparties comme les places.
fn repartir(logements: &[Logement], foule: u64) -> Vec<u64> {
    let total: u64 = logements.iter().map(|l| u64::from(l.places)).sum();
    if total == 0 {
        return vec![0; logements.len()];
    }
    let foule = foule.min(total);
    let mut avant = 0;
    let part = |l: &Logement| {
        let fin = avant + u64::from(l.places);
        let n = (fin * foule).div_ceil(total) - (avant * foule).div_ceil(total);
        avant = fin;
        n
    };
    logements.iter().map(part).collect()
}

/// Numéro du `k`-ième habitant du bâtiment `cle` : de lui viennent son nom, ses traits et ses journées.
fn numero((t, batiment): Cle, k: u64) -> u32 {
    let ici = hash3(SEL_NUMERO, t.ix as u32 as u64, t.iy as u32 as u64);
    (hash3(ici, batiment, k) >> 33) as u32
}

/// Où sont les habitants dont on tire les départs.
pub(super) enum Quartiers {
    /// À lire.
    ALire(Recensement),
    /// Déjà lus.
    Connu(Arc<Quartier>),
}

/// Des départs à tirer.
pub(super) struct Demande {
    pub(super) quartier: Quartiers,
    pub(super) rythme: Rythme,
    pub(super) fenetre: Fenetre,
}

/// Les départs tirés, et les habitants, pour la prochaine fois.
pub(super) type Tirage = (Arc<Quartier>, Vec<Depart>);

/// Tire les départs demandés.
pub(super) fn tirer(d: &Demande) -> Option<Tirage> {
    let quartier = match &d.quartier {
        Quartiers::ALire(r) => Arc::new(r.lire()),
        Quartiers::Connu(q) => q.clone(),
    };
    let graine = d.rythme.graine;
    let mut departs = Vec::new();
    for &(numero, logement, mairie) in &quartier.habitants {
        let mairie = mairie.map(|p| (But::Mairie(logement.commune), p));
        let hasard = hash3(graine ^ SEL_EMPLOI, u64::from(numero), 0);
        let nombre = quartier.ateliers.len().max(1) as u64;
        let atelier = quartier.ateliers.get((hasard % nombre) as usize).filter(|_| uniform(hasard) < EMPLOYES);
        let travail = atelier.map(|(cle, porte)| (But::Batiment(*cle), *porte));
        for jour in d.fenetre.jours() {
            let voisin = journee::voisin(graine, (numero, jour), quartier.habitants.len());
            let voisin = voisin.map(|k| quartier.habitants[k].1).filter(|v| v.cle != logement.cle);
            let voisin = voisin.map(|v| (But::Batiment(v.cle), v.devant()));
            let buts = [travail, mairie, voisin];
            let h = Habitant { numero, metier: None, cle: logement.cle, porte: logement.devant(), buts };
            d.rythme.tirer(&h, jour, &d.fenetre, &mut departs);
        }
    }
    Some((quartier, departs))
}

/// Où en est une tile d'outre-mer suivie.
#[derive(Default)]
pub(super) struct Suivi {
    quartier: Option<Arc<Quartier>>,
    tirage: Option<Calcul<Demande, Tirage>>,
}

impl Suivi {
    /// Demande les départs de la `fenetre` ; `faux` : le tirage d'avant n'est pas fini, ou il n'y a personne à lire.
    /// `recenser` : de quoi lire ses habitants, la première fois.
    pub(super) fn demander(
        &mut self,
        ouvriers: &Ouvriers<Demande, Tirage>,
        (rythme, fenetre): (Rythme, Fenetre),
        recenser: impl FnOnce() -> Option<Recensement>,
    ) -> bool {
        if self.tirage.is_some() {
            return false;
        }
        let connu = self.quartier.clone().map(Quartiers::Connu);
        let Some(quartier) = connu.or_else(|| recenser().map(Quartiers::ALire)) else { return false };
        self.tirage = Some(ouvriers.lancer(Demande { quartier, rythme, fenetre }));
        true
    }

    /// Les départs tirés depuis la dernière fois.
    pub(super) fn recevoir(&mut self) -> Vec<Depart> {
        let Some((quartier, departs)) = self.tirage.take_if(|t| t.pret()).and_then(Calcul::resultat) else {
            return Vec::new();
        };
        self.quartier = Some(quartier);
        departs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_foule_se_prend_partout() {
        let l = |places| Logement { cle: (TileId { ix: 0, iy: 0 }, 1), porte: [0.0; 2], commune: 0, places };
        let ville = [l(10), l(1), l(400), l(1), l(88)];
        assert_eq!(repartir(&ville, 4_000), [10, 1, 400, 1, 88], "tout le monde, s'il y a la place");
        let v = repartir(&ville, 50);
        assert_eq!(v.iter().sum::<u64>(), 50);
        assert!((39..=41).contains(&v[2]) && (8..=10).contains(&v[4]), "{v:?}");
        assert_eq!(repartir(&[], 50), [0u64; 0]);
        assert_eq!(repartir(&[l(0)], 50), [0]);
    }

    #[test]
    fn chacun_son_numero() {
        let t = TileId { ix: 6_500, iy: 7_600 };
        let mut v: Vec<u32> = (0..50).flat_map(|b| (0..20).map(move |k| numero((t, b), k))).collect();
        assert_eq!(v[21], numero((t, 1), 1), "toujours le même");
        v.sort_unstable();
        v.dedup();
        assert_eq!(v.len(), 1_000);
        assert!(v.iter().all(|n| n >> 31 == 0));
    }
}
