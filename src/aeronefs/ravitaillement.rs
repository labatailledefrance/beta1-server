//! Ravitaillement en vol : un avion ravitailleur qui patrouille ou attend en l'air donne le carburant de son réservoir à
//! ceux qui ont une perche, sans ordre du joueur.
//!
//! À court de carburant ([`SEUIL`]), un aéronef qui a une perche rejoint le ravitailleur le plus proche qui a un tuyau
//! libre, si son carburant l'y mène, puis reprend son ordre où il en était. Le ravitailleur ralentit pour ceux qui
//! viennent, et descend à la hauteur d'un hélicoptère. Au contact, il est tenu derrière lui, au bout de son tuyau, et fait
//! le plein au débit du tuyau. Le ravitailleur garde de quoi rentrer.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::avion::Avion;
use super::inertie::vers_la_hauteur;
use super::{Aeronef, OrdreVol, RESERVE, Reservoir, Vol, vers};
use crate::app::DT;
use crate::catalogue::{Catalogue, TypeAeronef};

/// Part du réservoir sous laquelle un aéronef cherche un ravitailleur : au-dessus de la réserve, où il rentre.
const SEUIL: f32 = 0.4;
/// Part du réservoir où il est plein : il consomme pendant qu'il se remplit.
const PLEIN: f32 = 0.98;
/// Part de son réservoir que le ravitailleur garde pour lui.
const GARDE: f32 = RESERVE + 0.05;
/// Part de son autonomie qu'il met au plus à rejoindre un ravitailleur.
const DETOUR: f32 = 0.5;
/// Un aéronef qui va se poser à moins de cela n'est plus dérouté (m).
const PRES_DU_BUT: f32 = 30_000.0;
/// Le ravitailleur ralentit et change de hauteur pour ceux qui sont à moins de cela (m).
const ATTENTION: f32 = 20_000.0;
/// Allure du ravitailleur, en part de la vitesse du plus lent qui vient : il se laisse rattraper.
const ALLURE: f32 = 0.85;
/// À moins de cela de sa place, il est au contact (m).
const CONTACT: f32 = 400.0;
/// Cosinus de l'écart de cap au ravitailleur au-delà duquel il n'est pas au contact (60°).
const ALIGNE: f32 = 0.5;
/// Vitesse où il gagne sa place, une fois au contact, par rapport au ravitailleur (m/s).
const RAPPROCHEMENT: f32 = 15.0;
/// En place à cela près (m) : le carburant passe.
const EN_PLACE: f32 = 5.0;
/// Écart de hauteur où le carburant passe (m).
const MEME_HAUTEUR: f32 = 60.0;
/// Sa place : à cela derrière le ravitailleur, et de côté pour chaque tuyau (m).
const DERRIERE: f32 = 45.0;
const DE_COTE: f32 = 18.0;

/// Un aéronef qui rejoint un ravitailleur, ou qui y fait le plein.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RendezVous {
    /// Numéro du ravitailleur.
    pub ravitailleur: u32,
    /// Tuyau qui lui est donné.
    pub tuyau: u8,
    /// Au contact : tenu derrière lui.
    pub contact: bool,
}

/// Ceux qui se ravitaillent en vol, par leur numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct EnRavitaillement(pub BTreeMap<u32, RendezVous>);

/// Un ravitailleur en l'air, disponible.
#[derive(Debug, Clone, Copy)]
struct EnVol {
    pos: Pos,
    hauteur: f32,
    cap: f32,
    tuyaux: u8,
    debit: f32,
    /// Ce qu'il peut encore donner (L).
    reste: f32,
    carburant: beta1_common::catalogue::IdRessource,
}

impl EnVol {
    /// La place derrière lui, au bout de ce tuyau.
    fn place(&self, tuyau: u8) -> Pos {
        let cote = (f32::from(tuyau) - f32::from(self.tuyaux - 1) / 2.0) * 2.0 * DE_COTE;
        let (s, c) = self.cap.sin_cos();
        self.pos.offset([-c * DERRIERE - s * cote, -s * DERRIERE + c * cote])
    }
}

/// Le ravitailleur qu'est cet aéronef, s'il en est un et qu'il peut donner.
fn en_vol(t: &TypeAeronef, v: &Vol, r: &Reservoir, o: &OrdreVol) -> Option<EnVol> {
    let x = t.ravitailleur?;
    let reste = r.0 - GARDE * t.reservoir;
    let dispo = v.en_l_air() && (*o == OrdreVol::Tenir || o.patrouille()) && reste > 0.0;
    let (pos, hauteur, cap) = (v.pos, v.hauteur, v.cap);
    dispo.then_some(EnVol { pos, hauteur, cap, tuyaux: x.tuyaux, debit: x.debit, reste, carburant: t.carburant })
}

