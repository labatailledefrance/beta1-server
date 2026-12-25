//! Allumage de la végétation par l'éclair d'une explosion nucléaire (G-05, A-06 ; P-27).
//!
//! Dès qu'une explosion est annoncée ([`crate::explosions::Annonce`]), une tâche de fond calcule,
//! pour chaque case de 2 m de la zone, la probabilité d'allumage par la **fluence** (seuil du
//! combustible, humidité, visibilité, ligne de vue sur le relief ; calcul commun avec le client,
//! `beta1_common::allumage`), son instant pendant l'impulsion thermique, puis sa fin de combustion
//! et l'arrivée du feu chez ses voisines. Le tick de l'explosion l'attend s'il le faut (A-12) et
//! l'installe dans le feu ([`Incendies::installer`]) : le feu ne coûte ensuite que ses cases qui
//! brûlent.

use std::collections::BTreeMap;
use std::time::Instant;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::allumage::{Allumage, N_RELIEF, PAS_RELIEF};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{ExplosionNucleaire, MeteoLocale};
use beta1_common::tile::sections::CELLS;

use super::{AUCUN, Incendies, Lecteur, PRECALCULE, evenement};
use crate::app::{DT, ScenarioEnCours};
use crate::catalogue::Catalogue;
use crate::explosions::{Annonce, Eclair};
use crate::meteo::{Horloge, Meteo};
use crate::tiles::Donnees;

/// Marge de tiles autour de la zone d'allumage (le feu en sort).
const MARGE: i32 = 3;

/// Allumage précalculé d'une explosion.
pub struct Precalcul {
    /// Tiles de la zone : indice dans le feu, combustible, cases promises.
    tiles: Vec<(u32, Vec<u8>, Vec<u32>)>,
    /// Agenda : paquets triés, par tick.
    agenda: BTreeMap<u64, Vec<u64>>,
    /// Cases promises.
    promises: u64,
    /// Durée du calcul (s), pour le journal.
    duree: f32,
}

/// Précalculs en cours : l'explosion, la tâche (hors de l'état sauvé : relancés à la reprise).
#[derive(Resource, Default)]
pub struct Precalculs(Vec<(ExplosionNucleaire, Task<Precalcul>)>);

/// Les explosions annoncées : la zone de leur allumage est connue du feu dès maintenant
/// (indices fixés, dans l'ordre des annonces), le précalcul lancé en tâche de fond.
#[allow(clippy::too_many_arguments)]
pub fn lancer(
    scenario: Res<ScenarioEnCours>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    donnees: Res<Donnees>,
    mut annonces: MessageReader<Annonce>,
    mut incendies: ResMut<Incendies>,
    mut precalculs: ResMut<Precalculs>,
) {
    let graine_monde = scenario.0.as_ref().map_or(0, |s| s.graine);
    for &Annonce(x) in annonces.read() {
        let Some(explosion) = x.nucleaire else { continue };
        let (pied, e) = (explosion.pos, x.loi);
        let seuils: Vec<[f32; 2]> = catalogue.combustibles().iter().map(|c| c.seuils_allumage).collect();
        let allumage =
            Allumage::new(e, pied, explosion.graine, &seuils, explosion.humide, explosion.visibilite, explosion.z);
        let rayon = allumage.rayon;
        let n = (rayon / 1000.0).ceil() as i32 + MARGE;
        let mut ids: Vec<TileId> = (-n..=n)
            .flat_map(|dj| (-n..=n).map(move |di| TileId { ix: pied.tile.ix + di, iy: pied.tile.iy + dj }))
            .collect();
        ids.sort();
        let zone: Vec<(u32, TileId)> = ids.iter().map(|&t| (incendies.indice(t), t)).collect();
        let heure = horloge.heure(explosion.tick);
        let meteos: BTreeMap<TileId, MeteoLocale> =
            ids.iter().map(|&t| (t, meteo.au_point(Pos { tile: t, local: [0.0; 2] }, heure))).collect();
        info!(
            "allumage de l'explosion du tick {} : rayon {:.1} km, {} tiles",
            explosion.tick,
            rayon / 1000.0,
            zone.len()
        );
        let entree = Entree {
            explosion,
            allumage,
            zone,
            n_indices: incendies.nb_tiles(),
            meteos,
            catalogue: catalogue.clone(),
            publication: donnees.0.clone(),
            graine: graine_monde,
        };
        precalculs.0.push((explosion, AsyncComputeTaskPool::get().spawn(async move { precalculer(entree) })));
    }
}

/// L'éclair de ce tick : l'allumage précalculé entre dans le feu (le tick l'attend au besoin).
pub fn installer(
    mut eclairs: MessageReader<Eclair>,
    mut precalculs: ResMut<Precalculs>,
    mut incendies: ResMut<Incendies>,
) {
    for Eclair(x) in eclairs.read() {
        let Some(x) = &x.nucleaire else { continue };
        let Some(i) = precalculs.0.iter().position(|(y, _)| y == x) else { continue };
        let (_, tache) = precalculs.0.remove(i);
        let attente = Instant::now();
        let p = crate::telemetrie::attendre("allumage", tache);
        let evenements: usize = p.agenda.values().map(Vec::len).sum();
        info!(
            "allumage au tick {} : {} cases promises, {evenements} événements, précalculés en {:.1} s (attendu {:.1} s)",
            x.tick,
            p.promises,
            p.duree,
            attente.elapsed().as_secs_f32()
        );
        incendies.installer(p.tiles, p.agenda);
    }
}

