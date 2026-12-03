//! Alertes communes (D-04) : les mêmes pour tous les joueurs, sans résumé du front.
//!
//! Une fois par seconde, le plugin relève les unités au sol dont une arme est sous le
//! seuil « munitions basses » de son type (part de la dotation, comparée arme par arme)
//! et les véhicules dont le réservoir est sous le seuil « carburant bas » de leur
//! motorisation. Une alerte garde sa position et son tick d'apparition tant qu'elle
//! dure ; elle disparaît quand l'unité est ravitaillée (ou n'est plus). Le réseau envoie
//! la liste entière à tous les clients quand elle change ([`Alertes::version`]).
//!
//! Elles se déduisent de l'état : ni dans le hash d'état, ni dans l'instantané (après une
//! reprise, elles réapparaissent à la première seconde, avec ce tick d'apparition).

use bevy::prelude::*;

use beta1_common::protocol::{AlerteVue, GenreAlerte, MAX_ALERTES};

use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::unites::{Feu, Mobile, Unite};
use crate::vehicules::Carburant;

/// Période du relevé (ticks) : 1 s.
const PERIODE: u64 = 20;

/// Alertes en cours, (unité, genre) strictement croissants, [`MAX_ALERTES`] au plus.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Alertes {
    /// Alertes.
    pub liste: Vec<AlerteVue>,
    /// Change avec la liste.
    pub version: u64,
}

/// Plugin des alertes.
pub struct AlertesPlugin;

impl Plugin for AlertesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Alertes>().add_systems(FixedUpdate, relever.in_set(Phase::Nettoyage));
    }
}

/// Relève les alertes, une fois par seconde.
fn relever(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: Query<(&Unite, &Mobile, Option<&Feu>, Option<&Carburant>)>,
    mut alertes: ResMut<Alertes>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = unites.iter().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let avant = &alertes.liste;
    let mut nouvelles = Vec::new();
    for (u, m, feu, carburant) in liste {
        let Some(t) = catalogue.unite(u.genre) else { continue };
        let munitions = feu.is_some_and(|f| {
            t.armes.iter().zip(&f.armes).any(|(d, e)| (e.restant() as f32) < t.seuil_alerte * d.total() as f32)
        });
        let carburant = match (carburant, t.vehicule.as_ref()) {
            (Some(c), Some(v)) => c.litres < v.seuil_alerte * v.reservoir,
            _ => false,
        };
        for (vrai, genre) in [(munitions, GenreAlerte::MunitionsBasses), (carburant, GenreAlerte::CarburantBas)] {
            if !vrai || nouvelles.len() >= MAX_ALERTES {
                continue;
            }
            let deja = avant.binary_search_by_key(&(u.numero, genre), |a| (a.unite, a.genre)).ok().map(|k| avant[k]);
            nouvelles.push(deja.unwrap_or(AlerteVue { unite: u.numero, genre, pos: m.pos, depuis: tick.0 }));
        }
    }
    if nouvelles != alertes.liste {
        alertes.liste = nouvelles;
        alertes.version += 1;
    }
}
