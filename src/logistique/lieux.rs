//! Dépôts des lieux (LOCATIONS) : ceux que dote le scénario ([`au_depart`]) ; les autres s'ouvrent avec le premier stock
//! qui y est laissé ([`StocksDeLieu`]) ; ce qu'il y a dans une emprise ([`disponibles`], [`reunis`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IdRessource, Scenario};
use beta1_common::geo::Pos;

use super::{Depot, ProchainDepot, Stock, StocksDeLieu, VIDE};
use crate::catalogue::Catalogue;
use crate::lieux::Lieux;

/// Catégorie des mairies.
const MAIRIES: &str = "mairies";

/// Dépôts du départ, et s'ils sont ouverts, numérotés dans l'ordre : ceux que pose le scénario, puis un par lieu des catégories et des types
/// qu'il dote (G-06), dans l'ordre de `lieux.bin` (catégorie, tile, nom) ; un type qui a ses stocks n'a pas ceux de sa
/// catégorie. Un dépôt posé à portée d'une mairie en est le stock
/// (la FOB d'Ouessant) : il s'ouvre et se ferme avec elle.
pub(super) fn au_depart(scenario: &Scenario, lieux: &Lieux) -> Vec<(Depot, bool)> {
    let mairies = scenario.stocks_lieux.iter().find(|x| lieux.categorie(x.categorie) == MAIRIES);
    let mairie_de = |p: Pos| {
        let rayon = mairies?.rayon;
        let a_portee = lieux.de(MAIRIES).map(|(k, m)| (p.distance(m), k)).filter(|&(d, _)| d <= rayon);
        a_portee.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, k)| k)
    };
    let mut depots: Vec<(Depot, bool)> = Vec::with_capacity(scenario.depots.len());
    let mut des_mairies: BTreeMap<u32, Vec<(IdRessource, f32)>> = BTreeMap::new();
    for d in &scenario.depots {
        match mairie_de(d.position) {
            Some(k) => des_mairies.entry(k).or_default().extend(&d.stocks),
            None => depots.push((Depot::fixe(depots.len() as u32, d.position, d.rayon, d.stocks.clone()), true)),
        }
    }
    let a_part: Vec<usize> = scenario.stocks_lieux.iter().filter_map(|x| x.genre.map(usize::from)).collect();
    for x in &scenario.stocks_lieux {
        let avant = depots.len();
        let mairie = lieux.categorie(x.categorie) == MAIRIES;
        let dote = |k: u32| match (x.genre, lieux.indice_du_genre(k)) {
            (Some(voulu), genre) => genre == Some(usize::from(voulu)),
            (None, genre) => !genre.is_some_and(|g| a_part.contains(&g)),
        };
        for (k, pos) in lieux.de(lieux.categorie(x.categorie)).filter(|&(k, _)| dote(k)) {
            let mut d = Depot::fixe(depots.len() as u32, pos, x.rayon, x.stocks.clone());
            for (r, q) in des_mairies.remove(&k).unwrap_or_default() {
                d.ajouter(r, q);
            }
            depots.push((Depot { mairie, lieu: Some(k), ..d }, !mairie && lieux.exigee(k) == 0));
        }
        info!("stocks partiels : {} dépôts « {} »", depots.len() - avant, lieux.categorie(x.categorie));
    }
    depots
}

/// Range les stocks laissés dans un lieu : à son dépôt, sinon dans un nouveau, qui sert dans toute son emprise
/// et reste une fois vide.
pub(super) fn deposer(
    (catalogue, lieux): (Res<Catalogue>, Res<Lieux>),
    mut lus: MessageReader<StocksDeLieu>,
    mut prochain: ResMut<ProchainDepot>,
    mut depots: Query<&mut Depot>,
    mut commands: Commands,
) {
    if lus.is_empty() {
        return;
    }
    let mut nouveaux: BTreeMap<u32, Depot> = BTreeMap::new();
    for x in lus.read() {
        let ranger = |d: &mut Depot| d.stock.absorber(x.stock.clone());
        // Un lieu a un dépôt au plus.
        if let Some(mut d) = depots.iter_mut().find(|d| d.lieu == Some(x.lieu)) {
            ranger(&mut d);
            continue;
        }
        if let Some(d) = nouveaux.get_mut(&x.lieu) {
            ranger(d);
            continue;
        }
        let (Some(pos), Some(genre)) = (lieux.position(x.lieu), lieux.genre(&catalogue, x.lieu)) else { continue };
        let mut d = Depot::fixe(prochain.0, pos, genre.rayon, Vec::new());
        ranger(&mut d);
        info!("dépôt {} ouvert : {}", prochain.0, lieux.nom(x.lieu));
        prochain.0 += 1;
        nouveaux.insert(x.lieu, Depot { lieu: Some(x.lieu), ..d });
    }
    commands.spawn_batch(nouveaux.into_values());
}

/// Ceux des `depots` ouverts où l'on puise depuis `p`, ceux à moins de `portee` compris ([`super::Demande::portee`]) ;
/// jamais la soute d'un navire. Par numéro : une somme de flottants dépend de son ordre, et celui des dépôts change à la
/// reprise.
fn a_portee<'a>(depots: impl Iterator<Item = &'a Depot>, p: Pos, portee: f32) -> Vec<&'a Depot> {
    let ici = |d: &&Depot| d.navire.is_none() && d.pos.distance(p) <= d.rayon.max(portee);
    let mut la: Vec<&Depot> = depots.filter(ici).collect();
    la.sort_unstable_by_key(|d| d.numero);
    la
}

/// Ce que les dépôts à portée de `p` distribuent ensemble : pas ce qui est sur palettes.
pub fn disponibles<'a>(depots: impl Iterator<Item = &'a Depot>, p: Pos, portee: f32) -> BTreeMap<IdRessource, f32> {
    let mut total = BTreeMap::new();
    for (r, q) in a_portee(depots, p, portee).into_iter().flat_map(Depot::disponibles) {
        if q > VIDE {
            *total.entry(r).or_insert(0.0) += q;
        }
    }
    total
}

/// Tout ce que gardent les dépôts à portée de `p`, tel qu'il est emballé.
pub fn reunis<'a>(depots: impl Iterator<Item = &'a Depot>, p: Pos, portee: f32) -> Stock {
    let mut total = Stock::default();
    for d in a_portee(depots, p, portee) {
        total.absorber(d.stock.clone());
    }
    total
}
