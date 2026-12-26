//! Unités au travail (D-02, A-16, A-18) : ce plugin sait qui travaille, où, et s'il en est
//! capable. Il l'annonce aux domaines dont c'est l'ouvrage, qui n'ont ainsi à connaître ni les
//! ordres ni la santé des unités : à chaque tick, les bâtisseurs aptes à leur chantier
//! ([`Batisseur`]), engins du génie compris ; une fois par seconde, les chantiers dont des unités ou des aéronefs au sol
//! occupent l'emprise ([`Degager`], qui en écarte aussi les unités) ; à chaque période de santé, ceux qui ramassent des
//! corps ([`Ramasseur`]).
//!
//! L'annonce part en début de phase Logistique, après le combat et avant le ramassage et les
//! travaux : rien n'écrit entre-temps les ordres, les positions ni la santé qu'elle lit.

use std::collections::BTreeSet;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{PhaseVol, cap_octet};

use super::{Attelages, EtapeCorps, Gabarit, Mobile, Ordre, SansConducteur, Unite};
use crate::aeronefs::{Aeronef, Vol};
use crate::app::Tick;
use crate::catalogue::{Catalogue, IdUnite};
use crate::constructions::{Batisseur, Construction, Degager, ECART_PLACE, Emprise, Engin};
use crate::corps::Ramasseur;
use crate::sante::{AU_TRAVAIL, Sante};
use crate::vehicules::{Avaries, Carburant, a_l_arret};

/// Marge autour de l'emprise d'un chantier où une unité la gêne (m).
pub const MARGE_UNITE: f32 = 0.3;

