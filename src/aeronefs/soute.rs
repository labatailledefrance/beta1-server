//! Soute d'un aéronef posé : qui y monte et qui en descend, à pied ou en véhicule (SYSTEMES, véhicules).
//!
//! À pied, on monte au plus près de l'appareil, dans la limite des places ; un bombardier d'eau n'en a que soute vide
//! ([`Emport::transporte`]). Un avion de transport qui a une soute à
//! **véhicules** (`soute` au catalogue) les prend par la rampe, l'un derrière l'autre, avec ceux qu'ils portent, tant que
//! leur masse et leur gabarit y tiennent ; le plancher qu'ils prennent, les passagers à pied ne l'ont plus. Il porte des
//! véhicules ou du fret, pas les deux. Un hélicoptère qui a une **élingue** en accroche un seul sous lui, et l'un des
//! passagers à pied à la fois au **treuil** ([`super::treuil`]).
//!
//! L'ordre Débarquer fait descendre tout le monde : à pied sur son flanc gauche, les véhicules derrière la rampe.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{IdUnite, Motorisation};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, PhaseVol};

use super::fret::MissionFret;
use super::heliportage::Heliportage;
use super::navette::NavetteLargage;
use super::pont::SurPont;
use super::treuil::{self, Treuillage};
use super::{Aeronef, Debarque, DemandeEmbarquement, Embarque, Emport, OrdreVol, PORTEE_EMBARQUEMENT, Vol};
use crate::app::Tick;
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::logistique::{Cargaison, VIDE};
use crate::navires::{Navire, Transborde};
use crate::quais::MiseATerre;
use crate::rampe::Rampe;
use crate::tiles::greve::Greve;
use crate::tiles::terrain::places_a_pied;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::depannage::Attelages;
use crate::unites::{ABord, Mobile, OrdreJoueur, Unite};

/// Écart des places de débarquement au centre de l'aéronef, sur son flanc gauche (m).
const FLANC: f32 = 14.0;

/// Ceux qui sont à bord, dans l'ordre d'embarquement.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Soute {
    /// À pied.
    pub a_pied: Vec<u32>,
    /// Véhicules en soute, avec leur type ; leurs passagers restent les leurs.
    pub vehicules: Vec<(u32, IdUnite)>,
}

impl Soute {
    /// Tous, à pied d'abord.
    pub fn tous(&self) -> impl Iterator<Item = u32> + '_ {
        self.a_pied.iter().copied().chain(self.vehicules.iter().map(|v| v.0))
    }

    /// Combien ils sont.
    pub fn nombre(&self) -> usize {
        self.a_pied.len() + self.vehicules.len()
    }

    /// Une unité de plus, du type `genre`, y tient-elle ?
    fn accueille(&self, catalogue: &Catalogue, t: &TypeAeronef, genre: IdUnite) -> bool {
        let motorisation = |g: IdUnite| catalogue.unite(g).and_then(|t| t.vehicule.as_ref());
        let dedans = || self.vehicules.iter().filter_map(|&(_, g)| motorisation(g));
        let prise: f32 = dedans().map(|v| v.longueur).fold(0.0, |a, b| a + b);
        // Les places à pied qui restent quand des véhicules prennent `prise` m du plancher.
        let places = |prise: f32| match t.soute {
            Some(s) => (f32::from(t.places) * (1.0 - prise / s.longueur).max(0.0)) as usize,
            None => usize::from(t.places),
        };
        let entre = |v: &Motorisation| {
            t.soute.is_some_and(|s| s.accueille(dedans(), v)) && self.a_pied.len() <= places(prise + v.longueur)
        };
        // À l'élingue : un seul, qui ne prend pas de place à bord.
        let suspendu = |v: &Motorisation| t.elingue.is_some_and(|e| self.vehicules.is_empty() && v.masse <= e.masse);
        motorisation(genre).map_or(self.a_pied.len() < places(prise), |v| entre(v) || suspendu(v))
    }
}

/// Où descendent ses passagers à pied : à son flanc gauche.
fn flanc(v: &Vol) -> Pos {
    v.pos.offset([-v.cap.sin() * FLANC, v.cap.cos() * FLANC])
}

