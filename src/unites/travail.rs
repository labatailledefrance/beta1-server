//! Unités au travail (D-02, A-16, A-18) : ce plugin sait qui travaille, où, et s'il en est
//! capable. Il l'annonce aux domaines dont c'est l'ouvrage, qui n'ont ainsi à connaître ni les
//! ordres ni la santé des unités : à chaque tick, les bâtisseurs aptes à leur chantier
//! ([`Batisseur`]) ; une fois par seconde, les chantiers dont des unités occupent l'emprise
//! ([`Degager`], qui les en écarte aussi) ; à chaque période de santé, ceux qui ramassent des
//! corps ([`Ramasseur`]).
//!
//! L'annonce part en début de phase Logistique, après le combat et avant le ramassage et les
//! travaux : rien n'écrit entre-temps les ordres, les positions ni la santé qu'elle lit.

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::{EtapeIncineration, Gabarit, Mobile, Ordre, Unite};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::constructions::{Batisseur, Construction, Degager, Emprise, Ouvrage, par_dessus};
use crate::corps::Ramasseur;
use crate::sante::{AU_TRAVAIL, Sante};

/// Marge autour de l'emprise d'un chantier où une unité la gêne (m).
pub const MARGE_UNITE: f32 = 0.3;

/// Unités au sol : type, position, ordre, santé (une unité sans santé travaille toujours).
type AuSol<'w, 's> = Query<'w, 's, (&'static Unite, &'static Mobile, &'static Ordre, Option<&'static Sante>)>;

/// Une unité en `pos`, au cap `cap` (radians), gêne-t-elle l'emprise ? Un fantassin, si son
/// point y est (à [`MARGE_UNITE`] près) ; un véhicule (son `gabarit`), si sa caisse la recouvre.
pub fn gene(emprise: &Emprise, pos: Pos, cap: f32, gabarit: Option<Gabarit>) -> bool {
    match gabarit {
        Some(g) => Emprise::new(pos, beta1_common::protocol::cap_octet(cap), g.longueur, g.largeur).recouvre(emprise),
        None => emprise.contient(pos, MARGE_UNITE),
    }
}

/// Annonce qui travaille : les bâtisseurs à chaque tick, les emprises occupées une fois par
/// seconde, les ramasseurs de corps à chaque période de santé. Un inapte ou un homme en
/// débandade ne travaille pas ; l'expérience donne du rendement (A-18).
pub fn signaler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: AuSol,
    constructions: Query<&Construction>,
    (mut batisseurs, mut occupes, mut ramasseurs): (
        MessageWriter<Batisseur>,
        MessageWriter<Degager>,
        MessageWriter<Ramasseur>,
    ),
) {
    let rendement = catalogue.sante().map_or(0.0, |r| r.rendement_xp);
    batisseurs.write_batch(unites.iter().filter_map(|(u, m, o, s)| match *o {
        Ordre::Batir { chantier: Some(n), .. } if s.is_none_or(|s| s.peut_travailler()) => Some(Batisseur {
            chantier: n,
            genre: u.genre,
            pos: m.pos,
            bonus: s.map_or(0.0, |s| s.experience * rendement),
        }),
        _ => None,
    }));
    if tick.0.is_multiple_of(crate::constructions::PERIODE) {
        occupes.write_batch(emprises_occupees(&catalogue, &unites, &constructions));
    }
    if tick.0.is_multiple_of(crate::sante::PERIODE) {
        ramasseurs.write_batch(unites.iter().filter_map(|(u, m, o, s)| ramasseur(u, m, o, s?)));
    }
}

/// Chantiers à bâtir dont des unités occupent l'emprise, par numéro croissant ; pas ceux qui
/// s'élèvent par-dessus elles ([`par_dessus`]).
fn emprises_occupees(catalogue: &Catalogue, unites: &AuSol, constructions: &Query<&Construction>) -> Vec<Degager> {
    let positions: Vec<(Pos, f32, Option<Gabarit>)> =
        unites.iter().map(|(u, m, ..)| (m.pos, m.cap, Gabarit::de(catalogue, u.genre))).collect();
    let mut chantiers: Vec<&Construction> =
        constructions.iter().filter(|c| c.ouvrage() == Some(Ouvrage::Batir)).collect();
    chantiers.sort_unstable_by_key(|c| c.numero);
    chantiers
        .into_iter()
        .filter_map(|c| {
            let t = catalogue.construction(c.genre)?;
            let emprise = Emprise::de(t, c.pos, c.cap);
            let dedans = !par_dessus(t) && positions.iter().any(|&(p, cap, g)| gene(&emprise, p, cap, g));
            dedans.then_some(Degager { chantier: c.numero, emprise })
        })
        .collect()
}

/// L'unité ramasse des corps là où elle est : elle décontamine une zone (A-16), ou cherche un
/// corps pour un incinérateur ; apte, et arrivée.
fn ramasseur(u: &Unite, m: &Mobile, o: &Ordre, s: &Sante) -> Option<Ramasseur> {
    if !s.peut_travailler() {
        return None;
    }
    let (zone, but) = match *o {
        Ordre::Decontaminer { zone, but: Some(b) } => (Some(zone), b),
        Ordre::Incinerer { etape: EtapeIncineration::Cherche, but: Some(b), .. } => (None, b),
        _ => return None,
    };
    (m.pos.distance(but) < AU_TRAVAIL).then_some(Ramasseur { unite: u.numero, zone, but })
}
