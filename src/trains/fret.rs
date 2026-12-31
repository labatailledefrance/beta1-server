//! Fret des trains (D-03, G-03) : les stocks d'une gare à l'autre ([`crate::fret`]).
//!
//! Toutes les [`PERIODE`] ticks, [`conduire`] mène chaque train à la gare de son étape et y décharge ; [`charger`]
//! demande ensuite aux dépôts de la gare de quoi remplir ses wagons ; [`recevoir`] y met ce que la logistique a cédé
//! au même tick, tel que c'est emballé.

use bevy::prelude::*;

use beta1_common::catalogue::{Cargaison, IdTrain};
use beta1_common::protocol::{CaleVue, EtatFret, Liaison, MAX_LOTS};

use super::{Gares, OrdreTrain, Roulage, Train};
use crate::app::{Phase, Tick, a_son_tour};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::fret::{Contenant, PERIODE, Quai, Voyage, au_lieu, remplir};
use crate::horaire;
use crate::lieux::Lieux;
use crate::logistique::{
    DemandeDeFret, Depots, DepotsPrets, LivraisonDeFret, Service, Stock, StocksDeLieu, conteneurs_vus, emballes_vus,
    lots_vus,
};
use crate::quais::Debarquements;

/// Ce qu'un train porte, et sa liaison de fret s'il en a une.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Wagons {
    /// Son fret, tel qu'il est emballé.
    pub stock: Stock,
    /// Où il en est de sa liaison.
    pub voyage: Option<Voyage>,
}

crate::etat::format::sauver_struct!(Wagons { stock, voyage });

impl Wagons {
    /// Une liaison qui commence, pour un train de type `genre` ; `None` : il ne porte pas de fret.
    pub(super) fn liaison(&self, catalogue: &Catalogue, genre: IdTrain, l: &Liaison) -> Option<Voyage> {
        let porte = catalogue.train(genre).is_some_and(|t| t.charge > 0.0);
        porte.then(|| Voyage::nouveau(l.clone(), !self.stock.est_vide()))
    }

    /// Masse de son fret (t), arrondie au-dessus.
    pub(super) fn tonnes(&self, catalogue: &Catalogue) -> u32 {
        (self.stock.masse(catalogue) / 1000.0).ceil() as u32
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
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) {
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
            let gare_tenue = (gares.tenue.tenu(gare), quai(&catalogue, lieux, gare));
            let (suite, laisse) = au_lieu(&catalogue, v, gare_tenue, &wagons.stock);
            if let Some((reste, stock)) = laisse {
                wagons.stock = reste;
                depots.write(StocksDeLieu { lieu: gare, stock });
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

/// Ce que cette gare a pour charger et décharger un train.
fn quai(catalogue: &Catalogue, lieux: &Lieux, gare: u32) -> Quai {
    let escale = lieux.genre(catalogue, gare).and_then(|t| t.escale);
    escale.map_or(Quai { debit: 0.0, levage: 0.0 }, |e| Quai::de(&e, 1.0))
}

/// Les trains à la gare de chargement demandent de quoi remplir leurs wagons ; plein, ou la gare vidée, un train passe
/// à la suite.
fn charger(
    (tick, catalogue, lieux): (Res<Tick>, Res<Catalogue>, Res<Lieux>),
    mut trains: Query<(&Train, &mut Wagons)>,
    depots: Depots,
    mut demandes: MessageWriter<DemandeDeFret>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) {
        return;
    }
    for (n, mut wagons) in &mut trains {
        let Some(v) = wagons.voyage.as_ref().filter(|v| v.a_charger()) else { continue };
        let Some(t) = catalogue.train(n.genre) else { continue };
        let Some(gare) = v.lieu(&lieux) else { continue };
        let quai = quai(&catalogue, &lieux, gare);
        let c =
            Contenant { numero: n.numero, stock: &wagons.stock, charge: t.charge, cargaison: Cargaison::Mixte, quai };
        let suite = match remplir((&catalogue, &lieux), depots.ouverts(), v, c) {
            Ok((suite, sienne)) => {
                demandes.write_batch(sienne);
                Some(suite)
            }
            Err(suite) => suite,
        };
        if wagons.voyage != suite {
            wagons.voyage = suite;
        }
    }
}

/// Met dans les wagons ce que les dépôts de la gare ont cédé.
fn recevoir(mut livraisons: MessageReader<LivraisonDeFret>, mut trains: Query<(&Train, &mut Wagons)>) {
    for l in livraisons.read() {
        if let Some((_, mut wagons)) = trains.iter_mut().find(|(n, _)| n.numero == l.contenant) {
            wagons.stock.absorber(l.stock.clone());
        }
    }
}

/// Ce qu'un train a à bord, tel que le client le voit ; `None` : rien, ni liaison.
pub fn wagons_vus(n: &Train, wagons: &Wagons) -> Option<CaleVue> {
    let quelque_chose = !wagons.stock.est_vide() || wagons.voyage.is_some();
    quelque_chose.then(|| CaleVue {
        numero: n.numero,
        lots: lots_vus(&wagons.stock.lots, MAX_LOTS),
        emballes: emballes_vus(&wagons.stock.emballes, MAX_LOTS),
        conteneurs: conteneurs_vus(&wagons.stock.conteneurs),
        liaison: wagons.voyage.as_ref().map(Voyage::vue),
        ..CaleVue::default()
    })
}