/// Fait monter à bord les unités qui le demandent, par aéronef puis par unité croissants. Un véhicule attelé attend
/// d'être dételé ; aucun ne monte dans un avion chargé de fret, ou qui va en charger, ni sous un hélicoptère qui vide un
/// navire.
#[allow(clippy::type_complexity)]
pub(super) fn embarquer(
    (tick, catalogue, attelages): (Res<Tick>, Res<Catalogue>, Res<Attelages>),
    mut lues: MessageReader<DemandeEmbarquement>,
    au_sol: Query<&Unite, With<Mobile>>,
    mut aeronefs: Query<(
        &Aeronef,
        &Vol,
        &mut Soute,
        Option<&Cargaison>,
        &MissionFret,
        &NavetteLargage,
        (&mut Treuillage, &Heliportage, &Emport),
    )>,
    mut embarques: MessageWriter<Embarque>,
) {
    let mut demandes: Vec<DemandeEmbarquement> = lues.read().copied().collect();
    if demandes.is_empty() {
        return;
    }
    demandes.sort_unstable_by_key(|d| (d.vehicule, d.unite));
    demandes.dedup_by_key(|d| (d.vehicule, d.unite));
    let demandeuses: BTreeSet<u32> = demandes.iter().map(|d| d.unite).collect();
    let genres: BTreeMap<u32, IdUnite> =
        au_sol.iter().filter(|u| demandeuses.contains(&u.numero)).map(|u| (u.numero, u.genre)).collect();
    let attele = |n: u32| attelages.0.iter().any(|(&tracteur, r)| tracteur == n || r.numero == n);
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (a, ..))| (a.numero, k)).collect();
    for d in demandes {
        let (Some(&k), Some(&genre)) = (index.get(&d.vehicule), genres.get(&d.unite)) else { continue };
        let (a, vol, soute, cargaison, mission, navette, (travail, heliportage, emport)) = &mut liste[k];
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let vehicule = catalogue.est_vehicule(genre);
        // Un véhicule, de sa place dans la file derrière la rampe.
        let portee = if vehicule { Rampe::portee(t.longueur) } else { 0.0 } + PORTEE_EMBARQUEMENT;
        let occupe = || {
            mission.0.is_some()
                || navette.0.is_some()
                || heliportage.0.is_some()
                || cargaison.is_some_and(|c| c.stock.lots.iter().any(|(_, q)| *q > VIDE))
        };
        let pose = vol.phase == PhaseVol::Pose;
        if vol.pos.distance(d.pos) > portee
            || soute.tous().any(|n| n == d.unite)
            || !soute.accueille(&catalogue, t, genre)
            || !emport.transporte(t)
            || vehicule && (!pose || occupe() || attele(d.unite))
        {
            continue;
        }
        // Au treuil, un par un, chacun son tour.
        if !pose && !treuil::monter(t, vol, travail, tick.0) {
            continue;
        }
        if vehicule {
            soute.vehicules.push((d.unite, genre));
        } else {
            soute.a_pied.push(d.unite);
        }
        embarques.write(Embarque { unite: d.unite, vehicule: d.vehicule });
    }
}

/// Où descendent ceux d'un aéronef posé : à pied sur son flanc gauche, les véhicules derrière la rampe.
struct Sortie<'w, 's, 'a> {
    actives: &'a TilesActives,
    tiles: &'a Query<'w, 's, &'static TileActive>,
    /// Ce qui est déjà au sol : (position, véhicule).
    pris: Vec<(Pos, bool)>,
}

impl Sortie<'_, '_, '_> {
    /// Fait descendre ceux de la soute que garde `qui`, là où il y a de la place : les autres restent à bord.
    fn descendre(&mut self, soute: &mut Soute, vol: &Vol, t: &TypeAeronef, qui: impl Fn(u32) -> bool) -> Vec<Debarque> {
        let mut sorties = Vec::new();
        let partants: Vec<u32> = soute.a_pied.iter().copied().filter(|&n| qui(n)).collect();
        let flanc = flanc(vol);
        if !partants.is_empty()
            && let Some(terrain) = self.actives.0.get(&flanc.tile).and_then(|&e| self.tiles.get(e).ok())
        {
            let places = places_a_pied(&terrain.terrain, flanc, partants.len());
            sorties.extend(partants.iter().zip(places).map(|(&unite, pos)| Debarque { unite, pos }));
        }
        let engins: Vec<(u32, bool)> = soute.vehicules.iter().filter(|v| qui(v.0)).map(|v| (v.0, true)).collect();
        if !engins.is_empty() {
            let greve = Greve { actives: self.actives, tiles: self.tiles };
            let rampe = Rampe::de(vol.pos, vol.cap, t.longueur);
            let places = greve.places(rampe.pied, vol.cap + std::f32::consts::PI, &engins, &self.pris);
            self.pris.extend(places.iter().map(|&(_, p)| (p, true)));
            sorties.extend(places.into_iter().map(|(unite, pos)| Debarque { unite, pos }));
        }
        let sorti = |n: u32| sorties.iter().any(|d| d.unite == n);
        soute.a_pied.retain(|&n| !sorti(n));
        soute.vehicules.retain(|v| !sorti(v.0));
        sorties
    }
}

