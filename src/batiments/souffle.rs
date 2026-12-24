//! Souffle et éclair d'une explosion sur les bâtiments (B-02, G-05 ; P-27) : toute explosion,
//! bombe, obus, roquette, missile ou arme nucléaire, passe par la même loi.
//!
//! Dès qu'une explosion est annoncée ([`crate::explosions::Annonce`]), une tâche de fond tire, pour
//! chaque bâtiment de la zone du souffle, la **part de sa barre de vie** qu'elle lui enlève : la
//! surpression de crête de Brode à son centre contre les seuils de sa classe (vitres soufflées,
//! toit arraché et façade éventrée, effondrement), avec un écart propre au bâtiment ; et la chance
//! que l'éclair d'une arme nucléaire l'allume par ses fenêtres (fluence à son centre). Au tick de
//! l'explosion, les pertes **se cumulent** ([`Degats`]) : l'état visible suit la barre de vie
//! (vitres dès un quart perdu, toit et façade à la moitié, effondrement à la fin) ; un bâtiment que
//! le souffle a éventré ou effondré peut prendre feu (chauffage, gaz, court-circuits), et les
//! allumages entrent dans l'agenda du feu ([`FeuxBatiments`]). Les états partent aux clients par
//! tile ; le client les montre au passage du front.

use std::time::Instant;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::allumage::{phi, phi_inverse};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::BATIMENT_EFFONDRE;
use beta1_common::rng::{hash3, uniform};
use beta1_common::tile::sections::{self, Building};
use beta1_common::tile::{self, SectionId};

use super::{BatimentPerdu, BatimentsTile, Degats, FeuxBatiments};
use crate::app::{DT, ScenarioEnCours, Tick};
use crate::explosions::{Annonce, Eclair, Explosion};
use crate::tiles::Donnees;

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

/// Barre de vie perdue (sur 255) à partir de laquelle un bâtiment a ses vitres soufflées (un
/// quart), son toit arraché et sa façade éventrée (la moitié) ; effondré à 255 (B-02).
const QUART: u8 = 64;
const MOITIE: u8 = 128;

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

/// Barre de vie (sur 255) qu'enlève une surpression de crête `psi` à un bâtiment de classe
/// `classe` : rien sous son premier seuil, un quart à la moitié entre le premier et le deuxième, la
/// moitié au tout entre le deuxième et le troisième (en échelle logarithmique), tout au-delà. Les
/// seuils sont décalés de l'écart propre au bâtiment `id`.
fn perte(classe: usize, id: u64, psi: f32, graine: u64) -> u8 {
    let z = phi_inverse(f64::from(uniform(hash3(graine, id, 0x6465_6761)))) as f32;
    let [s1, s2, s3] = CLASSES[classe].1.map(|x| x * (SIGMA_DEGATS * z).exp());
    let entre = |a: f32, b: f32| (psi / a).ln() / (b / a).ln();
    if psi < s1 {
        0
    } else if psi < s2 {
        (f32::from(QUART) * (1.0 + entre(s1, s2))).clamp(f32::from(QUART), f32::from(MOITIE - 1)) as u8
    } else if psi < s3 {
        (f32::from(MOITIE) + 127.0 * entre(s2, s3)).clamp(f32::from(MOITIE), 254.0) as u8
    } else {
        u8::MAX
    }
}

/// État visible d'un bâtiment qui a perdu `perte` de sa barre de vie (sur 255)
/// (`beta1_common::protocol::BATIMENT_*`).
pub fn etat(perte: u8) -> u8 {
    match perte {
        u8::MAX => 3,
        p if p >= MOITIE => 2,
        p if p >= QUART => 1,
        _ => 0,
    }
}

/// Bâtiments d'une tile, dans l'ordre de sa section (celui du client).
pub(super) fn lire_batiments(p: Option<&crate::tiles::publication::Publication>, t: TileId) -> Vec<Building> {
    let Some(octets) = p.and_then(|p| p.lire(t).ok().flatten()) else { return Vec::new() };
    let Ok(tl) = tile::decode(&octets, true) else { return Vec::new() };
    match tl.section(SectionId::Buildings) {
        Ok(Some(b)) => sections::buildings(&b).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Ce que le feu connaît de bâtiments, dans leur ordre.
pub(super) fn batiments_du_feu(bats: &[Building]) -> BatimentsTile {
    let rayon = |b: &Building| {
        let s = b.polygons.first().and_then(|p| p.first()).map_or(0.0, |r| aire(r));
        (s / std::f32::consts::PI).sqrt().max(1.0)
    };
    BatimentsTile::new(
        bats.iter().map(|b| b.id).collect(),
        bats.iter().map(|b| centre_batiment(b).unwrap_or([0.0, 0.0])).collect(),
        bats.iter().map(rayon).collect(),
        bats.iter().map(|b| classe_batiment(b) as u8).collect(),
    )
}

/// Aire (m²) d'un contour.
fn aire(r: &[[f32; 2]]) -> f32 {
    let n = r.len();
    (0..n).map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1]).sum::<f32>().abs() / 2.0
}

