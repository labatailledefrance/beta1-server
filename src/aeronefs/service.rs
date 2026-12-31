//! Les pistes en service (B-07), telles que les joueurs les voient : partout dans le monde, celles qui ont un emplacement
//! bâti, avec ce que les cratères en laissent, leurs emplacements libres et leur garnison ([`PisteVue`]).
//!
//! La simulation n'en lit rien : une vue, comme celle des installations. La tile d'une piste en dur n'est pas toujours
//! active, et se montrer ne la réveille pas (A-01) : ses pistes se lisent alors en tâche de fond, une fois pour toutes, sans
//! tick fixé puisque rien de simulé ne les attend.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};

use beta1_common::geo::TileId;
use beta1_common::piste::{MAX_PISTES, Piste, PisteVue, Rang, RefPiste};

use super::avion::{Avion, Emplacement, base_tenue, emplacements};
use super::pistes::Pistes;
use crate::app::Tick;
use crate::catalogue::{Catalogue, Gabarit};
use crate::constructions::Construction;
use crate::lieux::Tenue;
use crate::tiles::{Donnees, charger};

/// Pistes en service, références croissantes, au tick de leur dernier changement (0 : il n'y en a jamais eu).
#[derive(Resource, Default)]
pub struct VuePistes {
    /// Ce que les joueurs reçoivent.
    pub vues: Arc<(u64, Vec<PisteVue>)>,
    /// Pistes en dur des tiles où il y en a en service : elles ne changent pas.
    lues: BTreeMap<TileId, Vec<Piste>>,
    lectures: BTreeMap<TileId, Task<Vec<Piste>>>,
}

impl VuePistes {
    /// Pistes en dur de la tile `t`, prises à son terrain si elle est active ; sinon, leur lecture est lancée, et `None`
    /// tant qu'elle dure.
    fn en_dur(&mut self, t: TileId, pistes: &Pistes, donnees: &Donnees) -> Option<&[Piste]> {
        if !self.lues.contains_key(&t) {
            let lues = pistes.terrain(t).map(|x| x.pistes.clone()).or_else(|| {
                let tache = self.lectures.entry(t).or_insert_with(|| {
                    let publication = donnees.0.clone();
                    IoTaskPool::get().spawn(async move { lire(publication.as_deref(), t) })
                });
                check_ready(tache)
            })?;
            self.lectures.remove(&t);
            self.lues.insert(t, lues);
        }
        self.lues.get(&t).map(Vec::as_slice)
    }
}

/// Pistes en dur d'une tile de la publication ; illisible, elle n'en montre pas.
fn lire(publication: Option<&crate::tiles::Publication>, t: TileId) -> Vec<Piste> {
    charger(publication, t, None).map(|x| x.pistes).unwrap_or_else(|e| {
        warn!("pistes d'une tile illisibles : {e}");
        Vec::new()
    })
}

/// Emplacements libres par gabarit, dans l'ordre de [`Gabarit::TOUS`] ; `pris` : ceux où un avion stationne, ou va.
fn libres(siens: &[Emplacement], pris: &BTreeSet<u32>) -> [u8; 2] {
    Gabarit::TOUS.map(|g| {
        let n = siens.iter().filter(|e| e.gabarit == g && !pris.contains(&e.numero)).count();
        u8::try_from(n).unwrap_or(u8::MAX)
    })
}

/// Relève les pistes en service, une fois par seconde (phase Sortie, avant l'état).
pub fn relever(
    (tick, catalogue, donnees): (Res<Tick>, Res<Catalogue>, Res<Donnees>),
    (pistes, tenue): (Pistes, Tenue),
    (constructions, avions): (Query<&Construction>, Query<&Avion>),
    mut vue: ResMut<VuePistes>,
) {
    let mut par_piste: BTreeMap<RefPiste, Vec<Emplacement>> = BTreeMap::new();
    for e in emplacements(constructions.iter(), &catalogue) {
        par_piste.entry(e.piste).or_default().push(e);
    }
    let pris: BTreeSet<u32> = avions.iter().filter_map(|av| av.emplacement).collect();
    let mut liste: Vec<PisteVue> = Vec::with_capacity(par_piste.len());
    for (reference, siens) in par_piste {
        let piste = match reference.rang {
            Rang::Dur(k) => vue.en_dur(reference.tile, &pistes, &donnees).and_then(|v| v.get(usize::from(k)).copied()),
            Rang::Sommaire(_) => pistes.sommaire(reference),
        };
        let Some(piste) = piste else { continue };
        let utile = pistes.reste(reference, piste).map_or(0.0, |x| x.longueur.min(piste.longueur));
        let tenue = base_tenue(&tenue, reference, &piste);
        liste.push(PisteVue { reference, piste, utile, libres: libres(&siens, &pris), tenue });
    }
    liste.truncate(MAX_PISTES);
    if liste != vue.vues.1 {
        vue.vues = Arc::new((tick.0.max(1), liste));
    }
}
