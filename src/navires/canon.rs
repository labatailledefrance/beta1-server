//! Appui-feu naval (D-02, G-05) : un navire tire au canon une mission de feu, comme une pièce d'artillerie.
//!
//! Il s'arrête, met sa mise en batterie, puis tire à la cadence de son arme sur des points au hasard de la zone,
//! jusqu'au compte ou au dernier obus. Ses obus volent, éclatent et s'entendent comme ceux de l'artillerie
//! ([`crate::frappes`]) ; il refait sa dotation avec ses pleins ([`super::soutes`]).

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::soutes::Soutes;
use super::{Nage, Navire, OrdreNavire};
use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, IdNavire, TypeArme};
use crate::etat::Inscrire;
use crate::frappes::Largage;
use crate::unites::Tirs;
use crate::unites::combat::{self, CoupIndirect, TirEffectue, point_vise, porte_jusqu_a};

/// Mission de feu d'un navire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mission {
    /// Centre de la zone.
    pub centre: Pos,
    /// Son rayon (m).
    pub rayon: f32,
    /// Coups qui restent à tirer.
    pub coups: u16,
    /// Tick de l'ordre.
    pub depuis: u64,
}

/// Canon d'un navire : son arme au catalogue ([`beta1_common::catalogue::CanonNaval`]), ses obus dans les soutes.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Canon {
    /// Temps avant d'être prêt à tirer (s).
    pub attente: f32,
    /// Coups tirés depuis le début.
    pub total: u64,
}

crate::etat::format::sauver_struct!(Mission { centre, rayon, coups, depuis });
crate::etat::format::sauver_struct!(Canon { attente, total });

/// Ajoute le canon au plugin des navires.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Navire, Canon>("navires.canon");
    app.add_systems(FixedUpdate, tirer.in_set(Phase::Combat).in_set(Tirs).before(combat::tirer));
}

/// Arme du canon d'un type de navire.
pub fn arme(catalogue: &Catalogue, genre: IdNavire) -> Option<(crate::catalogue::IdArme, &TypeArme)> {
    let id = catalogue.navire(genre)?.canon?.arme;
    Some((id, catalogue.arme(id)?))
}

/// L'ordre d'une mission de feu à un navire de ce type en `de` ; `None` : il n'a pas de canon, ou elle est hors de
/// sa portée.
pub(super) fn mission(catalogue: &Catalogue, genre: IdNavire, de: Pos, m: Mission) -> Option<OrdreNavire> {
    let (_, arme) = arme(catalogue, genre)?;
    porte_jusqu_a(arme, de, m.centre).then_some(OrdreNavire::Feu(m))
}

/// Missions de feu des navires, par numéro.
fn tirer(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    mut navires: Query<(&Navire, &Nage, &mut OrdreNavire, &mut Soutes, &mut Canon)>,
    mut largages: MessageWriter<Largage>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut liste: Vec<_> = navires.iter_mut().filter(|(_, _, o, ..)| matches!(**o, OrdreNavire::Feu(_))).collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    for (n, nage, mut ordre, mut soutes, mut canon) in liste {
        let (OrdreNavire::Feu(m), Some(arme)) = (*ordre, arme(&catalogue, n.genre)) else { continue };
        if m.coups == 0 || soutes.obus == 0 {
            *ordre = OrdreNavire::Tenir;
            continue;
        }
        canon.attente = (canon.attente - DT).max(-DT);
        let pose = arme.1.indirect.map_or(0.0, |i| i.mise_en_batterie);
        let en_batterie = tick.0.saturating_sub(m.depuis) as f32 * DT >= pose;
        if !en_batterie || nage.vitesse > 0.0 || canon.attente > 0.0 {
            continue;
        }
        let vise = point_vise(graine, n.numero, canon.total, m.centre, m.rayon);
        soutes.obus -= 1;
        canon.total += 1;
        let coup = CoupIndirect { tireur: n.numero, de: nage.pos, arme, munition: 0, total: canon.total };
        canon.attente += coup.delai(graine, n.numero, tick.0);
        coup.partir(vise, &mut largages, &mut tirs);
        *ordre = OrdreNavire::Feu(Mission { coups: m.coups - 1, ..m });
    }
}
