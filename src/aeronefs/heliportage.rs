//! Héliportage (G-06, ordre permanent `Transborder` donné à un hélicoptère) : il vide un porte-hélicoptères de ses
//! formations à pied, par rotations, comme une navette de débarquement mais par les airs.
//!
//! Quatre étapes, celles des navettes ([`crate::navires::navettes`]) :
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
//!
//! **Dans l'autre sens** (ordre `Rembarquer`), les mêmes étapes : posé à la zone, ou au treuil au-dessus d'elle, il
//! appelle des formations entières arrivées là ([`appeler`], [`crate::rembarquement`]) ; tous à bord, il rentre au pont,
//! où ils passent sur le navire. Les formations qui ont un véhicule à la grève attendent avec lui, si des engins de
//! débarquement viennent les prendre.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, EtapeFret, EtapeNavette, FretVue, PhaseVol, Tournee};

use super::navette::PLEIN_MIN;
use super::pont::SurPont;
use super::treuil::Treuillage;
use super::{Aeronef, OrdreVol, PERIODE, Reservoir, Soute, Vol};
use crate::app::{Tick, secondes, ticks_de};
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::commandement::Organigramme;
use crate::navires::{Nage, Navire, OrdreNavire, Transborde};
use crate::passagers::{Passager, Places, choisir, passagers};
use crate::rembarquement::{Attente, AuSol, AvecColons, Moyens, PLUS_PERSONNE};
use crate::sante::Sante;
use crate::unites::{ABord, OrdreJoueur, Unite};

/// Un hélicoptère attend au plus ce temps ceux qu'il a appelés (ticks).
const PATIENCE: u64 = secondes(240);

/// Héliportage en cours d'un hélicoptère ; rien la plupart du temps.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Heliportage(pub Option<Rotation>);

/// Où en est un héliportage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation {
    /// Navire à vider, ou à remplir.
    pub navire: u32,
    /// Il prend à terre, et porte au navire.
    pub retour: bool,
    /// Où déposer, ou prendre.
    pub zone: Pos,
    /// Étape ; la « plage » est la zone.
    pub etape: EtapeNavette,
    /// Tick où il s'est posé sur le pont ; au retour, où il est parti pour la zone (0 : pas encore), s'y est posé, ou y a
    /// appelé ceux qu'il attend.
    pub depuis: u64,
}

impl Rotation {
    /// Étape, telle que le client la voit.
    pub fn vue(&self) -> FretVue {
        let etape = match (self.etape, self.retour) {
            (EtapeNavette::VersNavire, false) | (EtapeNavette::VersPlage, true) => EtapeFret::VersDepot,
            (EtapeNavette::AuNavire, false) | (EtapeNavette::ATerre, true) => EtapeFret::Chargement,
            (EtapeNavette::VersPlage, false) | (EtapeNavette::VersNavire, true) => EtapeFret::VersDestination,
            (EtapeNavette::ATerre, false) | (EtapeNavette::AuNavire, true) => EtapeFret::Dechargement,
        };
        FretVue { etape, tournee: if self.retour { Tournee::Rembarquement } else { Tournee::Heliportage } }
    }
}

crate::etat::format::sauver_newtype!(Heliportage);
crate::etat::format::sauver_struct!(Rotation { navire, retour, zone, etape, depuis });

/// Le départ d'un héliportage entre le navire et la zone : à la zone s'il a déjà du monde à y mettre, ou à y prendre ; sinon
/// au navire. `None` : il n'en fait pas.
pub(super) fn depart(
    t: &TypeAeronef,
    soute: &Soute,
    (navire, zone): (u32, Pos),
    retour: bool,
) -> Option<(Rotation, OrdreVol)> {
    t.heliportage?;
    let r = Rotation { navire, retour, zone, etape: EtapeNavette::VersNavire, depuis: 0 };
    Some(match (soute.a_pied.is_empty(), retour) {
        (true, false) | (false, true) => (r, OrdreVol::Tenir),
        (false, false) => (Rotation { etape: EtapeNavette::VersPlage, ..r }, OrdreVol::Poser { but: zone }),
        (true, true) => (Rotation { etape: EtapeNavette::VersPlage, ..r }, OrdreVol::Tenir),
    })
}

