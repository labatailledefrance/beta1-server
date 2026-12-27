//! Feu des dépôts (A-06, D-05) : un dépôt au sol ou bâti que des flammes touchent prend feu s'il a de quoi brûler
//! ([`crate::incendies::objets`]) : carburants, bois, tissus, vivres. Chaque ressource perd chaque minute la part que dit
//! le catalogue, vrac, caisses et palettes ; un conteneur fermé protège ce qu'il contient. Les stocks d'un lieu ou d'une
//! mairie sont dans ses murs, ceux d'un navire dans sa coque : ils ne brûlent pas.

use beta1_common::catalogue::IdRessource;
use bevy::prelude::*;

use super::emballage::Parts;
use super::{Depot, Ferme};
use crate::catalogue::Catalogue;
use crate::incendies::objets::{Contact, Embrasement, Foyers, MINUTES, Objet, ObjetEnFeu};

/// Rayon d'un tas de stocks (m).
const RAYON: f32 = 4.0;
/// Quantité sous laquelle une ressource n'entretient plus un feu, et finit de brûler.
const RESTE: f32 = 1.0;

/// Dépôts en feu, par numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct EnFeu(pub Foyers);

crate::etat::format::sauver_newtype!(EnFeu);

/// Ce qui brûle dans un dépôt : ressources, et leur part perdue par minute.
fn combustibles(catalogue: &Catalogue, d: &Depot) -> Vec<(IdRessource, f32)> {
    if d.lieu.is_some() || d.mairie || d.navire.is_some() {
        return Vec::new();
    }
    let part = |&(r, q): &(IdRessource, f32)| {
        let feu = catalogue.ressource(r).map(|t| t.feu).filter(|f| *f > 0.0 && q >= RESTE)?;
        Some((r, feu))
    };
    d.stock.lots.iter().filter_map(part).collect()
}

impl Depot {
    /// La part `part` de `r` brûle, sous toutes ses formes ; ce qui n'entretient plus le feu finit de brûler.
    fn consumer(&mut self, r: IdRessource, part: f32) {
        let p = self.parts(r);
        let f = if p.total() * (1.0 - part) < RESTE { 1.0 } else { part };
        self.retirer_parts(r, Parts { vrac: p.vrac * f, caisses: p.caisses * f, palettes: p.palettes * f });
    }
}

/// Les dépôts prennent feu, brûlent et s'éteignent.
pub(super) fn bruler(
    mut contact: Contact,
    catalogue: Res<Catalogue>,
    mut feux: ResMut<EnFeu>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
    mut en_feu: MessageWriter<ObjetEnFeu>,
) {
    let tous = || {
        let brulables = depots.iter().filter(|d| !combustibles(&catalogue, d).is_empty());
        brulables.map(|d| Objet { numero: d.numero, pos: d.pos, rayon: RAYON }).collect()
    };
    if !contact.suivre(&mut feux.0, Embrasement::Depots, tous) {
        return;
    }
    for mut d in depots.iter_mut().filter(|d| feux.0.contient(d.numero)) {
        for (r, par_minute) in combustibles(&catalogue, &d) {
            d.consumer(r, par_minute * MINUTES);
        }
        en_feu.write(ObjetEnFeu { pos: d.pos, rayon: RAYON });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::{Pos, TileId};

    #[test]
    fn un_feu_consume_vrac_et_palettes_puis_finit() {
        let r = IdRessource(3);
        let mut d = Depot::au_sol(1, Pos { tile: TileId { ix: 1, iy: 1 }, local: [0.0; 2] }, vec![]);
        d.ajouter_parts(r, Parts { vrac: 100.0, caisses: 0.0, palettes: 300.0 });
        d.consumer(r, 0.1);
        let p = d.parts(r);
        assert!((p.vrac - 90.0).abs() < 1e-3 && (p.palettes - 270.0).abs() < 1e-3, "{p:?}");
        d.consumer(r, 0.999);
        assert_eq!(d.quantite(r), 0.0, "il en restait moins d'une unité");
    }
}
