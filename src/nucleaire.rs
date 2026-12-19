//! Explosion nucléaire (G-05, A-06 ; P-27) côté serveur.
//!
//! Un tir ([`TirNucleaire`]) vient d'un ASMP-A lâché par un avion ([`crate::frappes`]) ou d'une
//! tête de M51 ([`crate::dissuasion`]) : l'explosion a lieu au tick de l'arrivée de l'arme, fixé
//! dès le tir. Entre les deux, une tâche de fond calcule l'**allumage de la
//! végétation par la fluence** : pour chaque case de 2 m de la zone, la probabilité d'allumage
//! (seuil du combustible, humidité, visibilité, ligne de vue sur le relief), son instant pendant
//! l'impulsion thermique, puis sa fin de combustion et l'arrivée du feu chez ses voisines. Le
//! tick de l'explosion l'attend s'il le faut (A-12) et l'installe dans le feu
//! ([`Incendies::installer`]) : le feu ne coûte ensuite que ses cases qui brûlent.
//!
//! Le même précalcul tire l'**état de chaque bâtiment** de la zone du souffle (B-02) : la
//! surpression de crête de Brode à son centre contre les seuils de sa classe (vitres soufflées,
//! toit arraché et façade éventrée, effondrement), avec un écart propre au bâtiment. Ces états
//! ([`Degats`]) partent aux clients par tile ; le client les montre au passage du front.
//!
//! L'explosion reste dans l'état toute la partie ([`Nucleaires`]) et part vers les clients, qui
//! en tirent l'éclair, le souffle, le nuage et leur propre allumage (C-07). Un instantané repris
//! relance le précalcul des explosions encore à venir.
//!
//! **Victimes**, au tick de l'explosion ([`victimes_humaines`], [`victimes_zombies`]) : un humain
//! à découvert est tué ou blessé par l'éclair (fluence) et par le souffle (surpression de crête),
//! selon les seuils des règles de santé ; dans un bâtiment, l'éclair ne l'atteint pas. Un zombie
//! exposé s'enflamme et brûle jusqu'à sa mort ; dans une tile inerte, il meurt d'emblée et laisse
//! son corps. Simplifications : ni ligne de vue pour les victimes, ni attente du front.

use std::collections::BTreeMap;
use std::time::Instant;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::allumage::{self, Allumage, N_RELIEF, PAS_RELIEF, phi, phi_inverse};
use beta1_common::geo::{Pos, TileId};
use beta1_common::nucleaire::{CAL_CM2, Explosion, PSI};
use beta1_common::protocol::{ExplosionNucleaire, MeteoLocale, NUCLEAIRES_MAX};
use beta1_common::rng::{hash3, uniform};
use beta1_common::tile::sections::{self, Building, CELLS};
use beta1_common::tile::{self, SectionId};

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::incendies::{self, AUCUN, Incendies, Lecteur, PRECALCULE, evenement};
use crate::meteo::{Horloge, Meteo};
use crate::tiles::Donnees;
use crate::zombies::DT;

/// Marge de tiles autour de la zone d'allumage (le feu en sort).
const MARGE: i32 = 3;

/// Classes de bâtiments face au souffle et leurs seuils de surpression de crête (psi) : vitres
/// soufflées, toit arraché et façade éventrée, effondrement. Ordres de grandeur de Glasstone &
/// Dolan (1977, chapitre V : habitations à ossature bois, maçonnerie, béton armé, bâtiments
/// industriels légers), rapportés aux attributs de la BD TOPO ; à vérifier, au catalogue ensuite.
const CLASSES: [(&str, [f32; 3]); 7] = [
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

/// Dégâts et feu des bâtiments d'une tile (ordre de la section des bâtiments).
#[derive(Debug, Clone, PartialEq)]
pub struct EtatBatiments {
    /// Tick du dernier changement.
    pub version: u64,
    /// État après le souffle (`beta1_common::protocol::BATIMENT_*`).
    pub etats: Vec<u8>,
    /// Feu ([`crate::feu_batiments::INTACT`], `EN_FEU`, `BRULE`).
    pub feux: Vec<u8>,
}

/// Dégâts et feu des bâtiments (P-27), par tile.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Degats {
    /// Par tile.
    pub tiles: BTreeMap<TileId, EtatBatiments>,
    /// Tick du dernier changement, toutes tiles (l'instantané du réseau le suit).
    pub version: u64,
}

