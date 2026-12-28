//! Groupes navals et patrouilles d'aéronefs (D-01) : des formations comme les autres, dont les membres sont des navires
//! ou des aéronefs.
//!
//! Le scénario les compose un par un ; ils sont créés avant toute autre formation, si bien que leur numéro est leur rang
//! dans le scénario ([`creer`]). En cours de partie, détacher des navires en fait un groupe naval, des aéronefs une
//! patrouille. Un navire ou un aéronef seul n'est d'aucune formation.
//!
//! La formation d'une unité est dans [`Unite`] ; la leur est ici ([`Appartenance`]), au commandement.

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{Echelon, Scenario};
use beta1_common::geo::Pos;

use super::{Affectation, ECART_AD_HOC, Formation, Membres, Organigramme, effectifs};
use crate::aeronefs::Aeronef;
use crate::navires::Navire;
use crate::unites::{Mobile, Unite};

/// Place d'un navire ou d'un aéronef dans l'organigramme ; sans elle, il n'est d'aucune formation.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appartenance {
    /// Sa formation.
    pub formation: u32,
    /// Son rang parmi les membres directs ; à égalité, le plus petit numéro d'abord.
    pub rang: u16,
}

crate::etat::format::sauver_struct!(Appartenance { formation, rang });

impl Appartenance {
    /// Met le navire ou l'aéronef `e` du scénario à sa place, s'il est d'un groupe constitué.
    pub fn poser(e: &mut EntityCommands, groupe: Option<u16>) {
        if let Some(g) = groupe {
            e.insert(Appartenance { formation: u32::from(g), rang: 0 });
        }
    }
}

/// Crée les groupes constitués du scénario, dans un organigramme encore vide.
pub(super) fn creer(o: &mut Organigramme, scenario: &Scenario) {
    let mut numeros: BTreeMap<Echelon, u8> = BTreeMap::new();
    for (k, echelon) in scenario.constitues().into_iter().enumerate() {
        let n = numeros.entry(echelon).or_insert(0);
        *n = n.saturating_add(1);
        let mut f = Formation::neuve(None, echelon, None, *n, ECART_AD_HOC);
        f.regiment = scenario.regiments_constitues.get(k).copied().flatten();
        o.creer(f);
    }
}

/// Tous les navires et tous les aéronefs, et leur place dans l'organigramme.
#[derive(SystemParam)]
pub(super) struct Constitues<'w, 's> {
    pub(super) navires: Query<'w, 's, (Entity, &'static Navire, Option<&'static Appartenance>)>,
    aeronefs: Query<'w, 's, (Entity, &'static Aeronef, Option<&'static Appartenance>)>,
}

impl Constitues<'_, '_> {
    /// Navires, puis aéronefs : entité, numéro, place.
    fn tous(&self) -> impl Iterator<Item = (Entity, u32, Option<&Appartenance>)> {
        let navires = self.navires.iter().map(|(e, n, a)| (e, n.numero, a));
        navires.chain(self.aeronefs.iter().map(|(e, x, a)| (e, x.numero, a)))
    }

    /// Leurs numéros.
    pub(super) fn numeros(&self) -> impl Iterator<Item = u32> {
        self.tous().map(|(_, n, _)| n)
    }

    /// Ceux qui sont d'une formation : numéro, place.
    pub(super) fn places(&self) -> impl Iterator<Item = (u32, Appartenance)> {
        self.tous().filter_map(|(_, n, a)| Some((n, *a?)))
    }

    /// Échelon du groupe que feraient les membres `liste` : naval, de navires seulement ; une patrouille, d'aéronefs
    /// seulement ; sinon un groupe.
    pub(super) fn echelon(&self, liste: &[u32]) -> Echelon {
        let navires = self.navires.iter().filter(|(_, n, _)| liste.contains(&n.numero)).count();
        let aeronefs = self.aeronefs.iter().filter(|(_, x, _)| liste.contains(&x.numero)).count();
        match liste.len() {
            0 => Echelon::Groupe,
            n if n == navires => Echelon::GroupeNaval,
            n if n == aeronefs => Echelon::Patrouille,
            _ => Echelon::Groupe,
        }
    }

    /// Ne garde dans `liste` que ceux qu'une formation de cet échelon peut prendre : à la mer, des navires et des
    /// aéronefs ; en patrouille, des aéronefs.
    pub(super) fn accueillis(&self, echelon: Echelon, liste: &mut Vec<u32>) {
        if echelon.a_terre() {
            return;
        }
        let navires = self.navires.iter().map(|(_, n, _)| n.numero).filter(|_| echelon == Echelon::GroupeNaval);
        let admis: BTreeSet<u32> = navires.chain(self.aeronefs.iter().map(|(_, x, _)| x.numero)).collect();
        liste.retain(|n| admis.contains(n));
    }

    /// Membres directs de chaque formation, navires et aéronefs compris, et position des unités au sol.
    pub(super) fn effectifs(&self, unites: &Query<(&Unite, Option<&Mobile>)>) -> (Membres, BTreeMap<u32, Pos>) {
        let (mut membres, positions) = effectifs(unites.iter());
        for (n, a) in self.places() {
            let m = membres.entry(a.formation).or_default();
            m.insert(m.partition_point(|x| *x < (a.rang, n)), (a.rang, n));
        }
        (membres, positions)
    }
}

/// Change la formation des navires et des aéronefs détachés ou rattachés ; celle des unités, leur plugin la change.
pub(super) fn affecter(mut lus: MessageReader<Affectation>, constitues: Constitues, mut commands: Commands) {
    let voulues: BTreeMap<u32, Affectation> = lus.read().map(|a| (a.unite, *a)).collect();
    if voulues.is_empty() {
        return;
    }
    for (e, n, _) in constitues.tous() {
        if let Some(a) = voulues.get(&n) {
            commands.entity(e).insert(Appartenance { formation: a.formation, rang: a.rang });
        }
    }
}