/// Où est un hélicoptère qui fait des rotations.
struct Situation {
    tick: u64,
    /// Posé, sur le pont de son navire, à terre.
    pose: bool,
    sur_le_pont: bool,
    a_terre: bool,
    /// Il a du monde à bord.
    charge: bool,
    /// Assez de carburant pour une rotation.
    plein: bool,
    /// Son navire est à flot.
    pont: bool,
}

/// Fait avancer les héliportages (phase Decision, avant les décisions de vol), sauf le chargement ([`charger`],
/// [`appeler`]).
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
    for ((a, vol, soute, sur_pont, reservoir), mut ordre, mut travail, mut heliportage) in &mut helicopteres {
        let Some(mut r) = heliportage.0 else { continue };
        let garde = r;
        let pose = vol.phase == PhaseVol::Pose;
        let ou = Situation {
            tick: tick.0,
            pose,
            sur_le_pont: pose && sur_pont.0.is_some_and(|p| p.navire == r.navire),
            a_terre: pose && sur_pont.0.is_none(),
            charge: !soute.a_pied.is_empty(),
            plein: de_quoi_repartir(&catalogue, a, reservoir),
            pont: a_flot.iter().any(|n| n.numero == r.navire),
        };
        let mut suivant = *ordre;
        let (fin, descendent) =
            if r.retour { (rentrer(&mut r, &mut suivant, &ou), false) } else { deposer(&mut r, &mut suivant, &ou) };
        ordre.set_if_neq(suivant);
        if descendent {
            travail.descendre(soute.a_pied.iter().copied());
        }
        if let Some(pourquoi) = fin {
            info!(numero = a.numero, "aéronef : héliportage fini, {pourquoi}");
            heliportage.0 = None;
        } else if r != garde {
            heliportage.0 = Some(r);
        }
    }
}

/// Vers le navire, dans les deux sens : posé ailleurs, il attend d'avoir de quoi repartir.
fn vers_le_pont(r: &Rotation, ordre: &mut OrdreVol, ou: &Situation) -> Option<&'static str> {
    if !ou.pont {
        return Some("plus de pont où se poser");
    }
    if !ou.pose || ou.plein {
        *ordre = OrdreVol::Apponter { navire: r.navire };
    }
    None
}

/// Étape suivante de celui qui vide un navire : pourquoi il a fini, s'il a fini ; et si ses passagers descendent au câble.
fn deposer(r: &mut Rotation, ordre: &mut OrdreVol, ou: &Situation) -> (Option<&'static str>, bool) {
    let seconde = ou.tick.is_multiple_of(PERIODE);
    match (r.etape, *ordre) {
        (EtapeNavette::VersNavire, OrdreVol::Tenir) if ou.sur_le_pont => {
            (r.etape, r.depuis) = (EtapeNavette::AuNavire, ou.tick);
            if ou.charge {
                *ordre = OrdreVol::Debarquer;
            }
        }
        (EtapeNavette::VersNavire, OrdreVol::Tenir) => return (vers_le_pont(r, ordre, ou), false),
        (EtapeNavette::AuNavire, _) if !ou.sur_le_pont => r.etape = EtapeNavette::VersNavire,
        (EtapeNavette::VersPlage, OrdreVol::Tenir) if ou.a_terre => {
            r.etape = EtapeNavette::ATerre;
            *ordre = OrdreVol::Debarquer;
        }
        (EtapeNavette::VersPlage, OrdreVol::Treuiller { .. }) => {
            r.etape = EtapeNavette::ATerre;
            return (None, true);
        }
        (EtapeNavette::VersPlage, OrdreVol::Tenir) => return (Some("pas de place où les déposer"), false),
        (EtapeNavette::ATerre, _) if !ou.charge => {
            r.etape = EtapeNavette::VersNavire;
            *ordre = OrdreVol::Tenir;
        }
        // Il en reste, faute de place au sol : il réessaie.
        (EtapeNavette::ATerre, OrdreVol::Tenir) if ou.a_terre && seconde => *ordre = OrdreVol::Debarquer,
        (EtapeNavette::ATerre, OrdreVol::Treuiller { .. }) if seconde => return (None, true),
        _ => {}
    }
    (None, false)
}

