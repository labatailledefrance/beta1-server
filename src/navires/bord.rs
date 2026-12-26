//! Armes de bord des navires (D-02) : mitrailleuses et petits canons, qui tirent seuls sur les zombies à leur portée, chacun
//! dans son secteur ([`crate::unites::combat`]).
//!
//! Un navire armé, à l'arrêt ou en patrouille, réveille la côte qu'ils battent : à terre, une tile inerte n'a pas de
//! zombies à viser. En route, il passe sans la réveiller. Leurs munitions se refont avec ses pleins ([`super::soutes`]).

use std::collections::BTreeSet;

use bevy::prelude::*;

use beta1_common::catalogue::{IdRessource, TypeNavire};
use beta1_common::geo::TileId;

use super::{Nage, Navire, OrdreNavire};
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::logistique::ajouter;
use crate::navigation::Carte;
use crate::navigation::carte::Nature;
use crate::tiles::{ActiverTile, PERIODE_DEMANDE};
use crate::unites::combat::Feu;
use crate::unites::tiles_autour;

/// Ajoute les armes de bord au plugin des navires.
pub(super) fn brancher(app: &mut App) {
    app.add_systems(FixedUpdate, veiller.in_set(Phase::Decision).after(crate::aeronefs::Pilotage));
}

/// Les armes de bord d'un navire de ce type, pleines ; `None` : il n'en a pas.
pub(super) fn armement(t: &TypeNavire, cap: f32) -> Option<Feu> {
    (!t.armes.is_empty()).then(|| Feu::new(t.armes.iter().map(|x| x.dotation.coups), cap))
}

/// Ce qui manque à ses armes de bord pour refaire leur dotation, ressources croissantes.
pub(super) fn manque(catalogue: &Catalogue, t: &TypeNavire, feu: Option<&Feu>) -> Vec<(IdRessource, f32)> {
    let mut lots: Vec<(IdRessource, f32)> = Vec::new();
    for (x, e) in t.armes.iter().zip(feu.into_iter().flat_map(|f| &f.armes)) {
        let Some(arme) = catalogue.arme(x.dotation.arme) else { continue };
        for ((m, &dotation), &porte) in arme.munitions.iter().zip(&x.dotation.coups).zip(&e.munitions) {
            if porte < dotation {
                ajouter(&mut lots, m.ressource, (dotation - porte) as f32);
            }
        }
    }
    lots
}

/// Une fois par seconde, un navire armé qui ne fait pas route demande les tiles à terre que battent ses armes ; la demande
/// renouvelle leur bail (A-01).
fn veiller(
    (tick, catalogue, carte): (Res<Tick>, Res<Catalogue>, Res<Carte>),
    navires: Query<(&Navire, &Nage, &OrdreNavire), With<Feu>>,
    mut activer: MessageWriter<ActiverTile>,
) {
    if !tick.0.is_multiple_of(PERIODE_DEMANDE) {
        return;
    }
    let mut voulues: BTreeSet<TileId> = BTreeSet::new();
    for (n, nage, ordre) in &navires {
        if nage.vitesse > 0.0 && !matches!(ordre, OrdreNavire::Patrouiller { .. }) {
            continue;
        }
        let armes = catalogue.navire(n.genre).into_iter().flat_map(|t| &t.armes);
        let portee = armes.filter_map(|x| Some(catalogue.arme(x.dotation.arme)?.portee)).fold(0.0, f32::max);
        let a_terre = |t: &TileId| carte.0.nature(*t) != Nature::Large;
        voulues.extend(tiles_autour(nage.pos, portee).into_iter().filter(a_terre));
    }
    activer.write_batch(voulues.into_iter().map(ActiverTile));
}
