//! Les explosions sur les humains (G-05, A-18) : toute explosion, bombe, obus, roquette, missile ou
//! arme nucléaire, par la même loi.
//!
//! - **Souffle** : un humain est tué, blessé gravement ou légèrement selon la surpression de crête
//!   reçue, contre les seuils des règles de santé. Un véhicule terrestre, un train ou un aéronef posé ne protège pas
//!   ses occupants : ils sont là où il est, sauf en tunnel ; à bord d'un navire ou en vol, ils sont épargnés.
//! - **Éclats** d'une bombe ou d'un obus : dans leur rayon au catalogue, un humain à découvert (ni
//!   dans un bâtiment, ni à bord) est blessé, de moins en moins loin du point d'impact, gravement
//!   près de lui.
//! - **Éclair** d'une arme nucléaire : un humain à découvert (pas dans un bâtiment) est tué ou
//!   blessé selon la fluence reçue. Simplifications : ni ligne de vue, ni attente du front.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{Assise, PhaseVol};
use beta1_common::rng::{hash3, uniform};

use super::{ABord, Dedans, Mobile, Unite};
use crate::aeronefs::{Aeronef, Vol};
use crate::catalogue::Catalogue;
use crate::explosions::{Eclair, Explosion, Seuils, Souffles, seuils_victimes};
use crate::trains::{Roulage, Train};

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

/// Une unité : où elle est, à découvert, dans un bâtiment ou à bord.
type Atteint = (&'static Unite, Option<&'static Mobile>, Option<&'static Dedans>, Option<&'static ABord>);

/// Les trains et les aéronefs, qui portent des humains.
type Contenants<'w, 's> =
    (Query<'w, 's, (&'static Train, &'static Roulage)>, Query<'w, 's, (&'static Aeronef, &'static Vol)>);

/// Où est ce qui porte des humains sans les protéger : les trains hors des tunnels, les aéronefs posés, les véhicules au
/// sol ou à leur bord.
fn porteurs(catalogue: &Catalogue, unites: &Query<Atteint>, (trains, aeronefs): &Contenants) -> BTreeMap<u32, Pos> {
    let exposes = trains.iter().filter(|(_, r)| r.assise != Assise::Tunnel);
    let mut porteurs: BTreeMap<u32, Pos> = exposes.map(|(n, r)| (n.numero, r.milieu)).collect();
    let poses = aeronefs.iter().filter(|(_, v)| v.phase == PhaseVol::Pose);
    porteurs.extend(poses.map(|(a, v)| (a.numero, v.pos)));
    let vehicules = unites.iter().filter(|(u, ..)| catalogue.est_vehicule(u.genre));
    let places = vehicules.filter_map(|(u, m, _, abord)| {
        let pos = m.map(|m| m.pos).or_else(|| porteurs.get(&abord?.vehicule).copied())?;
        Some((u.numero, pos))
    });
    let places: Vec<(u32, Pos)> = places.collect();
    porteurs.extend(places);
    porteurs
}

/// Humains touchés par les explosions de ce tick : tués (décès), blessés gravement ou légèrement ;
/// le pire des effets et des explosions.
pub(super) fn victimes(
    catalogue: Res<Catalogue>,
    eclairs: MessageReader<Eclair>,
    unites: Query<Atteint>,
    contenants: Contenants,
    mut deces: MessageWriter<crate::sante::Deces>,
    mut blesses: MessageWriter<crate::sante::Blesse>,
) {
    let Some(s) = seuils_victimes(&catalogue) else { return };
    let Some(souffles) = Souffles::du_tick(eclairs, [s.souffle_leger]) else { return };
    let porteurs = porteurs(&catalogue, &unites, &contenants);
    // Où est chacun, une fois pour toutes les explosions ; ceux qu'un navire ou un vol met à l'abri n'y sont pas.
    let a_pied = unites.iter().filter(|(u, ..)| !catalogue.est_vehicule(u.genre));
    let places = a_pied.filter_map(|(u, m, dedans, abord)| {
        let pos = match abord {
            None => m.map(|m| m.pos),
            Some(b) => porteurs.get(&b.vehicule).copied(),
        };
        Some((u.numero, pos?, dedans.is_some(), abord.is_some()))
    });
    let mut liste: Vec<(u32, Pos, bool, bool)> = places.collect();
    liste.sort_unstable_by_key(|x| x.0);
    let mut touches: BTreeMap<u32, u8> = BTreeMap::new();
    for (x, souffle) in souffles.iter() {
        let eclats = x.charge.eclats.map_or(0.0, |e| e.rayon);
        // Au-delà, ni souffle qui blesse, ni éclats ; une arme nucléaire brûle bien plus loin.
        let portee = if x.loi.thermique { f32::INFINITY } else { souffle.max(eclats) };
        for &(numero, pos, dedans, abord) in liste.iter().filter(|(_, pos, ..)| x.pos.distance(*pos) <= portee) {
            let e = effet(x, eclats, &s, numero, pos, dedans, abord);
            if e > 0 {
                let k = touches.entry(numero).or_default();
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
