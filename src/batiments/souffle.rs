//! Souffle et éclair d'une explosion sur les bâtiments (B-02, G-05 ; P-27).
//!
//! Dès qu'une explosion est annoncée ([`crate::explosions::Annonce`]), une tâche de fond tire
//! l'**état de chaque bâtiment** de la zone du souffle : la surpression de crête de Brode à son
//! centre contre les seuils de sa classe (vitres soufflées, toit arraché et façade éventrée,
//! effondrement), avec un écart propre au bâtiment ; et son **allumage** : l'éclair par ses
//! fenêtres (fluence à son centre), le souffle (bâtiment éventré ou effondré). Au tick de
//! l'explosion, les états entrent dans [`Degats`] (une seconde explosion n'améliore rien : le pire
//! des deux) et les allumages dans l'agenda du feu ([`FeuxBatiments`]). Les états partent aux
//! clients par tile ; le client les montre au passage du front.

use std::time::Instant;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::allumage::{phi, phi_inverse};
use beta1_common::geo::{Pos, TileId};
use beta1_common::nucleaire::{CAL_CM2, Explosion, PSI};
use beta1_common::protocol::ExplosionNucleaire;
use beta1_common::rng::{hash3, uniform};
use beta1_common::tile::sections::{self, Building};
use beta1_common::tile::{self, SectionId};

use super::{BatimentsTile, Degats, FeuxBatiments};
use crate::app::{ScenarioEnCours, Tick};
use crate::explosions::{Annonce, Eclair};
use crate::tiles::Donnees;
use crate::zombies::DT;

/// Classes de bâtiments face au souffle et leurs seuils de surpression de crête (psi) : vitres
/// soufflées, toit arraché et façade éventrée, effondrement. Ordres de grandeur de Glasstone &
/// Dolan (1977, chapitre V : habitations à ossature bois, maçonnerie, béton armé, bâtiments
/// industriels légers), rapportés aux attributs de la BD TOPO ; à vérifier, au catalogue ensuite.
pub const CLASSES: [(&str, [f32; 3]); 7] = [
    ("léger", [0.6, 1.5, 3.0]),
    ("bois", [0.8, 2.5, 5.0]),
    ("maçonnerie", [0.9, 3.5, 6.5]),
    ("béton", [1.0, 6.0, 15.0]),
    ("hangar", [0.8, 2.0, 4.5]),
    ("massif", [1.2, 6.0, 12.0]),
    ("ouvrage", [8.0, 25.0, 60.0]),
];
/// Écart type (log) des seuils d'un bâtiment à l'autre.
const SIGMA_DEGATS: f32 = 0.25;

/// Seuil médian de fluence (cal/cm²) qui allume l'intérieur d'un bâtiment par ses fenêtres
/// (rideaux, mobilier, papiers) et part maximale de bâtiments allumés, par classe ([`CLASSES`]).
/// Ordres de grandeur (Glasstone & Dolan, chapitre VII ; Hiroshima, Nagasaki), à vérifier.
const ALLUMAGE_BATIMENTS: [(f32, f32); 7] =
    [(6.0, 0.5), (8.0, 0.6), (12.0, 0.5), (16.0, 0.4), (14.0, 0.4), (20.0, 0.3), (f32::INFINITY, 0.0)];
/// Part des bâtiments éventrés, effondrés, que le souffle allume (chauffage, gaz, court-circuits).
const ALLUMAGE_SOUFFLE: [f32; 4] = [0.0, 0.0, 0.08, 0.15];

/// Classe d'un bâtiment ([`CLASSES`]) : nature, construction légère, matériau des murs,
/// hauteur, usage (codes de `beta1_common::tile::codes`).
fn classe_batiment(b: &Building) -> usize {
    match b.nature {
        11 => return 6,                               // fort, blockhaus, casemate
        2 | 3 | 4 | 7 | 8 | 12 | 13 | 14 => return 5, // églises, châteaux, tours, phares…
        5 | 9 => return 0,                            // serre, tribune
        6 => return 3,                                // silo
        1 => return 4,                                // industriel, agricole ou commercial
        _ => {}
    }
    if b.light {
        return 0;
    }
    // Matériau principal des murs (premier chiffre du code) : 3 béton, 6 bois.
    let mur = b.materials.map(|(m, _)| if m >= 10 { m / 10 } else { m });
    let hauteur = b.height_dm.map(|h| h as f32 / 10.0).or(b.floors.map(|e| e as f32 * 3.0)).unwrap_or(0.0);
    match mur {
        Some(6) => 1,
        Some(3) => 3,
        _ if hauteur >= 15.0 => 3,
        _ if matches!(b.usage1, 4 | 7) => 4,
        _ if b.usage1 == 2 => 0,
        _ => 2,
    }
}

/// Centre d'un bâtiment (m, repère de la tile) : moyenne des sommets de son premier contour.
fn centre_batiment(b: &Building) -> Option<[f32; 2]> {
    let r = b.polygons.first()?.first()?;
    let n = r.len().max(1) as f32;
    Some(r.iter().fold([0.0, 0.0], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n]))
}

