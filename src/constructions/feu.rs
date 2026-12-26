//! Feu des constructions (A-06, CONSTRUCTIONS.md) : bâtie et faite de quoi brûler (toile, bois), une construction que
//! des flammes touchent prend feu ([`crate::incendies::objets`]) ; sa barre de vie se vide alors en un temps propre à
//! son type, jusqu'à sa destruction ([`super::vie`]), sauf si on l'éteint. Éteinte, elle se répare.

use bevy::prelude::*;

use super::Construction;
use crate::catalogue::Catalogue;
use crate::incendies::objets::{Contact, Embrasement, Foyers, MINUTES, Objet, ObjetEnFeu};

/// Constructions en feu, par numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct EnFeu(pub Foyers);

crate::etat::format::sauver_newtype!(EnFeu);

/// Les constructions prennent feu, brûlent et s'éteignent.
pub(super) fn bruler(
    mut contact: Contact,
    catalogue: Res<Catalogue>,
    mut feux: ResMut<EnFeu>,
    mut constructions: Query<&mut Construction>,
    mut en_feu: MessageWriter<ObjetEnFeu>,
) {
    // Bâtie, et de quoi brûler : l'objet, et le temps que le feu y met (min).
    let combustible = |c: &Construction| {
        let t = catalogue.construction(c.genre).filter(|t| c.batie() && t.solidite.feu > 0.0)?;
        let objet = Objet { numero: c.numero, pos: c.pos, rayon: (t.longueur + t.largeur) / 4.0 };
        Some((objet, t.solidite.feu))
    };
    let toutes = || constructions.iter().filter_map(|c| Some(combustible(c)?.0)).collect();
    if !contact.suivre(&mut feux.0, Embrasement::Constructions, toutes) {
        return;
    }
    for mut c in constructions.iter_mut().filter(|c| feux.0.contient(c.numero)) {
        let Some((objet, minutes)) = combustible(&c) else { continue };
        c.vie -= MINUTES / minutes;
        en_feu.write(ObjetEnFeu { pos: objet.pos, rayon: objet.rayon });
    }
}