/// Ce que le précalcul prend avec lui.
struct Entree {
    explosion: ExplosionNucleaire,
    allumage: Allumage,
    zone: Vec<(u32, TileId)>,
    n_indices: usize,
    meteos: BTreeMap<TileId, MeteoLocale>,
    catalogue: Catalogue,
    publication: Option<std::sync::Arc<crate::tiles::publication::Publication>>,
    graine: u64,
}

/// Combustible et relief grossier d'une tile de la zone.
fn lire(p: Option<&crate::tiles::publication::Publication>, table: &[u8; 16], t: TileId) -> (Vec<u8>, Vec<f32>) {
    let terr = crate::tiles::charger(p, t, None).ok();
    let comb = terr.as_ref().map_or_else(|| vec![AUCUN; CELLS], |t| super::combustibles(table, &t.occupation));
    let mut relief = vec![0.0f32; N_RELIEF * N_RELIEF];
    if let Some(terr) = &terr {
        for j in 0..N_RELIEF {
            for k in 0..N_RELIEF {
                let l = [(k as f32 + 0.5) * PAS_RELIEF - 500.0, (j as f32 + 0.5) * PAS_RELIEF - 500.0];
                relief[j * N_RELIEF + k] = terr.altitude(l).unwrap_or(0.0);
            }
        }
    }
    (comb, relief)
}

/// Le précalcul (tâche de fond, sur tous les cœurs) : lecture des tiles, allumage de chaque case,
/// puis ses suites (fin, voisines). Le résultat ne dépend pas du nombre de threads.
fn precalculer(x: Entree) -> Precalcul {
    let debut = Instant::now();
    let fils = super::fils();
    let table = super::table_combustibles(&x.catalogue);
    // 1. Lecture : combustible de chaque case, relief grossier.
    let lues: Vec<(u32, TileId, Vec<u8>, Vec<f32>)> = std::thread::scope(|s| {
        let hs: Vec<_> = x
            .zone
            .chunks(x.zone.len().div_ceil(fils).max(1))
            .map(|ch| {
                let (p, table) = (x.publication.as_deref(), &table);
                s.spawn(move || {
                    ch.iter()
                        .map(|&(i, t)| {
                            let (comb, relief) = lire(p, table, t);
                            (i, t, comb, relief)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    let reliefs: BTreeMap<TileId, Vec<f32>> = lues.iter().map(|(_, t, _, r)| (*t, r.clone())).collect();
    let relief_a = |p: Pos| -> f32 {
        let p = p.normalized();
        let Some(r) = reliefs.get(&p.tile) else { return 0.0 };
        let i = (((p.local[0] + 500.0) / PAS_RELIEF) as usize).min(N_RELIEF - 1);
        let j = (((p.local[1] + 500.0) / PAS_RELIEF) as usize).min(N_RELIEF - 1);
        r[j * N_RELIEF + i]
    };
    let haut_max = reliefs.values().flat_map(|r| r.iter().copied()).fold(0.0f32, f32::max);
    let mut zone = Incendies::zone(x.n_indices, lues.into_iter().map(|(i, t, c, _)| (i, t, c)).collect());

    // 2. Allumage : chaque case prend feu quand la fluence cumulée atteint son seuil propre
    // (calcul commun avec le client, `beta1_common::allumage`).
    let allumages: Vec<(u32, Vec<(u32, u64)>)> = std::thread::scope(|s| {
        let hs: Vec<_> = x
            .zone
            .chunks(x.zone.len().div_ceil(fils).max(1))
            .map(|ch| {
                let (zone, relief_a, x) = (&zone, &relief_a, &x);
                s.spawn(move || {
                    ch.iter()
                        .map(|&(ti, t)| {
                            let cases = x
                                .allumage
                                .tile(t, &|k| zone.combustible(ti, k), relief_a, haut_max)
                                .into_iter()
                                .map(|(k, instant)| (k, x.explosion.tick + 1 + (instant / DT).ceil() as u64))
                                .collect();
                            (ti, cases)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut promises = 0u64;
    for (ti, cases) in &allumages {
        for &(k, _) in cases {
            zone.promettre(*ti, k);
            promises += 1;
        }
    }

    // 3. Suites : fin de combustion et voisines non promises, l'état de la zone figé. Pendant
    // l'impulsion, le feu ne franchit pas 2 m : les allumages ne dépendent pas de la propagation.
    // Aucune tempête de feu dans le précalcul : elle se lève après.
    let calme = BTreeMap::new();
    let lecteur = Lecteur { feu: &zone, catalogue: &x.catalogue, meteos: &x.meteos, vents: &calme, graine: x.graine };
    let lecteur = &lecteur;
    let morceaux: Vec<Vec<(u64, u64)>> = std::thread::scope(|s| {
        let hs: Vec<_> = allumages
            .chunks(allumages.len().div_ceil(fils).max(1))
            .map(|ch| {
                s.spawn(move || {
                    let mut out = Vec::new();
                    for (ti, cases) in ch {
                        for &(k, quand) in cases {
                            out.push((quand, PRECALCULE | evenement(false, *ti, k)));
                            lecteur.suites(quand, *ti, k, &mut out);
                        }
                    }
                    out
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut agenda: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for v in morceaux {
        for (quand, e) in v {
            agenda.entry(quand).or_default().push(e);
        }
    }
    for v in agenda.values_mut() {
        v.sort_unstable();
    }
    let mut par_tile: BTreeMap<u32, Vec<u32>> =
        allumages.into_iter().map(|(ti, cases)| (ti, cases.into_iter().map(|(k, _)| k).collect())).collect();
    let tiles = x
        .zone
        .iter()
        .map(|&(i, _)| (i, zone.prendre_combustible(i), par_tile.remove(&i).unwrap_or_default()))
        .collect();
    Precalcul { tiles, agenda, promises, duree: debut.elapsed().as_secs_f32() }
}
