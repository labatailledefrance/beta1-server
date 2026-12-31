//! Zombies et feu : souffle et éclair des explosions, zombies en feu (ZOMBIES.md, feu ; A-06, G-05).
//!
//! - **Souffle** de toute explosion : un zombie meurt au-delà de son seuil de surpression létal,
//!   avec un écart propre à chacun (le hasard est un hachage de l'explosion et du zombie) ; une
//!   explosion nucléaire aérienne les laisse debout au sol, une bombe les tue près de son impact.
//! - **Éclair** d'une explosion nucléaire : un zombie exposé s'enflamme et brûle jusqu'à sa mort ;
//!   dans une tile inerte, il meurt d'emblée et laisse son corps.
//! - **Feu** : un zombie dans une case en feu, ou touché par une munition incendiaire
//!   (lance-flammes, grenade : [`crate::unites::combat::Enflamme`]), s'enflamme. Il continue d'avancer
//!   (il ne sent rien) et met le feu à la végétation des cases où il passe, une
//!   fois par seconde ; au bout de sa durée de brûlure, le feu a détruit sa tête :
//!   il meurt.

use bevy::prelude::*;

use beta1_common::allumage::phi;
use beta1_common::geo::{Pos, TileId};
use beta1_common::nucleaire::CAL_CM2;
use beta1_common::rng::{hash3, uniform};

use super::{SUR_PLACE, Zombies};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::corps::Tombe;
use crate::explosions::{Eclair, Explosion, seuils_victimes};
use crate::incendies::{Allumage, Incendies};
use crate::paquets::en_parallele;
use crate::tiles::terrain;
use crate::tiles::{Donnees, TileActive, TilesActives};

/// Période des allumages par un zombie en feu (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);

/// Zombies tués par le feu et par le souffle depuis le démarrage.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pertes {
    /// Tués par le souffle d'une explosion.
    pub souffle: u64,
    /// Morts brûlés.
    pub brules: u64,
    /// Enflammés.
    pub enflammes: u64,
}

/// Met en feu les zombies touchés par une munition incendiaire à ce tick.
pub fn enflammer(
    tick: Res<Tick>,
    actives: Res<TilesActives>,
    mut lus: MessageReader<crate::unites::combat::Enflamme>,
    mut tiles: Query<&mut Zombies>,
    mut pertes: ResMut<Pertes>,
) {
    for x in lus.read() {
        let Some(mut z) = actives.0.get(&x.tile).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
        if let Some(zombie) = z.liste.iter_mut().find(|z| z.id == x.zombie && z.brule == 0) {
            zombie.brule = tick.0.max(1);
            pertes.enflammes += 1;
        }
    }
}

/// Enflamme les zombies des cases en feu ; les zombies en feu allument leur case, puis meurent.
pub fn bruler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    incendies: Res<Incendies>,
    mut tiles: Query<(&TileActive, &mut Zombies)>,
    (mut allumages, mut tombes): (MessageWriter<Allumage>, MessageWriter<Tombe>),
    mut pertes: ResMut<Pertes>,
) {
    let t = tick.0;
    let mut morts = 0;
    let feu = |tile: &TileActive| incendies.tuile(tile.id).filter(|f| f.nb_en_feu > 0);
    // Presque partout, rien ne brûle et personne n'est en feu : le savoir demande de les regarder tous, à la fois.
    let mut presents: Vec<(Entity, usize, bool)> =
        actives.0.values().filter_map(|&e| Some((e, tiles.get(e).ok()?.1.liste.len(), false))).collect();
    en_parallele(
        &mut presents,
        SUR_PLACE,
        |&(_, nombre, _)| nombre,
        |(e, _, brule)| {
            *brule = tiles.get(*e).is_ok_and(|(tile, z)| feu(tile).is_some() || z.liste.iter().any(|x| x.brule != 0));
        },
    );
    for (e, ..) in presents.into_iter().filter(|&(_, _, brule)| brule) {
        let Ok((tile, mut z)) = tiles.get_mut(e) else { continue };
        let feu = feu(tile);
        let z = &mut *z;
        let mut k = 0;
        while k < z.liste.len() {
            let zombie = &mut z.liste[k];
            let case = terrain::case(zombie.local);
            if zombie.brule == 0 {
                if let (Some(f), Some(c)) = (feu, case)
                    && f.en_feu.contient(c as u32)
                {
                    zombie.brule = t;
                    pertes.enflammes += 1;
                }
                k += 1;
                continue;
            }
            let tz = &catalogue.zombies()[zombie.genre.0 as usize];
            if t >= zombie.brule + u64::from(tz.duree_brulure) {
                if let Some(c) = case {
                    z.occupation[c] = z.occupation[c].saturating_sub(1);
                }
                let mort = z.liste.remove(k);
                tombes.write(Tombe { pos: Pos { tile: tile.id, local: mort.local }, nombre: 1 });
                morts += 1;
                continue;
            }
            if (t + u64::from(zombie.id)).is_multiple_of(PERIODE) {
                allumages.write(Allumage { pos: Pos { tile: tile.id, local: zombie.local } });
            }
            k += 1;
        }
    }
    pertes.brules += morts;
}

/// Écart type (log) du seuil létal du souffle d'un zombie à l'autre.
const SIGMA_SOUFFLE: f32 = 0.2;