/// Étape suivante de celui qui remplit un navire : pourquoi il a fini, s'il a fini.
fn rentrer(r: &mut Rotation, ordre: &mut OrdreVol, ou: &Situation) -> Option<&'static str> {
    match (r.etape, *ordre) {
        // Pas encore parti ; posé, il attend d'avoir de quoi.
        (EtapeNavette::VersPlage, OrdreVol::Tenir) if r.depuis == 0 => {
            if !ou.pose || ou.plein {
                r.depuis = ou.tick.max(1);
                *ordre = OrdreVol::Poser { but: r.zone };
            }
        }
        (EtapeNavette::VersPlage, OrdreVol::Tenir) if !ou.a_terre => return Some("pas de place où les prendre"),
        (EtapeNavette::VersPlage, OrdreVol::Tenir | OrdreVol::Treuiller { .. }) => {
            (r.etape, r.depuis) = (EtapeNavette::ATerre, ou.tick);
        }
        // [`appeler`] décide quand il repart. Sans carburant au treuil, il s'est replié.
        (EtapeNavette::ATerre, OrdreVol::Tenir | OrdreVol::Treuiller { .. }) => {}
        (EtapeNavette::ATerre, _) => r.etape = EtapeNavette::VersNavire,
        (EtapeNavette::VersNavire, OrdreVol::Tenir) if ou.sur_le_pont => {
            (r.etape, r.depuis) = (EtapeNavette::AuNavire, ou.tick);
            if ou.charge {
                *ordre = OrdreVol::Debarquer;
            }
        }
        (EtapeNavette::VersNavire, OrdreVol::Tenir) => return vers_le_pont(r, ordre, ou),
        (EtapeNavette::AuNavire, _) if !ou.sur_le_pont => r.etape = EtapeNavette::VersNavire,
        // D'autres sont montés entre-temps, le navire est plein : il réessaie.
        (EtapeNavette::AuNavire, OrdreVol::Tenir) if ou.charge && ou.tick.is_multiple_of(PERIODE) => {
            *ordre = OrdreVol::Debarquer;
        }
        _ => {}
    }
    None
}

/// Il a assez de carburant pour une rotation.
fn de_quoi_repartir(catalogue: &Catalogue, a: &Aeronef, reservoir: &Reservoir) -> bool {
    catalogue.aeronef(a.genre).is_none_or(|t| reservoir.0 > t.reservoir * PLEIN_MIN)
}

/// Formations de ceux-ci qui ont un véhicule parmi eux.
fn motorisees<'a>(qui: impl Iterator<Item = &'a Passager>) -> BTreeSet<u32> {
    qui.filter(|p| p.vehicule).map(|p| p.formation).collect()
}

