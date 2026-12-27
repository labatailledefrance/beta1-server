//! Morsures (ZOMBIES.md) : une unité au contact d'un zombie est mordue ([`encaisser`]), continue le temps du délai de
//! zombification, puis se change ([`zombifier`]).
//!
//! Un véhicule fermé abrite ses occupants. Ceux d'un véhicule **ouvert** ([`Ouvert`], SYSTEMES.md) sont mordus à l'arrêt :
//! d'abord ses passagers, qui descendent et se changent à terre, puis son équipage implicite. L'équipage se change de
//! même ; le véhicule reste, et il faut un passager pour le conduire ([`super::conduite`]). Ceux d'une embarcation échouée
//! le sont aussi (G-02), pas ceux des véhicules qu'elle porte.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::Ouvert;
use beta1_common::protocol::Consigne;

use super::{ABord, Mobile, Mordue, Planifications, Unite};
use crate::app::Tick;
use crate::catalogue::{Catalogue, IdUnite, IdZombie};
use crate::commandement::{Cible, OrdreRecu};
use crate::sante::UnitePerdue;
use crate::vehicules::{Avaries, a_l_arret};
use crate::zombies::chasse::{Morsure, Zombification};

/// L'équipage mordu d'un véhicule ouvert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquipageMordu {
    /// Tick où il se change : ensuite, le véhicule n'en a plus.
    pub au: u64,
    /// Type des zombies qu'il devient.
    pub genre: IdZombie,
}

/// Véhicules ouverts dont l'équipage a été mordu, par numéro : il ne revient pas.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct EquipagesMordus(pub BTreeMap<u32, EquipageMordu>);

impl EquipagesMordus {
    /// Le véhicule `numero` a perdu son équipage au tick `tick`.
    pub fn perdu(&self, numero: u32, tick: u64) -> bool {
        self.0.get(&numero).is_some_and(|x| x.au <= tick)
    }
}

/// Ce qui n'abrite pas les occupants d'un véhicule du type `genre` ; `None` : il est fermé, ou ce n'en est pas un.
pub(super) fn ouvert(catalogue: &Catalogue, genre: IdUnite) -> Option<Ouvert> {
    catalogue.unite(genre)?.vehicule.as_ref()?.ouvert
}

/// Morsures de ce tick, dans leur ordre : la première compte, une unité déjà mordue ne l'est pas deux fois. Celles d'un
/// véhicule ouvert vont à ses passagers, par numéro croissant, puis à son équipage ; celles d'une embarcation, à ses
/// passagers à pied.
#[allow(clippy::type_complexity)]
pub(super) fn encaisser(
    (tick, catalogue, avaries): (Res<Tick>, Res<Catalogue>, Res<Avaries>),
    mut lues: MessageReader<Morsure>,
    unites: Query<(Entity, &Unite, Option<&Mobile>, Option<&ABord>), Without<Mordue>>,
    mut equipages: ResMut<EquipagesMordus>,
    mut commands: Commands,
) {
    let morsures: Vec<Morsure> = lues.read().copied().collect();
    if morsures.is_empty() {
        return;
    }
    let mut a_pied: BTreeMap<u32, Entity> = BTreeMap::new();
    let mut a_bord: BTreeMap<u32, BTreeMap<u32, Entity>> = BTreeMap::new();
    let mut vehicules: BTreeMap<u32, Option<Ouvert>> = BTreeMap::new();
    for (e, u, mobile, bord) in &unites {
        if let Some(b) = bord {
            if !catalogue.est_vehicule(u.genre) {
                a_bord.entry(b.vehicule).or_default().insert(u.numero, e);
            }
        } else if catalogue.est_vehicule(u.genre) {
            // En roulant, personne n'est mordu.
            let arrete = mobile.is_some_and(a_l_arret);
            vehicules.insert(u.numero, ouvert(&catalogue, u.genre).filter(|_| arrete));
        } else {
            a_pied.insert(u.numero, e);
        }
    }
    for m in morsures {
        let au = tick.0 + catalogue.zombie(m.genre).map_or(0, |z| u64::from(z.delai_zombification));
        let victime = match vehicules.get(&m.unite) {
            None => a_pied.remove_entry(&m.unite).or_else(|| a_bord.get_mut(&m.unite)?.pop_first()),
            Some(None) => None,
            Some(Some(o)) => {
                let passager = a_bord.get_mut(&m.unite).and_then(BTreeMap::pop_first);
                let equipage = passager.is_none() && o.equipage > 0 && !avaries.detruit(m.unite);
                if equipage && !equipages.0.contains_key(&m.unite) {
                    equipages.0.insert(m.unite, EquipageMordu { au, genre: m.genre });
                    info!(numero = m.unite, "équipage du véhicule mordu");
                }
                passager
            }
        };
        let Some((numero, e)) = victime else { continue };
        commands.entity(e).insert(Mordue { depuis: tick.0, au, genre: m.genre });
        info!(numero, "unité mordue : zombie au tick {au}");
    }
}

/// Les passagers mordus au tick d'avant descendent : un réflexe, comme l'abri ; leur groupe garde son ordre (D-01).
pub(super) fn descendre(
    tick: Res<Tick>,
    mordus: Query<(&Unite, &Mordue), With<ABord>>,
    mut ordres: MessageWriter<OrdreRecu>,
) {
    let mut liste: Vec<u32> = mordus.iter().filter(|(_, m)| m.depuis + 1 == tick.0).map(|(u, _)| u.numero).collect();
    if !liste.is_empty() {
        liste.sort_unstable();
        ordres.write(OrdreRecu { origine: 0, cible: Cible::Unites(liste), consigne: Consigne::Debarquer });
    }
}

/// Les unités mordues dont le délai est passé deviennent zombies, par numéro croissant ; les équipages mordus aussi, là où
/// est leur véhicule.
pub(super) fn zombifier(
    (tick, catalogue, avaries): (Res<Tick>, Res<Catalogue>, Res<Avaries>),
    planifications: Res<Planifications>,
    unites: Query<(Entity, &Unite, &Mobile, &Mordue)>,
    (equipages, toutes): (Res<EquipagesMordus>, Query<(&Unite, &Mobile)>),
    mut zombifications: MessageWriter<Zombification>,
    mut pertes: MessageWriter<UnitePerdue>,
    mut commands: Commands,
) {
    let mut perdues: Vec<_> = unites.iter().filter(|(_, _, _, m)| m.au <= tick.0).collect();
    perdues.sort_unstable_by_key(|(_, u, _, _)| u.numero);
    for (e, u, m, mordue) in perdues {
        zombifications.write(Zombification { pos: m.pos, genre: mordue.genre });
        pertes.write(UnitePerdue {
            numero: u.numero,
            genre: u.genre,
            formation: u.formation,
            rang: u.rang,
            pos: m.pos,
        });
        planifications.oublier(u.numero);
        commands.entity(e).despawn();
        info!(numero = u.numero, "unité perdue : zombie");
    }
    for (&numero, x) in equipages.0.iter().filter(|(n, x)| x.au == tick.0 && !avaries.detruit(**n)) {
        let Some((u, m)) = toutes.iter().find(|(u, _)| u.numero == numero) else { continue };
        let nombre = ouvert(&catalogue, u.genre).map_or(0, |o| o.equipage);
        zombifications.write_batch((0..nombre).map(|_| Zombification { pos: m.pos, genre: x.genre }));
        info!(numero, "équipage du véhicule perdu : {nombre} zombies");
    }
}

crate::etat::format::sauver_struct!(EquipageMordu { au, genre });
crate::etat::format::sauver_newtype!(EquipagesMordus);