/// État d'un bâtiment sous une surpression de crête `psi` : le nombre de seuils de sa classe
/// dépassés, chacun décalé de l'écart propre au bâtiment.
fn etat_batiment(b: &Building, psi: f32, graine: u64) -> u8 {
    let s = CLASSES[classe_batiment(b)].1;
    let z = phi_inverse(f64::from(uniform(hash3(graine, b.id, 0x6465_6761)))) as f32;
    let k = (SIGMA_DEGATS * z).exp();
    s.iter().filter(|&&x| psi >= x * k).count() as u8
}

/// Bâtiments d'une tile, dans l'ordre de sa section (celui du client).
fn lire_batiments(p: Option<&crate::tiles::publication::Publication>, t: TileId) -> Vec<Building> {
    let Some(octets) = p.and_then(|p| p.lire(t).ok().flatten()) else { return Vec::new() };
    let Ok(tl) = tile::decode(&octets, true) else { return Vec::new() };
    match tl.section(SectionId::Buildings) {
        Ok(Some(b)) => sections::buildings(&b).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Aire (m²) d'un contour.
fn aire(r: &[[f32; 2]]) -> f32 {
    let n = r.len();
    (0..n).map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1]).sum::<f32>().abs() / 2.0
}

/// Bâtiments d'une tile de la zone du souffle : états, ce que le feu en connaît, allumages
/// (bâtiment, tick).
type DegatsTile = (TileId, Vec<u8>, BatimentsTile, Vec<(u32, u64)>);

/// Dégâts précalculés d'une explosion.
pub struct Precalcul {
    /// Bâtiments de chaque tile de la zone du souffle qui en a.
    degats: Vec<DegatsTile>,
    /// Durée du calcul (s), pour le journal.
    duree: f32,
}

/// Précalculs en cours : l'explosion, la tâche (hors de l'état sauvé : relancés à la reprise).
#[derive(Resource, Default)]
pub struct Precalculs(Vec<(ExplosionNucleaire, Task<Precalcul>)>);

/// Les explosions annoncées : le calcul des dégâts de la zone du souffle part en tâche de fond.
pub fn lancer(
    scenario: Res<ScenarioEnCours>,
    donnees: Res<Donnees>,
    mut annonces: MessageReader<Annonce>,
    mut precalculs: ResMut<Precalculs>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    for &Annonce(explosion) in annonces.read() {
        let (e, pied) = (Explosion::new(explosion.kt, explosion.hauteur), explosion.pos);
        // Zone du souffle : jusqu'où le plus faible seuil (vitres d'une construction légère, deux
        // écarts types sous la médiane) peut être atteint.
        let seuil_min = CLASSES.iter().map(|c| c.1[0]).fold(f32::MAX, f32::min) * (-2.0 * SIGMA_DEGATS).exp();
        let mut r_souffle = 0.0f32;
        while e.surpression(r_souffle) / PSI > seuil_min && r_souffle < 60_000.0 {
            r_souffle += 250.0;
        }
        let nd = (r_souffle / 1000.0).ceil() as i32 + 1;
        let zone: Vec<TileId> = (-nd..=nd)
            .flat_map(|dj| (-nd..=nd).map(move |di| TileId { ix: pied.tile.ix + di, iy: pied.tile.iy + dj }))
            .filter(|t| donnees.0.as_ref().is_some_and(|p| p.contient(*t)))
            .collect();
        info!(
            "souffle de l'explosion du tick {} : jusqu'à {:.1} km, {} tiles",
            explosion.tick,
            r_souffle / 1000.0,
            zone.len()
        );
        let entree = Entree { explosion, e, zone, publication: donnees.0.clone(), graine };
        precalculs.0.push((explosion, AsyncComputeTaskPool::get().spawn(async move { precalculer(entree) })));
    }
}

/// L'éclair de ce tick : les dégâts précalculés entrent dans l'état (le tick les attend au
/// besoin), les allumages dans l'agenda du feu.
pub fn appliquer(
    tick: Res<Tick>,
    mut eclairs: MessageReader<Eclair>,
    mut precalculs: ResMut<Precalculs>,
    mut degats: ResMut<Degats>,
    mut feux: ResMut<FeuxBatiments>,
) {
    for Eclair(x) in eclairs.read() {
        let Some(i) = precalculs.0.iter().position(|(y, _)| y == x) else { continue };
        let (_, tache) = precalculs.0.remove(i);
        let attente = Instant::now();
        let p = crate::telemetrie::attendre("degats", tache);
        info!(
            "souffle au tick {} : {} bâtiments touchés ({} effondrés) sur {} tiles, {} allumés, précalculés en {:.1} s (attendu {:.1} s)",
            tick.0,
            p.degats.iter().map(|(_, e, ..)| e.iter().filter(|&&x| x > 0).count()).sum::<usize>(),
            p.degats.iter().map(|(_, e, ..)| e.iter().filter(|&&x| x == 3).count()).sum::<usize>(),
            p.degats.iter().filter(|(_, e, ..)| e.iter().any(|&x| x > 0)).count(),
            p.degats.iter().map(|(.., a)| a.len()).sum::<usize>(),
            p.duree,
            attente.elapsed().as_secs_f32()
        );
        degats.version = tick.0;
        for (t, etats, bats, allumages) in p.degats {
            let entree = degats.tile(t, etats.len());
            if entree.etats.len() == etats.len() {
                for (a, b) in entree.etats.iter_mut().zip(etats) {
                    *a = (*a).max(b);
                }
                entree.version = tick.0;
            }
            feux.tiles.entry(t).or_insert(bats);
            for (i, quand) in allumages {
                feux.programmer(quand, t, i, false);
            }
        }
    }
}

