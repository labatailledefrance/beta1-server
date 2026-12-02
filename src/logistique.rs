//! Logistique (SYSTEMES, cargaison et logistique ; G-03) : dépôts et prélèvements.
//!
//! Premier pas : les dépôts du scénario (le dépôt de F-34 de la FOB Ouessant)
//! et le plein des aéronefs posés à leur portée. Un plugin qui a besoin d'une
//! ressource envoie une [`Demande`] ; le dépôt le plus ancien du scénario qui
//! est à portée et en a la sert, et répond par une [`Livraison`]. Comme une
//! file de requêtes traitée dans l'ordre des numéros des demandeurs : le
//! résultat ne dépend pas de l'ordre d'arrivée.
//!
//! Viendront la cargaison au détail (masse, volume, lots), le transport et les
//! mairies comme dépôts par défaut.

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::Pos;

use crate::app::{Phase, ScenarioEnCours};

/// Dépôt : un stock par ressource, puisé dans un rayon.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Depot {
    /// Rang dans le scénario : ordre de service et du hash d'état.
    pub numero: u32,
    /// Position.
    pub pos: Pos,
    /// Rayon où l'on y puise (m).
    pub rayon: f32,
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
}

/// Demande d'une ressource à un dépôt (phase Logistique, avant [`Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Demande {
    /// Numéro du demandeur (unité ou aéronef) : ordre de service.
    pub demandeur: u32,
    /// Où il est.
    pub pos: Pos,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité voulue.
    pub quantite: f32,
}

/// Ce qu'un dépôt a donné (phase Logistique, après [`Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Livraison {
    /// Numéro du demandeur.
    pub demandeur: u32,
    /// Ressource donnée (celle de la demande).
    pub ressource: IdRessource,
    /// Quantité donnée, plus de zéro.
    pub quantite: f32,
}

/// Service des demandes : les demandeurs se rangent avant, les livraisons se lisent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Service;

/// Plugin de la logistique.
pub struct LogistiquePlugin;

impl Plugin for LogistiquePlugin {
    fn build(&self, app: &mut App) {
        let depots: Vec<Depot> = app
            .world()
            .resource::<ScenarioEnCours>()
            .0
            .as_ref()
            .map(|s| {
                s.depots
                    .iter()
                    .enumerate()
                    .map(|(k, d)| Depot { numero: k as u32, pos: d.position, rayon: d.rayon, stocks: d.stocks.clone() })
                    .collect()
            })
            .unwrap_or_default();
        for d in depots {
            app.world_mut().spawn(d);
        }
        app.add_message::<Demande>()
            .add_message::<Livraison>()
            .add_systems(FixedUpdate, servir.in_set(Phase::Logistique).in_set(Service));
    }
}

/// Sert les demandes par numéro de demandeur croissant, au premier dépôt à portée qui a la ressource.
fn servir(mut lues: MessageReader<Demande>, mut depots: Query<&mut Depot>, mut livraisons: MessageWriter<Livraison>) {
    let mut demandes: Vec<&Demande> = lues.read().collect();
    if demandes.is_empty() {
        return;
    }
    demandes.sort_by_key(|d| d.demandeur);
    let mut liste: Vec<Mut<Depot>> = depots.iter_mut().collect();
    liste.sort_by_key(|d| d.numero);
    for d in demandes {
        if d.quantite.is_nan() || d.quantite <= 0.0 {
            continue;
        }
        for depot in liste.iter_mut() {
            if depot.pos.distance(d.pos) > depot.rayon {
                continue;
            }
            let Some(k) = depot.stocks.iter().position(|(r, q)| *r == d.ressource && *q > 0.0) else { continue };
            let donne = depot.stocks[k].1.min(d.quantite);
            depot.stocks[k].1 -= donne;
            livraisons.write(Livraison { demandeur: d.demandeur, ressource: d.ressource, quantite: donne });
            break;
        }
    }
}

crate::sauvegarde::format::sauver_struct!(Depot { numero, pos, rayon, stocks });