/// Peut-il se dérouter vers un ravitailleur ? Ni sur un axe de frappe, ni près de se poser, ni en largage.
fn deroutable(t: &TypeAeronef, v: &Vol, o: &OrdreVol, avion: Option<&Avion>) -> bool {
    let libre = match o {
        OrdreVol::Patrouiller { .. } | OrdreVol::Passer { .. } | OrdreVol::Tenir => true,
        OrdreVol::Frapper { .. } => !avion.and_then(|a| a.frappe.as_ref()).is_some_and(|f| f.sur_axe),
        OrdreVol::Poser { but } => v.pos.distance(*but) > PRES_DU_BUT,
        OrdreVol::Debarquer | OrdreVol::Apponter { .. } | OrdreVol::Larguer { .. } | OrdreVol::Treuiller { .. } => {
            false
        }
    };
    t.perche && v.en_l_air() && libre
}

/// Qui se ravitaille, et chez qui (phase Decision, après les décisions de vol, dont il corrige la vitesse) : ceux qui
/// rejoignent un ravitailleur, et lui qui les attend.
#[allow(clippy::type_complexity)]
pub(super) fn rejoindre(
    catalogue: Res<Catalogue>,
    mut aeronefs: Query<(&Aeronef, &mut Vol, &Reservoir, &OrdreVol, Option<&Avion>)>,
    mut en_cours: ResMut<EnRavitaillement>,
) {
    let mut ravitailleurs: BTreeMap<u32, EnVol> = BTreeMap::new();
    for (a, v, r, o, _) in &aeronefs {
        if let Some(x) = catalogue.aeronef(a.genre).and_then(|t| en_vol(t, v, r, o)) {
            ravitailleurs.insert(a.numero, x);
        }
    }
    if ravitailleurs.is_empty() {
        if !en_cours.0.is_empty() {
            en_cours.0.clear();
        }
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    // Ceux qui y sont déjà gardent leur tuyau, jusqu'au plein.
    let mut suivants: BTreeMap<u32, RendezVous> = BTreeMap::new();
    let mut candidats = Vec::new();
    for (a, v, r, o, avion) in &liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        if ravitailleurs.contains_key(&a.numero) || !deroutable(t, v, o, *avion) || r.0 >= t.reservoir * PLEIN {
            continue;
        }
        match en_cours.0.get(&a.numero).filter(|x| ravitailleurs.contains_key(&x.ravitailleur)) {
            Some(x) => {
                suivants.insert(a.numero, *x);
            }
            None if r.0 <= t.reservoir * SEUIL => candidats.push((a.numero, v.pos, r.0, t)),
            None => {}
        }
    }
    for (numero, pos, carburant, t) in candidats {
        let portee = DETOUR * carburant / t.consommation.max(1e-3) * t.vitesse;
        let libre = |n: u32, x: &EnVol| {
            (0..x.tuyaux).find(|&k| !suivants.values().any(|y| (y.ravitailleur, y.tuyau) == (n, k)))
        };
        let choix = ravitailleurs
            .iter()
            .filter(|(_, x)| x.carburant == t.carburant && x.pos.distance(pos) <= portee)
            .filter_map(|(&n, x)| Some((x.pos.distance(pos), n, libre(n, x)?)))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if let Some((_, ravitailleur, tuyau)) = choix {
            info!(numero, "aéronef : va se ravitailler en vol auprès de {ravitailleur}");
            suivants.insert(numero, RendezVous { ravitailleur, tuyau, contact: false });
        }
    }
    // Allure et hauteur de chaque ravitailleur : celles du plus lent et du plus bas de ceux qui arrivent.
    let mut allures: BTreeMap<u32, (f32, f32)> = BTreeMap::new();
    for (a, v, ..) in &mut liste {
        let Some((x, t)) = suivants.get_mut(&a.numero).zip(catalogue.aeronef(a.genre)) else { continue };
        let Some(r) = ravitailleurs.get(&x.ravitailleur) else { continue };
        let place = r.place(x.tuyau);
        // Au contact par l'arrière seulement : croisé de face, il fait d'abord demi-tour.
        x.contact |= v.pos.distance(place) <= CONTACT && (v.cap - r.cap).cos() >= ALIGNE;
        v.vitesse = vers(v.pos, place, t.vitesse);
        let hauteur = r.hauteur.min(t.hauteur_croisiere);
        v.vz = vers_la_hauteur(t, v, hauteur);
        if v.pos.distance(r.pos) <= ATTENTION {
            let e = allures.entry(x.ravitailleur).or_insert((f32::INFINITY, f32::INFINITY));
            *e = (e.0.min(t.vitesse * ALLURE), e.1.min(t.hauteur_croisiere));
        }
    }
    for (a, v, ..) in &mut liste {
        let Some((&(allure, hauteur), t)) = allures.get(&a.numero).zip(catalogue.aeronef(a.genre)) else { continue };
        let Some(f) = &t.voilure_fixe else { continue };
        let n = v.vitesse[0].hypot(v.vitesse[1]);
        let k = allure.clamp(f.vitesse_min, t.vitesse) / n.max(1e-3);
        if k < 1.0 {
            v.vitesse = v.vitesse.map(|x| x * k);
        }
        v.vz = vers_la_hauteur(t, v, hauteur.min(t.hauteur_croisiere));
    }
    if en_cours.0 != suivants {
        en_cours.0 = suivants;
    }
}

