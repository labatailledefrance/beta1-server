//! Parachutistes (D-05) : sur l'ordre Larguer, les passagers à pied et aptes d'un avion qui le permet (`saut` au catalogue)
//! sautent un par un le long de l'axe, à intervalle régulier.
//!
//! L'axe trop court pour tous, il fait autant de passages qu'il en faut : personne ne saute au-delà de sa fin. Celui qui
//! est blessé, malade ou civil reste à bord, comme les véhicules et leurs passagers. Sous voile, un parachutiste est à
//! bord de son parachute ([`crate::largages`]) ; au sol, il suit la consigne de sa formation.
//!
//! **Éjection** (`ejection` au catalogue) : à sec, un avion plane et s'écrase ; son équipage le quitte avant, sous une
//! hauteur donnée. Ceux qui étaient à son bord en passagers n'ont pas de siège éjectable.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{Saut, TypeAeronef};
use beta1_common::protocol::Largage;

use super::avion::Avion;
use super::axe::{Frappe, a_l_aplomb};
use super::soute::Soute;
use super::{Aeronef, OrdreVol, Vol};
use crate::catalogue::Catalogue;
use crate::largages::{Ejecte, Saute};
use crate::sante::Sante;
use crate::unites::{ABord, Unite};

/// Ceux qui sauteront de chaque avion qui en a l'ordre, dans leur ordre d'embarquement ; refait à chaque tick.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Sauteurs(BTreeMap<u32, Vec<u32>>);

impl Sauteurs {
    /// Combien sauteront encore de l'avion `numero`.
    pub(super) fn nombre(&self, numero: u32) -> u16 {
        self.0.get(&numero).map_or(0, |x| x.len() as u16)
    }
}

/// Relève les sauteurs (phase Decision, avant les décisions des avions).
pub(super) fn relever(
    catalogue: Res<Catalogue>,
    avions: Query<(&Aeronef, &OrdreVol, &Soute), With<Avion>>,
    a_bord: Query<(&Unite, Option<&Sante>), With<ABord>>,
    mut sauteurs: ResMut<Sauteurs>,
) {
    let saute = |o: &OrdreVol| matches!(o, OrdreVol::Larguer { quoi: Largage::Passagers, .. });
    let mut suivants: BTreeMap<u32, Vec<u32>> =
        avions.iter().filter(|(_, o, _)| saute(o)).map(|(a, _, s)| (a.numero, s.a_pied.clone())).collect();
    if !suivants.is_empty() {
        let apte = |(u, s): &(&Unite, Option<&Sante>)| {
            let militaire = catalogue.unite(u.genre).is_some_and(|t| !t.civil);
            militaire && s.is_none_or(Sante::peut_travailler)
        };
        let aptes: BTreeSet<u32> = a_bord.iter().filter(apte).map(|(u, _)| u.numero).collect();
        for liste in suivants.values_mut() {
            liste.retain(|n| aptes.contains(n));
        }
    }
    if sauteurs.0 != suivants {
        sauteurs.0 = suivants;
    }
}

/// Fait sauter un parachutiste pour chaque point de l'axe que l'avion a passé : il quitte la soute.
pub(super) fn larguer(
    numero: u32,
    (v, derive): (&Vol, [f32; 2]),
    fr: &mut Frappe,
    s: Saut,
    (soute, sauteurs): (&mut Soute, &mut Sauteurs),
    sauts: &mut MessageWriter<Saute>,
) {
    while a_l_aplomb((v, derive), fr, s.intervalle) {
        let Some(liste) = sauteurs.0.get_mut(&numero).filter(|x| !x.is_empty()) else {
            fr.larguees = fr.total;
            break;
        };
        let unite = liste.remove(0);
        soute.a_pied.retain(|&n| n != unite);
        sauts.write(Saute { unite, de: v.pos, hauteur: v.hauteur, cap: v.cap, descente: s.descente });
        fr.larguees += 1;
    }
}

/// L'équipage de l'avion perdu `numero` s'éjecte, une fois, dès qu'il est assez bas.
pub(super) fn ejecter(numero: u32, t: &TypeAeronef, v: &Vol, ejecte: &mut bool, ejections: &mut MessageWriter<Ejecte>) {
    let Some(e) = t.ejection.as_ref().filter(|e| !*ejecte && v.hauteur <= e.hauteur) else { return };
    *ejecte = true;
    ejections.write_batch(e.equipage.iter().enumerate().map(|(rang, &genre)| Ejecte {
        aeronef: numero,
        genre,
        rang: rang as u16,
        de: v.pos,
        hauteur: v.hauteur,
        cap: v.cap,
        descente: e.descente,
    }));
}
