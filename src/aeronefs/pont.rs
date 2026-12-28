//! Ponts d'envol (UNITS.md, naval ; PHA) : un hélicoptère s'y pose sur un spot, suit le navire
//! et s'y ravitaille.
//!
//! Le pont est au catalogue du navire : sa hauteur et ses spots. L'ordre `Embarquer` donné à un
//! hélicoptère sur un navire qui en a un devient [`super::OrdreVol::Apponter`] : il réserve le
//! premier spot libre ([`SurPont`]), y vole, descend en le suivant et s'y pose. Posé, il garde
//! sa place à bord : [`suivre`] le déplace avec le navire, après celui-ci. Sans spot libre, il
//! attend en vol stationnaire à côté du navire qu'il s'en libère un ; de même, à moins d'être à sa réserve de carburant,
//! quand la mer est trop forte pour ce pont ([`Pont::agite`], A-11).
//!
//! Un navire qui traverse la haute mer (G-01) n'est plus dans les tiles : ce qui est posé sur son pont non plus
//! ([`en_haute_mer`]). Un aéronef n'y décolle pas ; en vol, il n'a plus de pont où rentrer.
//!
//! Le plein et les munitions passent par la logistique commune : la **soute d'aviation** du
//! navire est un dépôt qui le suit ([`crate::logistique::Depot::navire`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::PhaseVol;

use super::{Aeronef, OrdreVol, Vol};
use crate::catalogue::Catalogue;
use crate::meteo::Ciel;
use crate::navires::{Nage, Navire};

/// Distance à son spot sous laquelle un hélicoptère en vol descend s'y poser (m).
pub const ARRIVEE_PONT: f32 = 3.0;
/// Attente d'un spot : écart au bord du navire (m), et entre deux hélicoptères qui attendent.
const ATTENTE: f32 = 80.0;
const ECART_ATTENTE: f32 = 40.0;

/// Pont où un hélicoptère est posé, ou va se poser ; rien la plupart du temps.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SurPont(pub Option<Appontage>);

/// Une place sur un pont.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Appontage {
    /// Numéro du navire.
    pub navire: u32,
    /// Spot (rang dans ceux de son type).
    pub spot: u8,
}

crate::etat::format::sauver_struct!(Appontage { navire, spot });
crate::etat::format::sauver_newtype!(SurPont);

/// Le pont d'envol d'un navire à flot, là où il est à ce tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Pont {
    /// Milieu du navire.
    pub centre: Pos,
    /// Cap du navire (radians depuis l'est).
    pub cap: f32,
    /// Hauteur du pont (m).
    pub hauteur: f32,
    /// Position des spots.
    pub spots: Vec<Pos>,
    /// Vitesse du navire (m/s).
    pub vitesse: [f32; 2],
    /// Largeur du navire (m).
    pub(super) largeur: f32,
    /// Hauteur des vagues au-delà de laquelle rien n'y apponte (m) ; 0 : la mer ne le gêne pas.
    pub(super) mer: f32,
}

impl Pont {
    /// La mer est trop forte pour qu'on s'y pose.
    pub fn agite(&self, ciel: &Ciel) -> bool {
        ciel.meteo(self.centre).mer_forte(self.mer)
    }

    /// Premier spot libre du navire `navire` ; `pris` : les places occupées ou réservées.
    pub fn libre(&self, navire: u32, pris: &BTreeSet<Appontage>) -> Option<Appontage> {
        (0..self.spots.len() as u8).map(|spot| Appontage { navire, spot }).find(|a| !pris.contains(a))
    }

    /// Où attendre un spot, en vol stationnaire à côté du navire ; `rang` écarte ceux qui attendent.
    pub fn attente(&self, rang: usize) -> Pos {
        let (c, s) = (self.cap.cos(), self.cap.sin());
        let lateral = self.largeur / 2.0 + ATTENTE;
        let long = -(rang as f32) * ECART_ATTENTE;
        self.centre.offset([c * long - s * lateral, s * long + c * lateral])
    }
}

/// Ponts d'envol des navires à flot, par numéro de navire.
pub fn ponts<'a>(catalogue: &Catalogue, navires: impl Iterator<Item = (&'a Navire, &'a Nage)>) -> BTreeMap<u32, Pont> {
    navires
        .filter_map(|(n, x)| {
            let t = catalogue.navire(n.genre)?;
            let p = t.pont.as_ref()?;
            let (c, s) = (x.cap.cos(), x.cap.sin());
            let spots = p.spots.iter().map(|&[a, g]| x.pos.offset([c * a - s * g, s * a + c * g])).collect();
            let (hauteur, largeur, mer) = (p.hauteur, t.largeur, t.mer);
            let vitesse = [c * x.vitesse, s * x.vitesse];
            Some((n.numero, Pont { centre: x.pos, cap: x.cap, hauteur, spots, vitesse, largeur, mer }))
        })
        .collect()
}

/// Où va un hélicoptère qui se pose sur un pont, qui avance avec le navire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurLePont {
    /// Le point.
    pub pos: Pos,
    /// C'est la place qu'il a réservée ; sinon, il y attend qu'une se libère.
    pub a_sa_place: bool,
    /// Hauteur du pont (m), cap et vitesse du navire (m/s).
    pub hauteur: f32,
    pub cap: f32,
    pub vitesse: [f32; 2],
}

