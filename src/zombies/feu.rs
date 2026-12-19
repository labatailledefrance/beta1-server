//! Zombies et feu : souffle des bombes, zombies en feu (ZOMBIES.md, feu ; A-06).
//!
//! - **Souffle** : une explosion tue tous les zombies à moins de son rayon létal,
//!   puis de moins en moins jusqu'à son rayon de souffle (le hasard est un
//!   hachage de l'explosion et du zombie).
//! - **Feu** : un zombie dans une case en feu, ou touché par une munition incendiaire
//!   (lance-flammes, grenade : [`crate::unites::combat::Enflamme`]), s'enflamme. Il continue d'avancer
//!   (il ne sent rien) et met le feu à la végétation des cases où il passe, une
//!   fois par seconde ; au bout de sa durée de brûlure, le feu a détruit sa tête :
//!   il meurt.

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::rng::{hash3, uniform};

use super::Zombies;
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::corps::Tombe;
use crate::frappes::Explosion;
use crate::incendies::{Allumage, Incendies};
use crate::tiles::terrain;
use crate::tiles::{TileActive, TilesActives};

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

/// Tue les zombies pris dans le souffle des explosions de ce tick.
pub fn souffler(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    mut lues: MessageReader<Explosion>,
    mut tiles: Query<&mut Zombies>,
    mut pertes: ResMut<Pertes>,
    mut tombes: MessageWriter<Tombe>,
) {
    for x in lues.read() {
        let Some(b) = catalogue.bombe(x.bombe) else { continue };
        let r = b.rayon_souffle;
        if r <= 0.0 {
            continue;
        }
        let n = (r / 1000.0).ceil() as i32 + 1;
        let mut tues = 0;
        for dy in -n..=n {
            for dx in -n..=n {
                let t = beta1_common::geo::TileId { ix: x.pos.tile.ix + dx, iy: x.pos.tile.iy + dy };
                let Some(mut z) = actives.0.get(&t).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
                let z = &mut *z;
                let mut k = 0;
                while k < z.liste.len() {
                    let zombie = &z.liste[k];
                    let d = x.pos.distance(Pos { tile: t, local: zombie.local });
                    let p = if d <= b.rayon_letal {
                        1.0
                    } else if d <= r {
                        let f = (r - d) / (r - b.rayon_letal).max(1e-3);
                        f * f
                    } else {
                        0.0
                    };
                    if p > 0.0 && uniform(hash3(x.id, u64::from(zombie.id), 7)) < p {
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
        }
        pertes.souffle += tues;
        if tues > 0 {
            info!("explosion : {tues} zombies tués par le souffle");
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
    for &e in actives.0.values() {
        let Ok((tile, mut z)) = tiles.get_mut(e) else { continue };
        let feu = incendies.tuile(tile.id).filter(|f| f.nb_en_feu > 0);
        // Rien ne brûle dans la tile et personne n'y est en feu : rien à faire.
        if feu.is_none() && z.liste.iter().all(|x| x.brule == 0) {
            continue;
        }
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
