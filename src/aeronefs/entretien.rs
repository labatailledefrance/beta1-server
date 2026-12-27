//! Entretien des aéronefs (LOCATIONS, bases aériennes ; UNITS.md, aérien) : un aéronef a devant lui un **potentiel**, le
//! temps de vol qui lui reste avant que ses mécaniciens le reprennent en main.
//!
//! - En vol, le potentiel baisse ([`user`]).
//! - Posé dans une base tenue qui entretient les aéronefs, ou sur un pont, il remonte sans ordre ([`demander_pieces`],
//!   [`entretenir`]) : pièces et liquides viennent du dépôt où l'aéronef fait son plein, au prorata de ce qui se fait. Rien
//!   ne le retient au sol : reparti plus tôt, il emporte ce qui a été refait. Des mécaniciens à côté hâtent le travail
//!   ([`crate::mecaniciens`]).
//! - À bout de potentiel, ou [avarié](super::avaries), il finit son vol ; une fois posé, il ne garde que l'ordre de
//!   rejoindre une base ou un pont ([`retenir`]), et une alerte le dit. Endommagé, on le répare d'abord.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::Entretien;
use beta1_common::geo::Pos;
use beta1_common::protocol::{GenreAlerte, PhaseVol};

use super::avaries::Cellule;
use super::heliportage::Heliportage;
use super::navette::NavetteLargage;
use super::pont::SurPont;
use super::{Aeronef, MissionFret, OrdreVol, PERIODE, Vol};
use crate::app::{DT, Tick};
use crate::catalogue::Catalogue;
use crate::lieux::Tenue;
use crate::logistique::travail::Pieces;
use crate::logistique::{Demande, Demandeur, Livraison, livrees};
use crate::mecaniciens::Mecaniciens;

/// Ce qu'un aéronef a volé depuis son entretien, et les pièces de celui qui est en cours.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Potentiel {
    /// Temps de vol depuis le dernier entretien (s).
    pub vole: f32,
    /// Pièces reçues et pas encore montées ; vide : on ne l'entretient pas.
    pub pieces: Pieces,
}

impl Potentiel {
    /// Il a volé tout son intervalle.
    pub fn a_bout(&self, e: &Entretien) -> bool {
        self.vole >= e.intervalle
    }

    /// Part (0 à 1) de son potentiel, tant qu'on l'entretient.
    pub fn en_entretien(&self, e: &Entretien) -> Option<f32> {
        (!self.pieces.0.is_empty()).then(|| 1.0 - self.vole / e.intervalle)
    }

    /// Ce qui lui en reste, en 1/255 : 0 à bout seulement ; toujours entier pour un aéronef qui se passe d'entretien.
    pub fn octet(&self, e: Option<&Entretien>) -> u8 {
        e.map_or(u8::MAX, |e| {
            let reste = ((1.0 - self.vole / e.intervalle) * f32::from(u8::MAX)).round().clamp(0.0, 255.0) as u8;
            if self.a_bout(e) { 0 } else { reste.max(1) }
        })
    }
}

/// L'entretien d'un aéronef, s'il en demande.
fn entretien_de<'a>(catalogue: &'a Catalogue, a: &Aeronef) -> Option<&'a Entretien> {
    catalogue.aeronef(a.genre)?.entretien.as_ref()
}

/// On entretient les aéronefs en `p` : une base tenue.
pub(super) fn base(catalogue: &Catalogue, tenue: &Tenue, p: Pos) -> bool {
    let sert = |k: u32| tenue.lieux.genre(catalogue, k).is_some_and(|t| t.entretien) && tenue.tenu(k);
    tenue.lieux.autour(p).any(|(k, _)| sert(k))
}

/// Une fois par seconde, le temps de vol s'ajoute (phase Mouvement).
pub(super) fn user(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Potentiel)>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    for (a, v, mut p) in &mut aeronefs {
        let Some(e) = entretien_de(&catalogue, a).filter(|e| v.en_l_air() && !p.a_bout(e)) else { continue };
        p.vole = (p.vole + PERIODE as f32 * DT).min(e.intervalle);
    }
}

/// Ce qu'un aéronef a d'ordre, et ce qui lui en redonne un.
type Missions =
    (&'static mut OrdreVol, &'static mut MissionFret, &'static mut NavetteLargage, &'static mut Heliportage);

/// À bout de potentiel ou avarié, un aéronef posé ne garde que l'ordre de rejoindre une base ou un pont (phase Decision).
pub(super) fn retenir(
    (catalogue, tenue): (Res<Catalogue>, Tenue),
    mut aeronefs: Query<(&Aeronef, &Vol, (&Potentiel, &Cellule), Missions)>,
) {
    for (a, v, (p, cellule), (mut ordre, mut mission, mut navette, mut heliportage)) in &mut aeronefs {
        let a_bout = entretien_de(&catalogue, a).is_some_and(|e| p.a_bout(e));
        if v.phase != PhaseVol::Pose || !a_bout && !cellule.0.avarie() {
            continue;
        }
        let permis = match *ordre {
            OrdreVol::Tenir | OrdreVol::Debarquer => true,
            // Détruit, il ne lui reste qu'à se vider.
            _ if cellule.0.perdu() => false,
            OrdreVol::Apponter { .. } => true,
            OrdreVol::Poser { but } => base(&catalogue, &tenue, but),
            _ => false,
        };
        if !permis {
            info!(numero = a.numero, "aéronef : avarié ou à entretenir, il reste au sol");
            *ordre = OrdreVol::Tenir;
        }
        mission.set_if_neq(MissionFret(None));
        navette.set_if_neq(NavetteLargage(None));
        heliportage.set_if_neq(Heliportage(None));
    }
}

