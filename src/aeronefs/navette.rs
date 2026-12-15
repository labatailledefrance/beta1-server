//! Navette de largage (D-05, ordre permanent `NavetteLargage`) : un avion de transport charge
//! au dépôt, largue le long d'un axe, rentre et recommence jusqu'à épuisement du dépôt.
//!
//! Trois étapes ([`EtapeRotation`]) que [`enchainer`] fait avancer : se poser au dépôt (rien à
//! faire s'il y est garé), y charger (la logistique, au débit de son fret, plateforme par
//! plateforme : [`a_charger`]), puis larguer : c'est l'ordre [`OrdreVol::Larguer`], qui le
//! ramène se poser d'où il est parti. Il fait le plein pendant qu'il charge et ne repart pas
//! sous sa réserve.
//!
//! **Une ressource par plateforme, chacune son tour** : il remplit une plateforme entière avant
//! d'en ouvrir une autre, et le voyage suivant reprend à la ressource où s'est arrêté celui-ci.
//! Un dépôt de vingt ressources se vide ainsi de toutes à la fois, comme un ordonnanceur à
//! tour de rôle.

use std::collections::BTreeSet;

use bevy::prelude::*;

use beta1_common::catalogue::{Fret, IdRessource};
use beta1_common::geo::Pos;
use beta1_common::protocol::{EtapeFret, PhaseVol};

use super::avion::{ARRONDI, Avion};
use super::{Aeronef, OrdreVol, Reservoir, Vol};
use crate::catalogue::Catalogue;
use crate::logistique::{Cargaison, Depot, EtapeFinie, VIDE};

/// Carburant qu'il lui faut pour repartir (part du réservoir) : un peu plus que la réserve sous
/// laquelle un avion rentre de lui-même.
const PLEIN_MIN: f32 = 0.3;

/// Navette en cours d'un avion de transport ; rien la plupart du temps.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct NavetteLargage(pub Option<Rotation>);

/// Où en est une navette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtapeRotation {
    /// Il va se poser au dépôt.
    VersDepot = 0,
    /// Garé au dépôt, il charge.
    Chargement = 1,
    /// Il largue, et rentre.
    Largage = 2,
}

/// Une navette de largage.
#[derive(Debug, Clone, PartialEq)]
pub struct Rotation {
    /// Dépôt où charger.
    pub depot: u32,
    /// Ressources à livrer, strictement croissantes ; vide : tout le dépôt.
    pub ressources: Vec<IdRessource>,
    /// Début de l'axe.
    pub de: Pos,
    /// Fin de l'axe.
    pub a: Pos,
    /// Étape.
    pub etape: EtapeRotation,
    /// Il a quitté le sol pendant cette étape.
    pub parti: bool,
    /// Ordre de se poser au dépôt donné pendant cette étape : retombé sans effet, il est refusé.
    pub demande: bool,
    /// Ressource par où commence le prochain chargement (rang dans celles qu'il peut charger).
    pub suivante: u16,
    /// Tick de l'ordre : une étape finie d'un ordre remplacé depuis ne compte pas.
    pub depuis: u64,
}

impl Rotation {
    /// Étape, telle que le client la voit.
    pub fn vue(&self) -> EtapeFret {
        match self.etape {
            EtapeRotation::VersDepot => EtapeFret::VersDepot,
            EtapeRotation::Chargement => EtapeFret::Chargement,
            EtapeRotation::Largage => EtapeFret::VersDestination,
        }
    }
}

crate::sauvegarde::format::sauver_newtype!(NavetteLargage);
crate::sauvegarde::format::sauver_struct!(Rotation {
    depot,
    ressources,
    de,
    a,
    etape,
    parti,
    demande,
    suivante,
    depuis
});

