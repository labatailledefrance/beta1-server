//! Mécaniciens (SYSTEMES, véhicules) : sans ordre et à l'arrêt près d'un véhicule ou d'un aéronef qu'on répare ou qu'on
//! entretient, ils font avancer le travail plus vite.
//!
//! Ils ne changent rien à ce qui se répare, ni où : l'atelier, la base ou le pont travaillent seuls à la vitesse 1, et ce
//! qu'il faut de pièces reste le même. Chacun travaille sur un seul engin ; une équipe (au catalogue) borne ce qu'un engin
//! en prend, les autres vont au suivant.
//!
//! Une fois par seconde, avant que les ateliers et les bases demandent les pièces de la seconde, [`affecter`] range chacun
//! à son engin ([`Mecaniciens`]), les engins puis les mécaniciens par numéro.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::Mecanicien;
use beta1_common::geo::Pos;

use crate::aeronefs::entretien::Potentiel;
use crate::aeronefs::{Aeronef, Cellule, SoutesAeronefs, Vol};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::logistique::travail::Allures;
use crate::sante::Sante;
use crate::unites::{Mobile, Ordre, Unite};
use crate::vehicules::atelier::Reparations;
use crate::vehicules::{Carburant, a_l_arret};

/// Période (ticks), celle des ateliers et des bases : une seconde.
const PERIODE: u64 = secondes(1);

/// Qui travaille sur quoi.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Mecaniciens {
    /// Vitesse du travail sur les engins où il s'en trouve.
    pub allures: Allures,
    /// Engin de chacun, par numéro de mécanicien.
    pub au_travail: BTreeMap<u32, u32>,
}

crate::etat::format::sauver_struct!(Mecaniciens { allures, au_travail });

/// Plugin des mécaniciens.
pub struct MecaniciensPlugin;

impl Plugin for MecaniciensPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Mecaniciens>("mecaniciens")
            .init_resource::<Mecaniciens>()
            .add_systems(FixedUpdate, affecter.in_set(Phase::Logistique).before(SoutesAeronefs));
    }
}

/// Un mécanicien libre.
#[derive(Debug, Clone, Copy)]
struct Libre {
    numero: u32,
    pos: Pos,
    metier: Mecanicien,
}

/// Range les mécaniciens `libres` (numéros croissants) aux `engins` (de même) : à chacun, ceux qui sont à leur portée de
/// lui, une équipe au plus.
fn repartir(engins: &[(u32, Pos)], mut libres: Vec<Libre>) -> Mecaniciens {
    let mut m = Mecaniciens::default();
    for &(engin, pos) in engins {
        let (mut equipe, mut gain) = (0, 0.0);
        libres.retain(|l| {
            let vient = equipe < l.metier.equipe && l.pos.distance(pos) <= l.metier.portee;
            if vient {
                equipe += 1;
                gain += l.metier.gain;
                m.au_travail.insert(l.numero, engin);
            }
            !vient
        });
        if equipe > 0 {
            m.allures.0.insert(engin, 1.0 + gain);
        }
    }
    m
}

/// Range chaque mécanicien à son engin, une fois par seconde (phase Logistique).
#[allow(clippy::type_complexity)]
fn affecter(
    (tick, catalogue, reparations): (Res<Tick>, Res<Catalogue>, Res<Reparations>),
    vehicules: Query<(&Unite, &Mobile), With<Carburant>>,
    aeronefs: Query<(&Aeronef, &Vol, &Cellule, &Potentiel)>,
    a_pied: Query<(&Unite, &Mobile, &Ordre, Option<&Sante>), Without<Carburant>>,
    mut mecaniciens: ResMut<Mecaniciens>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let repares =
        vehicules.iter().filter(|(u, _)| reparations.0.contains_key(&u.numero)).map(|(u, m)| (u.numero, m.pos));
    let en_mains = |c: &Cellule, p: &Potentiel| c.0.en_reparation() || !p.pieces.0.is_empty();
    let entretenus = aeronefs.iter().filter(|(.., c, p)| en_mains(c, p)).map(|(a, v, ..)| (a.numero, v.pos));
    let mut engins: Vec<(u32, Pos)> = repares.chain(entretenus).collect();
    if engins.is_empty() {
        mecaniciens.set_if_neq(Mecaniciens::default());
        return;
    }
    engins.sort_unstable_by_key(|e| e.0);
    let libre = |(u, m, o, s): (&Unite, &Mobile, &Ordre, Option<&Sante>)| {
        let metier = catalogue.unite(u.genre)?.mecanicien?;
        let dispose = *o == Ordre::Tenir && a_l_arret(m) && s.is_none_or(Sante::peut_travailler);
        dispose.then_some(Libre { numero: u.numero, pos: m.pos, metier })
    };
    let mut libres: Vec<Libre> = a_pied.iter().filter_map(libre).collect();
    libres.sort_unstable_by_key(|l| l.numero);
    mecaniciens.set_if_neq(repartir(&engins, libres));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_equipe_au_plus_par_engin_et_les_autres_au_suivant() {
        let o = Pos::new(146, 6837, 0.0, 0.0);
        let metier = Mecanicien { portee: 40.0, gain: 0.25, equipe: 2 };
        let libre = |numero: u32, x: f32| Libre { numero, pos: o.offset([x, 0.0]), metier };
        // Trois près du 7, dont un aussi près du 9 ; un quatrième loin de tout.
        let engins = [(7, o), (9, o.offset([50.0, 0.0]))];
        let m = repartir(&engins, vec![libre(1, 5.0), libre(2, 10.0), libre(3, 20.0), libre(4, 200.0)]);
        assert_eq!(m.au_travail, BTreeMap::from([(1, 7), (2, 7), (3, 9)]));
        assert_eq!([7, 9, 11].map(|n| m.allures.de(n)), [1.5, 1.25, 1.0]);
        // Sans engin, personne ne travaille.
        assert_eq!(repartir(&[], vec![libre(1, 5.0)]), Mecaniciens::default());
    }
}