/// Part de l'entretien entier qui se fait en une seconde à la vitesse `allure`, au plus ce qu'il y a à refaire.
fn part(e: &Entretien, p: &Potentiel, allure: f32) -> f32 {
    (PERIODE as f32 * DT * allure / e.travail.duree).min(p.vole / e.intervalle)
}

/// Une fois par seconde, ce qu'il faut de pièces à ceux qu'on entretient (phase Logistique).
pub(super) fn demander_pieces(
    (tick, catalogue, tenue, mecaniciens): (Res<Tick>, Res<Catalogue>, Tenue, Res<Mecaniciens>),
    mut aeronefs: Query<(&Aeronef, &Vol, (&SurPont, &Cellule), &mut Potentiel)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, (pont, cellule), mut p) in liste {
        let Some(e) = entretien_de(&catalogue, a) else { continue };
        let a_faire = v.phase == PhaseVol::Pose && p.vole > 0.0 && !cellule.0.en_reparation();
        if !(a_faire && (pont.0.is_some() || base(&catalogue, &tenue, v.pos))) {
            // Reparti, la base perdue, ou en réparation d'abord : ce qui n'était pas monté reste là.
            if !p.pieces.0.is_empty() {
                p.pieces = Pieces::default();
            }
            continue;
        }
        if p.pieces.0.is_empty() {
            p.pieces = Pieces::neuves(&e.travail);
        }
        let part = part(e, &p, mecaniciens.allures.de(a.numero));
        for (ressource, quantite) in p.pieces.manque(&catalogue, &e.travail, part) {
            let demandeur = Demandeur::Unite(a.numero);
            demandes.write(Demande { demandeur, pos: v.pos, ressource, secours: None, quantite, portee: 0.0 });
        }
    }
}

/// Monte les pièces livrées : le potentiel remonte de ce qu'elles permettent (phase Logistique, après le service).
pub(super) fn entretenir(
    (tick, catalogue, mecaniciens): (Res<Tick>, Res<Catalogue>, Res<Mecaniciens>),
    mut livraisons: MessageReader<Livraison>,
    mut aeronefs: Query<(&Aeronef, &mut Potentiel)>,
) {
    let recues = livrees(livraisons.read());
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    for (a, mut p) in aeronefs.iter_mut().filter(|(_, p)| !p.pieces.0.is_empty()) {
        let Some(e) = entretien_de(&catalogue, a) else { continue };
        let part = part(e, &p, mecaniciens.allures.de(a.numero));
        p.pieces.recevoir(&e.travail, |x| recues.get(&(a.numero, x)).copied().unwrap_or(0.0));
        let faite = p.pieces.monter(&e.travail, part);
        if faite > 0.0 {
            p.vole = (p.vole - faite * e.intervalle).max(0.0);
        }
        // À une seconde de la fin, c'est fini.
        if p.vole < PERIODE as f32 * DT {
            *p = Potentiel::default();
            info!(numero = a.numero, "aéronef : entretenu");
        }
    }
}

/// Les aéronefs à bout de potentiel, pour les alertes.
#[derive(SystemParam)]
pub struct Dus<'w, 's> {
    catalogue: Res<'w, Catalogue>,
    aeronefs: Query<'w, 's, (&'static Aeronef, &'static Vol, &'static Potentiel)>,
}

impl Dus<'_, '_> {
    /// Une alerte pour chacun : son numéro, où il est.
    pub fn alertes(&self) -> Vec<(u32, GenreAlerte, Pos)> {
        let du = |a: &Aeronef, p: &Potentiel| entretien_de(&self.catalogue, a).is_some_and(|e| p.a_bout(e));
        let dus = self.aeronefs.iter().filter(|(a, _, p)| du(a, p));
        dus.map(|(a, v, _)| (a.numero, GenreAlerte::EntretienDu, v.pos)).collect()
    }
}

crate::etat::format::sauver_struct!(Potentiel { vole, pieces });

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::catalogue::Reparation;

    #[test]
    fn la_jauge_ne_tombe_a_zero_qu_a_bout() {
        let e = Entretien { intervalle: 36_000.0, travail: Reparation { cout: vec![], duree: 7200.0 } };
        let p = |vole| Potentiel { vole, ..default() };
        assert_eq!(p(0.0).octet(Some(&e)), 255);
        assert_eq!(p(18_000.0).octet(Some(&e)), 128);
        assert_eq!(p(35_999.0).octet(Some(&e)), 1);
        assert_eq!(p(36_000.0).octet(Some(&e)), 0);
        assert_eq!(p(36_000.0).octet(None), 255);
        // Une seconde de mécaniciens, ou ce qui reste à refaire s'il y en a moins.
        assert_eq!(part(&e, &p(18_000.0), 1.0), 1.0 / 7200.0);
        assert_eq!(part(&e, &p(18_000.0), 2.0), 1.0 / 3600.0);
        assert!(part(&e, &p(1.0), 2.0) < 1.0 / 7200.0);
    }
}
