//! Dépôts ouverts et fermés. Le monde en compte des dizaines de milliers, presque tous fermés : les stocks des mairies et
//! des lieux que personne n'a repris. Un marqueur ([`Ferme`]) les range à part ; qui sert ou se sert ne parcourt que les
//! ouverts ([`Depots`]).

use std::collections::BTreeSet;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::codec::{self, Reader, Writer};

use super::{Depot, PERIODE_LIEUX, ProchainDepot};
use crate::app::{ScenarioEnCours, Tick, a_son_tour};
use crate::catalogue::Catalogue;
use crate::lieux::Tenue;
use crate::mairies::Ruines;
use crate::navires::{Nage, Navire};
use crate::zombies::presence::Presence;

/// Tour, dans la seconde, de l'ouverture des lieux ([`a_son_tour`]).
const DECALAGE_LIEUX: u64 = 17;

/// Dépôt inutilisable : un lieu qui n'a pas sa garnison ; une mairie, tant que des zombies sont dans son rayon, que
/// personne ne l'a reprise ou qu'elle est en ruine ([`ouvrir_lieux`]) ; la soute d'un navire en haute mer
/// ([`suivre_navires`]).
#[derive(Component, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ferme;

impl crate::etat::format::Sauver for Ferme {
    fn ecrire(&self, _: &mut Writer) {}

    fn lire(_: &mut Reader) -> codec::Result<Ferme> {
        Ok(Ferme)
    }
}

/// Les dépôts, en lecture.
#[derive(SystemParam)]
pub struct Depots<'w, 's> {
    ouverts: Query<'w, 's, &'static Depot, Without<Ferme>>,
    fermes: Query<'w, 's, &'static Depot, With<Ferme>>,
}

impl Depots<'_, '_> {
    /// Ceux où l'on puise, dans un ordre quelconque.
    pub fn ouverts(&self) -> impl Iterator<Item = &Depot> {
        self.ouverts.iter()
    }

    /// Tous, dans un ordre quelconque.
    pub fn tous(&self) -> impl Iterator<Item = &Depot> {
        self.ouverts.iter().chain(&self.fermes)
    }

    /// Le dépôt `numero`, même fermé.
    pub fn de(&self, numero: u32) -> Option<&Depot> {
        self.tous().find(|d| d.numero == numero)
    }
}

/// Une fois par seconde, la soute d'aviation de chaque navire à flot que le scénario a approvisionné
/// devient un dépôt qui couvre son pont d'envol (PHA).
pub(super) fn ouvrir_soutes(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    navires: Query<(&Navire, &Nage)>,
    depots: Depots,
    mut prochain: ResMut<ProchainDepot>,
    mut commands: Commands,
) {
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    let Some(s) = scenario.0.as_ref() else { return };
    let ouvertes: BTreeSet<u32> = depots.tous().filter_map(|d| d.navire).collect();
    let mut nouvelles: Vec<_> = navires
        .iter()
        .filter(|(n, _)| !ouvertes.contains(&n.numero))
        .filter_map(|(n, x)| {
            let stocks = &s.navires.get(usize::from(n.rang))?.aviation;
            let t = catalogue.navire(n.genre).filter(|t| t.pont.is_some() && !stocks.is_empty())?;
            Some((n.numero, x.pos, t.longueur / 2.0, stocks.clone()))
        })
        .collect();
    nouvelles.sort_by_key(|x| x.0);
    for (navire, pos, rayon, stocks) in nouvelles {
        let numero = prochain.0;
        prochain.0 += 1;
        info!(numero = navire, "navire : soute d'aviation, dépôt {numero}");
        commands.spawn(Depot { navire: Some(navire), ..Depot::fixe(numero, pos, rayon, stocks) });
    }
}

/// Les soutes d'aviation suivent leur navire ; en haute mer avec lui (G-01), elles sont fermées, et rouvrent dans la
/// seconde de son retour.
pub(super) fn suivre_navires(
    tick: Res<Tick>,
    navires: Query<(&Navire, &Nage)>,
    mut ouvertes: Query<(Entity, &mut Depot), Without<Ferme>>,
    mut fermees: Query<(Entity, &mut Depot), With<Ferme>>,
    mut commands: Commands,
) {
    let ou = |n: u32| navires.iter().find(|(x, _)| x.numero == n).map(|(_, x)| x.pos);
    for (e, mut d) in &mut ouvertes {
        let Some(n) = d.navire else { continue };
        match ou(n) {
            Some(pos) if d.pos != pos => d.pos = pos,
            Some(_) => {}
            None => {
                commands.entity(e).insert(Ferme);
            }
        }
    }
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    for (e, mut d) in &mut fermees {
        if let Some(pos) = d.navire.and_then(ou) {
            d.pos = pos;
            commands.entity(e).remove::<Ferme>();
        }
    }
}

/// Une fois par seconde, les stocks d'un lieu s'ouvrent quand il a sa garnison ([`Tenue`]), et se
/// ferment dès qu'il ne l'a plus. Une mairie s'en passe : elle est reprise quand sa tile est active et qu'aucun zombie
/// n'est dans son rayon ; perdue sinon. Reprise, elle le reste quand sa tile s'endort, tant qu'aucun
/// zombie n'y vient (A-14). Ses stocks ne servent qu'une fois reprise, et debout ([`crate::mairies`]).
pub(super) fn ouvrir_lieux(
    tick: Res<Tick>,
    (tenue, presence): (Tenue, Presence),
    ruines: Res<Ruines>,
    depots: Query<(Entity, &Depot, Has<Ferme>)>,
    mut commands: Commands,
) {
    if !a_son_tour(tick.0, PERIODE_LIEUX, DECALAGE_LIEUX) {
        return;
    }
    for (e, d, ferme) in &depots {
        if d.lieu.is_none() && !d.mairie {
            continue;
        }
        let reprise = || {
            let debout = !ruines.mairies.contains_key(&d.numero);
            debout && presence.toujours_tenu(d.pos, d.rayon, !ferme)
        };
        let ouvre = d.lieu.is_none_or(|k| tenue.tenu(k)) && (!d.mairie || reprise());
        if ouvre != ferme {
            continue;
        }
        if d.mairie {
            info!("mairie {} {}", d.numero, if ouvre { "reprise" } else { "perdue" });
        }
        if ouvre {
            commands.entity(e).remove::<Ferme>();
        } else {
            commands.entity(e).insert(Ferme);
        }
    }
}