impl Degats {
    /// État des `n` bâtiments de la tile `t`, créé intact au besoin.
    pub fn tile(&mut self, t: TileId, n: usize) -> &mut EtatBatiments {
        self.tiles.entry(t).or_insert_with(|| EtatBatiments { version: 0, etats: vec![0; n], feux: vec![0; n] })
    }
}

/// Seuil médian de fluence (cal/cm²) qui allume l'intérieur d'un bâtiment par ses fenêtres
/// (rideaux, mobilier, papiers) et part maximale de bâtiments allumés, par classe ([`CLASSES`]).
/// Ordres de grandeur (Glasstone & Dolan, chapitre VII ; Hiroshima, Nagasaki), à vérifier.
const ALLUMAGE_BATIMENTS: [(f32, f32); 7] =
    [(6.0, 0.5), (8.0, 0.6), (12.0, 0.5), (16.0, 0.4), (14.0, 0.4), (20.0, 0.3), (f32::INFINITY, 0.0)];
/// Part des bâtiments éventrés, effondrés, que le souffle allume (chauffage, gaz, court-circuits).
const ALLUMAGE_SOUFFLE: [f32; 4] = [0.0, 0.0, 0.08, 0.15];

/// Aire (m²) d'un contour.
fn aire(r: &[[f32; 2]]) -> f32 {
    let n = r.len();
    (0..n).map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1]).sum::<f32>().abs() / 2.0
}

/// Ensemble des systèmes de l'explosion (tir, précalcul, installation).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Explosions;

/// Un tir : l'explosion de `kt` kilotonnes à `hauteur` au-dessus de `pos`, au tick `tick`
/// (l'arrivée de l'arme, au moins le tick suivant).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct TirNucleaire {
    /// Point zéro.
    pub pos: Pos,
    /// Énergie (kt).
    pub kt: f32,
    /// Hauteur de l'explosion au-dessus du sol (m).
    pub hauteur: f32,
    /// Tick de l'explosion.
    pub tick: u64,
}

/// Une explosion a lieu à ce tick (après [`exploser`]) : les victimes s'en déduisent.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Eclair(pub ExplosionNucleaire);

/// Explosions de la partie, gardées toute la partie (G-05), envoyées aux clients.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Nucleaires(pub Vec<ExplosionNucleaire>);

/// Allumage précalculé d'une explosion.
pub struct Precalcul {
    /// Tiles de la zone : indice dans le feu, combustible, cases promises.
    tiles: Vec<(u32, Vec<u8>, Vec<u32>)>,
    /// Agenda : paquets triés, par tick.
    agenda: BTreeMap<u64, Vec<u64>>,
    /// Cases promises.
    promises: u64,
    /// Bâtiments de chaque tile de la zone du souffle qui en a.
    degats: Vec<DegatsTile>,
    /// Durée du calcul (s), pour le journal.
    duree: f32,
}

/// Précalculs en cours : l'explosion, la tâche (hors de l'état sauvé : relancés à la reprise).
#[derive(Resource, Default)]
struct Precalculs(Vec<(ExplosionNucleaire, Task<Precalcul>)>);

/// Plugin de l'explosion nucléaire.
pub struct NucleairePlugin;

impl Plugin for NucleairePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Nucleaires>()
            .init_resource::<Degats>()
            .init_resource::<Precalculs>()
            .add_message::<TirNucleaire>()
            .add_message::<Eclair>()
            .add_systems(
                FixedUpdate,
                (reprendre, tirer, exploser, victimes_humaines, victimes_zombies)
                    .chain()
                    .in_set(Phase::Combat)
                    .in_set(Explosions)
                    .after(crate::frappes::Explosions)
                    .after(crate::dissuasion::Tirs)
                    .before(incendies::Propagation),
            );
    }
}

