//! Équipages des engins neufs (A-09) : un engin sorti d'usine part avec des gens de sa garnison, qui cessent d'être des
//! unités à pied. L'équipage d'un véhicule, d'un aéronef ou d'un navire est compté avec lui.

use bevy::prelude::*;

use super::{Mobile, Planifications, Unite, garnisons};
use crate::catalogue::Catalogue;
use crate::lieux::Lieux;
use crate::production::EquipagePris;
use crate::sante::Sante;

/// Les derniers arrivés de la garnison montent à bord : ceux des plus grands numéros. Ce qu'ils portent part avec eux.
pub(super) fn embarquer(
    (catalogue, lieux): (Res<Catalogue>, Res<Lieux>),
    mut pris: MessageReader<EquipagePris>,
    unites: Query<(Entity, &Unite, &Mobile, Option<&Sante>)>,
    planifications: Res<Planifications>,
    mut commands: Commands,
) {
    for e in pris.read() {
        let garde = |u: &Unite, m: &Mobile, s: Option<&Sante>| {
            garnisons::gardes((&catalogue, &lieux), u, m.pos, s).any(|k| k == e.lieu)
        };
        let mut presents: Vec<(u32, Entity)> =
            unites.iter().filter(|(_, u, m, s)| garde(u, m, *s)).map(|(x, u, ..)| (u.numero, x)).collect();
        presents.sort_unstable_by_key(|x| std::cmp::Reverse(x.0));
        for &(numero, entite) in presents.iter().take(e.nombre.into()) {
            planifications.oublier(numero);
            commands.entity(entite).despawn();
        }
        info!(
            "{} : {} personnes pour l'équipage d'un engin neuf",
            lieux.nom(e.lieu),
            presents.len().min(e.nombre.into())
        );
    }
}