/// Les ponts d'envol à flot et leurs places, dans l'ordre où les aéronefs les demandent à ce tick.
pub struct Spots {
    /// Par numéro de navire.
    pub ponts: BTreeMap<u32, Pont>,
    /// Places occupées ou réservées.
    pris: BTreeSet<Appontage>,
    /// Hélicoptères qui attendent une place.
    en_attente: usize,
}

impl Spots {
    pub fn new(ponts: BTreeMap<u32, Pont>, pris: impl Iterator<Item = Appontage>) -> Spots {
        Spots { ponts, pris: pris.collect(), en_attente: 0 }
    }

    /// Un spot du pont de ce navire est libre.
    pub fn a_de_la_place(&self, navire: u32) -> bool {
        self.ponts.get(&navire).is_some_and(|p| p.libre(navire, &self.pris).is_some())
    }

    /// Une place n'est plus prise.
    pub fn rendre(&mut self, place: Option<Appontage>) {
        if let Some(p) = place {
            self.pris.remove(&p);
        }
    }

    /// Réserve un spot libre de ce pont, si la mer permet de s'y poser ou à la réserve de carburant (`a_sec`).
    pub fn reserver(&mut self, navire: u32, ciel: &Ciel, a_sec: bool) -> Option<Appontage> {
        let pont = self.ponts.get(&navire).filter(|p| a_sec || !p.agite(ciel))?;
        let place = pont.libre(navire, &self.pris)?;
        self.pris.insert(place);
        Some(place)
    }

    /// Où va sur ce pont un hélicoptère : sa `place` ; sans place, l'attente à côté du navire, chacun à son rang s'il
    /// est en vol (`en_vol`).
    pub fn but(&mut self, navire: u32, place: Option<Appontage>, en_vol: bool) -> Option<SurLePont> {
        let pont = self.ponts.get(&navire)?;
        let sur_place = |pos, a_sa_place| SurLePont {
            pos,
            a_sa_place,
            hauteur: pont.hauteur,
            cap: pont.cap,
            vitesse: pont.vitesse,
        };
        if let Some(x) = place {
            return Some(sur_place(pont.spots.get(usize::from(x.spot)).copied().unwrap_or(pont.centre), true));
        }
        self.en_attente += usize::from(en_vol);
        Some(sur_place(pont.attente(self.en_attente), false))
    }
}

/// Posé sur le pont d'un navire qui n'est pas à flot (`a_flot`, par numéro) : il traverse la haute mer avec lui.
pub fn en_haute_mer(vol: &Vol, pont: &SurPont, a_flot: impl Fn(u32) -> bool) -> bool {
    vol.phase == PhaseVol::Pose && pont.0.is_some_and(|a| !a_flot(a.navire))
}

/// Retient sur son pont un aéronef en haute mer : il n'a rien à décider, un ordre reçu là est sans objet.
pub fn retenir(vol: &Vol, ordre: &mut Mut<OrdreVol>, pont: &SurPont, ponts: &BTreeMap<u32, Pont>) -> bool {
    let retenu = en_haute_mer(vol, pont, |n| ponts.contains_key(&n));
    if retenu {
        ordre.set_if_neq(OrdreVol::Tenir);
    }
    retenu
}

/// Les hélicoptères posés sur un pont suivent leur navire (phase Mouvement, après lui).
pub fn suivre(
    catalogue: Res<Catalogue>,
    navires: Query<(&Navire, &Nage)>,
    mut aeronefs: Query<(&Aeronef, &SurPont, &mut Vol)>,
) {
    if aeronefs.iter().all(|(_, p, _)| p.0.is_none()) {
        return;
    }
    let ponts = ponts(&catalogue, navires.iter());
    for (_, p, mut v) in &mut aeronefs {
        let Some(a) = p.0.filter(|_| v.phase == PhaseVol::Pose) else { continue };
        let Some(pont) = ponts.get(&a.navire) else { continue };
        let Some(&pos) = pont.spots.get(usize::from(a.spot)) else { continue };
        if v.pos != pos || v.cap != pont.cap || v.hauteur != pont.hauteur {
            v.pos = pos;
            v.cap = pont.cap;
            v.hauteur = pont.hauteur;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premier_spot_libre_et_attente_a_cote() {
        let centre = Pos::new(120, 6826, 0.0, 0.0);
        let p = Pont {
            centre,
            cap: 0.0,
            hauteur: 15.6,
            spots: vec![centre.offset([-80.0, 8.0]), centre.offset([70.0, 8.0])],
            vitesse: [0.0; 2],
            largeur: 32.0,
            mer: 0.0,
        };
        let mut pris = BTreeSet::new();
        let a = p.libre(4, &pris).unwrap();
        assert_eq!(a, Appontage { navire: 4, spot: 0 });
        pris.insert(a);
        // Le spot d'un autre navire ne compte pas.
        pris.insert(Appontage { navire: 5, spot: 1 });
        pris.insert(p.libre(4, &pris).unwrap());
        assert_eq!(p.libre(4, &pris), None);
        // Cap à l'est : bâbord est au nord, hors du navire, et chacun a sa place.
        let v = centre.vector_to(p.attente(0));
        assert!(v[0].abs() < 1e-3 && (v[1] - 96.0).abs() < 1e-3, "{v:?}");
        assert!(p.attente(0).distance(p.attente(1)) >= 25.0);
    }
}
