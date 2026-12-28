//! Treuil et élingue des hélicoptères (SYSTEMES, véhicules).
//!
//! **Treuil** (`treuil` au catalogue) : là où il n'a pas la place de se poser, ou au-dessus d'un bâtiment, un hélicoptère
//! se tient en vol stationnaire bas ([`PhaseVol::Treuil`]). Ceux à qui l'on ordonne d'y embarquer montent un par un au
//! câble ; l'ordre Débarquer fait descendre ses passagers un par un à la corde lisse, plus vite. Au-dessus d'un bâtiment,
//! il est à l'aplomb de la porte, au-dessus du toit : ses passagers entrent dans le bâtiment, et ses occupants en
//! montent sans passer par la rue (B-02).
//!
//! **Élingue** (`elingue`) : posé, il accroche un véhicule léger, avec ceux qu'il porte ; il l'emporte suspendu sous lui,
//! plus lentement. Envoyé se poser, il dépose d'abord sa charge au point demandé, puis se pose à l'écart.

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::IdUnite;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, PhaseVol};

use super::heliportage::Heliportage;
use super::inertie::{gagner, vers_la_hauteur};
use super::soute::Soute;
use super::zones::ECART_POSER;
use super::{ARRIVEE, Aeronef, CHOIX, Debarque, OrdreVol, PORTEE_EMBARQUEMENT, Vol};
use crate::app::{Tick, ticks_de};
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::quais::MiseATerre;
use crate::tiles::greve::Greve;
use crate::tiles::terrain::{P_EAU, Terrain, case, places_a_pied};
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{Mobile, OrdreJoueur, Unite};

/// Écart entre deux personnes au pied de la corde (m).
const ECART: f32 = 1.5;
/// Distance (m) où il attend que la place se libère.
const ATTENTE: f32 = 50.0;
/// Vitesse où il corrige sa position en vol stationnaire (m/s).
const MAINTIEN: f32 = 1.0;
/// Places à pied cherchées au pied de la corde.
const PLACES: usize = 64;

/// Travail du treuil et de l'élingue d'un hélicoptère ; rien la plupart du temps.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Treuillage {
    /// Passagers à descendre, le prochain d'abord.
    pub file: Vec<u32>,
    /// Tick où le câble est de nouveau libre.
    pub libre: u64,
    /// Où il vient de déposer sa charge : il se pose à l'écart.
    pub depose: Option<Pos>,
}

crate::etat::format::sauver_struct!(Treuillage { file, libre, depose });

/// Une unité que le treuil descend ([`Debarque`]) sur le toit d'un bâtiment de sa tile y entre (phase Logistique).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParLeToit {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Identifiant du bâtiment.
    pub batiment: u64,
}

impl Treuillage {
    /// Fait descendre `passagers`, à la suite de ceux qui attendent déjà.
    pub(super) fn descendre(&mut self, passagers: impl IntoIterator<Item = u32>) {
        for n in passagers {
            if !self.file.contains(&n) {
                self.file.push(n);
            }
        }
    }
}

/// Le véhicule suspendu sous un aéronef du type `t` : son type.
pub fn charge(t: &TypeAeronef, soute: &Soute) -> Option<IdUnite> {
    t.elingue.and(soute.vehicules.first()).map(|v| v.1)
}

/// Sa vitesse de croisière : moindre avec une charge suspendue.
pub(super) fn allure(t: &TypeAeronef, soute: &Soute) -> f32 {
    t.elingue.filter(|_| !soute.vehicules.is_empty()).map_or(t.vitesse, |e| e.vitesse)
}

/// Il se tient en place au treuil : le câble peut servir.
fn en_place(vol: &Vol) -> bool {
    vol.phase == PhaseVol::Treuil && vol.vz == 0.0
}

/// Ce que devient l'ordre d'aller se poser là où il n'y a pas la place : le treuil, s'il en a un et qu'on peut y descendre ;
/// sinon, il tient.
pub(super) fn a_defaut(t: &TypeAeronef, but: Pos, terrain: &Terrain) -> OrdreVol {
    let eau = case(but.local).is_none_or(|k| terrain.passage[k] & P_EAU != 0);
    if t.treuil.is_some() && !eau { OrdreVol::Treuiller { but, toit: None } } else { OrdreVol::Tenir }
}

/// Il passe au treuil, là où il est, et commence à descendre.
pub(super) fn prendre_place(t: &TypeAeronef, v: &mut Vol) {
    v.phase = PhaseVol::Treuil;
    v.vz = -t.vitesse_verticale;
}