/// Ce que le précalcul prend avec lui.
struct Entree {
    explosion: ExplosionNucleaire,
    e: Explosion,
    zone: Vec<TileId>,
    publication: Option<std::sync::Arc<crate::tiles::publication::Publication>>,
    graine: u64,
}

/// Le précalcul (tâche de fond, sur tous les cœurs) : l'état et l'allumage de chaque bâtiment de
/// la zone du souffle. Le résultat ne dépend pas du nombre de threads.
fn precalculer(x: Entree) -> Precalcul {
    let debut = Instant::now();
    let fils = crate::incendies::fils();
    let degats: Vec<DegatsTile> = std::thread::scope(|s| {
        let hs: Vec<_> = x
            .zone
            .chunks(x.zone.len().div_ceil(fils).max(1))
            .map(|ch| {
                let x = &x;
                s.spawn(move || ch.iter().filter_map(|&t| tile_soufflee(x, t)).collect::<Vec<_>>())
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    Precalcul { degats, duree: debut.elapsed().as_secs_f32() }
}

/// L'état et l'allumage des bâtiments de la tile `t` ; le feu prend l'intérieur en quelques
/// minutes (de 1 à 8, tirées).
fn tile_soufflee(x: &Entree, t: TileId) -> Option<DegatsTile> {
    let bats = lire_batiments(x.publication.as_deref(), t);
    if bats.is_empty() {
        return None;
    }
    let (e, pied) = (&x.e, x.explosion.pos);
    let graine_degats = hash3(x.graine, x.explosion.tick, 0x6465_6761);
    let graine_feu = hash3(x.graine, x.explosion.tick, 0x6665_7562);
    let mut etats = Vec::with_capacity(bats.len());
    let mut allumages = Vec::new();
    let (mut centres, mut rayons, mut classes) = (Vec::new(), Vec::new(), Vec::new());
    for (i, b) in bats.iter().enumerate() {
        let c = centre_batiment(b).unwrap_or([0.0, 0.0]);
        let classe = classe_batiment(b);
        let v = pied.vector_to(Pos { tile: t, local: c });
        let d = v[0].hypot(v[1]);
        let etat = etat_batiment(b, e.surpression(d) / PSI, graine_degats);
        let q = e.fluence(e.oblique(d), x.explosion.visibilite) / CAL_CM2;
        let (q50, pmax) = ALLUMAGE_BATIMENTS[classe];
        let eclair = pmax * phi((q.max(1e-6).ln() - q50.ln()) / 0.5);
        let souffle = ALLUMAGE_SOUFFLE[usize::from(etat)];
        let chance = 1.0 - (1.0 - eclair) * (1.0 - souffle);
        if uniform(hash3(graine_feu, b.id, 1)) < chance {
            let delai = 60.0 * 8f32.powf(uniform(hash3(graine_feu, b.id, 2)));
            allumages.push((i as u32, x.explosion.tick + (delai / DT) as u64));
        }
        etats.push(etat);
        centres.push(c);
        let s = b.polygons.first().and_then(|p| p.first()).map_or(0.0, |r| aire(r));
        rayons.push((s / std::f32::consts::PI).sqrt().max(1.0));
        classes.push(classe as u8);
    }
    let ids = bats.iter().map(|b| b.id).collect();
    Some((t, etats, BatimentsTile::new(ids, centres, rayons, classes), allumages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degats_des_batiments() {
        let maison = Building {
            id: 42,
            nature: 0,
            usage1: 0,
            usage2: 0,
            light: false,
            height_dm: Some(70),
            floors: None,
            dwellings: None,
            roof_dm: None,
            materials: Some((10, 20)),
            door: None,
            polygons: vec![vec![vec![[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]]]],
        };
        assert_eq!(classe_batiment(&maison), 2);
        assert_eq!(centre_batiment(&maison), Some([5.0, 4.0]));
        // Les états croissent avec la surpression, de intact à effondré, en passant par les deux degrés.
        let etats: Vec<u8> = (0..400).map(|k| etat_batiment(&maison, k as f32 * 0.1, 7)).collect();
        assert!(etats.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!((etats[0], etats[399]), (0, 3));
        assert!(etats.contains(&1) && etats.contains(&2));
        let blockhaus = Building { nature: 11, ..maison.clone() };
        assert_eq!(etat_batiment(&blockhaus, 5.0, 7), 0);
    }
}
