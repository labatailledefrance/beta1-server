//! Les explosions sur les humains (G-05, A-18) : toute explosion, bombe, obus, roquette, missile ou
//! arme nucléaire, par la même loi.
//!
//! - **Souffle** : un humain est tué, blessé gravement ou légèrement selon la surpression de crête
//!   reçue, contre les seuils des règles de santé. Un véhicule terrestre ne protège pas ses
//!   occupants : ils sont là où il est ; à bord d'un aéronef ou d'un navire, ils sont épargnés.
//! - **Éclats** d'une bombe ou d'un obus : dans leur rayon au catalogue, un humain à découvert (ni
//!   dans un bâtiment, ni à bord) est blessé, de moins en moins loin du point d'impact, gravement
//!   près de lui.
//! - **Éclair** d'une arme nucléaire : un humain à découvert (pas dans un bâtiment) est tué ou
//!   blessé selon la fluence reçue. Simplifications : ni ligne de vue, ni attente du front.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::rng::{hash3, uniform};

use super::{ABord, Dedans, Mobile, Unite, est_vehicule};
use crate::catalogue::Catalogue;
use crate::explosions::{Eclair, Explosion, Seuils, seuils_victimes};

/// Blessé légèrement, gravement, tué.
const LEGER: u8 = 1;
const GRAVE: u8 = 2;
const TUE: u8 = 3;

/// Ce qu'une explosion fait à un humain en `pos` : rien (0), [`LEGER`], [`GRAVE`] ou [`TUE`].
/// `dedans` : dans un bâtiment ; `abord` : à bord d'un véhicule.
fn effet(x: &Explosion, eclats: f32, s: &Seuils, numero: u32, pos: Pos, dedans: bool, abord: bool) -> u8 {
    let (q, psi) = x.effets_en(pos);
    let souffle = if psi >= s.souffle_mortel {
        TUE
    } else if psi >= s.souffle_grave {
        GRAVE
    } else if psi >= s.souffle_leger {
        LEGER
    } else {
        0
    };
    let eclair = if dedans {
        0
    } else if q >= s.brulure_mortelle {
        TUE
    } else if q >= s.brulure {
        GRAVE
    } else {
        0
    };
    let d = x.pos.distance(pos);
    let eclats = if dedans || abord || d >= eclats {
        0
    } else {
        // De moins en moins probable loin du point d'impact (A-18) ; grave près de lui.
        let f = 1.0 - d / eclats;
        let tirage = uniform(hash3(x.id, u64::from(numero), 11));
        if tirage < f * f {
            GRAVE
        } else if tirage < f {
            LEGER
        } else {
            0
        }
    };
    souffle.max(eclair).max(eclats)
}

/// Humains touchés par les explosions de ce tick : tués (décès), blessés gravement ou légèrement ;
/// le pire des effets et des explosions.
pub(super) fn victimes(
    catalogue: Res<Catalogue>,
    mut eclairs: MessageReader<Eclair>,
    unites: Query<(&Unite, &Mobile, Option<&Dedans>, Option<&ABord>)>,
    mut deces: MessageWriter<crate::sante::Deces>,
    mut blesses: MessageWriter<crate::sante::Blesse>,
) {
    let explosions: Vec<Explosion> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    let s = seuils_victimes(&catalogue);
    let mut liste: Vec<_> = unites.iter().filter(|(u, ..)| !est_vehicule(&catalogue, u.genre)).collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    // Position des véhicules terrestres, pour leurs passagers.
    let vehicules: BTreeMap<u32, Pos> =
        unites.iter().filter(|(u, ..)| est_vehicule(&catalogue, u.genre)).map(|(u, m, ..)| (u.numero, m.pos)).collect();
    let mut touches: BTreeMap<u32, u8> = BTreeMap::new();
    for x in &explosions {
        let eclats = catalogue.bombe(x.bombe).map_or(0.0, |b| b.rayon_eclats);
        // Au-delà, ni souffle qui blesse, ni éclats ; une arme nucléaire brûle bien plus loin.
        let portee = if x.loi.thermique { f32::INFINITY } else { x.portee(s.souffle_leger).max(eclats) };
        for (u, m, dedans, abord) in &liste {
            let pos = match abord {
                None => m.pos,
                Some(b) => match vehicules.get(&b.vehicule) {
                    Some(&p) => p,
                    None => continue,
                },
            };
            if x.pos.distance(pos) > portee {
                continue;
            }
            let e = effet(x, eclats, &s, u.numero, pos, dedans.is_some(), abord.is_some());
            if e > 0 {
                let k = touches.entry(u.numero).or_default();
                *k = (*k).max(e);
            }
        }
    }
    let (mut tues, mut graves, mut legers) = (0, 0, 0);
    for (numero, e) in touches {
        match e {
            TUE => {
                deces.write(crate::sante::Deces { unite: numero });
                tues += 1;
            }
            _ => {
                blesses.write(crate::sante::Blesse { unite: numero, grave: e == GRAVE });
                if e == GRAVE {
                    graves += 1;
                } else {
                    legers += 1;
                }
            }
        }
    }
    if tues + graves + legers > 0 {
        info!("explosion : {tues} humains tués, {graves} blessés graves, {legers} blessés légers");
    }
}
