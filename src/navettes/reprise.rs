//! Reprise des stocks laissés sur une grève (G-06, ordre `Reprendre`) : la navette d'un engin de débarquement va prendre un
//! dépôt à terre et le porte aux cales d'un navire. Une force qui rembarque ([`super::retour`]) n'abandonne pas ce qu'elle
//! a débarqué.
//!
//! Mêmes étapes que le rembarquement, que [`super::retour::mener`] enchaîne. Échoué, l'engin charge pendant la durée du
//! catalogue, puis demande au dépôt sa pleine charge, la même part de chaque ressource ([`puiser`]) : la logistique la lui
//! livre comme à un cargo au port ([`crate::navires::fret`]). Le dépôt vidé, ou le navire plein, il rentre. Ce qui est sur
//! palettes ou en conteneur reste à terre : il faut un port pour le lever.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::protocol::EtapeNavette;

use crate::app::{Tick, ticks_de};
use crate::catalogue::Catalogue;
use crate::fret::{Lots, masse, reduire};
use crate::logistique::{Demande, Demandeur, Depot, Depots, VIDE};
use crate::navires::{Cale, Nage, Navette, Navire, OrdreNavire, etrave};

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
    /// Le navire n'a plus de place dans ses cales.
    pub comble: bool,
}

/// La navette d'un engin qui reprend des stocks, et leur dépôt.
fn reprise(ordre: &OrdreNavire) -> Option<(Navette, u32)> {
    match *ordre {
        OrdreNavire::Navette(x) => Some((x, x.depot?)),
        _ => None,
    }
}

/// Ce qu'un engin peut prendre à ce dépôt : tout ce qui est en vrac, sauf les corps.
fn a_prendre(catalogue: &Catalogue, d: &Depot) -> Lots {
    let corps = catalogue.sante().map(|s| s.corps);
    d.disponibles().into_iter().filter(|&(r, q)| q > VIDE && Some(r) != corps).collect()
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
    let garnis = depots.ouverts().filter(|d| vises.contains(&d.numero) && !a_prendre(catalogue, d).is_empty());
    let garnis: BTreeSet<u32> = garnis.map(|d| d.numero).collect();
    let etat = |(n, o, cale): (&Navire, &OrdreNavire, &Cale)| {
        let (x, depot) = reprise(o)?;
        let comble = places.get(&x.navire).is_none_or(|&p| p <= VIDE);
        let (charge, reste) = (!cale.stocks.is_empty(), garnis.contains(&depot));
        Some((n.numero, Reprise { navire: x.navire, charge, reste, comble }))
    };
    navires.into_iter().filter_map(etat).collect()
}

/// Les engins échoués depuis le temps d'un chargement demandent leur charge au dépôt (phase Logistique), une fois par
/// seconde ; [`crate::navires::fret`] la met à leur bord.
pub fn puiser(
    (tick, catalogue, depots): (Res<Tick>, Res<Catalogue>, Depots),
    navires: Query<(&Navire, Option<&Nage>, &OrdreNavire, &Cale)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(super::PERIODE) || navires.iter().all(|(_, _, o, _)| reprise(o).is_none()) {
        return;
    }
    let mut tous: Vec<_> = navires.iter().collect();
    tous.sort_unstable_by_key(|x| x.0.numero);
    let lus: Vec<Lu> = tous.iter().map(|&(n, _, o, cale)| (n, o, cale)).collect();
    let mut places = places(&catalogue, &lus);
    let prets = tous.iter().filter_map(|(n, nage, o, cale)| {
        let ((x, depot), t) = (reprise(o)?, catalogue.navire(n.genre)?);
        let pret = x.etape == EtapeNavette::ATerre && tick.0 >= x.depuis + ticks_de(t.chargement);
        let nage = nage.filter(|a| a.echoue && pret && cale.stocks.is_empty())?;
        Some((n.numero, x.navire, depot, t, etrave(nage, t)))
    });
    for (numero, navire, depot, t, etrave) in prets {
        let Some(d) = depots.ouverts().find(|d| d.numero == depot && d.pos.distance(etrave) <= PORTEE) else {
            continue;
        };
        let Some(place) = places.get_mut(&navire) else { continue };
        let mut lots = a_prendre(&catalogue, d);
        reduire(&catalogue, &mut lots, t.charge.min(*place));
        *place -= masse(&catalogue, &lots);
        info!(numero, "reprise : {:.0} t prises au dépôt {depot}", masse(&catalogue, &lots) / 1000.0);
        let demandeur = Demandeur::Fret(numero);
        demandes.write_batch(lots.into_iter().map(|(ressource, quantite)| Demande {
            demandeur,
            pos: d.pos,
            ressource,
            secours: None,
            quantite,
            portee: 0.0,
        }));
    }
}