/// Les tirs de ce tick : l'explosion est fixée, le précalcul de l'allumage lancé.
#[allow(clippy::too_many_arguments)]
fn tirer(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    donnees: Res<Donnees>,
    mut lus: MessageReader<TirNucleaire>,
    mut incendies: ResMut<Incendies>,
    mut nucleaires: ResMut<Nucleaires>,
    mut precalculs: ResMut<Precalculs>,
) {
    let graine_monde = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut tirs: Vec<TirNucleaire> = lus.read().copied().collect();
    // Dans l'ordre de leur explosion : rien ne dépend de l'ordre des messages.
    tirs.sort_by(|a, b| {
        (a.tick, a.pos.tile, a.pos.local[0].to_bits(), a.pos.local[1].to_bits()).cmp(&(
            b.tick,
            b.pos.tile,
            b.pos.local[0].to_bits(),
            b.pos.local[1].to_bits(),
        ))
    });
    for tir in tirs {
        if nucleaires.0.len() >= NUCLEAIRES_MAX {
            warn!("tir nucléaire refusé : {NUCLEAIRES_MAX} explosions déjà");
            continue;
        }
        let quand = tir.tick.max(tick.0 + 1);
        let pied = tir.pos.normalized();
        let heure = horloge.heure(quand);
        let m0 = meteo.au_point(pied, heure);
        let (visibilite, humidite) = (m0.visibilite(), f32::from(m0.humidite));
        let humide = allumage::humide(humidite);
        // Altitude de l'explosion : relief grossier au point zéro (celui du précalcul), envoyée
        // aux clients avec la graine et la météo : ils refont l'allumage à l'identique.
        let sol = crate::tiles::charger(donnees.0.as_deref(), pied.tile)
            .ok()
            .and_then(|t| t.altitude(allumage::point_grossier(pied.local)))
            .unwrap_or(0.0);
        // Deux têtes au même tick : graines distinctes.
        let rang = nucleaires.0.iter().filter(|x| x.tick == quand).count() as u64;
        let graine = allumage::graine(graine_monde ^ rang, quand);
        let explosion = ExplosionNucleaire {
            pos: pied,
            kt: tir.kt,
            hauteur: tir.hauteur,
            tick: quand,
            graine,
            humide,
            visibilite,
            z: sol + tir.hauteur,
        };
        nucleaires.0.push(explosion);
        let p = lancer(explosion, graine_monde, &catalogue, &horloge, &meteo, &donnees, &mut incendies);
        precalculs.0.push((explosion, p));
    }
}

/// Instantané repris : le précalcul des explosions encore à venir est relancé (même résultat :
/// il ne dépend que de l'explosion, du catalogue et des tiles).
#[allow(clippy::too_many_arguments)]
fn reprendre(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    donnees: Res<Donnees>,
    nucleaires: Res<Nucleaires>,
    mut incendies: ResMut<Incendies>,
    mut precalculs: ResMut<Precalculs>,
    mut fait: Local<bool>,
) {
    if std::mem::replace(&mut *fait, true) {
        return;
    }
    let graine_monde = scenario.0.as_ref().map_or(0, |s| s.graine);
    for x in nucleaires.0.iter().filter(|x| x.tick > tick.0) {
        let p = lancer(*x, graine_monde, &catalogue, &horloge, &meteo, &donnees, &mut incendies);
        precalculs.0.push((*x, p));
    }
}