/// Zombies tués par le souffle d'une explosion et par ses éclats (la tête touchée, de moins en moins
/// loin de l'impact), dans les tiles actives (une bombe active la tile de son impact ; une explosion
/// nucléaire aérienne ne les tue pas au sol).
fn souffler(
    x: &Explosion,
    catalogue: &Catalogue,
    actives: &TilesActives,
    tiles: &mut Query<&mut Zombies>,
    tombes: &mut MessageWriter<Tombe>,
) -> u64 {
    let seuil_min = catalogue.zombies().iter().map(|z| z.souffle_letal).fold(f32::MAX, f32::min);
    let souffle = x.portee(seuil_min * (-3.0 * SIGMA_SOUFFLE).exp());
    let eclats = x.charge.eclats.map_or(0.0, |e| e.rayon);
    let r = souffle.max(eclats);
    if r <= 0.0 {
        return 0;
    }
    let mut tues = 0;
    for t in x.tiles(r) {
        let Some(mut z) = actives.0.get(&t).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
        let z = &mut *z;
        let mut k = 0;
        while k < z.liste.len() {
            let zombie = &z.liste[k];
            let p = Pos { tile: t, local: zombie.local };
            let seuil = catalogue.zombies().get(zombie.genre.0 as usize).map_or(f32::MAX, |tz| tz.souffle_letal);
            let d = x.pos.distance(p);
            let tue = (d <= souffle && {
                let psi = x.effets_en(p).1;
                uniform(hash3(x.id, u64::from(zombie.id), 7)) < phi((psi.ln() - seuil.ln()) / SIGMA_SOUFFLE)
            }) || x.charge.eclats.is_some_and(|e| {
                d < e.rayon && uniform(hash3(x.id, u64::from(zombie.id), 13)) < e.tete * (1.0 - d / e.rayon)
            });
            if tue {
                if let Some(c) = terrain::case(zombie.local) {
                    z.occupation[c] = z.occupation[c].saturating_sub(1);
                }
                let mort = z.liste.remove(k);
                tombes.write(Tombe { pos: Pos { tile: t, local: mort.local }, nombre: 1 });
                tues += 1;
            } else {
                k += 1;
            }
        }
    }
    tues
}

/// Zombies touchés par les explosions de ce tick : tués par le souffle ; enflammés par l'éclair
/// d'une arme nucléaire (ils brûlent jusqu'à leur mort, A-06). Dans une tile inerte, ceux que
/// l'éclair enflamme meurent d'emblée et laissent leur corps : rangés, un par un ; comptés, la part
/// de la tile exposée. Simplification : ni ligne de vue, ni attente du front.
#[allow(clippy::too_many_arguments)]
pub fn eclair(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    actives: Res<TilesActives>,
    mut eclairs: MessageReader<Eclair>,
    mut tiles: Query<&mut Zombies>,
    (mut stocks, mut rangees): (ResMut<super::Stocks>, ResMut<super::rangees::Rangees>),
    mut pertes: ResMut<Pertes>,
    mut tombes: MessageWriter<Tombe>,
) {
    let explosions: Vec<Explosion> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    let seuil = seuils_victimes(&catalogue).map_or(f32::INFINITY, |s| s.brulure_zombie);
    for x in &explosions {
        let tues = souffler(x, &catalogue, &actives, &mut tiles, &mut tombes);
        pertes.souffle += tues;
        if tues > 0 {
            info!("explosion : {tues} zombies tués par le souffle");
        }
        let Some(n) = &x.nucleaire else { continue };
        let e = &x.loi;
        // Rayon où l'éclair enflamme encore un zombie.
        let mut r = 0.0f32;
        while e.fluence(e.oblique(r), n.visibilite) / CAL_CM2 >= seuil && r < 60_000.0 {
            r += 100.0;
        }
        let n = (r / 1000.0).ceil() as i32 + 1;
        let (mut enflammes, mut morts) = (0u64, 0u64);
        for dy in -n..=n {
            for dx in -n..=n {
                let t = TileId { ix: x.pos.tile.ix + dx, iy: x.pos.tile.iy + dy };
                let expose = |l: [f32; 2]| x.effets_en(Pos { tile: t, local: l }).0 >= seuil;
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
                    Some((mut rg, arrivees)) => {
                        // Ceux arrivés depuis sa désactivation n'ont pas encore de place.
                        rg.a_placer += arrivees.iter().sum::<u32>();
                        let avant = rg.total();
                        let mut gardes = Vec::with_capacity(rg.octets.len());
                        for i in 0..rg.places() as usize {
                            let (l, ..) = super::rangees::decoder(&rg.octets, i);
                            if !expose(l) {
                                gardes.extend_from_slice(
                                    &rg.octets[i * super::rangees::OCTETS..(i + 1) * super::rangees::OCTETS],
                                );
                            }
                        }
                        let part = part_de_tile(&expose);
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
                        (n as f32 * part_de_tile(&expose)).round() as u32
                    }
                };
                if tues > 0 {
                    let reste = stocks.n(k).saturating_sub(tues);
                    stocks.poser(k, reste);
                    morts += u64::from(tues);
                    let mut reste = tues;
                    while reste > 0 {
                        let nombre = reste.min(u32::from(u16::MAX)) as u16;
                        tombes.write(Tombe { pos: Pos { tile: t, local: [0.0; 2] }, nombre });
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

/// Part d'une tile, de 0 à 1, où `atteint` est vrai : 8 × 8 points locaux.
pub(super) fn part_de_tile(atteint: &dyn Fn([f32; 2]) -> bool) -> f32 {
    let mut n = 0;
    for j in 0..8 {
        for i in 0..8 {
            if atteint([(i as f32 + 0.5) * 125.0 - 500.0, (j as f32 + 0.5) * 125.0 - 500.0]) {
                n += 1;
            }
        }
    }
    n as f32 / 64.0
}