/// Une tile de la zone du souffle : ses bâtiments (ce que le feu en connaît), la barre de vie que
/// l'explosion enlève à chacun (sur 255), la chance que son éclair l'allume.
struct TileSoufflee {
    tile: TileId,
    batiments: BatimentsTile,
    pertes: Vec<u8>,
    eclairs: Vec<f32>,
}

/// Dégâts précalculés d'une explosion.
pub struct Precalcul {
    /// Tiles de la zone du souffle qui ont des bâtiments.
    tiles: Vec<TileSoufflee>,
    /// Graine des allumages.
    graine_feu: u64,
    /// Durée du calcul (s), pour le journal.
    duree: f32,
}

/// Précalculs en cours : l'explosion, la tâche (hors de l'état sauvé : relancés à la reprise).
#[derive(Resource, Default)]
pub struct Precalculs(Vec<(Explosion, Task<Precalcul>)>);

/// Les explosions annoncées : le calcul des dégâts de la zone du souffle part en tâche de fond.
pub fn lancer(
    scenario: Res<ScenarioEnCours>,
    donnees: Res<Donnees>,
    mut annonces: MessageReader<Annonce>,
    mut precalculs: ResMut<Precalculs>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    for &Annonce(x) in annonces.read() {
        // Zone du souffle : jusqu'où le plus faible seuil (vitres d'une construction légère, deux
        // écarts types sous la médiane) est atteint.
        let seuil_min = CLASSES.iter().map(|c| c.1[0]).fold(f32::MAX, f32::min) * (-2.0 * SIGMA_DEGATS).exp();
        let rayon = x.portee(seuil_min);
        let zone: Vec<TileId> =
            x.tiles(rayon).into_iter().filter(|t| donnees.0.as_ref().is_some_and(|p| p.contient(*t))).collect();
        if zone.is_empty() {
            continue;
        }
        if x.nucleaire.is_some() {
            info!("souffle de l'explosion du tick {} : jusqu'à {:.1} km, {} tiles", x.tick, rayon / 1000.0, zone.len());
        }
        let entree = Entree { explosion: x, zone, publication: donnees.0.clone(), graine };
        precalculs.0.push((x, AsyncComputeTaskPool::get().spawn(async move { precalculer(entree) })));
    }
}

/// L'éclair de ce tick : les dégâts précalculés entrent dans l'état (le tick les attend au
/// besoin) et s'ajoutent aux précédents ; les allumages entrent dans l'agenda du feu.
pub fn appliquer(
    tick: Res<Tick>,
    mut eclairs: MessageReader<Eclair>,
    mut precalculs: ResMut<Precalculs>,
    mut degats: ResMut<Degats>,
    mut feux: ResMut<FeuxBatiments>,
    mut perdus: MessageWriter<BatimentPerdu>,
) {
    for Eclair(x) in eclairs.read() {
        let Some(i) = precalculs.0.iter().position(|(y, _)| y == x) else { continue };
        let (_, tache) = precalculs.0.remove(i);
        let attente = Instant::now();
        let p = crate::telemetrie::attendre("degats", tache);
        let (mut touches, mut effondres, mut allumes) = (0, 0, 0);
        for TileSoufflee { tile: t, batiments, pertes, eclairs } in p.tiles {
            let entree = degats.tile(t, pertes.len());
            if entree.pertes.len() != pertes.len() {
                continue;
            }
            for (i, (&q, &eclair)) in pertes.iter().zip(&eclairs).enumerate() {
                if q == 0 && eclair <= 0.0 {
                    continue;
                }
                let cumul = entree.pertes[i].saturating_add(q);
                let e = etat(cumul);
                if e == BATIMENT_EFFONDRE && entree.etats[i] < BATIMENT_EFFONDRE {
                    perdus.write(BatimentPerdu::de(t, &batiments, i, true));
                    effondres += 1;
                }
                entree.pertes[i] = cumul;
                entree.etats[i] = entree.etats[i].max(e);
                touches += usize::from(q > 0);
                // Le feu : l'éclair par les fenêtres, le souffle qui l'a éventré ou effondré ;
                // l'intérieur prend en quelques minutes (de 1 à 8, tirées).
                let souffle = if q > 0 { ALLUMAGE_SOUFFLE[usize::from(e)] } else { 0.0 };
                let id = batiments.ids[i];
                if uniform(hash3(p.graine_feu, id, 1)) < 1.0 - (1.0 - eclair) * (1.0 - souffle) {
                    let delai = 60.0 * 8f32.powf(uniform(hash3(p.graine_feu, id, 2)));
                    feux.programmer(x.tick + (delai / DT) as u64, t, i as u32, false);
                    allumes += 1;
                }
            }
            entree.version = tick.0;
            feux.tiles.entry(t).or_insert(batiments);
        }
        degats.version = tick.0;
        if touches > 0 || x.nucleaire.is_some() {
            info!(
                "souffle au tick {} : {touches} bâtiments touchés, {effondres} effondrés, {allumes} allumés, précalculés en {:.1} s (attendu {:.1} s)",
                tick.0,
                p.duree,
                attente.elapsed().as_secs_f32()
            );
        }
    }
}