/// Lance le précalcul d'une explosion en tâche de fond.
fn lancer(
    explosion: ExplosionNucleaire,
    graine_monde: u64,
    catalogue: &Catalogue,
    horloge: &Horloge,
    meteo: &Meteo,
    donnees: &Donnees,
    incendies: &mut Incendies,
) -> Task<Precalcul> {
    {
        let tir = &explosion;
        let (quand, pied, graine, humide, visibilite) =
            (explosion.tick, explosion.pos, explosion.graine, explosion.humide, explosion.visibilite);
        let e = Explosion::new(tir.kt, tir.hauteur);
        let heure = horloge.heure(quand);
        let seuils: Vec<[f32; 2]> = catalogue.combustibles().iter().map(|c| c.seuils_allumage).collect();
        let allumage = Allumage::new(e, pied, graine, &seuils, humide, visibilite, explosion.z);
        let rayon = allumage.rayon;
        // Zone : les tiles de l'allumage et une marge, connues du feu dès maintenant (indices fixés).
        let n = (rayon / 1000.0).ceil() as i32 + MARGE;
        let mut ids: Vec<TileId> = (-n..=n)
            .flat_map(|dj| (-n..=n).map(move |di| TileId { ix: pied.tile.ix + di, iy: pied.tile.iy + dj }))
            .collect();
        ids.sort();
        let zone: Vec<(u32, TileId)> = ids.iter().map(|&t| (incendies.indice(t), t)).collect();
        // Zone du souffle : jusqu'où le plus faible seuil (vitres d'une construction légère, deux
        // écarts types sous la médiane) peut être atteint.
        let seuil_min = CLASSES.iter().map(|c| c.1[0]).fold(f32::MAX, f32::min) * (-2.0 * SIGMA_DEGATS).exp();
        let mut r_souffle = 0.0f32;
        while e.surpression(r_souffle) / PSI > seuil_min && r_souffle < 60_000.0 {
            r_souffle += 250.0;
        }
        let nd = (r_souffle / 1000.0).ceil() as i32 + 1;
        let zone_souffle: Vec<TileId> = (-nd..=nd)
            .flat_map(|dj| (-nd..=nd).map(move |di| TileId { ix: pied.tile.ix + di, iy: pied.tile.iy + dj }))
            .filter(|t| donnees.0.as_ref().is_some_and(|p| p.contient(*t)))
            .collect();
        let meteos: BTreeMap<TileId, MeteoLocale> =
            ids.iter().map(|&t| (t, meteo.au_point(Pos { tile: t, local: [0.0; 2] }, heure))).collect();
        info!(
            "tir nucléaire : {} kt à {} m, explosion au tick {quand} ; visibilité {visibilite:.0} m : rayon d'allumage {:.1} km, {} tiles ; souffle jusqu'à {:.1} km, {} tiles",
            tir.kt,
            tir.hauteur,
            rayon / 1000.0,
            zone.len(),
            r_souffle / 1000.0,
            zone_souffle.len()
        );
        let entree = Entree {
            explosion,
            e,
            allumage,
            visibilite,
            zone,
            zone_souffle,
            n_indices: incendies.nb_tiles(),
            meteos,
            catalogue: catalogue.clone(),
            publication: donnees.0.clone(),
            graine: graine_monde,
        };
        AsyncComputeTaskPool::get().spawn(async move { precalculer(entree) })
    }
}

