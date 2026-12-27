//! Fret servi aux navires et aux trains (D-03) : ce qu'un dépôt cède d'un coup, tel qu'il est emballé, une fois tous les
//! autres demandeurs servis. Une [`super::Demande`] distribue une ressource, donc jamais ce qui est sur palettes ; un
//! chargement déplace des colis, conteneurs compris.

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::{Depot, Ferme, Stock};

/// Un navire, ou un train, veut charger ce stock (phase Logistique, avant [`super::Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct DemandeDeFret {
    /// Son numéro.
    pub contenant: u32,
    /// Où sont les dépôts.
    pub pos: Pos,
    /// Il puise à ceux qui sont à moins de cela, même hors de leur rayon.
    pub portee: f32,
    /// Ce qu'il en veut, tel que c'est emballé.
    pub stock: Stock,
}

/// Ce que les dépôts lui ont cédé (phase Logistique, après [`super::Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct LivraisonDeFret {
    /// Numéro du navire ou du train.
    pub contenant: u32,
    /// Jamais vide.
    pub stock: Stock,
}

/// Sert le fret, par numéro de contenant : chaque dépôt ouvert à portée, par numéro, cède ce qu'il a de ce qui est encore
/// voulu. Jamais la soute d'un navire.
pub(super) fn charger(
    mut lues: MessageReader<DemandeDeFret>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
    mut livraisons: MessageWriter<LivraisonDeFret>,
) {
    let mut demandes: Vec<&DemandeDeFret> = lues.read().collect();
    if demandes.is_empty() {
        return;
    }
    demandes.sort_by_key(|d| d.contenant);
    let mut liste: Vec<Mut<Depot>> = depots.iter_mut().filter(|d| d.navire.is_none()).collect();
    liste.sort_unstable_by_key(|d| d.numero);
    for d in demandes {
        let (mut voulu, mut stock) = (d.stock.clone(), Stock::default());
        for depot in liste.iter_mut().filter(|x| x.pos.distance(d.pos) <= x.rayon.max(d.portee)) {
            if voulu.est_vide() {
                break;
            }
            stock.absorber(depot.ceder(&mut voulu));
        }
        if !stock.est_vide() {
            livraisons.write(LivraisonDeFret { contenant: d.contenant, stock });
        }
    }
}
