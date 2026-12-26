//! Repli d'un hélicoptère en vol, sans ordre du joueur : à la réserve de carburant, ou quand il n'a plus de quoi tirer, il
//! va se poser au plus proche dépôt qui a ce qui lui manque, parmi ceux qu'on tient d'abord, pont d'envol qui a un spot
//! libre compris.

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

/// Les dépôts ouverts, où se replier.
pub(super) struct Depots<'a> {
    /// Par numéro croissant.
    pub liste: Vec<&'a Depot>,
    /// Ceux d'un numéro plus petit viennent du scénario.
    pub du_scenario: u32,
}

impl Depots<'_> {
    /// Dépôt que l'on tient : ceux du scénario, les dépôts au sol et les ponts ; pas les stocks d'avant l'effondrement, au
    /// milieu des zombies.
    fn tenu(&self, d: &Depot) -> bool {
        d.numero < self.du_scenario || d.sol || d.navire.is_some()
    }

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
        let ailleurs = self.liste.iter().filter(|d| d.pos.distance(pos) > ICI);
        let ouverts = ailleurs.filter(|d| d.navire.is_none_or(&spot_libre));
        let depot = ouverts.filter(|d| m.besoins.iter().any(|&r| d.disponible(r) > 0.0)).min_by(|x, y| {
            let [(a, b), (c, d)] = [x, y].map(|d| (!self.tenu(d), d.pos.distance(pos)));
            a.cmp(&c).then(b.total_cmp(&d)).then(x.numero.cmp(&y.numero))
        });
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
