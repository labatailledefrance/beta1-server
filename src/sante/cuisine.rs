//! La cuisine d'une tente ou d'un abri modulaire (A-17, CONSTRUCTIONS.md) : qui y loge mange chaud, tant qu'un dépôt à
//! sa portée a des vivres frais.
//!
//! La cuisine passe avant la ration : un peu avant d'entamer la sienne, une personne logée demande un repas au dépôt.
//! Servi, il la rassasie et lui rend du moral ; sans vivres frais, elle finit par manger ce qu'elle porte.

use beta1_common::catalogue::{IdRessource, ReglesSante, Repas};

use super::{Sante, jauge};

/// Le repas chaud qu'une personne demande au dépôt, si elle est `logee` et commence à avoir faim.
pub(super) fn commander(r: &ReglesSante, chaud: Option<Repas>, logee: bool, s: &Sante) -> Option<Repas> {
    chaud.filter(|_| logee && s.faim > r.faim_cuisine)
}

/// Range ce qu'une personne qui mange des `repas` a `recu` à manger : un repas chaud se mange aussitôt ; le reste va
/// dans son inventaire. Un civil porte les vivres que sert la cuisine : il ne s'attable que `logee`.
pub(super) fn servir(
    r: &ReglesSante,
    (repas, chaud): (Option<Repas>, Option<Repas>),
    logee: bool,
    recu: impl Fn(IdRessource) -> Option<f32>,
    s: &mut Sante,
) {
    let en_repas = |x: Repas| recu(x.ressource).unwrap_or(0.0) / x.quantite;
    let du_sac = |x: Repas| repas.is_some_and(|y| y.ressource == x.ressource);
    let mut a_ranger = repas.map_or(0.0, en_repas);
    if let Some(x) = chaud.filter(|x| (logee || !du_sac(*x)) && s.faim > r.faim_cuisine) {
        // À moitié servi, il apaise la moitié de la faim.
        let part = en_repas(x).min(1.0);
        s.faim *= 1.0 - part;
        jauge(&mut s.moral, r.moral_repas_chaud * part);
        if du_sac(x) {
            a_ranger -= part;
        }
    }
    s.provisions.rations += a_ranger;
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATION: IdRessource = IdRessource(0);
    const FRAIS: IdRessource = IdRessource(1);
    const CHAUD: Repas = Repas { ressource: FRAIS, quantite: 2.0 };

    fn regles() -> ReglesSante {
        ReglesSante { faim_cuisine: 0.4, moral_repas_chaud: 0.1, ..ReglesSante::uniformes(RATION, 0.0) }
    }

    fn affamee() -> Sante {
        Sante { faim: 0.45, moral: 0.5, ..Sante::neuve(None) }
    }

    /// Faim, moral et repas portés après avoir reçu `kg` de vivres frais.
    fn apres(repas: Repas, logee: bool, kg: f32) -> [f32; 3] {
        let mut s = affamee();
        servir(&regles(), (Some(repas), Some(CHAUD)), logee, |r| (r == FRAIS).then_some(kg), &mut s);
        [s.faim, s.moral, s.provisions.rations].map(|x| (x * 1000.0).round() / 1000.0)
    }

    #[test]
    fn logee_et_un_peu_affamee_elle_demande_un_repas() {
        let commande = |logee, faim| commander(&regles(), Some(CHAUD), logee, &Sante { faim, ..Sante::neuve(None) });
        assert_eq!([commande(true, 0.45), commande(false, 0.45), commande(true, 0.3)], [Some(CHAUD), None, None]);
    }

    #[test]
    fn un_soldat_s_attable_et_garde_ses_rations() {
        let ration = Repas { ressource: RATION, quantite: 1.0 };
        assert_eq!(apres(ration, true, 2.0), [0.0, 0.6, 0.0]);
        assert_eq!(apres(ration, true, 1.0), [0.225, 0.55, 0.0], "à moitié servi");
        assert_eq!(apres(ration, true, 0.0), [0.45, 0.5, 0.0], "rien dans la marmite");
    }

    #[test]
    fn un_civil_range_ce_qu_il_ne_mange_pas() {
        // Deux repas pour son sac et un servi chaud ; dehors, tout va dans le sac.
        assert_eq!(apres(CHAUD, true, 6.0), [0.0, 0.6, 2.0]);
        assert_eq!(apres(CHAUD, false, 4.0), [0.45, 0.5, 2.0]);
    }
}
