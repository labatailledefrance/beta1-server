//! Manipuler des corps (A-16, A-17, A-18) : ce que cette corvée coûte au moral et à la santé.
//!
//! Chaque corps ramassé use un **sac mortuaire** de qui le prend. Tant qu'il lui en reste un, il ne risque pas d'en tomber
//! malade, et son moral en souffre moins. Sans sac, il ramasse quand même. Qui n'en emporte pas (un fantassin envoyé
//! décontaminer) en prend un à la fois au dépôt à portée, une fois auprès des corps.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::Query;

use beta1_common::catalogue::ReglesSante;

use super::{H, Lue, Sante, suffit};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;

/// Une personne manipule des corps (A-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Corvee {
    /// Incinérateur ou fosse commune où elle les porte (son numéro) ; `None` : au tas de la zone
    /// qu'elle décontamine.
    pub(super) site: Option<u32>,
}

/// Ce que pèse sur le moral chaque site de traitement où travaille une des personnes `lues`
/// ([`beta1_common::catalogue::Traitement::moral`]).
pub(super) fn poids_des_sites(
    catalogue: &Catalogue,
    constructions: &Query<&Construction>,
    lues: &[Lue],
) -> BTreeMap<u32, f32> {
    let sites: BTreeSet<u32> = lues.iter().filter_map(|l| l.corps?.site).collect();
    if sites.is_empty() {
        return BTreeMap::new();
    }
    let traitement = |c: &Construction| catalogue.construction(c.genre)?.traitement;
    let siens = constructions.iter().filter(|c| sites.contains(&c.numero));
    siens.filter_map(|c| Some((c.numero, traitement(c)?.moral))).collect()
}

/// Sacs mortuaires dont a besoin tout de suite qui est auprès des corps (`corvee`) : de quoi mettre en sac le prochain.
pub(super) fn sacs_voulus(corvee: Option<Corvee>) -> f32 {
    if corvee.is_some() { 1.0 } else { 0.0 }
}

/// Il lui reste un sac : les corps qu'elle manipule ne la rendent pas malade.
pub(super) fn en_sac(s: &Sante) -> bool {
    suffit(s.provisions.sacs, 1.0)
}

/// Moral et usure que coûte une période auprès des corps, pour un site qui pèse `poids` sur le moral.
pub(super) fn peine(r: &ReglesSante, poids: f32, s: &Sante) -> (f32, f32) {
    let part = if en_sac(s) { r.moral_en_sac } else { 1.0 };
    (r.moral_corps_par_heure * poids * part * H, r.usure_corps_par_heure * part * H)
}

/// Elle a ramassé `corps` corps : autant de sacs de moins, tant qu'elle en a.
pub(super) fn user(s: &mut Sante, corps: u32) {
    s.provisions.sacs = (s.provisions.sacs - corps as f32).max(0.0);
}

#[cfg(test)]
mod tests {
    use beta1_common::catalogue::IdRessource;

    use super::*;

    #[test]
    fn un_sac_par_corps_et_moins_de_peine_tant_qu_il_en_reste() {
        let r = ReglesSante {
            moral_corps_par_heure: 0.4,
            usure_corps_par_heure: 0.2,
            moral_en_sac: 0.5,
            ..ReglesSante::uniformes(IdRessource(0), 0.0)
        };
        let mut s = Sante::neuve(None);
        s.provisions.sacs = 2.0;
        assert_eq!(peine(&r, 1.5, &s), (0.4 * 1.5 * 0.5 * H, 0.2 * 0.5 * H));
        user(&mut s, 1);
        assert!(en_sac(&s) && s.provisions.sacs == 1.0);
        user(&mut s, 3);
        assert_eq!((en_sac(&s), s.provisions.sacs), (false, 0.0));
        assert_eq!(peine(&r, 1.0, &s), (0.4 * H, 0.2 * H));
        assert_eq!((sacs_voulus(None), sacs_voulus(Some(Corvee { site: None }))), (0.0, 1.0));
    }
}
