//! Fret d'un avion de transport (D-03, D-05) : la mission que donne l'ordre `Charger` ou `Decharger`, et comment elle
//! avance ; le départ d'une navette de largage, que [`super::navette`] fait avancer.

use std::collections::BTreeSet;

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, Destination, Largage, PhaseVol};

use super::avion::{Avion, DEJA_LA};
use super::navette::{EtapeRotation, Rotation};
use super::soute::Soute;
use super::{Aeronef, Emport, OrdreVol, Vol};
use crate::catalogue::Catalogue;
use crate::logistique::{Cargaison, Depots, EtapeFinie, VIDE, plateformes};
use crate::unites::{Etape, Mobile, Unite};

/// Mission de fret d'un avion de transport (D-03) : se poser près du dépôt A, y charger, se poser près de la
/// destination, y décharger, puis tenir ; un ordre `Decharger` commence au second vol. Le vol passe par
/// [`OrdreVol::Poser`] ; la manutention est à la logistique, qui annonce la fin du
/// chargement et du déchargement ([`EtapeFinie`]). `None` : pas de mission.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct MissionFret(pub Option<Mission>);

/// Ce qu'une mission de fret prend à un dépôt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prise {
    /// Dépôt où charger.
    pub depot: u32,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité voulue ; 0 : autant qu'il peut.
    pub quantite: f32,
}

/// Une mission de fret en cours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mission {
    /// Ce qu'il charge, puis décharge ; `None` : rien à charger, il décharge tout ce qu'il a à bord.
    pub prise: Option<Prise>,
    /// Où décharger : un dépôt, un point ou une unité (auprès d'elle, comme en un point).
    pub vers: Destination,
    /// Étape.
    pub etape: Etape,
    /// Point où se poser pour l'étape en cours : le dépôt, puis la destination.
    pub but: Pos,
    /// Il a quitté le sol pendant ce vol : garé ensuite, il est arrivé.
    pub parti: bool,
    /// Tick de l'ordre : une étape finie d'un ordre remplacé depuis ne compte pas.
    pub depuis: u64,
}

crate::etat::format::sauver_struct!(Prise { depot, ressource, quantite });
crate::etat::format::sauver_struct!(Mission { prise, vers, etape, but, parti, depuis });

/// Un avion de transport à qui on donne un ordre de fret.
pub(super) struct Porteur<'a> {
    pub a: &'a Aeronef,
    pub vol: &'a Vol,
    pub soute: &'a Soute,
    pub emport: &'a Emport,
    pub cargaison: Option<&'a Cargaison>,
    /// Son rang parmi ceux de l'ordre.
    pub rang: u16,
}

/// Ce qu'un ordre de fret lui donne à faire.
pub(super) struct Depart {
    pub mission: Option<Mission>,
    pub navette: Option<Rotation>,
    pub ordre: OrdreVol,
}

/// Le départ d'une mission de fret ou d'une navette de largage : se poser au dépôt, puis le reste par étapes
/// ([`avancer`], [`super::navette::enchainer`]). `None` : il ne peut pas (type, dépôt ou ressource inconnus, soute prise par
/// des véhicules, de l'eau ou du retardant), et garde son ordre.
pub(super) fn depart(
    catalogue: &Catalogue,
    depots: &Depots,
    p: &Porteur,
    consigne: &Consigne,
    tick: u64,
) -> Option<Depart> {
    let t = catalogue.aeronef(p.a.genre)?;
    let f = t.fret?;
    if !p.soute.vehicules.is_empty() || !p.emport.transporte(t) {
        return None;
    }
    let au_sol = |n: u32| depots.de(n).filter(|d| d.navire.is_none());
    match *consigne {
        Consigne::Charger { depot, ressource, quantite, vers, .. } => {
            let ressource = IdRessource(ressource);
            let but = au_sol(depot)?.pos;
            catalogue.ressource(ressource)?;
            let prise = Some(Prise { depot, ressource, quantite });
            let m = Mission { prise, vers, etape: Etape::VersA, but, parti: false, depuis: tick };
            Some(Depart { mission: Some(m), navette: None, ordre: OrdreVol::Poser { but } })
        }
        Consigne::Decharger { vers } => {
            let but = match vers {
                Destination::Depot(n) => au_sol(n)?.pos,
                Destination::Point(p) => p,
                Destination::Unite(_) | Destination::ABord => return None,
            };
            p.cargaison.filter(|c| !c.stock.est_vide() || c.citerne.is_some_and(|x| x.1 > VIDE))?;
            let m = Mission { prise: None, vers, etape: Etape::VersB, but, parti: false, depuis: tick };
            Some(Depart { mission: Some(m), navette: None, ordre: OrdreVol::Poser { but } })
        }
        // Déjà chargé, et pas au dépôt, il commence par larguer.
        Consigne::NavetteLargage { depot, ref ressources, de, a } => {
            let l = t.largage.filter(|_| t.voilure_fixe.is_some())?;
            if ressources.iter().any(|&r| catalogue.ressource(IdRessource(r)).is_none()) {
                return None;
            }
            let d = au_sol(depot)?;
            let plein = p.cargaison.is_some_and(|c| c.stock.lots.iter().any(|(_, q)| *q > VIDE));
            let charge = plein && p.vol.pos.distance(d.pos) > d.rayon;
            let rotation = Rotation {
                depot,
                ressources: ressources.iter().map(|&r| IdRessource(r)).collect(),
                de,
                a,
                etape: if charge { EtapeRotation::Largage } else { EtapeRotation::VersDepot },
                parti: charge && p.vol.phase != PhaseVol::Pose,
                demande: false,
                // Envoyés ensemble, chacun commence où finit le chargement du précédent.
                suivante: plateformes::places(&f, l.charge).saturating_mul(p.rang),
                depuis: tick,
            };
            let ordre = if charge { OrdreVol::Larguer { de, a, quoi: Largage::Fret } } else { OrdreVol::Tenir };
            Some(Depart { mission: None, navette: Some(rotation), ordre })
        }
        _ => None,
    }
}