/// Unités au sol : type, position, ordre, santé (une unité sans santé travaille toujours), réservoir d'un véhicule.
type AuSol<'w, 's> = Query<
    'w,
    's,
    (&'static Unite, &'static Mobile, &'static Ordre, Option<&'static Sante>, Option<&'static Carburant>),
>;

/// Bâtisseurs que vaut une unité du type `genre`, et l'écart de sa place à l'emprise de son chantier (m) : un engin s'en
/// tient à sa demi-longueur de plus qu'une personne, pour que sa caisse n'y soit jamais.
pub fn batisseur(catalogue: &Catalogue, genre: IdUnite) -> (u16, f32) {
    let bras = catalogue.unite(genre).map_or(1, |t| t.bras());
    (bras, ECART_PLACE + Gabarit::de(catalogue, genre).map_or(0.0, |g| g.longueur / 2.0))
}

/// Une unité en `pos`, au cap `cap` (radians), gêne-t-elle l'emprise ? Un fantassin, si son
/// point y est (à [`MARGE_UNITE`] près) ; un véhicule (son `gabarit`), si sa caisse la recouvre.
pub fn gene(emprise: &Emprise, pos: Pos, cap: f32, gabarit: Option<Gabarit>) -> bool {
    match gabarit {
        Some(g) => Emprise::new(pos, cap_octet(cap), g.longueur, g.largeur).recouvre(emprise),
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
    aeronefs: Query<(&Aeronef, &Vol)>,
    constructions: Query<&Construction>,
    (avaries, attelages, sans_conducteur): (Res<Avaries>, Res<Attelages>, Res<SansConducteur>),
    (mut batisseurs, mut occupes, mut ramasseurs): (
        MessageWriter<Batisseur>,
        MessageWriter<Degager>,
        MessageWriter<Ramasseur>,
    ),
) {
    let rendement = catalogue.sante().map_or(0.0, |r| r.rendement_xp);
    // Un engin arrêté, qui a du carburant, quelqu'un aux commandes, et qui roulerait.
    let engin = |u: &Unite, m: &Mobile, c: Option<&Carburant>| {
        let roule = !avaries.immobilise(u.numero)
            && !attelages.est_remorquee(u.numero)
            && !sans_conducteur.0.contains(&u.numero);
        let pret = roule && a_l_arret(m) && c.is_some_and(|c| !c.immobile());
        let longueur = Gabarit::de(&catalogue, u.genre).filter(|_| pret)?.longueur;
        Some(Engin { numero: u.numero, bras: batisseur(&catalogue, u.genre).0, demi: longueur / 2.0 })
    };
    batisseurs.write_batch(unites.iter().filter_map(|(u, m, o, s, c)| match *o {
        Ordre::Batir { chantier: Some(n), .. } if s.is_none_or(|s| s.peut_travailler()) => Some(Batisseur {
            chantier: n,
            genre: u.genre,
            regiment: s.and_then(|s| s.regiment),
            pos: m.pos,
            bonus: s.map_or(0.0, |s| s.experience * rendement),
            engin: if catalogue.est_vehicule(u.genre) { Some(engin(u, m, c)?) } else { None },
        }),
        _ => None,
    }));
    if tick.0.is_multiple_of(crate::constructions::PERIODE) {
        occupes.write_batch(emprises_occupees(&catalogue, &unites, &aeronefs, &constructions));
    }
    if tick.0.is_multiple_of(crate::sante::PERIODE) {
        ramasseurs.write_batch(unites.iter().filter_map(|(u, m, o, s, _)| ramasseur(u, m, o, s?)));
    }
}

/// Emprise d'un aéronef au sol : posé, au roulage ou sur la piste ; `None` en vol.
fn emprise_au_sol(catalogue: &Catalogue, a: &Aeronef, v: &Vol) -> Option<Emprise> {
    let au_sol = matches!(v.phase, PhaseVol::Pose | PhaseVol::Taxi | PhaseVol::Roulage);
    let t = catalogue.aeronef(a.genre).filter(|_| au_sol)?;
    Some(Emprise::new(v.pos, cap_octet(v.cap), t.longueur, t.envergure))
}

/// Chantiers à bâtir, et ponts du génie à démonter, dont des unités ou des aéronefs au sol occupent l'emprise, par numéro
/// croissant ; pas ceux qui s'élèvent par-dessus eux (`TypeConstruction::par_dessus`).
fn emprises_occupees(
    catalogue: &Catalogue,
    unites: &AuSol,
    aeronefs: &Query<(&Aeronef, &Vol)>,
    constructions: &Query<&Construction>,
) -> Vec<Degager> {
    let a_vider = |c: &&Construction| catalogue.construction(c.genre).is_some_and(|t| c.a_vider(t));
    let mut chantiers: Vec<&Construction> = constructions.iter().filter(a_vider).collect();
    chantiers.sort_unstable_by_key(|c| c.numero);
    // Un plan ouvre des milliers de chantiers : les seules unités de leurs tiles et des voisines.
    let autour = |t: TileId| (-1..=1).flat_map(move |x| (-1..=1).map(move |y| TileId { ix: t.ix + x, iy: t.iy + y }));
    let tiles: BTreeSet<TileId> = chantiers.iter().flat_map(|c| autour(c.pos.tile)).collect();
    let au_sol: Vec<Emprise> = aeronefs
        .iter()
        .filter(|(_, v)| tiles.contains(&v.pos.tile))
        .filter_map(|(a, v)| emprise_au_sol(catalogue, a, v))
        .collect();
    let positions: Vec<(Pos, f32, Option<Gabarit>)> = unites
        .iter()
        .filter(|(_, m, ..)| tiles.contains(&m.pos.tile))
        .map(|(u, m, ..)| (m.pos, m.cap, Gabarit::de(catalogue, u.genre)))
        .collect();
    chantiers
        .into_iter()
        .filter_map(|c| {
            let t = catalogue.construction(c.genre)?;
            let emprise = Emprise::de(t, c.pos, c.cap);
            let dedans = !t.par_dessus()
                && (positions.iter().any(|&(p, cap, g)| gene(&emprise, p, cap, g))
                    || au_sol.iter().any(|a| a.recouvre(&emprise)));
            dedans.then_some(Degager { chantier: c.numero, emprise })
        })
        .collect()
}

/// L'unité ramasse des corps là où elle est : elle décontamine une zone (A-16), ou cherche un
/// corps pour un site de traitement ; apte, et arrivée.
fn ramasseur(u: &Unite, m: &Mobile, o: &Ordre, s: &Sante) -> Option<Ramasseur> {
    if !s.peut_travailler() {
        return None;
    }
    let (zone, but) = match *o {
        Ordre::Decontaminer { zone, but: Some(b) } => (Some(zone), b),
        Ordre::TraiterCorps { etape: EtapeCorps::Cherche, but: Some(b), .. } => (None, b),
        _ => return None,
    };
    (m.pos.distance(but) < AU_TRAVAIL).then_some(Ramasseur { unite: u.numero, zone, but })
}
