//! Départs tirés d'avance (A-14, A-15) : qui sort, quand et vers où, colon ou habitant de l'outre-mer. Leur chemin se
//! cherche ensuite.

use beta1_common::catalogue::{IdItineraire, Journee, ReglesColons};
use beta1_common::geo::{Pos, TileId};
use beta1_common::heure::{jour_legal, minuit};
use beta1_common::protocol::Sortie;

use super::TROP_LOIN;
use super::journee::{self, Trajets};
use crate::colons::Cle;

/// Où l'on va, de chez soi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum But {
    /// Au travail : l'indice du lieu.
    Lieu(u32),
    /// À la mairie de cette commune.
    Mairie(u32),
    /// Dans ce bâtiment : y travailler, ou voir ceux qui y vivent.
    Batiment(Cle),
}

/// Quelqu'un qui peut sortir de chez lui.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Habitant {
    pub(super) numero: u32,
    pub(super) metier: Option<u16>,
    /// Chez lui, et devant sa porte.
    pub(super) cle: Cle,
    pub(super) porte: Pos,
    /// Où il travaille, sa mairie, le voisin du jour.
    pub(super) buts: [Option<(But, Pos)>; 3],
}

/// Un départ tiré, qui attend son chemin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Depart {
    pub(super) cle: Cle,
    pub(super) but: But,
    /// Devant sa porte, et devant là où il va.
    pub(super) de: Pos,
    pub(super) vers: Pos,
    pub(super) numero: u32,
    pub(super) metier: Option<u16>,
    pub(super) sortie: Sortie,
    pub(super) retour: bool,
    /// Heure (ms UTC).
    pub(super) heure: i64,
}

/// Les heures dont on tire les départs.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Fenetre {
    /// De la première, comprise, à la dernière, non comprise (ms UTC).
    de: i64,
    a: i64,
    /// Il est cette heure (ms UTC) : qui est déjà arrivé ne se montre plus.
    maintenant: i64,
    /// Jours dont les sorties peuvent y tomber, et l'heure où chacun commence (ms UTC).
    jours: Vec<(i64, i64)>,
}

impl Fenetre {
    pub(super) fn new(tile: TileId, (de, a): (i64, i64), maintenant: i64) -> Fenetre {
        let zone = tile.zone();
        // La nuit d'hier finit aujourd'hui ; l'équipe de minuit part la veille.
        let jours = jour_legal(zone, de) - 1..=jour_legal(zone, a) + 1;
        Fenetre { de, a, maintenant, jours: jours.map(|j| (j, minuit(zone, j))).collect() }
    }

    /// Les jours, par leur numéro.
    pub(super) fn jours(&self) -> impl Iterator<Item = i64> + '_ {
        self.jours.iter().map(|j| j.0)
    }
}

/// À quel rythme on vit, et à quelle allure on marche.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rythme {
    pub(super) graine: u64,
    journee: Journee,
    /// Allure (m/s), et ce qu'une rue allonge un trajet à vol d'oiseau.
    marche: f32,
    detour: f32,
}

impl Rythme {
    /// Celui des règles des colons ; `None` : personne ne sort.
    pub(super) fn new(graine: u64, r: &ReglesColons) -> Option<Rythme> {
        Some(Rythme { graine, journee: r.journee?, marche: r.marche, detour: r.detour })
    }

    /// Classe d'itinéraire des rues où l'on marche.
    pub(super) fn itineraire(&self) -> IdItineraire {
        self.journee.itineraire
    }

    /// Ajoute à `departs` ceux de l'habitant `h` dans la `fenetre`, parmi ses sorties du `jour`.
    pub(super) fn tirer(&self, h: &Habitant, jour: i64, fenetre: &Fenetre, departs: &mut Vec<Depart>) {
        let Some(&(_, minuit)) = fenetre.jours.iter().find(|j| j.0 == jour) else { return };
        let duree = |k: usize| {
            let chemin = h.porte.distance(h.buts[k]?.1) * self.detour;
            (chemin <= TROP_LOIN).then_some(chemin / self.marche)
        };
        let trajets = Trajets { travail: duree(0), mairie: duree(1), voisin: duree(2) };
        for p in journee::programme(&self.journee, (self.graine, h.numero, jour), &trajets) {
            let Some(((but, vers), duree)) = h.buts[p.sortie as usize].zip(duree(p.sortie as usize)) else { continue };
            let ms = |s: f32| (f64::from(s) * 1000.0) as i64;
            let heure = minuit + ms(p.depart);
            // Le vrai chemin peut faire le double de l'estimation.
            if (fenetre.de..fenetre.a).contains(&heure) && heure + 2 * ms(duree) > fenetre.maintenant {
                let (numero, metier, sortie, retour) = (h.numero, h.metier, p.sortie, p.retour);
                departs.push(Depart { cle: h.cle, but, de: h.porte, vers, numero, metier, sortie, retour, heure });
            }
        }
    }
}
