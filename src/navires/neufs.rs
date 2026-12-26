//! Navires neufs (A-09) : un chantier naval les a montés, ils sont mis à flot au mouillage sûr le plus proche, à la portée
//! que dit la recette. Tant qu'il n'y en a pas de libre, le chantier garde le navire et redemande ([`EnginAPlacer`]).

use bevy::prelude::*;

use beta1_common::catalogue::{Engin, IdRecette, NavireInitial};
use beta1_common::geo::Pos;

use super::{ECART_MOUILLAGE, Nage, NaviresEnAttente};
use crate::catalogue::Catalogue;
use crate::navigation::route::mouillage;
use crate::navigation::{Carte, Gabarit};
use crate::production::{EnginAPlacer, EnginPlace};

/// Rang d'un navire que le scénario ne connaît pas : il n'a pas de nom.
const SANS_RANG: u16 = u16::MAX;

/// Donne aux navires finis à ce tick leur mouillage : ils y sont mis à flot avec ceux du scénario, juste après.
pub(super) fn lancer(
    (catalogue, carte): (Res<Catalogue>, Res<Carte>),
    a_flot: Query<&Nage>,
    mut finis: MessageReader<EnginAPlacer>,
    mut places: MessageWriter<EnginPlace>,
    mut attente: ResMut<NaviresEnAttente>,
) {
    if finis.is_empty() {
        return;
    }
    let mut pris: Vec<Pos> = a_flot.iter().map(|n| n.pos).collect();
    for f in finis.read() {
        let Some(neuf) = catalogue.recette(IdRecette(f.recette)).and_then(|r| r.engin) else { continue };
        let Engin::Navire(genre) = neuf.quoi else { continue };
        let Some(t) = catalogue.navire(genre) else { continue };
        let ecart = f64::from(t.longueur * ECART_MOUILLAGE);
        let place = mouillage(&carte.0, Gabarit::de(t), f.pos, &pris, ecart);
        let Some(position) = place.filter(|p| p.distance(f.pos) <= neuf.portee) else { continue };
        pris.push(position);
        let navire = NavireInitial {
            genre,
            position,
            cap: 0,
            porteur: None,
            nom: String::new(),
            stocks: Vec::new(),
            aviation: Vec::new(),
            colons: 0,
            groupe: None,
        };
        attente.0.push((SANS_RANG, navire));
        places.write(EnginPlace { lieu: f.lieu, equipage: neuf.equipage });
        info!("navire neuf ({}) mis à flot", t.id);
    }
}
