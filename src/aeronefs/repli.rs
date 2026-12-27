//! Repli d'un hélicoptère en vol, sans ordre du joueur : à la réserve de carburant, ou quand il n'a plus de quoi tirer, il
//! va se poser au plus proche dépôt ouvert qui a ce qui lui manque, pont d'envol qui a un spot libre compris.

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::Pos;

use super::{Emport, OrdreVol, RESERVE};
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::logistique::Depot;
use crate::unites::Feu;

/// À moins de cela d'un dépôt, il est au-dessus (m).
const ICI: f32 = 1.0;

/// Ce qui manque à un aéronef pour poursuivre son ordre.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Manque {
    /// En mots, pour le journal.
    quoi: &'static str,
    /// Un dépôt qui a l'une de ces ressources lui suffit.
    besoins: Vec<IdRessource>,
    /// Ce qu'il fait si aucun n'en a ; `None` : il poursuit.
    sinon: Option<OrdreVol>,
}

/// Ce qui manque à un aéronef du type `t` en vol en `pos`, qui suit l'ordre `o` : du carburant d'abord. `attend` : il attend
/// un spot. Un ordre de se poser va à son terme.
pub(super) fn manque(
    catalogue: &Catalogue,
    t: &TypeAeronef,
    (o, pos, attend): (&OrdreVol, Pos, bool),
    (reservoir, feu, emport): (f32, Option<&Feu>, &Emport),
) -> Option<Manque> {
    let patrouille = o.patrouille();
    let frappe = matches!(o, OrdreVol::Frapper { .. });
    // Au treuil, il n'a pas la place de se poser ; en vol stationnaire ou entre deux points, il garde son ordre.
    let garde = matches!(o, OrdreVol::Treuiller { .. } | OrdreVol::Tenir | OrdreVol::Passer { boucle: false, .. });
    if reservoir <= t.reservoir * RESERVE && (patrouille || frappe || attend || garde) {
        return Some(Manque {
            quoi: "réserve de carburant",
            besoins: std::iter::once(t.carburant).chain(t.secours).collect(),
            sinon: (!garde).then_some(OrdreVol::Poser { but: pos }),
        });
    }
    if frappe && emport.nombre == 0 {
        let bombe = t.emport(emport.chargement).and_then(|(b, _)| catalogue.bombe(b));
        let besoins = bombe.map(|b| b.munition).into_iter().collect();
        return Some(Manque { quoi: "frappe finie", besoins, sinon: Some(OrdreVol::Tenir) });
    }
    if patrouille && feu.is_some_and(|f| f.munitions() == 0) {
        let munitions = t.armes.iter().filter_map(|x| catalogue.arme(x.dotation.arme)?.munitions.first());
        let besoins = munitions.map(|m| m.ressource).collect();
        return Some(Manque { quoi: "plus de munitions", besoins, sinon: None });
    }
    None
}

/// Les dépôts ouverts, où se replier : on les tient tous, un lieu ou une mairie ne s'ouvrant que repris.
pub(super) struct Depots<'a>(pub Vec<&'a Depot>);

impl Depots<'_> {
    /// Nouvel ordre de l'aéronef `numero`, en `pos`, à qui il manque `m` ; `None` : il poursuit le sien. `spot_libre` : le
    /// pont de ce navire a de la place.
    pub(super) fn ordre(
        &self,
        numero: u32,
        pos: Pos,
        m: &Manque,
        spot_libre: impl Fn(u32) -> bool,
    ) -> Option<OrdreVol> {
        // Au-dessus d'un dépôt, il n'y a pas trouvé de place : le suivant.
        let ailleurs = self.0.iter().filter(|d| d.pos.distance(pos) > ICI);
        let ouverts = ailleurs.filter(|d| d.navire.is_none_or(&spot_libre));
        let depot = ouverts
            .filter(|d| m.besoins.iter().any(|&r| d.disponible(r) > 0.0))
            .min_by(|x, y| x.pos.distance(pos).total_cmp(&y.pos.distance(pos)).then(x.numero.cmp(&y.numero)));
        let ordre = match depot {
            Some(d) => Some(d.navire.map_or(OrdreVol::Poser { but: d.pos }, |navire| OrdreVol::Apponter { navire })),
            None => m.sinon,
        };
        if ordre.is_some() {
            info!(numero, "aéronef : {}, {}", m.quoi, if depot.is_some() { "rentre" } else { "aucun dépôt" });
        }
        ordre
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    /// Un dépôt bâti par les joueurs vaut ceux du scénario : le plus proche l'emporte, s'il a ce qui manque.
    #[test]
    fn il_va_au_plus_proche_qui_a_ce_qui_manque() {
        let ici = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };
        let (kerosene, munitions) = (IdRessource(3), IdRessource(5));
        let depot =
            |numero: u32, x: f32, r: IdRessource| Depot::fixe(numero, ici.offset([x, 0.0]), 60.0, vec![(r, 10.0)]);
        let du_scenario = depot(0, 9_000.0, kerosene);
        let bati = Depot { construction: Some(4), ..depot(7, 2_000.0, kerosene) };
        let soute = Depot { navire: Some(30), ..depot(8, 1_000.0, kerosene) };
        let (sans, dessous) = (depot(2, 500.0, munitions), depot(3, 0.0, kerosene));
        let depots = Depots(vec![&du_scenario, &sans, &dessous, &bati, &soute]);
        let m = Manque { quoi: "essai", besoins: vec![kerosene], sinon: Some(OrdreVol::Tenir) };
        assert_eq!(depots.ordre(1, ici, &m, |_| true), Some(OrdreVol::Apponter { navire: 30 }));
        assert_eq!(depots.ordre(1, ici, &m, |_| false), Some(OrdreVol::Poser { but: bati.pos }), "pont plein");
        let rien = Manque { besoins: vec![IdRessource(9)], ..m };
        assert_eq!(depots.ordre(1, ici, &rien, |_| true), Some(OrdreVol::Tenir));
    }
}
