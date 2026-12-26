//! Le travail des colons (A-15, A-18) : le métier de chacun, et le poste qu'il tient.
//!
//! Le **métier** ne se garde nulle part : il se retrouve d'après le numéro du colon, comme une empreinte ([`metier`]).
//! Le **poste** est un bail ([`Poste`]) que renouvelle qui l'engage ([`crate::emplois`]) ; tant qu'il court, le travail
//! donne de l'expérience, qu'on garde en devenant ouvrier ou milicien.

use bevy::prelude::*;

use beta1_common::catalogue::{IdMetier, ReglesSante};
use beta1_common::rng::{hash3, uniform};

use super::{Cle, Colon, Colonies, phase};
use crate::catalogue::Catalogue;

/// Sel du tirage des métiers.
const SEL: u64 = 0x006d_6574_6965_7273;

/// Où travaille un colon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Poste {
    /// Le lieu : son indice.
    pub lieu: u32,
    /// Jusqu'à quel tick.
    pub fin: u64,
    /// C'est son métier.
    pub du_metier: bool,
}

crate::etat::format::sauver_struct!(Poste { lieu, fin, du_metier });

/// Un colon engagé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Engage {
    /// Son logement.
    pub cle: Cle,
    /// Son numéro.
    pub numero: u32,
    /// C'est son métier.
    pub du_metier: bool,
}

/// Des colons travaillent au lieu `lieu` jusqu'au tick `fin` (phase Perception, avant [`super::Vie`]).
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct Engages {
    /// Le lieu : son indice.
    pub lieu: u32,
    /// Fin de leur engagement.
    pub fin: u64,
    /// Qui.
    pub colons: Vec<Engage>,
}

/// Métier du colon `numero` ; `None` : il n'en a pas de ceux que le jeu connaît.
pub fn metier(catalogue: &Catalogue, graine: u64, numero: u32) -> Option<IdMetier> {
    catalogue.metier_de(uniform(hash3(graine, u64::from(numero), SEL)))
}

impl Colon {
    /// Ni malade, ni trop affamé ou assoiffé.
    pub fn peut_travailler(&self, r: &ReglesSante) -> bool {
        self.valide() && self.faim.max(self.soif) <= r.seuil_besoins
    }

    /// Le lieu `lieu` peut l'engager au tick `t`, dans son métier ou non (`du_metier`) : il n'a pas de poste, ou y est
    /// déjà, ou n'a ailleurs qu'un poste hors de son métier.
    pub fn libre(&self, lieu: u32, du_metier: bool, t: u64) -> bool {
        self.poste.is_none_or(|p| p.fin <= t || p.lieu == lieu || (du_metier && !p.du_metier))
    }

    /// Le lieu où il tient un poste au tick `t`.
    pub fn poste_tenu(&self, t: u64) -> Option<u32> {
        self.poste.filter(|p| p.fin > t).map(|p| p.lieu)
    }

    /// Il tient un poste au tick `t`.
    pub(super) fn travaille(&self, t: u64) -> bool {
        self.poste_tenu(t).is_some()
    }
}

/// Les colons engagés tiennent leur poste.
pub(super) fn engager(mut lus: MessageReader<Engages>, mut colonies: ResMut<Colonies>) {
    for e in lus.read() {
        for x in &e.colons {
            let dossier = colonies.phases[phase(x.cle)].get_mut(&x.cle);
            let colon = dossier.and_then(|d| d.colons.iter_mut().find(|c| c.numero == x.numero));
            if let Some(c) = colon {
                c.poste = Some(Poste { lieu: e.lieu, fin: e.fin, du_metier: x.du_metier });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::{Pos, TileId};

    use super::*;

    #[test]
    fn un_lieu_ne_prend_a_un_autre_que_les_gens_de_son_metier() {
        let au_poste = |du_metier| Colon { poste: Some(Poste { lieu: 3, fin: 100, du_metier }), ..Colon::neuf(1, 0) };
        let (novice, expert) = (au_poste(false), au_poste(true));
        assert!(Colon::neuf(1, 0).libre(4, false, 50) && novice.libre(3, false, 50));
        assert!(novice.libre(4, true, 50) && !novice.libre(4, false, 50) && !expert.libre(4, true, 50));
        let porte = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0, 0.0] };
        assert_eq!(Colon { experience: 0.5, ..expert }.leve(porte).experience, 0.5, "il la garde en se levant");
        assert!(expert.libre(4, false, 100) && expert.travaille(99) && !expert.travaille(100));
        assert_eq!((expert.poste_tenu(99), expert.poste_tenu(100)), (Some(3), None));
    }
}
