//! Voies ferrées coupées (B-05) : un cratère coupe celles qu'il touche, et seul le régiment de chemin de fer les
//! répare. Une voie en tunnel passe dessous, une voie sur un pont au-dessus.
//!
//! Le cratère comblé par un autre, la voie reste coupée : il faut encore la reposer.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::Remise;
use beta1_common::emprise::Emprise;
use beta1_common::geo::Pos;

use super::{Passage, Reseau};
use crate::app::Tick;
use crate::explosions::{Eclair, RemiseFaite};

/// Du milieu d'une voie au bord de son ballast (m).
const DEMI_VOIE: f32 = 2.0;
/// Deux coupures plus proches que cela n'en font qu'une (m).
const CONFONDUES: f32 = 1.0;

/// Une coupure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coupure {
    /// Distance au nœud de départ de la voie (m).
    pub avance: f32,
    /// Où elle est.
    pub pos: Pos,
}

/// Coupures des voies ferrées, par voie (indice dans `rails.bin`).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct VoiesCoupees {
    voies: BTreeMap<u32, Vec<Coupure>>,
    /// Tick du dernier changement.
    version: u64,
}

crate::etat::format::sauver_struct!(Coupure { avance, pos });
crate::etat::format::sauver_struct!(VoiesCoupees { voies, version });

impl VoiesCoupees {
    /// Coupures d'une voie.
    pub fn sur(&self, voie: u32) -> &[Coupure] {
        self.voies.get(&voie).map_or(&[], Vec::as_slice)
    }

    /// Toutes les coupures.
    pub fn iter(&self) -> impl Iterator<Item = &Coupure> {
        self.voies.values().flatten()
    }

    /// Change quand une voie est coupée ou réparée.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Une coupure est-elle sous `emprise` ?
    pub fn sous(&self, emprise: &Emprise) -> bool {
        self.iter().any(|c| emprise.contient(c.pos, 0.0))
    }

    /// Coupe une voie, au tick `tick`.
    pub fn couper(&mut self, voie: u32, c: Coupure, tick: u64) {
        let ici = self.voies.entry(voie).or_default();
        if ici.iter().all(|x| (x.avance - c.avance).abs() >= CONFONDUES) {
            ici.push(c);
            self.version = tick;
        }
    }

    /// Répare les coupures sous `emprise`, au tick `tick` ; rend leur nombre.
    pub fn reparer(&mut self, emprise: &Emprise, tick: u64) -> usize {
        let avant = self.iter().count();
        self.voies.retain(|_, v| {
            v.retain(|c| !emprise.contient(c.pos, 0.0));
            !v.is_empty()
        });
        let reparees = avant - self.iter().count();
        if reparees > 0 {
            self.version = tick;
        }
        reparees
    }
}

/// Les cratères des explosions de ce tick coupent les voies au sol qu'ils touchent.
pub(super) fn creuser(
    tick: Res<Tick>,
    reseau: Res<Reseau>,
    mut eclairs: MessageReader<Eclair>,
    mut coupees: ResMut<VoiesCoupees>,
) {
    for Eclair(x) in eclairs.read() {
        let Some(rayon) = x.cratere() else { continue };
        let touchees = reseau.proches(x.pos, rayon + DEMI_VOIE).into_iter().filter(|(v, ..)| reseau.au_sol(*v));
        for (voie, avance, _) in touchees {
            let (pos, _) = reseau.point(Passage { voie, vers: true }, avance);
            info!("voie ferrée {voie} coupée à {avance:.0} m de son début");
            coupees.couper(voie, Coupure { avance, pos: pos.normalized() }, tick.0);
        }
    }
}

/// Les réparations de voie bâties rouvrent ce qu'elles couvrent ; leurs cratères sont comblés par
/// [`crate::explosions::combler`].
pub(super) fn reparer(tick: Res<Tick>, mut lues: MessageReader<RemiseFaite>, mut coupees: ResMut<VoiesCoupees>) {
    for r in lues.read().filter(|r| r.quoi == Remise::Voie) {
        let n = coupees.reparer(&r.emprise, tick.0);
        info!("{n} coupures de voie ferrée réparées");
    }
}
