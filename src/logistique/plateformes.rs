//! Chargement d'une cargaison sur des plateformes de largage (D-05) : une ressource par
//! plateforme, au plus la charge d'une plateforme chacune. Une navette de largage
//! ([`crate::aeronefs::navette`]) remplit une plateforme entière avant d'en ouvrir une autre
//! ([`a_charger`]), et le voyage suivant reprend à la ressource où s'est arrêté celui-ci
//! ([`apres`]) : un dépôt de vingt ressources se vide de toutes à la fois.

use bevy::prelude::*;

use beta1_common::catalogue::{Fret, IdRessource};

use super::{Cargaison, Depot, VIDE};
use crate::aeronefs::Aeronef;
use crate::catalogue::Catalogue;
use crate::largages::PlateformeLarguee;

/// Part d'une plateforme qui ne compte pas : l'arrondi des chargements successifs (moins de
/// cent grammes) n'en ouvre pas une de plus.
pub const ARRONDI: f32 = 1e-5;

/// Retire de la cargaison des avions ce qui vient de partir sur leurs plateformes.
pub(super) fn retirer_larguees(
    mut lues: MessageReader<PlateformeLarguee>,
    mut avions: Query<(&Aeronef, &mut Cargaison)>,
) {
    for p in lues.read() {
        if let Some((_, mut c)) = avions.iter_mut().find(|(a, _)| a.numero == p.aeronef) {
            c.retirer(p.ressource, p.quantite);
        }
    }
}

/// Plateformes qu'il faut pour larguer la cargaison `c`, une ressource par plateforme, au
/// plus `charge` kg chacune.
pub fn plateformes(catalogue: &Catalogue, c: &Cargaison, charge: f32) -> u16 {
    let n: f32 = c
        .stock
        .lots
        .iter()
        .filter(|(_, q)| *q > VIDE)
        .map(|&(r, q)| {
            let masse = catalogue.ressource(r).map_or(0.0, |t| t.masse * q);
            (masse / charge.max(1.0) - ARRONDI).ceil().max(1.0)
        })
        .sum();
    n.min(f32::from(u16::MAX)) as u16
}

/// Ressources qu'une navette peut charger dans ce dépôt : celles demandées, ou toutes ; jamais
/// les corps.
pub fn voulues(catalogue: &Catalogue, depot: &Depot, ressources: &[IdRessource]) -> Vec<IdRessource> {
    let corps = catalogue.sante().map(|s| s.corps);
    let toutes: Vec<IdRessource> = depot.stock.lots.iter().map(|x| x.0).collect();
    let liste = if ressources.is_empty() { &toutes } else { ressources };
    liste.iter().copied().filter(|&r| Some(r) != corps).collect()
}

/// Plateformes d'une ressource déjà à bord : (pleines, masse sur celle qui est entamée).
fn plateformes_de(catalogue: &Catalogue, c: &Cargaison, r: IdRessource, charge: f32) -> (u32, f32) {
    let m = catalogue.ressource(r).map_or(0.0, |t| t.masse) * c.quantite(r);
    let pleines = (m / charge + ARRONDI).floor();
    let reste = (m - pleines * charge).max(0.0);
    (pleines as u32, if reste > charge * ARRONDI { reste } else { 0.0 })
}

/// Plateformes de `charge` kg qu'un avion de ce fret lève, la dernière entamée comprise.
pub fn places(f: &Fret, charge: f32) -> u16 {
    (f.masse / charge.max(1.0)).ceil() as u16
}

/// Ce qu'une navette charge ensuite : (ressource, quantité au plus), ou `None` quand elle est
/// pleine ou que le dépôt n'a plus rien pour elle. La plateforme entamée d'abord, puis une
/// neuve : la ressource qui en a le moins à bord, en commençant par la `suivante`.
pub fn a_charger(
    catalogue: &Catalogue,
    f: &Fret,
    c: &Cargaison,
    depot: &Depot,
    ressources: &[IdRessource],
    suivante: u16,
    charge: f32,
) -> Option<(IdRessource, f32)> {
    let liste = voulues(catalogue, depot, ressources);
    let n = liste.len();
    // Au plus autant de plateformes qu'il en lève de pleines : les fonds de stock attendent.
    let places = places(f, charge);
    let a_bord = plateformes(catalogue, c, charge);
    liste
        .iter()
        .enumerate()
        .filter_map(|(k, &r)| {
            let masse = catalogue.ressource(r)?.masse;
            let (pleines, entamee) = plateformes_de(catalogue, c, r, charge);
            if entamee == 0.0 && a_bord >= places {
                return None;
            }
            let par_masse = if masse > 0.0 { (charge - entamee) / masse } else { f32::INFINITY };
            let q = par_masse.min(c.place(catalogue, f, r)).min(depot.disponible(r));
            let tour = (k + n - usize::from(suivante) % n) % n;
            // À l'arrondi près, elle est pleine, ou il n'y a plus de place.
            let utile = q > VIDE && (masse <= 0.0 || q * masse > charge * ARRONDI || q >= depot.disponible(r));
            utile.then_some(((entamee == 0.0, pleines, tour), r, q))
        })
        .min_by_key(|x| x.0)
        .map(|(_, r, q)| (r, q))
}

/// Où commencer le prochain chargement : après la dernière ressource à bord, dans le tour.
pub fn apres(catalogue: &Catalogue, c: &Cargaison, depot: &Depot, ressources: &[IdRessource], suivante: u16) -> u16 {
    let liste = voulues(catalogue, depot, ressources);
    let n = liste.len();
    if n == 0 {
        return 0;
    }
    let debut = usize::from(suivante) % n;
    let servies = (0..n).take_while(|k| c.quantite(liste[(debut + k) % n]) > VIDE).count();
    ((debut + servies) % n) as u16
}
