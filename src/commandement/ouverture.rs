//! Ordres du départ (G-06) : la partie s'ouvre avec ses patrouilles, ses gardes et ses navettes à l'œuvre.
//!
//! Le scénario les donne à ce qu'il pose ; ce qu'ils visent (tour de guet, site de corps, dépôt) y est désigné par un
//! point, faute de numéro avant le premier tick. À [`TICK`], quand tout est posé, chacun devient un ordre ordinaire, comme
//! si un joueur l'avait donné : le premier venu le remplace.
//!
//! Tirés du scénario à chaque lancement et donnés à un tick fixé, ils ne sont pas de l'état : une partie reprise avant ce
//! tick les retrouve, reprise après, elle les a déjà reçus.

use bevy::prelude::*;

use beta1_common::catalogue::{ConsigneInitiale, Destinataire, Scenario};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, Destination};

use super::{Cible, OrdreRecu};
use crate::app::{Tick, secondes};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::logistique::Depot;

/// Tick où ils sont donnés : les tiles du départ sont lues, tout y est posé.
pub const TICK: u64 = secondes(5);

/// Les ordres du départ : (formation, consigne), dans l'ordre du scénario.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Ouverture(pub Vec<(u32, ConsigneInitiale)>);

/// Numéros des formations que pose le scénario, dans son ordre.
#[derive(Debug, Default)]
pub(super) struct Posees {
    /// Groupes navals et patrouilles : leur numéro est leur rang.
    pub constitues: u32,
    /// Celle de chaque groupe ad hoc.
    pub groupes: Vec<u32>,
    /// Celle de chaque formation, puis celles des groupes qu'elle pose.
    pub formations: Vec<(Option<u32>, Vec<u32>)>,
}

impl Posees {
    fn numero(&self, qui: Destinataire) -> Option<u32> {
        match qui {
            Destinataire::Groupe(n) => self.groupes.get(usize::from(n)).copied(),
            Destinataire::Formation(n) => self.formations.get(usize::from(n))?.0,
            Destinataire::Place(n, k) => self.formations.get(usize::from(n))?.1.get(usize::from(k)).copied(),
            Destinataire::Constitue(n) => Some(u32::from(n)).filter(|n| *n < self.constitues),
        }
    }

    /// Les ordres de `scenario`, adressés à ces formations.
    pub fn ordres(&self, scenario: &Scenario) -> Ouverture {
        Ouverture(scenario.ordres.iter().filter_map(|o| Some((self.numero(o.qui)?, o.consigne.clone()))).collect())
    }
}

/// C'est l'heure des ordres du départ, et il y en a.
pub(super) fn heure(tick: Res<Tick>, ouverture: Res<Ouverture>) -> bool {
    tick.0 == TICK && !ouverture.0.is_empty()
}

/// Le plus proche de `p` ; à égalité, le plus petit numéro.
fn le_plus_proche(p: Pos, liste: impl Iterator<Item = (u32, Pos)>) -> Option<u32> {
    liste.map(|(n, q)| (p.distance(q), n)).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_, n)| n)
}

/// Donne les ordres du départ. Celui qui vise ce que le scénario n'a pas est perdu, et le journal le dit.
pub(super) fn donner(
    catalogue: Res<Catalogue>,
    ouverture: Res<Ouverture>,
    constructions: Query<&Construction>,
    depots: Query<&Depot>,
    mut ordres: MessageWriter<OrdreRecu>,
) {
    let batie = |p: Pos, est: fn(&beta1_common::catalogue::TypeConstruction) -> bool| {
        let types = constructions.iter().filter(|c| c.batie() && catalogue.construction(c.genre).is_some_and(est));
        le_plus_proche(p, types.map(|c| (c.numero, c.pos)))
    };
    let depot = |p: Pos| le_plus_proche(p, depots.iter().map(|d| (d.numero, d.pos)));
    for (formation, consigne) in &ouverture.0 {
        let consigne = match consigne {
            ConsigneInitiale::Telle(c) => Some(c.clone()),
            ConsigneInitiale::Poster(p) => {
                batie(*p, |t| t.poste.is_some()).map(|construction| Consigne::Poster { construction })
            }
            ConsigneInitiale::TraiterCorps(p) => {
                batie(*p, |t| t.traitement.is_some()).map(|site| Consigne::TraiterCorps { site })
            }
            ConsigneInitiale::Navette { de, ressource, vers } => depot(*de).zip(depot(*vers)).map(|(de, vers)| {
                let vers = Destination::Depot(vers);
                Consigne::Charger { depot: de, ressource: ressource.0, quantite: 0.0, vers, navette: true }
            }),
        };
        match consigne {
            Some(consigne) => {
                ordres.write(OrdreRecu { origine: 0, cible: Cible::Formation(*formation), consigne });
            }
            None => warn!(formation, "scénario : un ordre du départ vise ce qui n'est pas là"),
        }
    }
}