impl crate::sauvegarde::format::Sauver for EtapeRotation {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => EtapeRotation::VersDepot,
            1 => EtapeRotation::Chargement,
            2 => EtapeRotation::Largage,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

/// Ressources qu'une navette peut charger dans ce dépôt : celles demandées, ou toutes ; jamais
/// les corps.
fn voulues(catalogue: &Catalogue, depot: &Depot, ressources: &[IdRessource]) -> Vec<IdRessource> {
    let corps = catalogue.sante().map(|s| s.corps);
    let toutes: Vec<IdRessource> = depot.stocks.iter().map(|x| x.0).collect();
    let liste = if ressources.is_empty() { &toutes } else { ressources };
    liste.iter().copied().filter(|&r| Some(r) != corps).collect()
}

/// Plateformes d'une ressource déjà à bord : (pleines, masse sur celle qui est entamée).
fn plateformes(catalogue: &Catalogue, c: &Cargaison, r: IdRessource, charge: f32) -> (u32, f32) {
    let m = catalogue.ressource(r).map_or(0.0, |t| t.masse) * c.quantite(r);
    let pleines = (m / charge + ARRONDI).floor();
    let reste = (m - pleines * charge).max(0.0);
    (pleines as u32, if reste > charge * ARRONDI { reste } else { 0.0 })
}

/// Plateformes de `charge` kg qu'un avion de ce fret lève, la dernière entamée comprise.
pub fn places(f: &Fret, charge: f32) -> u16 {
    (f.masse / charge.max(1.0)).ceil() as u16
}

/// Ce qu'une navette charge ensuite : (ressource, quantité au plus), ou `None` quand elle est
/// pleine ou que le dépôt n'a plus rien pour elle. La plateforme entamée d'abord, puis une
/// neuve : la ressource qui en a le moins à bord, en commençant par la `suivante`.
pub fn a_charger(
    catalogue: &Catalogue,
    f: &Fret,
    c: &Cargaison,
    depot: &Depot,
    ressources: &[IdRessource],
    suivante: u16,
    charge: f32,
) -> Option<(IdRessource, f32)> {
    let liste = voulues(catalogue, depot, ressources);
    let n = liste.len();
    // Au plus autant de plateformes qu'il en lève de pleines : les fonds de stock attendent.
    let places = places(f, charge);
    let a_bord = super::avion::plateformes(catalogue, c, charge);
    liste
        .iter()
        .enumerate()
        .filter_map(|(k, &r)| {
            let masse = catalogue.ressource(r)?.masse;
            let (pleines, entamee) = plateformes(catalogue, c, r, charge);
            if entamee == 0.0 && a_bord >= places {
                return None;
            }
            let par_masse = if masse > 0.0 { (charge - entamee) / masse } else { f32::INFINITY };
            let q = par_masse.min(c.place(catalogue, f, r)).min(depot.quantite(r));
            let tour = (k + n - usize::from(suivante) % n) % n;
            // À l'arrondi près, elle est pleine, ou il n'y a plus de place.
            let utile = q > VIDE && (masse <= 0.0 || q * masse > charge * ARRONDI || q >= depot.quantite(r));
            utile.then_some(((entamee == 0.0, pleines, tour), r, q))
        })
        .min_by_key(|x| x.0)
        .map(|(_, r, q)| (r, q))
}

/// Où commencer le prochain chargement : après la dernière ressource à bord, dans le tour.
fn apres(catalogue: &Catalogue, c: &Cargaison, depot: &Depot, ressources: &[IdRessource], suivante: u16) -> u16 {
    let liste = voulues(catalogue, depot, ressources);
    let n = liste.len();
    if n == 0 {
        return 0;
    }
    let debut = usize::from(suivante) % n;
    let servies = (0..n).take_while(|k| c.quantite(liste[(debut + k) % n]) > VIDE).count();
    ((debut + servies) % n) as u16
}

/// Fait avancer les navettes de largage (phase Decision, avant les décisions de vol) : garé au
/// dépôt, il charge ; chargé et le plein fait, il largue ; rentré, il recommence. Le dépôt
/// épuisé ou disparu, un ordre de se poser refusé : la navette s'arrête là, il tient.
#[allow(clippy::type_complexity)]
pub fn enchainer(
    catalogue: Res<Catalogue>,
    mut finies: MessageReader<EtapeFinie>,
    depots: Query<&Depot>,
    mut avions: Query<(&Aeronef, &Vol, &Avion, &Reservoir, &Cargaison, &mut OrdreVol, &mut NavetteLargage)>,
) {
    let finies: BTreeSet<(u32, u64)> = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let mut liste: Vec<_> = avions.iter_mut().filter(|(.., n)| n.0.is_some()).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, vol, av, reservoir, cargaison, ordre, navette) in &mut liste {
        let Some(mut r) = navette.0.clone() else { continue };
        let garde = r.clone();
        let gare = vol.phase == PhaseVol::Pose && av.roulage.is_none() && av.taxi.is_none() && av.piste.is_none();
        let tient = **ordre == OrdreVol::Tenir;
        // Au sol sans être garé (il roule) : on attend qu'il le soit.
        let en_l_air = matches!(vol.phase, PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente);
        if vol.phase != PhaseVol::Pose {
            r.parti = true;
        }
        let depot = depots.iter().find(|d| d.numero == r.depot);
        let au_depot = gare && depot.is_some_and(|d| vol.pos.distance(d.pos) <= d.rayon);
        let mut fin = None;
        match (r.etape, depot) {
            (EtapeRotation::VersDepot | EtapeRotation::Chargement, None) => fin = Some("le dépôt n'existe plus"),
            (EtapeRotation::VersDepot, Some(d)) if tient => {
                if au_depot {
                    r.etape = EtapeRotation::Chargement;
                    r.parti = false;
                    info!("aéronef {} : au dépôt {}, il charge", a.numero, d.numero);
                } else if !r.demande && (gare || en_l_air) {
                    r.demande = true;
                    **ordre = OrdreVol::Poser { but: d.pos };
                } else if gare && r.parti {
                    fin = Some("garé trop loin du dépôt");
                } else if gare || en_l_air {
                    fin = Some("aucun emplacement libre à son gabarit près du dépôt");
                }
            }
            (EtapeRotation::VersDepot, Some(_)) => {}
            (EtapeRotation::Chargement, Some(d)) => {
                let plein = catalogue.aeronef(a.genre).is_none_or(|t| reservoir.0 > t.reservoir * PLEIN_MIN);
                if !tient {
                    r.etape = EtapeRotation::VersDepot;
                } else if finies.contains(&(a.numero, r.depuis)) {
                    if cargaison.lots.iter().all(|(_, q)| *q <= VIDE) {
                        fin = Some("plus rien à livrer au dépôt");
                    } else if plein {
                        r.suivante = apres(&catalogue, cargaison, d, &r.ressources, r.suivante);
                        r.etape = EtapeRotation::Largage;
                        r.parti = false;
                        **ordre = OrdreVol::Larguer { de: r.de, a: r.a };
                        info!("aéronef {} : chargé, il part larguer", a.numero);
                    }
                }
            }
            // Rentré, garé : il recommence. Resté au sol (décollage refusé) : il reprend le plein.
            (EtapeRotation::Largage, _) if tient && gare => {
                r.etape = EtapeRotation::VersDepot;
                (r.parti, r.demande) = (false, false);
            }
            (EtapeRotation::Largage, _) => {}
        }
        if let Some(pourquoi) = fin {
            info!("aéronef {} : navette de largage finie, {pourquoi}", a.numero);
            navette.0 = None;
        } else if r != garde {
            navette.0 = Some(r);
        }
    }
}
