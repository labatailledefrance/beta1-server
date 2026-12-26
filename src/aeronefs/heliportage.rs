//! Héliportage (G-06, ordre permanent `Transborder` donné à un hélicoptère) : il vide un porte-hélicoptères de ses
//! formations à pied, par rotations, comme une navette de débarquement mais par les airs.
//!
//! Quatre étapes, celles des navettes ([`crate::navettes`]) :
//!
//! 1. **vers le navire** : il se pose sur son pont ([`super::pont`]) ; ceux qu'il ramène passent à bord ;
//! 2. **chargement** : le temps d'un embarquement et le plein assez haut pour repartir, il prend des **formations
//!    entières**, dans l'ordre de l'organigramme ([`choisir`]). Celles qui ont un véhicule à bord du navire restent
//!    avec lui : elles débarquent par la mer. Les blessés gardent leur lit ;
//! 3. **vers la zone** : il va se poser au point demandé ; sans place où se poser, il s'y tient au treuil ;
//! 4. **déchargement** : tous descendent, prennent la consigne de leur formation, et il repart.
//!
//! Déjà chargé, il commence par la zone. Plus personne à prendre : il reste sur le pont, l'ordre est fini. Tombé à sa
//! réserve en attendant un spot, il va faire le plein ailleurs ([`super::repli`]), puis reprend.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{EtapeFret, EtapeNavette, PhaseVol};

use super::navette::PLEIN_MIN;
use super::pont::SurPont;
use super::treuil::Treuillage;
use super::{Aeronef, OrdreVol, PERIODE, Reservoir, Soute, Vol};
use crate::app::{Tick, ticks_de};
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::commandement::Organigramme;
use crate::navires::{Nage, Navire, Transborde};
use crate::passagers::{Passager, Places, choisir, passagers};
use crate::sante::Sante;
use crate::unites::{ABord, Unite};

/// Héliportage en cours d'un hélicoptère ; rien la plupart du temps.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Heliportage(pub Option<Rotation>);

/// Où en est un héliportage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation {
    /// Navire à vider.
    pub navire: u32,
    /// Où déposer.
    pub zone: Pos,
    /// Étape ; la « plage » est la zone.
    pub etape: EtapeNavette,
    /// Tick où il s'est posé sur le pont.
    pub depuis: u64,
}

impl Rotation {
    /// Étape, telle que le client la voit.
    pub fn vue(&self) -> EtapeFret {
        match self.etape {
            EtapeNavette::VersNavire => EtapeFret::VersDepot,
            EtapeNavette::AuNavire => EtapeFret::Chargement,
            EtapeNavette::VersPlage => EtapeFret::VersDestination,
            EtapeNavette::ATerre => EtapeFret::Dechargement,
        }
    }
}

crate::etat::format::sauver_newtype!(Heliportage);
crate::etat::format::sauver_struct!(Rotation { navire, zone, etape, depuis });

/// Le départ d'un héliportage : à la zone s'il a déjà du monde à bord, sinon au navire. `None` : il n'en fait pas.
pub(super) fn depart(t: &TypeAeronef, soute: &Soute, navire: u32, zone: Pos) -> Option<(Rotation, OrdreVol)> {
    t.heliportage?;
    let (etape, ordre) = if soute.a_pied.is_empty() {
        (EtapeNavette::VersNavire, OrdreVol::Tenir)
    } else {
        (EtapeNavette::VersPlage, OrdreVol::Poser { but: zone })
    };
    Some((Rotation { navire, zone, etape, depuis: 0 }, ordre))
}

/// Fait avancer les héliportages (phase Decision, avant les décisions de vol), sauf le chargement ([`charger`]).
#[allow(clippy::type_complexity)]
pub(super) fn enchainer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    a_flot: Query<&Navire, With<Nage>>,
    mut helicopteres: Query<(
        (&Aeronef, &Vol, &Soute, &SurPont, &Reservoir),
        &mut OrdreVol,
        &mut Treuillage,
        &mut Heliportage,
    )>,
) {
    let seconde = tick.0.is_multiple_of(PERIODE);
    for ((a, vol, soute, sur_pont, reservoir), mut ordre, mut travail, mut heliportage) in &mut helicopteres {
        let Some(mut r) = heliportage.0 else { continue };
        let garde = r;
        let pose = vol.phase == PhaseVol::Pose;
        let sur_le_pont = pose && sur_pont.0.is_some_and(|p| p.navire == r.navire);
        let a_terre = pose && sur_pont.0.is_none();
        let charge = !soute.a_pied.is_empty();
        let mut fin = None;
        match (r.etape, *ordre) {
            (EtapeNavette::VersNavire, OrdreVol::Tenir) if sur_le_pont => {
                (r.etape, r.depuis) = (EtapeNavette::AuNavire, tick.0);
                if charge {
                    *ordre = OrdreVol::Debarquer;
                }
            }
            (EtapeNavette::VersNavire, OrdreVol::Tenir) if a_flot.iter().all(|n| n.numero != r.navire) => {
                fin = Some("plus de pont où se poser");
            }
            // Posé ailleurs, il attend d'avoir de quoi repartir.
            (EtapeNavette::VersNavire, OrdreVol::Tenir) => {
                if !pose || de_quoi_repartir(&catalogue, a, reservoir) {
                    *ordre = OrdreVol::Apponter { navire: r.navire };
                }
            }
            (EtapeNavette::AuNavire, _) if !sur_le_pont => r.etape = EtapeNavette::VersNavire,
            (EtapeNavette::VersPlage, OrdreVol::Tenir) if a_terre => {
                r.etape = EtapeNavette::ATerre;
                *ordre = OrdreVol::Debarquer;
            }
            (EtapeNavette::VersPlage, OrdreVol::Treuiller { .. }) => {
                r.etape = EtapeNavette::ATerre;
                travail.descendre(soute.a_pied.iter().copied());
            }
            (EtapeNavette::VersPlage, OrdreVol::Tenir) => fin = Some("pas de place où les déposer"),
            (EtapeNavette::ATerre, _) if !charge => {
                r.etape = EtapeNavette::VersNavire;
                *ordre = OrdreVol::Tenir;
            }
            // Il en reste, faute de place au sol : il réessaie.
            (EtapeNavette::ATerre, OrdreVol::Tenir) if a_terre && seconde => *ordre = OrdreVol::Debarquer,
            (EtapeNavette::ATerre, OrdreVol::Treuiller { .. }) if seconde => {
                travail.descendre(soute.a_pied.iter().copied());
            }
            _ => {}
        }
        if let Some(pourquoi) = fin {
            info!(numero = a.numero, "aéronef : héliportage fini, {pourquoi}");
            heliportage.0 = None;
        } else if r != garde {
            heliportage.0 = Some(r);
        }
    }
}

