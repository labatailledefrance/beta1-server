//! Passe de tir d'un hélicoptère (ordre `Frapper`, D-02) : ses roquettes ou ses missiles, le long d'un axe.
//!
//! Il gagne un point en amont du premier point visé, puis avance vers le dernier. Il tire une munition sur chaque point
//! dès qu'il est à portée : il ne survole jamais ce qu'il vise. Quand il n'a plus rien à tirer, il se replie comme en
//! patrouille, vers un dépôt qui en a ([`super::repli`]).
//!
//! Un avion, lui, prend son axe de plus loin et ne ralentit pas ([`super::axe::piloter`]).

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::PhaseVol;

use super::avion::Avion;
use super::axe::{self, Frappe, scalaire};
use super::{Aeronef, Emport, OrdreVol, Vol};
use crate::catalogue::Catalogue;
use crate::frappes::Largage;

/// Élan : il prend son axe à cela en amont de la portée de ses munitions (m).
const ELAN: f32 = 200.0;
/// À moins de cela de l'axe, il le suit (m).
const COULOIR: f32 = 50.0;

/// Axe que suit un hélicoptère ; `None` : aucune passe en cours.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Passe(pub Option<Frappe>);

impl Passe {
    /// Où aller, depuis `pos`, pour tirer `nombre` munitions qui portent à `portee` m le long de l'axe `de`-`a`.
    pub(super) fn viser(&mut self, [de, a]: [Pos; 2], (nombre, portee): (u16, f32), pos: Pos) -> Pos {
        let en_cours = self.0.filter(|x| x.de == de && x.a == a);
        let mut fr = en_cours.unwrap_or_else(|| Frappe::new(de, a, pos, nombre, None));
        let rel = de.vector_to(pos);
        let ecart = (rel[0] * fr.axe[1] - rel[1] * fr.axe[0]).abs();
        // En amont du premier point, et dans l'axe : il le suit.
        fr.sur_axe |= ecart < COULOIR && scalaire(rel, fr.axe) <= 0.0;
        self.0 = Some(fr);
        let amont = -(portee + ELAN);
        if fr.sur_axe { a } else { de.offset([fr.axe[0] * amont, fr.axe[1] * amont]) }
    }
}

/// Tire (phase Mouvement, après le vol) : une munition par tick au plus, sur le premier point à portée.
pub(super) fn tirer(
    catalogue: Res<Catalogue>,
    mut aeronefs: Query<(&Aeronef, &Vol, &OrdreVol, &mut Emport, &mut Passe), Without<Avion>>,
    mut largages: MessageWriter<Largage>,
) {
    let en_passe = |o: &OrdreVol, v: &Vol| matches!(o, OrdreVol::Frapper { .. }) && v.phase == PhaseVol::Croisiere;
    let mut liste: Vec<_> = aeronefs.iter_mut().filter(|(_, v, o, ..)| en_passe(o, v)).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, _, emport, passe) in &mut liste {
        let Some(mut fr) = passe.0.filter(|x| x.sur_axe) else { continue };
        let bombe = catalogue.aeronef(a.genre).and_then(|t| t.emport(emport.chargement)).map(|(b, _)| b);
        let Some((b, tb)) = bombe.and_then(|b| Some((b, catalogue.bombe(b)?))) else { continue };
        let mut une = emport.nombre.min(1);
        axe::larguer(a.numero, (b, tb), v, &mut fr, &mut une, &mut largages);
        if passe.0 != Some(fr) {
            emport.nombre -= 1;
            passe.0 = Some(fr);
        }
    }
}

crate::etat::format::sauver_newtype!(Passe);

#[cfg(test)]
mod tests {
    use beta1_common::geo::TileId;

    use super::*;

    const DE: Pos = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };

    #[test]
    fn il_prend_son_axe_en_amont_puis_le_suit() {
        let a = DE.offset([600.0, 0.0]);
        let mut p = Passe::default();
        // De côté : il gagne un point en amont, plus loin que la portée.
        let entree = p.viser([DE, a], (4, 1500.0), DE.offset([0.0, 900.0]));
        assert!(entree.distance(DE.offset([-1700.0, 0.0])) < 0.01, "{entree:?}");
        assert!(!p.0.unwrap().sur_axe);
        // Arrivé, il va vers le dernier point ; ses quatre tirs se partagent l'axe.
        assert_eq!(p.viser([DE, a], (4, 1500.0), entree), a);
        let fr = p.0.unwrap();
        assert!(fr.sur_axe && fr.total == 4 && (fr.pas - 200.0).abs() < 1e-3, "{fr:?}");
        // Un peu dérouté, il garde son axe ; un autre axe commence une autre passe.
        assert_eq!(p.viser([DE, a], (2, 1500.0), DE.offset([10.0, 300.0])), a);
        assert_eq!(p.0.unwrap().total, 4);
        p.viser([a, DE], (2, 1500.0), DE.offset([0.0, 900.0]));
        assert_eq!(p.0.unwrap().total, 2);
    }

    #[test]
    fn sur_un_seul_point_il_y_va_droit() {
        let mut p = Passe::default();
        let ici = DE.offset([300.0, 400.0]);
        assert_eq!(p.viser([DE, DE], (8, 1500.0), ici), DE);
        let fr = p.0.unwrap();
        assert!(fr.sur_axe && fr.pas == 0.0 && fr.vise(7) == DE, "{fr:?}");
    }
}
