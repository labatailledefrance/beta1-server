//! Fret des trains (D-03, G-03) : les stocks d'une gare à l'autre ([`crate::fret`]).
//!
//! Toutes les [`PERIODE`] ticks, [`conduire`] mène chaque train à la gare de son étape et y décharge ; [`charger`]
//! demande ensuite aux dépôts de la gare de quoi remplir ses wagons ; [`recevoir`] y met ce que la logistique a servi
//! au même tick.

use bevy::prelude::*;

use beta1_common::catalogue::{Cargaison, IdTrain};
use beta1_common::protocol::{CaleVue, EtatFret, Liaison, MAX_LOTS};

use super::{Gares, OrdreTrain, Roulage, Train};
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::fret::{Contenant, Lots, PERIODE, Voyage, au_lieu, masse, oter, recus, remplir};
use crate::lieux::Lieux;
use crate::logistique::{Demande, Depots, DepotsPrets, Livraison, Service, StocksDeLieu, ajouter};
use crate::quais::Debarquements;

/// Ce qu'un train porte, et sa liaison de fret s'il en a une.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Wagons {
    /// Son fret.
    pub stocks: Lots,
    /// Où il en est de sa liaison.
    pub voyage: Option<Voyage>,
}

crate::etat::format::sauver_struct!(Wagons { stocks, voyage });

impl Wagons {
    /// Une liaison qui commence, pour un train de type `genre` ; `None` : il ne porte pas de fret.
    pub(super) fn liaison(&self, catalogue: &Catalogue, genre: IdTrain, l: &Liaison) -> Option<Voyage> {
        let porte = catalogue.train(genre).is_some_and(|t| t.charge > 0.0);
        porte.then(|| Voyage::nouveau(l.clone(), !self.stocks.is_empty()))
    }

    /// Masse de son fret (t), arrondie au-dessus.
    pub(super) fn tonnes(&self, catalogue: &Catalogue) -> u32 {
        (masse(catalogue, &self.stocks) / 1000.0).ceil() as u32
    }
}

/// Ajoute le fret au plugin des trains.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Train, Wagons>("trains.wagons");
    app.add_systems(
        FixedUpdate,
        charger
            .in_set(Phase::Logistique)
            .after(Debarquements)
            .after(DepotsPrets)
            .after(crate::navires::soutes::ravitailler)
            .before(Service),
    )
    .add_systems(FixedUpdate, recevoir.in_set(Phase::Logistique).after(Service));
}

/// Fait avancer chaque liaison : le train rejoint sa gare, y attend une garnison, y décharge.
pub(super) fn conduire(
    (tick, catalogue, gares): (Res<Tick>, Res<Catalogue>, Gares),
    mut trains: Query<(&Train, &Roulage, &mut OrdreTrain, &mut Wagons)>,
    mut depots: MessageWriter<StocksDeLieu>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = trains.iter_mut().filter(|x| x.3.voyage.is_some()).collect();
    liste.sort_unstable_by_key(|x| x.0.numero);
    for (n, r, ordre, wagons) in &mut liste {
        let Some(v) = wagons.voyage.clone() else { continue };
        let lieux = &gares.tenue.lieux;
        let Some(gare) = v.lieu(lieux).filter(|&k| gares.dessert(k)) else {
            info!(numero = n.numero, "train : ce lieu n'est pas une gare");
            wagons.voyage = None;
            continue;
        };
        let suite = if r.gare == Some(gare) && **ordre == OrdreTrain::Tenir {
            let gare_tenue = (gares.tenue.tenu(gare), debit(&catalogue, lieux, gare));
            let (suite, laisses) = au_lieu(&catalogue, v, gare_tenue, &wagons.stocks);
            if !laisses.is_empty() {
                oter(&mut wagons.stocks, &laisses);
                depots.write(StocksDeLieu { lieu: gare, stocks: laisses });
            }
            suite
        } else {
            ordre.set_if_neq(OrdreTrain::Rejoindre { gare });
            Some(Voyage { etat: EtatFret::EnRoute, ..v })
        };
        if wagons.voyage != suite {
            wagons.voyage = suite;
        }
    }
}

/// Fret que les manutentionnaires de cette gare chargent ou déchargent (kg/s).
fn debit(catalogue: &Catalogue, lieux: &Lieux, gare: u32) -> f32 {
    lieux.genre(catalogue, gare).and_then(|t| t.escale).map_or(0.0, |e| e.debit)
}

/// Les trains à la gare de chargement demandent de quoi remplir leurs wagons ; plein, ou la gare vidée, un train passe
/// à la suite.
fn charger(
    (tick, catalogue, lieux): (Res<Tick>, Res<Catalogue>, Res<Lieux>),
    mut trains: Query<(&Train, &mut Wagons)>,
    depots: Depots,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    for (n, mut wagons) in &mut trains {
        let Some(v) = wagons.voyage.as_ref().filter(|v| v.a_charger()) else { continue };
        let Some(t) = catalogue.train(n.genre) else { continue };
        let debit = v.lieu(&lieux).map_or(0.0, |gare| debit(&catalogue, &lieux, gare));
        let c =
            Contenant { numero: n.numero, lots: &wagons.stocks, charge: t.charge, cargaison: Cargaison::Mixte, debit };
        match remplir((&catalogue, &lieux), depots.ouverts(), v, c) {
            Ok(siennes) => {
                demandes.write_batch(siennes);
            }
            Err(suite) if wagons.voyage != suite => wagons.voyage = suite,
            Err(_) => {}
        }
    }
}

/// Met dans les wagons ce que les dépôts de la gare ont servi.
fn recevoir(mut livraisons: MessageReader<Livraison>, mut trains: Query<(&Train, &mut Wagons)>) {
    let mut recus = recus(livraisons.read());
    if recus.is_empty() {
        return;
    }
    for (n, mut wagons) in &mut trains {
        for (r, q) in recus.remove(&n.numero).into_iter().flatten() {
            ajouter(&mut wagons.stocks, r, q);
        }
    }
}

/// Ce qu'un train a à bord, tel que le client le voit ; `None` : rien, ni liaison.
pub fn wagons_vus(n: &Train, wagons: &Wagons) -> Option<CaleVue> {
    let quelque_chose = !wagons.stocks.is_empty() || wagons.voyage.is_some();
    quelque_chose.then(|| CaleVue {
        numero: n.numero,
        lots: wagons.stocks.iter().take(MAX_LOTS).map(|&(r, q)| (r.0, q)).collect(),
        liaison: wagons.voyage.as_ref().map(Voyage::vue),
        ..CaleVue::default()
    })
}