/// L'explosion de ce tick : son allumage précalculé entre dans le feu (le tick l'attend au besoin).
#[allow(clippy::too_many_arguments)]
fn exploser(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut precalculs: ResMut<Precalculs>,
    mut incendies: ResMut<Incendies>,
    mut degats: ResMut<Degats>,
    mut feux: ResMut<crate::feu_batiments::FeuxBatiments>,
    mut eclairs: MessageWriter<Eclair>,
    mut bruits: MessageWriter<crate::aeronefs::BruitRotor>,
) {
    // Dans l'ordre de leur tick, puis de leur rang : celui des tirs.
    while let Some(i) = precalculs.0.iter().position(|(x, _)| x.tick <= tick.0) {
        let (explosion, tache) = precalculs.0.remove(i);
        let attente = Instant::now();
        let p = crate::telemetrie::attendre("nucleaire", tache);
        let attendu = attente.elapsed().as_secs_f32();
        let evenements: usize = p.agenda.values().map(Vec::len).sum();
        eclairs.write(Eclair(explosion));
        // Le bruit porte loin : les zombies des tiles actives qui l'entendent y vont.
        let portee =
            catalogue.bombes().iter().filter_map(|b| b.nucleaire.as_ref().map(|_| b.portee_bruit)).fold(0.0, f32::max);
        bruits.write(crate::aeronefs::BruitRotor { de: explosion.pos, portee });
        info!(
            "explosion nucléaire au tick {} : {} cases promises, {evenements} événements, {} bâtiments touchés ({} effondrés) sur {} tiles, précalculés en {:.1} s (attendu {attendu:.1} s)",
            tick.0,
            p.promises,
            p.degats.iter().map(|(_, e, ..)| e.iter().filter(|&&x| x > 0).count()).sum::<usize>(),
            p.degats.iter().map(|(_, e, ..)| e.iter().filter(|&&x| x == 3).count()).sum::<usize>(),
            p.degats.iter().filter(|(_, e, ..)| e.iter().any(|&x| x > 0)).count(),
            p.duree
        );
        incendies.installer(p.tiles, p.agenda);
        // Une seconde explosion n'améliore rien : le pire des deux états.
        let allumes: usize = p.degats.iter().map(|(.., a)| a.len()).sum();
        info!("  {allumes} bâtiments allumés par l'éclair ou le souffle");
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

/// Bâtiments d'une tile de la zone du souffle : états, ce que le feu en connaît, allumages
/// (bâtiment, tick).
type DegatsTile = (TileId, Vec<u8>, crate::feu_batiments::BatimentsTile, Vec<(u32, u64)>);

/// Ce que le précalcul prend avec lui.
struct Entree {
    explosion: ExplosionNucleaire,
    e: Explosion,
    allumage: Allumage,
    visibilite: f32,
    zone: Vec<(u32, TileId)>,
    zone_souffle: Vec<TileId>,
    n_indices: usize,
    meteos: BTreeMap<TileId, MeteoLocale>,
    catalogue: Catalogue,
    publication: Option<std::sync::Arc<crate::tiles::publication::Publication>>,
    graine: u64,
}

/// Le précalcul (tâche de fond, sur tous les cœurs) : lecture des tiles, allumage de chaque case,
/// puis ses suites (fin, voisines). Le résultat ne dépend pas du nombre de threads.
fn precalculer(x: Entree) -> Precalcul {
    let debut = Instant::now();
    let fils = incendies::fils();
    let table = incendies::table_combustibles(&x.catalogue);
    let pied = x.explosion.pos;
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
                            let terr = crate::tiles::charger(p, t).ok();
                            let comb = terr
                                .as_ref()
                                .map_or_else(|| vec![AUCUN; CELLS], |t| incendies::combustibles(table, &t.occupation));
                            let mut relief = vec![0.0f32; N_RELIEF * N_RELIEF];
                            if let Some(terr) = &terr {
                                for j in 0..N_RELIEF {
                                    for k in 0..N_RELIEF {
                                        let l = [
                                            (k as f32 + 0.5) * PAS_RELIEF - 500.0,
                                            (j as f32 + 0.5) * PAS_RELIEF - 500.0,
                                        ];
                                        relief[j * N_RELIEF + k] = terr.altitude(l).unwrap_or(0.0);
                                    }
                                }
                            }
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
    let tiles_zone: Vec<(u32, TileId)> = x.zone.clone();
    let allumages: Vec<(u32, Vec<(u32, u64)>)> = std::thread::scope(|s| {
        let hs: Vec<_> = tiles_zone
            .chunks(tiles_zone.len().div_ceil(fils).max(1))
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
    let lecteur = Lecteur { feu: &zone, catalogue: &x.catalogue, meteos: &x.meteos, graine: x.graine };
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
    // 4. Souffle : l'état de chaque bâtiment de la zone.
    let graine_degats = hash3(x.graine, x.explosion.tick, 0x6465_6761);
    // Et le feu des bâtiments : l'éclair par les fenêtres, le souffle ; l'intérieur prend en
    // quelques minutes (de 1 à 8, tirées).
    let graine_feu = hash3(x.graine, x.explosion.tick, 0x6665_7562);
    type TileBati = (TileId, Vec<u8>, crate::feu_batiments::BatimentsTile, Vec<(u32, u64)>);
    let degats: Vec<TileBati> = std::thread::scope(|s| {
        let hs: Vec<_> = x
            .zone_souffle
            .chunks(x.zone_souffle.len().div_ceil(fils).max(1))
            .map(|ch| {
                let (p, e, x) = (x.publication.as_deref(), &x.e, &x);
                s.spawn(move || {
                    ch.iter()
                        .filter_map(|&t| {
                            let bats = lire_batiments(p, t);
                            if bats.is_empty() {
                                return None;
                            }
                            let mut etats = Vec::with_capacity(bats.len());
                            let mut allumages = Vec::new();
                            let (mut centres, mut rayons, mut classes) = (Vec::new(), Vec::new(), Vec::new());
                            for (i, b) in bats.iter().enumerate() {
                                let c = centre_batiment(b).unwrap_or([0.0, 0.0]);
                                let classe = classe_batiment(b);
                                let v = pied.vector_to(Pos { tile: t, local: c });
                                let d = v[0].hypot(v[1]);
                                let etat = etat_batiment(b, e.surpression(d) / PSI, graine_degats);
                                let q = e.fluence(e.oblique(d), x.visibilite) / CAL_CM2;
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
                            let bt = crate::feu_batiments::BatimentsTile::new(ids, centres, rayons, classes);
                            Some((t, etats, bt, allumages))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut par_tile: BTreeMap<u32, Vec<u32>> =
        allumages.into_iter().map(|(ti, cases)| (ti, cases.into_iter().map(|(k, _)| k).collect())).collect();
    let tiles = x
        .zone
        .iter()
        .map(|&(i, _)| (i, zone.prendre_combustible(i), par_tile.remove(&i).unwrap_or_default()))
        .collect();
    Precalcul { tiles, agenda, promises, degats, duree: debut.elapsed().as_secs_f32() }
}

/// Fluence (cal/cm²) et surpression de crête (psi) d'une explosion en `p`, au sol.
fn effets_en(x: &ExplosionNucleaire, e: &Explosion, p: Pos) -> (f32, f32) {
    let d = x.pos.distance(p);
    (e.fluence(e.oblique(d), x.visibilite) / CAL_CM2, e.surpression(d) / PSI)
}

/// Seuils par défaut des victimes, sans règles de santé au catalogue : (brûlure mortelle,
/// brûlure, souffle mortel, souffle, zombie enflammé) ; ordres de grandeur de Glasstone et
/// Dolan (chapitres VII et XII), à vérifier.
const SEUILS_VICTIMES: [f32; 5] = [10.0, 4.0, 15.0, 4.0, 6.0];

fn seuils_victimes(catalogue: &Catalogue) -> [f32; 5] {
    catalogue.sante().map_or(SEUILS_VICTIMES, |r| {
        [r.brulure_mortelle, r.brulure_blessure, r.souffle_mortel, r.souffle_blessure, r.brulure_zombie]
    })
}

/// Humains touchés par les explosions de ce tick : tués (décès) ou blessés, par l'éclair (à
/// découvert : pas dans un bâtiment) et par le souffle. Un humain à bord d'un véhicule terrestre
/// est là où est le véhicule, qui ne le protège pas ; à bord d'un aéronef ou d'un navire, épargné.
#[allow(clippy::type_complexity)]
fn victimes_humaines(
    catalogue: Res<Catalogue>,
    mut eclairs: MessageReader<Eclair>,
    unites: Query<(
        &crate::unites::Unite,
        &crate::unites::Mobile,
        Option<&crate::unites::Dedans>,
        Option<&crate::unites::ABord>,
    )>,
    mut deces: MessageWriter<crate::sante::Deces>,
    mut blesses: MessageWriter<crate::sante::Blesse>,
) {
    let explosions: Vec<ExplosionNucleaire> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    let s = seuils_victimes(&catalogue);
    let mut liste: Vec<_> = unites.iter().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    // Position des véhicules terrestres, pour leurs passagers.
    let vehicules: BTreeMap<u32, Pos> = liste
        .iter()
        .filter(|(u, ..)| catalogue.unite(u.genre).is_some_and(|t| t.vehicule.is_some()))
        .map(|(u, m, ..)| (u.numero, m.pos))
        .collect();
    let mut touches: BTreeMap<u32, u8> = BTreeMap::new();
    for x in &explosions {
        let e = Explosion::new(x.kt, x.hauteur);
        for (u, m, dedans, abord) in &liste {
            if catalogue.unite(u.genre).is_none_or(|t| t.vehicule.is_some()) {
                continue;
            }
            let pos = match abord {
                None => m.pos,
                Some(b) => match vehicules.get(&b.vehicule) {
                    Some(&p) => p,
                    None => continue,
                },
            };
            let (q, psi) = effets_en(x, &e, pos);
            let eclair = if dedans.is_some() { 0.0 } else { q };
            // 2 : tué ; 1 : blessé grave ; le pire des deux effets, et des explosions.
            let effet = if eclair >= s[0] || psi >= s[2] {
                2
            } else if eclair >= s[1] || psi >= s[3] {
                1
            } else {
                0
            };
            if effet > 0 {
                let k = touches.entry(u.numero).or_default();
                *k = (*k).max(effet);
            }
        }
    }
    let (mut tues, mut blesses_) = (0, 0);
    for (numero, effet) in touches {
        if effet == 2 {
            deces.write(crate::sante::Deces { unite: numero });
            tues += 1;
        } else {
            blesses.write(crate::sante::Blesse { unite: numero, grave: true });
            blesses_ += 1;
        }
    }
    if tues + blesses_ > 0 {
        info!("explosion nucléaire : {tues} humains tués, {blesses_} blessés");
    }
}

/// Zombies touchés par les explosions de ce tick : un zombie exposé à l'éclair s'enflamme (il
/// brûle jusqu'à sa mort, A-06) ; le souffle ne leur fait rien. Dans une tile inerte, ceux qui
/// s'enflamment meurent d'emblée et laissent leur corps : rangés, un par un ; comptés, la part de
/// la tile exposée.
#[allow(clippy::too_many_arguments)]
fn victimes_zombies(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    actives: Res<crate::tiles::TilesActives>,
    mut eclairs: MessageReader<Eclair>,
    mut tiles: Query<&mut crate::zombies::Zombies>,
    mut stocks: ResMut<crate::zombies::Stocks>,
    mut rangees: ResMut<crate::zombies::rangees::Rangees>,
    mut pertes: ResMut<crate::zombies::feu::Pertes>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
) {
    let explosions: Vec<ExplosionNucleaire> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    let seuil = seuils_victimes(&catalogue)[4];
    for x in &explosions {
        let e = Explosion::new(x.kt, x.hauteur);
        // Rayon où l'éclair enflamme encore un zombie.
        let mut r = 0.0f32;
        while e.fluence(e.oblique(r), x.visibilite) / CAL_CM2 >= seuil && r < 60_000.0 {
            r += 100.0;
        }
        let n = (r / 1000.0).ceil() as i32 + 1;
        let (mut enflammes, mut morts) = (0u64, 0u64);
        for dy in -n..=n {
            for dx in -n..=n {
                let t = TileId { ix: x.pos.tile.ix + dx, iy: x.pos.tile.iy + dy };
                let expose = |l: [f32; 2]| effets_en(x, &e, Pos { tile: t, local: l }).0 >= seuil;
                if let Some(mut z) = actives.0.get(&t).and_then(|&en| tiles.get_mut(en).ok()) {
                    for zombie in z.liste.iter_mut().filter(|z| z.brule == 0) {
                        if expose(zombie.local) {
                            zombie.brule = tick.0.max(1);
                            enflammes += 1;
                        }
                    }
                    continue;
                }
                // Tile inerte : ses zombies rangés un par un, sinon la part exposée de son compteur.
                let Some(k) = donnees.0.as_ref().and_then(|p| p.national.rank(t)) else { continue };
                let tues = match rangees.retirer(t) {
                    Some(mut rg) => {
                        let avant = rg.total();
                        let mut gardes = Vec::with_capacity(rg.octets.len());
                        for i in 0..rg.places() as usize {
                            let (l, ..) = crate::zombies::rangees::decoder(&rg.octets, i);
                            if !expose(l) {
                                gardes.extend_from_slice(
                                    &rg.octets[i * crate::zombies::rangees::OCTETS
                                        ..(i + 1) * crate::zombies::rangees::OCTETS],
                                );
                            }
                        }
                        let part = part_exposee(&expose);
                        rg.a_placer -= (rg.a_placer as f32 * part).round() as u32;
                        rg.octets = gardes;
                        let apres = rg.total();
                        // Par commune : au prorata des survivants.
                        let f = if avant == 0 { 0.0 } else { apres as f32 / avant as f32 };
                        for c in &mut rg.communes {
                            c.1 = (c.1 as f32 * f).round() as u32;
                        }
                        rg.communes.retain(|c| c.1 > 0);
                        rangees.ranger(t, rg);
                        avant - apres
                    }
                    None => {
                        let n = stocks.n(k);
                        (n as f32 * part_exposee(&expose)).round() as u32
                    }
                };
                if tues > 0 {
                    let reste = stocks.n(k).saturating_sub(tues);
                    stocks.poser(k, reste);
                    morts += u64::from(tues);
                    let mut reste = tues;
                    while reste > 0 {
                        let nombre = reste.min(u32::from(u16::MAX)) as u16;
                        tombes.write(crate::corps::Tombe { pos: Pos { tile: t, local: [0.0; 2] }, nombre });
                        reste -= u32::from(nombre);
                    }
                }
            }
        }
        pertes.enflammes += enflammes;
        pertes.brules += morts;
        info!("explosion nucléaire : {enflammes} zombies enflammés, {morts} morts dans les tiles inertes");
    }
}

/// Part d'une tile exposée à l'éclair : 8 × 8 points.
fn part_exposee(expose: &dyn Fn([f32; 2]) -> bool) -> f32 {
    let mut n = 0;
    for j in 0..8 {
        for i in 0..8 {
            if expose([(i as f32 + 0.5) * 125.0 - 500.0, (j as f32 + 0.5) * 125.0 - 500.0]) {
                n += 1;
            }
        }
    }
    n as f32 / 64.0
}

// Instantané : les explosions (toutes, même à venir) et l'état des bâtiments.
impl crate::sauvegarde::format::Sauver for ExplosionNucleaire {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        self.pos.ecrire(w);
        for v in [self.kt, self.hauteur, self.humide, self.visibilite, self.z] {
            v.ecrire(w);
        }
        self.tick.ecrire(w);
        self.graine.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let pos = Pos::lire(r)?;
        let [kt, hauteur, humide, visibilite, z] =
            [f32::lire(r)?, f32::lire(r)?, f32::lire(r)?, f32::lire(r)?, f32::lire(r)?];
        Ok(ExplosionNucleaire { pos, kt, hauteur, humide, visibilite, z, tick: u64::lire(r)?, graine: u64::lire(r)? })
    }
}
crate::sauvegarde::format::sauver_newtype!(Nucleaires);
crate::sauvegarde::format::sauver_struct!(EtatBatiments { version, etats, feux });
crate::sauvegarde::format::sauver_struct!(Degats { tiles, version });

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
