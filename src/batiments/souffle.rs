//! Souffle et éclair d'une explosion sur les bâtiments (B-02, G-05 ; P-27) : toute explosion,
//! bombe, obus, roquette, missile ou arme nucléaire, passe par la même loi.
//!
//! Dès qu'une explosion est annoncée ([`crate::explosions::Annonce`]), une tâche de fond tire, pour
//! chaque bâtiment de la zone du souffle, la **part de sa barre de vie** qu'elle lui enlève : la
//! surpression de crête de Brode à son centre contre les seuils de sa classe (vitres soufflées,
//! toit arraché et façade éventrée, effondrement), avec un écart propre au bâtiment ; et la chance
//! que l'éclair d'une arme nucléaire l'allume par ses fenêtres (fluence à son centre), ou une bombe
//! incendiaire s'il est dans le rayon de son feu.
//!
//! Au tick de l'explosion, les pertes **se cumulent** ([`Degats`]) : l'état visible suit la barre de vie
//! (vitres dès un quart perdu, toit et façade à la moitié, effondrement à la fin) ; un bâtiment que
//! le souffle a éventré ou effondré peut prendre feu (chauffage, gaz, court-circuits), et les
//! allumages entrent dans l'agenda du feu ([`FeuxBatiments`]). Les états partent aux clients par
//! tile ; le client les montre au passage du front.

use std::sync::Arc;
use std::time::Instant;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::allumage::{phi, phi_inverse};
use beta1_common::batiment::{PERTE_EVENTRE, PERTE_VITRES, etat};
use beta1_common::catalogue::{ClasseBatiment, ReglesBatiments};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::BATIMENT_EFFONDRE;
use beta1_common::rng::{hash3, uniform};
use beta1_common::tile::sections::Building;

