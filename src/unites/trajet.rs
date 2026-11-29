//! Trajets des unités : itinéraires calculés en tâche de fond, rendus à un
//! tick fixé (A-12, P-24).
//!
//! Quand l'ordre d'une unité demande un but que son [`Trajet`] ne mène pas,
//! la planification prend un instantané (terrains des tiles actives, réseau
//! routier) et lance le calcul dans un thread. Le résultat est repris au tick
//! `lancement + DELAI_CHEMIN`, que la simulation attend si le calcul n'a pas
//! fini : comme un job dont on lit le résultat à une heure fixée d'avance, le
//! monde ne dépend ni de la charge de la machine ni du nombre de threads.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::{Mobile, Ordre, Unite};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::routes::Routes;
use crate::routes::grille::Grille;
use crate::routes::itineraire::{self, Demande, Pas};
use crate::tiles::{TileActive, TilesActives};

/// Délai entre le lancement d'un calcul d'itinéraire et sa reprise (ticks) : 1,5 s.
pub const DELAI_CHEMIN: u64 = 30;

/// Itinéraire suivi par une unité.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Trajet {
    /// But pour lequel il a été calculé ; `None` : aucun.
    pub pour: Option<Pos>,
    /// Pas restants, le prochain en tête.
    pub pas: VecDeque<Pas>,
    /// Dernier point du trajet : là où l'unité se tient une fois arrivée.
    pub arrivee: Option<Pos>,
    /// Aucun chemin vers ce but : l'unité attend un autre ordre.
    pub echec: bool,
}

/// Calcul en cours pour une unité.
struct EnCours {
    but: Pos,
    pret_au: u64,
    tache: Tache,
}

/// Calcul dans un thread, ou déjà fait (thread impossible : calculé sur place, même résultat).
enum Tache {
    Thread(JoinHandle<Option<Vec<Pas>>>),
    Fait(Option<Vec<Pas>>),
}

impl Tache {
    fn resultat(self) -> Option<Vec<Pas>> {
        match self {
            // Un thread qui a paniqué ne rend pas de chemin.
            Tache::Thread(t) => t.join().ok().flatten(),
            Tache::Fait(r) => r,
        }
    }
}

/// Calculs en cours, par numéro d'unité.
#[derive(Resource, Default)]
pub struct Planifications(Mutex<BTreeMap<u32, EnCours>>);

impl Planifications {
    /// Nombre de calculs en cours.
    pub fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
    /// Aucun calcul en cours.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Reprend les calculs arrivés à leur tick, puis lance ceux que les ordres demandent.
#[allow(clippy::too_many_arguments)]
pub fn planifier(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    routes: Res<Routes>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    planifications: Res<Planifications>,
    mut unites: Query<(&Unite, &Mobile, &Ordre, &mut Trajet)>,
) {
    let mut en_cours = planifications.0.lock().unwrap_or_else(PoisonError::into_inner);
    // Instantané des terrains, pris une fois par tick au besoin.
    let mut grille: Option<Grille> = None;
    for (u, m, ordre, mut trajet) in &mut unites {
        let voulu = match *ordre {
            Ordre::Rejoindre { but } => Some(but),
            Ordre::Tenir => None,
        };
        // Reprise : à son tick, jamais avant ni après.
        if en_cours.get(&u.numero).is_some_and(|c| c.pret_au <= tick.0)
            && let Some(c) = en_cours.remove(&u.numero)
        {
            let pas = c.tache.resultat();
            if voulu == Some(c.but) {
                let arrivee = pas.as_ref().and_then(|p| p.last()).map(|p| p.pos);
                *trajet =
                    Trajet { pour: Some(c.but), echec: pas.is_none(), pas: pas.unwrap_or_default().into(), arrivee };
            }
        }
        let Some(but) = voulu else {
            // Tenir : plus de trajet ; un calcul en cours finit seul, ignoré.
            en_cours.remove(&u.numero);
            if trajet.pour.is_some() {
                *trajet = Trajet::default();
            }
            continue;
        };
        if trajet.pour == Some(but) || en_cours.get(&u.numero).is_some_and(|c| c.but == but) {
            continue;
        }
        let Some(t) = catalogue.unite(u.genre) else { continue };
        let g = grille
            .get_or_insert_with(|| {
                Grille::new(
                    actives
                        .0
                        .iter()
                        .filter_map(|(id, &e)| tiles.get(e).ok().map(|t| (*id, t.terrain.clone())))
                        .collect(),
                )
            })
            .clone();
        let demande = Demande {
            grille: g,
            reseau: routes.0.clone(),
            classe: t.itineraire,
            vitesse: t.vitesse_marche,
            depart: m.pos,
            but,
        };
        let partage = std::sync::Arc::new(demande);
        let pour_le_thread = partage.clone();
        let lance =
            std::thread::Builder::new().name("itineraire".into()).spawn(move || itineraire::calculer(&pour_le_thread));
        let tache = match lance {
            Ok(t) => Tache::Thread(t),
            Err(e) => {
                warn!("itinéraire de l'unité {} : thread impossible ({e}), calcul sur place", u.numero);
                Tache::Fait(itineraire::calculer(&partage))
            }
        };
        en_cours.insert(u.numero, EnCours { but, pret_au: tick.0 + DELAI_CHEMIN, tache });
    }
}