/// Ceux d'un navire qu'un hélicoptère peut prendre : les aptes des formations qui n'y ont pas de véhicule, dans l'ordre
/// de l'organigramme.
fn heliportables(mut a_bord: Vec<Passager>) -> Vec<Passager> {
    let motorisees = motorisees(a_bord.iter());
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
        h.0.is_some_and(|r| !r.retour && r.etape == EtapeNavette::AuNavire && tick.0 >= r.depuis + duree)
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

/// Ceux qui font des rotations de la terre au navire appellent ceux qui y attendent, et repartent (phase Entrees, avant les
/// ordres des joueurs : au même tick, le leur l'emporte), une fois par seconde : une demi-seconde après les engins de
/// débarquement, qui servent le même navire.
#[allow(clippy::type_complexity)]
pub(super) fn appeler(
    (tick, catalogue, organigramme): (Res<Tick>, Res<Catalogue>, Res<Organigramme>),
    (au_sol, a_bord, colons): (Query<AuSol>, Query<(&Unite, &ABord)>, Query<AvecColons>),
    navires: Query<(&Navire, &OrdreNavire)>,
    mut helicopteres: Query<(&Aeronef, &Vol, &Reservoir, &mut OrdreVol, &mut Heliportage)>,
    mut ordres: MessageWriter<OrdreJoueur>,
) {
    if tick.0 % PERIODE != PERIODE / 2 {
        return;
    }
    let mut liste: Vec<_> = helicopteres.iter_mut().filter(|x| x.4.0.is_some_and(|r| r.retour)).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|x| x.0.numero);
    let mut moyens = Moyens::new();
    for (n, o) in &navires {
        if let OrdreNavire::Navette(x) = *o
            && x.rembarque()
        {
            moyens.entry(x.navire).or_default().push(n.numero);
        }
    }
    let par_la_mer: BTreeSet<u32> = moyens.keys().copied().collect();
    for (a, .., h) in &liste {
        moyens.entry(h.0.map_or(0, |r| r.navire)).or_default().push(a.numero);
    }
    let mut attente = Attente::relever(&catalogue, moyens, a_bord.iter(), &colons, &au_sol);
    for (a, vol, reservoir, ordre, heliportage) in &mut liste {
        let Some(mut r) = heliportage.0 else { continue };
        let types = catalogue.aeronef(a.genre).zip(navires.iter().find(|(n, _)| n.numero == r.navire));
        let Some((t, navire)) = types.and_then(|(t, (n, _))| Some((t, catalogue.navire(n.genre)?))) else { continue };
        let avec_engins = par_la_mer.contains(&r.navire);
        let motorisees = motorisees(attente.attendent(r.navire).filter(|_| avec_engins));
        let prend = |p: &Passager| !p.vehicule && !motorisees.contains(&p.formation);
        let depuis = tick.0.saturating_sub(r.depuis);
        let siens: Vec<u32> = attente.appeles(a.numero).iter().map(|x| x.0.numero).collect();
        let a_bord = attente.charge(a.numero);
        let mut libres = attente.libres(r.navire, navire);
        let attendu = attente.attendent(r.navire).any(prend);
        let rappeler = Consigne::Rembarquer { navire: r.navire, plage: r.zone };
        let mut dire = |unites, consigne| {
            ordres.write(OrdreJoueur { origine: 0, unites, consigne });
        };
        match r.etape {
            EtapeNavette::ATerre if !siens.is_empty() => {
                if depuis < PATIENCE {
                    continue;
                }
                // Seules à se faire attendre, elles ne viendront pas : elles tiennent.
                info!(numero = a.numero, "aéronef : {} unités ne sont pas venues", siens.len());
                dire(siens, if a_bord { rappeler } else { Consigne::Tenir });
                r.depuis = tick.0;
            }
            EtapeNavette::ATerre if a_bord || libres.a_pied == 0 || !attendu && depuis >= PLUS_PERSONNE => {
                r.etape = EtapeNavette::VersNavire;
                **ordre = OrdreVol::Tenir;
            }
            EtapeNavette::ATerre if vol.phase == PhaseVol::Pose || vol.phase == PhaseVol::Treuil => {
                libres = Places { a_pied: libres.a_pied.min(usize::from(t.places)), vehicules: 0, masse: 0 };
                let arrives: Vec<Passager> = attente.arrives(r.navire).into_iter().filter(prend).collect();
                let choisis = choisir(&arrives, libres, |f| organigramme.sommet(f));
                if choisis.is_empty() {
                    continue;
                }
                info!(numero = a.numero, "aéronef : {} unités appelées pour le navire {}", choisis.len(), r.navire);
                attente.appeler((a.numero, r.navire), &choisis, vol.pos);
                dire(choisis, Consigne::Embarquer { vehicule: a.numero });
                r.depuis = tick.0;
            }
            EtapeNavette::AuNavire if **ordre == OrdreVol::Tenir && !a_bord => {
                if attendu && libres.a_pied > 0 {
                    if de_quoi_repartir(&catalogue, a, reservoir) {
                        (r.etape, r.depuis) = (EtapeNavette::VersPlage, 0);
                    }
                } else if !attendu && depuis >= PLUS_PERSONNE {
                    info!(
                        numero = a.numero,
                        "aéronef : héliportage fini, plus personne n'attend le navire {}", r.navire
                    );
                    heliportage.0 = None;
                    continue;
                }
            }
            // Il est reparti sans eux.
            _ if !siens.is_empty() => dire(siens, rappeler),
            _ => {}
        }
        heliportage.set_if_neq(Heliportage(Some(r)));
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