/// Tient au bout de leur tuyau ceux qui sont au contact, et passe le carburant (phase Mouvement, après les vols).
pub(super) fn remplir(
    catalogue: Res<Catalogue>,
    en_cours: Res<EnRavitaillement>,
    mut aeronefs: Query<(&Aeronef, &mut Vol, &mut Reservoir, Option<&mut Avion>)>,
) {
    if !en_cours.0.values().any(|x| x.contact) {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (a, ..))| (a.numero, k)).collect();
    for (numero, x) in en_cours.0.iter().filter(|(_, x)| x.contact) {
        let (Some(&i), Some(&j)) = (index.get(numero), index.get(&x.ravitailleur)) else { continue };
        let types = [i, j].map(|k| catalogue.aeronef(liste[k].0.genre));
        let [Some(t), Some(tr)] = types else { continue };
        let (_, vr, rr, ar) = &liste[j];
        let Some(r) = en_vol(tr, vr, rr, &OrdreVol::Tenir) else { continue };
        let allure = ar.as_ref().map_or(0.0, |a| a.vitesse);
        let marche = vr.elan.vitesse;
        let (_, v, reservoir, avion) = &mut liste[i];
        let place = r.place(x.tuyau);
        let d = v.pos.vector_to(place);
        let n = d[0].hypot(d[1]);
        let pas = (allure + RAPPROCHEMENT) * DT;
        v.pos = if n <= pas { place } else { v.pos.offset([d[0] / n * pas, d[1] / n * pas]) };
        v.cap = r.cap;
        (v.elan.vitesse, v.elan.lacet) = (marche, 0.0);
        if let Some(a) = avion {
            a.vitesse = allure;
        }
        if v.pos.distance(place) > EN_PLACE || (v.hauteur - r.hauteur).abs() > MEME_HAUTEUR {
            continue;
        }
        let q = (r.debit * DT).min(t.reservoir - reservoir.0).min(r.reste).max(0.0);
        reservoir.0 += q;
        liste[j].2.0 -= q;
    }
}

crate::etat::format::sauver_newtype!(EnRavitaillement);
crate::etat::format::sauver_struct!(RendezVous { ravitailleur, tuyau, contact });

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::catalogue::IdRessource;

    #[test]
    fn chacun_sa_place() {
        let pos = Pos::new(300, 300, 0.0, 0.0);
        let x = |tuyaux, cap| EnVol {
            pos,
            hauteur: 6000.0,
            cap,
            tuyaux,
            debit: 20.0,
            reste: 1000.0,
            carburant: IdRessource(0),
        };
        // Vers l'est : derrière, c'est à l'ouest ; deux tuyaux se partagent les côtés, un seul est dans l'axe.
        let v = |r: &EnVol, k| pos.vector_to(r.place(k));
        let deux = x(2, 0.0);
        assert!((v(&deux, 0)[0] + DERRIERE).abs() < 0.01 && (v(&deux, 0)[1] + DE_COTE).abs() < 0.01);
        assert!((v(&deux, 1)[1] - DE_COTE).abs() < 0.01);
        assert!(v(&x(1, 0.0), 0)[1].abs() < 0.01);
        // Vers le nord : au sud.
        assert!((v(&x(1, std::f32::consts::FRAC_PI_2), 0)[1] + DERRIERE).abs() < 0.01);
    }
}