use super::{BatimentPerdu, BatimentsTile, Degats, FeuxBatiments};
use crate::app::{DT, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::explosions::{Annonce, Eclair, Explosion};
use crate::tiles::Donnees;

/// Classe d'un bâtiment (rang dans [`beta1_common::catalogue::CLASSES_BATIMENTS`]) : nature, construction légère, matériau des murs,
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

/// Barre de vie (sur 255) qu'enlève une surpression de crête `psi` à un bâtiment dont la classe a ces
/// `seuils` (psi) : rien sous son premier seuil, un quart à la moitié entre le premier et le deuxième, la
/// moitié au tout entre le deuxième et le troisième (en échelle logarithmique), tout au-delà. Les
/// seuils sont décalés de l'écart propre au bâtiment `id`, tiré selon l'écart type `ecart`.
fn perte((seuils, ecart): ([f32; 3], f32), id: u64, psi: f32, graine: u64) -> u8 {
    let z = phi_inverse(f64::from(uniform(hash3(graine, id, 0x6465_6761)))) as f32;
    let [s1, s2, s3] = seuils.map(|x| x * (ecart * z).exp());
    let entre = |a: f32, b: f32| (psi / a).ln() / (b / a).ln();
    if psi < s1 {
        0
    } else if psi < s2 {
        (f32::from(PERTE_VITRES) * (1.0 + entre(s1, s2))).clamp(f32::from(PERTE_VITRES), f32::from(PERTE_EVENTRE - 1))
            as u8
    } else if psi < s3 {
        (f32::from(PERTE_EVENTRE) + 127.0 * entre(s2, s3)).clamp(f32::from(PERTE_EVENTRE), 254.0) as u8
    } else {
        u8::MAX
    }
}

/// Bâtiments d'une tile, retouches comprises, dans l'ordre du client.
pub fn lire_batiments(p: Option<&crate::tiles::publication::Publication>, t: TileId) -> Vec<Building> {
    p.map(|p| p.batiments(t)).unwrap_or_default()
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
/// l'explosion enlève à chacun (sur 255), la chance que son éclair ou son feu l'allume.
struct TileSoufflee {
    tile: TileId,
    batiments: Arc<BatimentsTile>,
    pertes: Vec<u8>,
    eclairs: Vec<f32>,
}

/// Dégâts précalculés d'une explosion.
pub struct Precalcul {
    /// Tiles de la zone du souffle.
    tiles: Vec<TileSoufflee>,
    /// Graine des allumages.
    graine_feu: u64,
    /// Part que le souffle allume, selon l'état où il laisse un bâtiment (0 : intact).
    allumage: [f32; 4],
    /// Durée du calcul (s), pour le journal.
    duree: f32,
}

/// Précalculs en cours : l'explosion, la tâche (hors de l'état sauvé : relancés à la reprise).
#[derive(Resource, Default)]
pub struct Precalculs(Vec<(Explosion, Task<Precalcul>)>);

/// Les explosions annoncées : le calcul des dégâts de la zone du souffle part en tâche de fond. Il reprend les bâtiments
/// que le feu connaît déjà : sous un tir d'artillerie, les mêmes tiles se liraient à chaque obus.
pub fn lancer(
    (scenario, catalogue): (Res<ScenarioEnCours>, Res<Catalogue>),
    (donnees, feux): (Res<Donnees>, Res<FeuxBatiments>),
    mut annonces: MessageReader<Annonce>,
    mut precalculs: ResMut<Precalculs>,
) {
    let Some(&regles) = catalogue.batiments() else { return };
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    for &Annonce(x) in annonces.read() {
        // Zone du souffle : jusqu'où le plus faible seuil (vitres d'une construction légère, deux
        // écarts types sous la médiane) est atteint.
        let seuil_min =
            regles.classes.iter().map(|c| c.souffle[0]).fold(f32::MAX, f32::min) * (-2.0 * regles.ecart).exp();
        let rayon = x.portee(seuil_min).max(x.charge.incendiaire.unwrap_or(0.0));
        let zone: Vec<TileVisee> = x
            .tiles(rayon)
            .into_iter()
            .filter(|t| donnees.0.as_ref().is_some_and(|p| p.contient(*t)))
            .map(|t| (t, feux.tiles.get(&t).cloned()))
            .collect();
        if zone.is_empty() {
            continue;
        }
        if x.nucleaire.is_some() {
            info!("souffle de l'explosion du tick {} : jusqu'à {:.1} km, {} tiles", x.tick, rayon / 1000.0, zone.len());
        }
        let entree = Entree { explosion: x, zone, publication: donnees.0.clone(), regles, graine };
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
        let Precalcul { tiles, graine_feu, allumage, duree } = crate::telemetrie::attendre("degats", tache);
        let mut bilan = Bilan::default();
        for v in tiles {
            entamer((tick.0, x.tick), (graine_feu, allumage), &v, (&mut *degats, &mut *feux), &mut perdus, &mut bilan);
            feux.tiles.entry(v.tile).or_insert(v.batiments);
        }
        degats.version = tick.0;
        let Bilan { touches, effondres, allumes } = bilan;
        if touches > 0 || x.nucleaire.is_some() {
            info!(
                "souffle au tick {} : {touches} bâtiments touchés, {effondres} effondrés, {allumes} allumés, précalculés en {duree:.1} s (attendu {:.1} s)",
                tick.0,
                attente.elapsed().as_secs_f32()
            );
        }
    }
}

/// Ce qu'une explosion fait aux bâtiments, pour le journal.
#[derive(Default)]
struct Bilan {
    touches: usize,
    effondres: usize,
    allumes: usize,
}

/// Au tick `t`, les dégâts d'une explosion du tick `quand` sur une tile s'ajoutent aux précédents. Le feu, l'éclair par les
/// fenêtres ou le souffle qui éventre ou effondre (`allumage`, par état), prend en quelques minutes (de 1 à 8, tirées de
/// `graine`) : il entre dans l'agenda.
fn entamer(
    (t, quand): (u64, u64),
    (graine, allumage): (u64, [f32; 4]),
    v: &TileSoufflee,
    (degats, feux): (&mut Degats, &mut FeuxBatiments),
    perdus: &mut MessageWriter<BatimentPerdu>,
    bilan: &mut Bilan,
) {
    if v.pertes.is_empty() {
        return;
    }
    let entree = degats.tile(v.tile, v.pertes.len());
    if entree.pertes.len() != v.pertes.len() {
        return;
    }
    for (i, (&q, &eclair)) in v.pertes.iter().zip(&v.eclairs).enumerate() {
        if q == 0 && eclair <= 0.0 {
            continue;
        }
        let cumul = entree.pertes[i].saturating_add(q);
        let e = etat(cumul);
        if e == BATIMENT_EFFONDRE && entree.etats[i] < BATIMENT_EFFONDRE {
            perdus.write(BatimentPerdu::de(v.tile, &v.batiments, i, true));
            bilan.effondres += 1;
        }
        entree.pertes[i] = cumul;
        entree.etats[i] = entree.etats[i].max(e);
        bilan.touches += usize::from(q > 0);
        let souffle = if q > 0 { allumage[usize::from(e)] } else { 0.0 };
        let id = v.batiments.ids[i];
        if uniform(hash3(graine, id, 1)) < 1.0 - (1.0 - eclair) * (1.0 - souffle) {
            let delai = 60.0 * 8f32.powf(uniform(hash3(graine, id, 2)));
            feux.programmer(quand + (delai / DT) as u64, v.tile, i as u32, false);
            bilan.allumes += 1;
        }
    }
    entree.version = t;
}

/// Une tile de la zone du souffle, et ses bâtiments si le feu les connaît ; sinon, ils se lisent dans la publication.
type TileVisee = (TileId, Option<Arc<BatimentsTile>>);

/// Tiles connues que parcourt au moins un thread : pour moins, le lancer coûte plus que le calcul.
const PAR_FIL: usize = 16;

/// Ce que le précalcul prend avec lui.
struct Entree {
    explosion: Explosion,
    zone: Vec<TileVisee>,
    publication: Option<Arc<crate::tiles::publication::Publication>>,
    regles: ReglesBatiments,
    graine: u64,
}

/// Le précalcul (tâche de fond, sur tous les cœurs s'il y a de quoi) : la barre de vie perdue et la chance
/// d'allumage par l'éclair de chaque bâtiment de la zone du souffle. Le résultat ne dépend pas du
/// nombre de threads.
fn precalculer(x: Entree) -> Precalcul {
    let debut = Instant::now();
    let a_lire = x.zone.iter().filter(|(_, connus)| connus.is_none()).count();
    let fils = crate::incendies::fils().min(a_lire + (x.zone.len() - a_lire).div_ceil(PAR_FIL));
    let souffler = |zone: &[TileVisee]| zone.iter().map(|v| tile_soufflee(&x, v)).collect::<Vec<_>>();
    let tiles = if fils <= 1 {
        souffler(&x.zone)
    } else {
        std::thread::scope(|s| {
            let morceaux = x.zone.chunks(x.zone.len().div_ceil(fils));
            let hs: Vec<_> = morceaux.map(|zone| s.spawn(move || souffler(zone))).collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        })
    };
    let (graine, e) = (x.graine ^ x.explosion.id, &x.explosion);
    Precalcul {
        tiles,
        graine_feu: hash3(graine, e.tick, 0x6665_7562),
        allumage: [0.0, 0.0, x.regles.eventres, x.regles.effondres],
        duree: debut.elapsed().as_secs_f32(),
    }
}

/// La barre de vie perdue et la chance d'allumage, par l'éclair ou par une charge incendiaire, des bâtiments d'une tile.
fn tile_soufflee(x: &Entree, (tile, connus): &TileVisee) -> TileSoufflee {
    let tile = *tile;
    let lire = || Arc::new(batiments_du_feu(&lire_batiments(x.publication.as_deref(), tile)));
    let batiments = connus.clone().unwrap_or_else(lire);
    let e = &x.explosion;
    let graine_degats = hash3(x.graine ^ e.id, e.tick, 0x6465_6761);
    let n = batiments.ids.len();
    let (mut pertes, mut eclairs) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for (i, &id) in batiments.ids.iter().enumerate() {
        let classe = &x.regles.classes[usize::from(batiments.classes[i])];
        let centre = Pos { tile, local: batiments.centres[i] };
        let (q, psi) = e.effets_en(centre);
        pertes.push(perte((classe.souffle, x.regles.ecart), id, psi, graine_degats));
        let mur = e.pos.distance(centre) - batiments.rayons[i];
        eclairs.push(allumage(e, classe, (q, mur), x.regles.incendiaire));
    }
    TileSoufflee { tile, batiments, pertes, eclairs }
}

/// Chance que l'explosion `e` allume un bâtiment de cette `classe` : par son éclair, dont il reçoit la fluence `q`, ou par sa
/// charge `incendiaire`, si son mur, à `mur` m de l'impact, est dans le rayon de son feu.
fn allumage(e: &Explosion, classe: &ClasseBatiment, (q, mur): (f32, f32), incendiaire: f32) -> f32 {
    let eclair =
        if e.loi.thermique { classe.eclair * phi((q.max(1e-6).ln() - classe.fluence.ln()) / 0.5) } else { 0.0 };
    let atteint = classe.feu > 0.0 && e.charge.incendiaire.is_some_and(|r| mur <= r);
    let feu = if atteint { incendiaire } else { 0.0 };
    1.0 - (1.0 - eclair) * (1.0 - feu)
}

#[cfg(test)]
mod tests {
    use beta1_common::catalogue::{CLASSES_BATIMENTS, Charge};

    use super::*;

    /// Une bombe au centre de sa tile, au feu de ce rayon.
    fn bombe(incendiaire: Option<f32>) -> Explosion {
        let charge = Charge {
            rendement: 20.0,
            hauteur: 0.0,
            bruit: 0.0,
            eclats: None,
            incendiaire,
            cratere: None,
            nucleaire: false,
        };
        Explosion {
            pos: Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] },
            tick: 0,
            id: 0,
            charge,
            loi: beta1_common::nucleaire::Explosion { kt: 2e-5, hauteur: 0.0, thermique: false },
            nucleaire: None,
        }
    }

    /// Des maisons qui brûlent pendant `feu`.
    fn classe(feu: f32) -> ClasseBatiment {
        ClasseBatiment { souffle: MAISON.0, fluence: 10.0, eclair: 0.5, feu, effondre: true }
    }

    /// Une bombe incendiaire allume les bâtiments dont elle atteint les murs, sauf ceux qui ne brûlent pas ; une bombe
    /// ordinaire, aucun par elle-même (A-06).
    #[test]
    fn une_bombe_incendiaire_allume() {
        let chance = |b: &Explosion, feu, mur| allumage(b, &classe(feu), (0.0, mur), 0.6);
        let b = bombe(Some(60.0));
        assert!((chance(&b, 60.0, 59.0) - 0.6).abs() < 1e-6);
        assert_eq!([chance(&b, 60.0, 61.0), chance(&b, 0.0, 10.0), chance(&bombe(None), 60.0, 10.0)], [0.0; 3]);
    }

    /// Les bâtiments que le feu connaît ne se relisent pas : ici, aucune publication ne les donnerait. Le résultat ne dépend
    /// pas du nombre de tiles, donc de threads.
    #[test]
    fn les_batiments_connus_ne_se_relisent_pas() {
        let tile = |k: i32| TileId { ix: 146 + k, iy: 6837 };
        let connus = Arc::new(BatimentsTile::new(vec![7, 8], vec![[5.0, 0.0], [400.0, 0.0]], vec![6.0; 2], vec![2; 2]));
        let regles = ReglesBatiments {
            classes: [classe(60.0); CLASSES_BATIMENTS.len()],
            ecart: MAISON.1,
            eventres: 0.1,
            effondres: 0.2,
            contagion: 0.1,
            ecart_contagion: 5.0,
            portee_contagion: 50.0,
            vegetation: 0.1,
            incendiaire: 0.6,
        };
        let calculer = |zone: Vec<TileVisee>| {
            let p = precalculer(Entree { explosion: bombe(None), zone, publication: None, regles, graine: 2030 });
            p.tiles.into_iter().map(|t| (t.tile, t.pertes)).collect::<Vec<_>>()
        };
        let proche = calculer(vec![(tile(0), Some(connus.clone()))]);
        assert!(matches!(&proche[..], [(_, p)] if p[0] > 0 && p[1] == 0), "{proche:?}");
        assert_eq!(calculer(vec![(tile(0), None)]), [(tile(0), vec![])]);
        let zone = (0..100).map(|k| (tile(k), Some(connus.clone()))).collect();
        let toutes = calculer(zone);
        assert_eq!((toutes.len(), &toutes[0]), (100, &proche[0]));
        assert!(toutes[1..].iter().all(|(_, p)| *p == [0, 0]));
    }

    /// Seuils et écart d'une maison en maçonnerie, puis d'un blockhaus.
    const MAISON: ([f32; 3], f32) = ([0.9, 3.5, 6.5], 0.25);
    const BLOCKHAUS: ([f32; 3], f32) = ([8.0, 25.0, 60.0], 0.25);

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
        let pertes: Vec<u8> = (0..400).map(|k| perte(MAISON, maison.id, k as f32 * 0.1, 7)).collect();
        assert!(pertes.windows(2).all(|w| w[0] <= w[1]));
        let etats: Vec<u8> = pertes.iter().map(|&p| etat(p)).collect();
        assert_eq!((etats[0], etats[399]), (0, 3));
        assert!(etats.contains(&1) && etats.contains(&2));
        // Un blockhaus ne craint pas 5 psi.
        assert_eq!(classe_batiment(&Building { nature: 11, ..maison.clone() }), 6);
        assert_eq!(perte(BLOCKHAUS, 42, 5.0, 7), 0);
        // Les pertes se cumulent : deux coups qui soufflent les vitres en font un qui arrache le toit.
        let q = perte(MAISON, maison.id, 1.2, 7);
        assert_eq!(etat(q), 1);
        assert!(etat(q.saturating_add(q)) >= 2);
    }
}