/// Ce que le précalcul prend avec lui.
struct Entree {
    explosion: Explosion,
    zone: Vec<TileId>,
    publication: Option<std::sync::Arc<crate::tiles::publication::Publication>>,
    graine: u64,
}

/// Le précalcul (tâche de fond, sur tous les cœurs) : la barre de vie perdue et la chance
/// d'allumage par l'éclair de chaque bâtiment de la zone du souffle. Le résultat ne dépend pas du
/// nombre de threads.
fn precalculer(x: Entree) -> Precalcul {
    let debut = Instant::now();
    let fils = crate::incendies::fils();
    let tiles: Vec<TileSoufflee> = std::thread::scope(|s| {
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
    let (graine, e) = (x.graine ^ x.explosion.id, &x.explosion);
    Precalcul { tiles, graine_feu: hash3(graine, e.tick, 0x6665_7562), duree: debut.elapsed().as_secs_f32() }
}

/// La barre de vie perdue et la chance d'allumage par l'éclair des bâtiments de la tile `t`.
fn tile_soufflee(x: &Entree, t: TileId) -> Option<TileSoufflee> {
    let bats = lire_batiments(x.publication.as_deref(), t);
    if bats.is_empty() {
        return None;
    }
    let e = &x.explosion;
    let graine_degats = hash3(x.graine ^ e.id, e.tick, 0x6465_6761);
    let batiments = batiments_du_feu(&bats);
    let n = bats.len();
    let (mut pertes, mut eclairs) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for (i, b) in bats.iter().enumerate() {
        let classe = usize::from(batiments.classes[i]);
        let (q, psi) = e.effets_en(Pos { tile: t, local: batiments.centres[i] });
        pertes.push(perte(classe, b.id, psi, graine_degats));
        let eclair = if e.loi.thermique {
            let (q50, pmax) = ALLUMAGE_BATIMENTS[classe];
            pmax * phi((q.max(1e-6).ln() - q50.ln()) / 0.5)
        } else {
            0.0
        };
        eclairs.push(eclair);
    }
    Some(TileSoufflee { tile: t, batiments, pertes, eclairs })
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
        // La barre de vie perdue croît avec la surpression ; l'état passe d'intact à effondré par les
        // deux degrés.
        let pertes: Vec<u8> = (0..400).map(|k| perte(2, maison.id, k as f32 * 0.1, 7)).collect();
        assert!(pertes.windows(2).all(|w| w[0] <= w[1]));
        let etats: Vec<u8> = pertes.iter().map(|&p| etat(p)).collect();
        assert_eq!((etats[0], etats[399]), (0, 3));
        assert!(etats.contains(&1) && etats.contains(&2));
        // Un blockhaus ne craint pas 5 psi.
        assert_eq!(perte(classe_batiment(&Building { nature: 11, ..maison.clone() }), 42, 5.0, 7), 0);
        // Les pertes se cumulent : deux coups qui soufflent les vitres en font un qui arrache le toit.
        let q = perte(2, maison.id, 1.2, 7);
        assert_eq!(etat(q), 1);
        assert!(etat(q.saturating_add(q)) >= 2);
    }
}