/// Il a assez de carburant pour une rotation.
fn de_quoi_repartir(catalogue: &Catalogue, a: &Aeronef, reservoir: &Reservoir) -> bool {
    catalogue.aeronef(a.genre).is_none_or(|t| reservoir.0 > t.reservoir * PLEIN_MIN)
}

/// Ceux d'un navire qu'un hélicoptère peut prendre : les aptes des formations qui n'y ont pas de véhicule, dans l'ordre
/// de l'organigramme.
fn heliportables(mut a_bord: Vec<Passager>) -> Vec<Passager> {
    let motorisees: BTreeSet<u32> = a_bord.iter().filter(|p| p.vehicule).map(|p| p.formation).collect();
    a_bord.retain(|p| p.valide && !motorisees.contains(&p.formation));
    a_bord.sort_unstable();
    a_bord
}

/// Ceux qui sont posés sur le pont depuis assez longtemps prennent leurs passagers et partent (phase Logistique), une fois
/// par seconde : une demi-seconde après les navettes de débarquement, qui vident le même navire.
#[allow(clippy::type_complexity)]
pub(super) fn charger(
    (tick, catalogue, organigramme): (Res<Tick>, Res<Catalogue>, Res<Organigramme>),
    a_flot: Query<&Navire, With<Nage>>,
    a_bord: Query<(&Unite, &ABord, Option<&Sante>)>,
    mut helicopteres: Query<(&Aeronef, &Reservoir, &mut Soute, &mut OrdreVol, &mut Heliportage)>,
    mut transbordes: MessageWriter<Transborde>,
) {
    if tick.0 % PERIODE != PERIODE / 2 {
        return;
    }
    let pret = |a: &Aeronef, x: &Reservoir, h: &Heliportage| {
        let duree = catalogue.aeronef(a.genre).and_then(|t| t.heliportage).map_or(0, |x| ticks_de(x.chargement));
        h.0.is_some_and(|r| r.etape == EtapeNavette::AuNavire && tick.0 >= r.depuis + duree)
            && de_quoi_repartir(&catalogue, a, x)
    };
    let mut liste: Vec<_> =
        helicopteres.iter_mut().filter(|(a, x, _, o, h)| **o == OrdreVol::Tenir && pret(a, x, h)).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    let mut restants: BTreeMap<u32, Vec<Passager>> =
        passagers(&catalogue, a_bord.iter()).into_iter().map(|(n, liste)| (n, heliportables(liste))).collect();
    for (a, _, soute, ordre, heliportage) in &mut liste {
        let (Some(mut r), Some(t)) = (heliportage.0, catalogue.aeronef(a.genre)) else { continue };
        // Il traverse la haute mer avec son navire : il attend.
        if a_flot.iter().all(|n| n.numero != r.navire) {
            continue;
        }
        let a_prendre = restants.entry(r.navire).or_default();
        let places = usize::from(t.places).saturating_sub(soute.a_pied.len());
        let places = Places { a_pied: places, vehicules: 0, masse: 0 };
        let choisis = choisir(a_prendre, places, |f| organigramme.sommet(f));
        if choisis.is_empty() {
            info!(numero = a.numero, "aéronef : héliportage fini, plus personne à prendre au navire {}", r.navire);
            heliportage.0 = None;
            continue;
        }
        info!(numero = a.numero, "aéronef : {} unités prises au navire {}", choisis.len(), r.navire);
        a_prendre.retain(|p| !choisis.contains(&p.numero));
        transbordes.write_batch(choisis.iter().map(|&unite| Transborde { unite, navire: a.numero }));
        soute.a_pied.extend(choisis);
        r.etape = EtapeNavette::VersPlage;
        heliportage.0 = Some(r);
        **ordre = OrdreVol::Poser { but: r.zone };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_formations_motorisees_et_les_blesses_restent() {
        let p = |formation, numero, vehicule, valide| Passager {
            formation,
            rang: 0,
            numero,
            vehicule,
            valide,
            masse: 0,
            dedans: 0,
        };
        // La formation 3 a son Griffon à bord ; le 7 est blessé.
        let a_bord = vec![
            p(5, 9, false, true),
            p(3, 1, false, true),
            p(3, 2, true, true),
            p(4, 7, false, false),
            p(4, 6, false, true),
        ];
        let pris: Vec<u32> = heliportables(a_bord).iter().map(|p| p.numero).collect();
        assert_eq!(pris, [6, 9]);
    }
}