/// `Débarquer`, donné à un hélicoptère au treuil ou qui y va : tous descendent, une fois en place.
pub(super) fn debarquer(ordre: &OrdreVol, soute: &Soute, travail: &mut Treuillage) -> bool {
    let au_treuil = matches!(ordre, OrdreVol::Treuiller { .. });
    if au_treuil {
        travail.descendre(soute.a_pied.iter().copied());
    }
    au_treuil
}

/// Positions de ceux qui sont au treuil.
pub(super) fn en_station<'a>(vols: impl Iterator<Item = &'a Vol>) -> Vec<Pos> {
    vols.filter(|v| v.phase == PhaseVol::Treuil).map(|v| v.pos).collect()
}

/// Au-dessus d'un bâtiment, il va à l'aplomb de sa porte, qu'il connaît dès que sa tile est active ; un bâtiment qu'on n'y
/// trouve pas : ordre sans objet.
pub(super) fn viser_la_porte(o: &mut OrdreVol, terrain: impl Fn(TileId) -> Option<Arc<Terrain>>) {
    let OrdreVol::Treuiller { but, toit: Some(id) } = o else { return };
    let Some(terrain) = terrain(but.tile) else { return };
    match terrain.batiment(*id) {
        Some(b) => but.local = b.porte,
        None => *o = OrdreVol::Tenir,
    }
}

/// En croisière vers le point `but` où il va treuiller, à la vitesse `allure` : la vitesse voulue ; arrivé, il descend, une
/// fois la tile `lue`. Un seul à la fois : si un autre y est, ou l'a retenu avant lui (`en_station`), il attend son tour à
/// l'écart.
pub(super) fn aller(t: &TypeAeronef, v: &mut Vol, (but, lue): (Pos, bool), allure: f32, en_station: &mut Vec<Pos>) {
    let ecart = but.vector_to(v.pos);
    let d = ecart[0].hypot(ecart[1]);
    if en_station.iter().any(|p| p.distance(but) < ECART_POSER) {
        // Du côté d'où il vient ; juste au-dessus de l'autre, il recule.
        let cote = if d > 1.0 { ecart.map(|x| x / d) } else { [-v.cap.cos(), -v.cap.sin()] };
        v.vitesse = gagner(v, but.offset(cote.map(|x| x * ATTENTE)), allure);
        return;
    }
    if d <= CHOIX {
        en_station.push(but);
    }
    if d > ARRIVEE {
        v.vitesse = gagner(v, but, allure);
    } else if lue {
        prendre_place(t, v);
    }
}

/// Au treuil : il descend à sa hauteur et s'y tient, tant que son ordre l'y laisse ; sinon, il remonte. `suspendu` : il a
/// une charge à déposer avant de se poser. `toit` : hauteur du bâtiment sous lui (m).
pub(super) fn stationner(t: &TypeAeronef, v: &mut Vol, o: &OrdreVol, suspendu: bool, toit: f32) {
    // Un peu plus loin que là où il a pris place : il corrige sans remonter.
    let au_dessus = |but: Pos| v.pos.distance(but) <= 2.0 * ARRIVEE;
    let hauteur = match *o {
        OrdreVol::Treuiller { but, .. } if au_dessus(but) => t.treuil.map(|x| x.hauteur + toit),
        OrdreVol::Poser { but } if suspendu && au_dessus(but) => t.elingue.map(|e| e.longueur),
        // Il tient là où il est.
        OrdreVol::Tenir | OrdreVol::Debarquer => return,
        _ => None,
    };
    let Some(hauteur) = hauteur else {
        v.phase = PhaseVol::Montee;
        v.vz = t.vitesse_verticale;
        return;
    };
    if let OrdreVol::Treuiller { but, .. } | OrdreVol::Poser { but } = *o {
        v.vitesse = gagner(v, but, MAINTIEN);
    }
    let hauteur = hauteur.min(t.hauteur_croisiere);
    // Au dixième de mètre près : la hauteur se cumule en f32.
    v.vz = if (hauteur - v.hauteur).abs() < 0.1 { 0.0 } else { vers_la_hauteur(t, v, hauteur) };
}

/// Hauteur (m) du bâtiment au-dessus duquel il treuille ; 0 : aucun, ou sa tile n'est pas active.
pub(super) fn hauteur_du_toit(o: &OrdreVol, terrain: impl Fn(TileId) -> Option<Arc<Terrain>>) -> f32 {
    let OrdreVol::Treuiller { but, toit: Some(id) } = *o else { return 0.0 };
    terrain(but.tile).and_then(|t| t.batiment(id).map(|b| b.hauteur)).unwrap_or(0.0)
}

/// Le câble prend-il quelqu'un à ce tick ? En place, libre, et personne n'attend de descendre. Il est alors pris le temps
/// d'une montée.
pub(super) fn monter(t: &TypeAeronef, vol: &Vol, travail: &mut Treuillage, tick: u64) -> bool {
    let Some(treuil) = t.treuil else { return false };
    let pret = en_place(vol) && travail.file.is_empty() && tick >= travail.libre;
    if pret {
        travail.libre = tick + ticks_de(treuil.montee);
    }
    pret
}