/// Fait descendre ceux des aéronefs posés à qui on l'a ordonné.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn debarquer(
    actives: Res<TilesActives>,
    tiles: Query<&'static TileActive>,
    catalogue: Res<Catalogue>,
    navires: Query<&Navire>,
    (a_bord, au_sol): (Query<&ABord>, Query<(&Unite, &Mobile)>),
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Soute, &mut OrdreVol, &SurPont, &Heliportage)>,
    (mut debarques, mut transbordes, mut a_terre): (
        MessageWriter<Debarque>,
        MessageWriter<Transborde>,
        MessageWriter<MiseATerre>,
    ),
) {
    let mut liste: Vec<_> = aeronefs
        .iter_mut()
        .filter(|(_, v, _, o, ..)| **o == OrdreVol::Debarquer && v.phase == PhaseVol::Pose)
        .collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    let pris = au_sol.iter().map(|(u, m)| (m.pos, catalogue.est_vehicule(u.genre))).collect();
    let mut sortie = Sortie { actives: &actives, tiles: &tiles, pris };
    // Places déjà données à ce tick sur chaque navire.
    let mut montes: BTreeMap<u32, usize> = BTreeMap::new();
    for (a, vol, soute, ordre, sur_pont, heliportage) in &mut liste {
        // Sur un pont : ils passent à bord du navire, dans la limite de ses places.
        if let Some(p) = sur_pont.0 {
            let deja = montes.entry(p.navire).or_default();
            let places = navires
                .iter()
                .find(|n| n.numero == p.navire)
                .and_then(|n| catalogue.navire(n.genre))
                .map_or(0, |t| usize::from(t.passagers));
            let libres = places.saturating_sub(a_bord.iter().filter(|b| b.vehicule == p.navire).count() + *deja);
            let n = soute.a_pied.len().min(libres);
            let passes: Vec<u32> = soute.a_pied.drain(..n).collect();
            *deja += passes.len();
            info!(numero = a.numero, "aéronef : {} passagers à bord du navire {}", passes.len(), p.navire);
            transbordes.write_batch(passes.into_iter().map(|unite| Transborde { unite, navire: p.navire }));
            **ordre = OrdreVol::Tenir;
            continue;
        }
        if soute.nombre() > 0 {
            // Au sol, il garde ses tiles actives : pas encore lues, il attend.
            if !actives.0.contains_key(&flanc(vol).tile) {
                continue;
            }
            let Some(t) = catalogue.aeronef(a.genre) else { continue };
            let sorties = sortie.descendre(soute, vol, t, |_| true);
            info!(numero = a.numero, "aéronef : {} débarqués, {} restent à bord", sorties.len(), soute.nombre());
            if heliportage.0.is_some() {
                a_terre.write_batch(sorties.iter().map(|d| MiseATerre { unite: d.unite }));
            }
            debarques.write_batch(sorties);
        }
        **ordre = OrdreVol::Tenir;
    }
}

/// `Debarquer` donné à des passagers d'un aéronef posé à terre (pas sur un pont) : chacun
/// descend seul ; en vol, l'ordre est ignoré.
pub(super) fn debarquer_un(
    (actives, catalogue): (Res<TilesActives>, Res<Catalogue>),
    tiles: Query<&'static TileActive>,
    mut lus: MessageReader<OrdreJoueur>,
    au_sol: Query<(&Unite, &Mobile)>,
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Soute, &SurPont)>,
    mut debarques: MessageWriter<Debarque>,
) {
    let seuls: BTreeSet<u32> =
        lus.read().filter(|o| o.consigne == Consigne::Debarquer).flat_map(|o| o.unites.iter().copied()).collect();
    if seuls.is_empty() {
        return;
    }
    let mut liste: Vec<_> = aeronefs
        .iter_mut()
        .filter(|(_, v, s, p)| v.phase == PhaseVol::Pose && p.0.is_none() && s.tous().any(|n| seuls.contains(&n)))
        .collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    let pris = au_sol.iter().map(|(u, m)| (m.pos, catalogue.est_vehicule(u.genre))).collect();
    let mut sortie = Sortie { actives: &actives, tiles: &tiles, pris };
    for (a, vol, soute, _) in &mut liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let sorties = sortie.descendre(soute, vol, t, |n| seuls.contains(&n));
        info!(numero = a.numero, "aéronef : {} débarqués seuls", sorties.len());
        debarques.write_batch(sorties);
    }
}

crate::etat::format::sauver_struct!(Soute { a_pied, vehicules });