/// Fait avancer les missions de fret (D-03) : posé et garé au bout de son vol (ou déjà
/// là), l'avion charge (au dépôt A) ou décharge (à destination) ; la logistique annonce la
/// fin de chaque manutention. Ordre de se poser refusé (garé sans être parti, loin du but,
/// ou en l'air sans ordre), rien chargé, un dépôt ou une unité disparus : la mission
/// s'arrête là, il tient.
#[allow(clippy::type_complexity)]
pub(super) fn avancer(
    mut finies: MessageReader<EtapeFinie>,
    depots: Depots,
    unites: Query<(&Unite, &Mobile)>,
    mut aeronefs: Query<(&Aeronef, &Vol, Option<&Avion>, Option<&Cargaison>, &mut OrdreVol, &mut MissionFret)>,
) {
    let finies: BTreeSet<(u32, u64)> = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let mut liste: Vec<_> = aeronefs.iter_mut().filter(|(.., m)| m.0.is_some()).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, vol, avion, cargaison, ordre, mission) in &mut liste {
        let Some(mut m) = mission.0 else { continue };
        let garde = m;
        // Posé et garé : ni roulage, ni piste tenue (un avion), l'ordre de se poser accompli.
        let gare = vol.phase == PhaseVol::Pose
            && avion.is_none_or(|av| av.roulage.is_none() && av.taxi.is_none() && av.piste.is_none());
        let en_l_air = vol.en_l_air();
        let mut fin = false;
        if matches!(m.etape, Etape::VersA | Etape::VersB) && vol.phase != PhaseVol::Pose {
            m.parti = true;
        }
        match m.etape {
            Etape::VersA | Etape::VersB if **ordre == OrdreVol::Tenir => {
                if gare && !m.parti && vol.pos.distance(m.but) > DEJA_LA {
                    info!(numero = a.numero, "aéronef : fret abandonné (ordre de se poser refusé)");
                    fin = true;
                } else if gare {
                    m.etape = if m.etape == Etape::VersA { Etape::Chargement } else { Etape::Dechargement };
                    info!(
                        numero = a.numero,
                        "aéronef : posé, {}",
                        if m.etape == Etape::Chargement { "charge" } else { "décharge" }
                    );
                } else if en_l_air {
                    info!(numero = a.numero, "aéronef : fret abandonné (pas d'ordre de se poser)");
                    fin = true;
                }
            }
            Etape::VersA | Etape::VersB => {}
            Etape::Chargement
                if finies.contains(&(a.numero, m.depuis))
                    && !m.prise.zip(*cargaison).is_some_and(|(p, c)| c.quantite(p.ressource) > VIDE) =>
            {
                info!(numero = a.numero, "aéronef : rien chargé, il tient");
                fin = true;
            }
            Etape::Chargement if finies.contains(&(a.numero, m.depuis)) && m.vers == Destination::ABord => {
                info!(numero = a.numero, "aéronef : chargé, il attend un ordre");
                fin = true;
            }
            Etape::Chargement if finies.contains(&(a.numero, m.depuis)) => {
                let but = match m.vers {
                    Destination::Depot(n) => depots.de(n).map(|d| d.pos),
                    Destination::Point(p) => Some(p),
                    Destination::Unite(n) => unites.iter().find(|(u, _)| u.numero == n).map(|(_, x)| x.pos),
                    Destination::ABord => None,
                };
                match but {
                    Some(but) => {
                        m.etape = Etape::VersB;
                        m.but = but;
                        m.parti = false;
                        **ordre = OrdreVol::Poser { but };
                    }
                    None => {
                        info!(numero = a.numero, "aéronef : destination disparue, il tient");
                        fin = true;
                    }
                }
            }
            Etape::Dechargement if finies.contains(&(a.numero, m.depuis)) => {
                info!(numero = a.numero, "aéronef : fret livré");
                fin = true;
            }
            Etape::Chargement | Etape::Dechargement => {}
        }
        if fin {
            mission.0 = None;
        } else if m != garde {
            mission.0 = Some(m);
        }
    }
}

crate::etat::format::sauver_newtype!(MissionFret);