/// Les hélicoptères en place au treuil déposent leur charge suspendue, puis font descendre leurs passagers un par un. Ceux
/// qui descendent sur un toit entrent dans le bâtiment.
#[allow(clippy::type_complexity)]
pub(super) fn descendre(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    au_sol: Query<(&Unite, &Mobile)>,
    mut aeronefs: Query<(&Aeronef, &Vol, &OrdreVol, &mut Soute, &mut Treuillage, &Heliportage)>,
    (mut debarques, mut entrants, mut a_terre): (
        MessageWriter<Debarque>,
        MessageWriter<ParLeToit>,
        MessageWriter<MiseATerre>,
    ),
) {
    let mut liste = Vec::new();
    for (a, vol, ordre, soute, mut travail, heliportage) in &mut aeronefs {
        // Un autre ordre l'a emmené : plus personne ne descend ; posé, il a fini avec sa charge.
        if !travail.file.is_empty() && !matches!(ordre, OrdreVol::Treuiller { .. }) {
            travail.file.clear();
        }
        if travail.depose.is_some() && vol.phase == PhaseVol::Pose {
            travail.depose = None;
        }
        let a_faire = !travail.file.is_empty() || !soute.vehicules.is_empty();
        if en_place(vol) && tick.0 >= travail.libre && a_faire {
            liste.push((a, vol, ordre, soute, travail, heliportage));
        }
    }
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    let mut pris: Vec<(Pos, bool)> = au_sol.iter().map(|(u, m)| (m.pos, catalogue.est_vehicule(u.genre))).collect();
    let greve = Greve { actives: &actives, tiles: &tiles };
    for (a, vol, ordre, soute, travail, heliportage) in &mut liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        if let (Some(_), Some(&(unite, _))) = (t.elingue, soute.vehicules.first()) {
            let Some(pos) = greve.place_sous(vol.pos, vol.cap, &pris) else { continue };
            info!(numero = a.numero, "aéronef : charge {unite} déposée");
            soute.vehicules.remove(0);
            travail.depose = Some(pos);
            pris.push((pos, true));
            debarques.write(Debarque { unite, pos });
            continue;
        }
        // Descendu ou mort entre-temps : au suivant.
        travail.file.retain(|n| soute.a_pied.contains(n));
        let (Some(treuil), Some(&unite)) = (t.treuil, travail.file.first()) else { continue };
        let toit = match **ordre {
            OrdreVol::Treuiller { but, toit: Some(id) } => Some((but, id)),
            _ => None,
        };
        let pied = || {
            let terrain = &tiles.get(*actives.0.get(&vol.pos.tile)?).ok()?.terrain;
            let libre = |p: &Pos| pris.iter().all(|(q, _)| q.distance(*p) >= ECART);
            places_a_pied(terrain, vol.pos, PLACES)
                .into_iter()
                .find(|p| p.distance(vol.pos) <= PORTEE_EMBARQUEMENT && libre(p))
        };
        let Some(pos) = toit.map(|(porte, _)| porte).or_else(pied) else {
            info!(numero = a.numero, "aéronef : personne ne peut descendre ici");
            travail.file.clear();
            continue;
        };
        travail.file.remove(0);
        travail.libre = tick.0 + ticks_de(treuil.descente);
        soute.a_pied.retain(|&n| n != unite);
        pris.push((pos, false));
        debarques.write(Debarque { unite, pos });
        if heliportage.0.is_some() {
            a_terre.write(MiseATerre { unite });
        }
        if let Some((_, batiment)) = toit {
            entrants.write(ParLeToit { unite, batiment });
        }
    }
}

/// `Débarquer` donné à des passagers d'un hélicoptère au treuil : ils descendent seuls, à leur tour.
pub(super) fn descendre_seuls(
    mut lus: MessageReader<OrdreJoueur>,
    mut aeronefs: Query<(&OrdreVol, &Soute, &mut Treuillage)>,
) {
    let seuls: Vec<u32> =
        lus.read().filter(|o| o.consigne == Consigne::Debarquer).flat_map(|o| o.unites.iter().copied()).collect();
    if seuls.is_empty() {
        return;
    }
    for (ordre, soute, mut travail) in &mut aeronefs {
        let concernes: Vec<u32> = soute.a_pied.iter().copied().filter(|n| seuls.contains(n)).collect();
        if matches!(ordre, OrdreVol::Treuiller { .. }) && !concernes.is_empty() {
            travail.descendre(concernes);
        }
    }
}
