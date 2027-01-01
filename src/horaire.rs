//! L'horaire de la seconde (A-02) : à quel tick de la seconde passe chacun des travaux périodiques qui pèsent.
//!
//! Tous au même tick, ils le faisaient durer deux à trois fois un tick ordinaire, chaque seconde, et bien plus toutes
//! les cinq et dix secondes : comme des tâches cron toutes réglées sur la minute pile. Chacun a son rang ici, pour les
//! voir d'un coup d'œil, et passe quand [`a_son_tour`](crate::app::a_son_tour) le dit. Une période de plusieurs
//! secondes garde le même rang : jamais deux travaux lourds au même tick.
//!
//! Le rang 0, la seconde ronde, est à tous ceux qui ne pèsent rien ou qui s'enchaînent d'un domaine à l'autre (énergie,
//! production, incendies) ; le 10 au second champ de poursuite des zombies. Un message ne vit que deux ticks : qui en
//! lit un d'un travail périodique passe au même tick que lui. L'état part aux joueurs aux ticks pairs : une vue qu'il
//! emporte a un rang pair.

/// La vue contrôle : zombies et corps de chaque commune.
pub const CONTROLE: u64 = 1;
/// Relevé des transports envoyé aux joueurs.
pub const TRANSPORTS: u64 = 2;
/// Ce qui est à bord, envoyé aux joueurs : deux fois par seconde, avec les transports puis dix ticks plus tard, loin des
/// deux ticks les plus chargés.
pub const BORD: u64 = TRANSPORTS;
/// Ce que les joueurs voient de loin, toutes les deux secondes : densités, positions, communes, feux, corps.
pub const LOINTAIN: u64 = NOYADE;
/// Munitions que demandent les unités à l'arrêt.
pub const MUNITIONS: u64 = FUITE;
/// Rues sécurisées.
pub const SECURITE: u64 = 3;
/// Groupements tactiques qui oublient leurs morts.
pub const GROUPEMENTS: u64 = SECURITE;
/// Dépôts et embarqués envoyés aux joueurs.
pub const DEPOTS: u64 = 4;
/// Chantiers : leur emprise, leurs matériaux.
pub const CHANTIERS: u64 = 5;
/// Parcours des formations.
pub const PARCOURS: u64 = 6;
/// Soutes des navires.
pub const SOUTES: u64 = 7;
/// Organigramme : sa vue, et les dispositifs qui se resserrent.
pub const ORGANIGRAMME: u64 = 8;
/// Troupes qui rejoignent leurs véhicules.
pub const MOTORISES: u64 = 9;
/// Relevé des métriques.
pub const RELEVE: u64 = 11;
/// Mise à l'abri de la météo.
pub const ABRI: u64 = 12;
/// Quais, navettes, fret des navires et des trains : un arrêt s'annonce aux quais, qui répondent aussitôt.
pub const QUAIS: u64 = 13;
/// Photographie de l'état pour l'instantané : le travail le plus long, au moment où rien d'autre ne pèse.
pub const INSTANTANE: u64 = 14;
/// Tiles demandées autour des unités.
pub const TILES: u64 = 15;
/// Alertes : tard dans la seconde, pour dire ce qui vient de s'y passer.
pub const ALERTES: u64 = 16;
/// Lieux qui ouvrent ou ferment.
pub const LIEUX: u64 = 17;
/// Unités prises par la marée.
pub const NOYADE: u64 = 18;
/// Unités qui fuient le feu.
pub const FUITE: u64 = 19;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::secondes;
    use crate::reseau::etat::PERIODE_ETAT;

    #[test]
    fn chacun_a_son_tick() {
        let mut rangs = [
            CONTROLE,
            TRANSPORTS,
            SECURITE,
            DEPOTS,
            CHANTIERS,
            PARCOURS,
            SOUTES,
            ORGANIGRAMME,
            MOTORISES,
            RELEVE,
            ABRI,
            QUAIS,
            INSTANTANE,
            TILES,
            ALERTES,
            LIEUX,
            NOYADE,
            FUITE,
        ];
        rangs.sort_unstable();
        assert!(rangs.windows(2).all(|x| x[0] < x[1]), "{rangs:?}");
        assert!(rangs[0] > 0 && rangs[rangs.len() - 1] < secondes(1) && !rangs.contains(&(secondes(1) / 2)));
        assert!(
            [ALERTES, BORD, DEPOTS, LOINTAIN, ORGANIGRAMME, TRANSPORTS].iter().all(|r| r.is_multiple_of(PERIODE_ETAT))
        );
    }
}
