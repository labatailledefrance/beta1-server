//! Reprise des stocks laissés sur une grève (G-06, ordre `Reprendre`) : la navette d'un engin de débarquement va prendre un
//! dépôt à terre et le porte aux cales d'un navire. Une force qui rembarque ([`super::retour`]) n'abandonne pas ce qu'elle
//! a débarqué.
//!
//! Mêmes étapes que le rembarquement, que [`super::retour::mener`] enchaîne. Échoué, l'engin charge pendant la durée du
//! catalogue, puis demande au dépôt sa pleine charge, la même part de chaque ressource, palettes comprises
//! ([`puiser`]) : la logistique la lui cède comme à un cargo au port ([`crate::navires::fret`]). Le dépôt vidé, ou le
//! navire plein, il rentre. Un conteneur plein reste à terre : il faut les grues d'un port pour le lever.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::protocol::EtapeNavette;

use super::super::{Cale, Nage, Navette, Navire, OrdreNavire, etrave};
use crate::app::{Tick, a_son_tour, ticks_de};
use crate::catalogue::Catalogue;
use crate::horaire;
use crate::logistique::{DemandeDeFret, Depot, Depots, Manutention, Stock, VIDE};

/// Un dépôt à moins de cela de l'étrave (m) se charge : la largeur d'un grand estran, et de quoi être hors d'atteinte de la
/// marée. Plus loin, l'engin attend que la mer monte.
const PORTEE: f32 = 600.0;

/// Où en est la reprise d'un engin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Reprise {
    /// Navire où il les porte.
    pub navire: u32,
    /// Il a des stocks à bord.
    pub charge: bool,
    /// Il reste de quoi prendre au dépôt.
    pub reste: bool,
    /// Le navire n'a plus de place dans ses cales pour rien de ce qui reste.
    pub comble: bool,
}

/// La navette d'un engin qui reprend des stocks, et leur dépôt.
fn reprise(ordre: &OrdreNavire) -> Option<(Navette, u32)> {
    match *ordre {
        OrdreNavire::Navette(x) => Some((x, x.depot?)),
        _ => None,
    }
}

/// Ce que des engins peuvent prendre à ce dépôt : tout, sauf les conteneurs et les corps.
fn a_prendre(catalogue: &Catalogue, d: &Depot) -> Stock {
    let mut stock = Stock { conteneurs: Vec::new(), ..d.stock.clone() };
    if let Some(corps) = catalogue.sante().map(|s| s.corps) {
        stock.retirer_parts(corps, stock.parts(corps));
    }
    stock
}

/// Ce qu'en emporte un engin qui porte `charge` kg.
fn emporte(catalogue: &Catalogue, stock: &Stock, charge: f32) -> Stock {
    stock.part(catalogue, &Stock::default(), charge, Manutention::SANS_GRUE)
}

/// Un navire à flot ou non, son ordre et ses cales.
pub(super) type Lu<'a> = (&'a Navire, &'a OrdreNavire, &'a Cale);

/// Place dans les cales de chaque navire où l'on ramène des stocks (kg), ce que ses engins lui portent déjà compté.
/// `navires` : tous, par numéro, car une somme de flottants dépend de son ordre.
fn places(catalogue: &Catalogue, navires: &[Lu]) -> BTreeMap<u32, f32> {
    let mut places: BTreeMap<u32, f32> =
        navires.iter().filter_map(|(_, o, _)| Some((reprise(o)?.0.navire, 0.0))).collect();
    for (n, o, cale) in navires {
        let r = reprise(o);
        let Some(place) = places.get_mut(&r.map_or(n.numero, |(x, _)| x.navire)) else { continue };
        if r.is_none() {
            *place += catalogue.navire(n.genre).map_or(0.0, |t| t.charge);
        }
        *place -= cale.masse(catalogue);
    }
    places
}

/// Où en est chaque engin qui reprend des stocks, par son numéro.
pub(super) fn relever(catalogue: &Catalogue, depots: &Depots, mut navires: Vec<Lu>) -> BTreeMap<u32, Reprise> {
    let vises: BTreeSet<u32> = navires.iter().filter_map(|(_, o, _)| Some(reprise(o)?.1)).collect();
    if vises.is_empty() {
        return BTreeMap::new();
    }
    navires.sort_unstable_by_key(|x| x.0.numero);
    let places = places(catalogue, &navires);
    let vises = depots.ouverts().filter(|d| vises.contains(&d.numero));
    let garnis = vises.map(|d| (d.numero, a_prendre(catalogue, d))).filter(|(_, stock)| !stock.est_vide());
    let garnis: BTreeMap<u32, Stock> = garnis.collect();
    let etat = |(n, o, cale): (&Navire, &OrdreNavire, &Cale)| {
        let (x, depot) = reprise(o)?;
        let place = places.get(&x.navire).copied().unwrap_or(0.0).min(catalogue.navire(n.genre)?.charge);
        let reste = garnis.get(&depot);
        // Il a encore de la place, mais pas pour une palette de ce qui reste.
        let comble = place <= VIDE || reste.is_some_and(|stock| emporte(catalogue, stock, place).est_vide());
        let charge = !cale.stock.est_vide();
        Some((n.numero, Reprise { navire: x.navire, charge, reste: reste.is_some(), comble }))
    };
    navires.into_iter().filter_map(etat).collect()
}

/// Les engins échoués depuis le temps d'un chargement demandent leur charge au dépôt (phase Logistique), une fois par
/// seconde ; [`crate::navires::fret`] la met à leur bord.
pub fn puiser(
    (tick, catalogue, depots): (Res<Tick>, Res<Catalogue>, Depots),
    navires: Query<(&Navire, Option<&Nage>, &OrdreNavire, &Cale)>,
    mut demandes: MessageWriter<DemandeDeFret>,
) {
    if !a_son_tour(tick.0, super::PERIODE, horaire::QUAIS) || navires.iter().all(|(_, _, o, _)| reprise(o).is_none()) {
        return;
    }
    let mut tous: Vec<_> = navires.iter().collect();
    tous.sort_unstable_by_key(|x| x.0.numero);
    let lus: Vec<Lu> = tous.iter().map(|&(n, _, o, cale)| (n, o, cale)).collect();
    let mut places = places(&catalogue, &lus);
    let prets = tous.iter().filter_map(|(n, nage, o, cale)| {
        let ((x, depot), t) = (reprise(o)?, catalogue.navire(n.genre)?);
        let pret = x.etape == EtapeNavette::ATerre && tick.0 >= x.depuis + ticks_de(t.chargement);
        let nage = nage.filter(|a| a.echoue && pret && cale.stock.est_vide())?;
        Some((n.numero, x.navire, depot, t, etrave(nage, t)))
    });
    for (numero, navire, depot, t, etrave) in prets {
        let Some(d) = depots.ouverts().find(|d| d.numero == depot && d.pos.distance(etrave) <= PORTEE) else {
            continue;
        };
        let Some(place) = places.get_mut(&navire) else { continue };
        let stock = emporte(&catalogue, &a_prendre(&catalogue, d), t.charge.min(*place));
        if stock.est_vide() {
            continue;
        }
        let masse = stock.masse(&catalogue);
        *place -= masse;
        info!(numero, "reprise : {:.0} t prises au dépôt {depot}", masse / 1000.0);
        demandes.write(DemandeDeFret { contenant: numero, pos: d.pos, portee: 0.0, stock });
    }
}
