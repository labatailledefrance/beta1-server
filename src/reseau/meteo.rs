//! Météo envoyée à un client (A-11, C-02) : celle du centre de sa vue, la prévision au même endroit, et celle de tout
//! le territoire, pour la carte. Son thread les calcule de temps en temps ; elles partent quand elles changent.

use beta1_common::geo::Pos;
use beta1_common::protocol::{MeteoLocale, PrevisionVue, ServerMessage};

use super::Shared;
use crate::meteo::{a_venir, du_territoire, locale};

/// Période du calcul de la météo et de la prévision d'un client (ticks).
const PERIODE: u64 = crate::app::secondes(5);
/// Saut de la vue qui recalcule la météo sans attendre (m).
const SAUT: f32 = 2000.0;
/// La vue a bougé de plus que cela : sa prévision est à refaire (m). La grille de la métropole, tirée d'AROME, a une
/// dizaine de kilomètres de pas.
const SAUT_PREVISION: f32 = 4_000.0;
/// Période de la météo du territoire (ticks) : une trentaine de ko pour la métropole, et le temps change lentement.
const PERIODE_TERRITOIRE: u64 = crate::app::secondes(600);

/// Ce qu'un client a déjà reçu.
#[derive(Default)]
pub(super) struct SuiviMeteo {
    /// Dernière météo envoyée, tick et lieu de son calcul.
    locale: Option<(MeteoLocale, u64, Pos)>,
    /// Dernière prévision envoyée, tick et lieu de son calcul.
    prevision: Option<(PrevisionVue, u64, Pos)>,
    /// Territoire (zone de projection) de la vue, et tick où regarder de nouveau sa météo.
    territoire: Option<(u8, u64)>,
}

impl SuiviMeteo {
    /// Ce qui a changé au tick `tick`, pour une vue centrée en `centre`.
    pub(super) fn maj(&mut self, tick: u64, centre: Pos, shared: &Shared) -> [Option<ServerMessage>; 3] {
        [self.locale(tick, centre, shared), self.prevision(tick, centre, shared), self.carte(tick, centre, shared)]
    }

    /// La météo du centre de la vue, calculée toutes les [`PERIODE`] ou quand la vue saute de plus de [`SAUT`],
    /// envoyée quand elle change.
    fn locale(&mut self, tick: u64, centre: Pos, shared: &Shared) -> Option<ServerMessage> {
        let a_calculer = self.locale.is_none_or(|(_, t, p)| tick >= t + PERIODE || p.distance(centre) > SAUT);
        if !a_calculer {
            return None;
        }
        let meteo = shared.d_apres_prevision(tick, |p, heure| locale(p, centre, heure));
        let change = self.locale.is_none_or(|(x, ..)| x != meteo);
        self.locale = Some((meteo, tick, centre));
        change.then_some(ServerMessage::Meteo { tick, meteo })
    }

    /// La prévision au centre de la vue, calculée toutes les [`PERIODE`] au même endroit, ou ailleurs quand la vue
    /// s'en est éloignée de plus de [`SAUT_PREVISION`] ; envoyée quand elle change : nouvelle échéance, nouveau run,
    /// autre lieu.
    fn prevision(&mut self, tick: u64, centre: Pos, shared: &Shared) -> Option<ServerMessage> {
        let lieu = match &self.prevision {
            Some((_, t, p)) if p.distance(centre) <= SAUT_PREVISION => {
                if tick < t + PERIODE {
                    return None;
                }
                *p
            }
            _ => centre,
        };
        let v = shared.d_apres_prevision(tick, |p, heure| a_venir(p, lieu, heure));
        let change = self.prevision.as_ref().map_or(!v.echeances.is_empty(), |(x, ..)| *x != v);
        self.prevision = Some((v.clone(), tick, lieu));
        change.then_some(ServerMessage::Prevision(v))
    }

    /// La météo du territoire de la vue, toutes les [`PERIODE_TERRITOIRE`] ou quand la vue change de territoire ; tant
    /// qu'il n'y en a pas (serveur qui démarre, haute mer), on regarde de nouveau à la [`PERIODE`] de la vue.
    fn carte(&mut self, tick: u64, centre: Pos, shared: &Shared) -> Option<ServerMessage> {
        let zone = centre.tile.zone();
        if self.territoire.is_some_and(|(z, prochain)| z == zone && tick < prochain) {
            return None;
        }
        let carte = shared.d_apres_prevision(tick, |p, heure| du_territoire(p, centre, heure));
        let periode = if carte.is_some() { PERIODE_TERRITOIRE } else { PERIODE };
        self.territoire = Some((zone, tick + periode));
        carte.map(|carte| ServerMessage::CarteMeteo { tick, carte })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use beta1_common::geo::TileId;
    use beta1_common::geodesie::{Geo, dans_zone};
    use beta1_common::meteo::{Grille, Prevision};

    use super::*;
    use crate::meteo::{HEURE_FIXE, Horloge};

    #[test]
    fn meteo_du_territoire_de_la_vue() {
        let brest = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };
        let paris = Pos { tile: TileId { ix: 652, iy: 6862 }, local: [0.0; 2] };
        let shared = Shared::default();
        shared.fixer_horloge(Horloge::default());
        let mut suivi = SuiviMeteo::default();
        let mut points = |tick, p| {
            let [_, _, carte] = suivi.maj(tick, p, &shared);
            carte.map(|m| match m {
                ServerMessage::CarteMeteo { carte, .. } => carte.points.len(),
                autre => panic!("{autre:?}"),
            })
        };
        assert_eq!(points(1, brest), None, "sans prévision, rien à dire");
        let g = Grille { sud: 41_000, ouest: -5_750, pas: 250, lignes: 43, colonnes: 64 };
        shared.publier_meteo(Some(Arc::new(Prevision::new(HEURE_FIXE, 3_600_000, 2, vec![g]).unwrap())));
        assert_eq!(points(2, brest), None, "pas avant la période");
        let t = 1 + PERIODE;
        assert_eq!(points(t, brest), Some(43 * 64));
        assert_eq!(points(t + 1, paris), None, "même territoire");
        assert_eq!(points(t + PERIODE_TERRITOIRE, paris), Some(43 * 64));
        // Outre-mer, hors de cette grille : rien ; au retour, tout de suite.
        let ailleurs = dans_zone(1, Geo { lat: 14.6, lon: -61.0 }).unwrap();
        let t = t + PERIODE_TERRITOIRE + 1;
        assert_eq!((points(t, ailleurs), points(t + 1, brest)), (None, Some(43 * 64)));
    }
}
