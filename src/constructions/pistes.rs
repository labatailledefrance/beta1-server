//! Pistes sommaires (B-07) : ce que font, bout à bout, les tronçons bâtis
//! ([`sommaire::assembler`](beta1_common::piste::sommaire::assembler), le même code qu'au client).
//!
//! Une piste porte le numéro de son plus ancien tronçon. Démonté, détruit ou relié à une autre piste, elle change de
//! nom : [`suivre`] le dit aux avions ([`PisteRenommee`]) et rattache de nouveau les emplacements qui en dépendent. Une
//! piste en dur, elle, ne change jamais.

use std::cmp::Reverse;

use bevy::prelude::*;

use beta1_common::emprise::Emprise;
use beta1_common::geo::Pos;
use beta1_common::piste::sommaire::{Sommaire, Troncon, assembler, autour, denivele};
use beta1_common::piste::{RefPiste, rattacher};

use super::{Construction, PERIODE};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::tiles::terrain::{Terrain, pistes_autour};

/// Les pistes sommaires du monde.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct PistesSommaires {
    /// Tous les tronçons bâtis, numéros croissants ; un tronçon seul n'est pas une piste.
    troncons: Vec<u32>,
    /// Les pistes qu'ils font.
    pub pistes: Vec<Sommaire>,
}

/// Une piste sommaire ne porte plus ce nom (phase Logistique) : elle en a un autre, ou n'existe plus.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct PisteRenommee {
    /// Ce qui la désignait.
    pub de: RefPiste,
    /// Ce qui la désigne.
    pub vers: Option<RefPiste>,
}

crate::etat::format::sauver_struct!(PistesSommaires { troncons, pistes });
crate::etat::format::sauver_struct!(PisteRenommee { de, vers });

pub(super) fn inscrire(app: &mut App) {
    app.inscrire_ressource::<PistesSommaires>("constructions.pistes")
        .inscrire_messages::<PisteRenommee>("constructions.pistes_renommees")
        .init_resource::<PistesSommaires>();
}

/// Tronçons bâtis parmi ces constructions.
fn troncons<'a>(catalogue: &Catalogue, constructions: impl Iterator<Item = &'a Construction>) -> Vec<Troncon> {
    let bati = |c: &Construction| {
        let t = catalogue.construction(c.genre).filter(|t| t.piste.is_some() && c.batie())?;
        Some(Troncon { numero: c.numero, emprise: Emprise::de(t, c.pos, c.cap) })
    };
    constructions.filter_map(bati).collect()
}

/// Une fois par seconde, les pistes que font les tronçons bâtis, et les emplacements d'avion qu'elles servent.
pub(super) fn suivre(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut constructions: Query<&mut Construction>,
    mut pistes: ResMut<PistesSommaires>,
    mut renommees: MessageWriter<PisteRenommee>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let batis = troncons(&catalogue, constructions.iter());
    let mut numeros: Vec<u32> = batis.iter().map(|t| t.numero).collect();
    numeros.sort_unstable();
    if numeros == pistes.troncons {
        return;
    }
    let neuves = assembler(batis);
    for x in &neuves {
        info!("piste sommaire {} : {:.0} m", x.troncons[0], x.piste.longueur);
    }
    renommees.write_batch(renommer(&pistes.pistes, &neuves));
    for mut c in &mut constructions {
        let Some(e) = catalogue.construction(c.genre).and_then(|t| t.emplacement) else { continue };
        if c.piste.is_some_and(|r| !r.sommaire()) {
            continue;
        }
        let proches: Vec<_> = autour(&neuves, c.pos).collect();
        let piste = rattacher(proches.iter().map(|(r, p)| (*r, p)), c.pos, &e);
        if c.piste != piste {
            c.piste = piste;
        }
    }
    *pistes = PistesSommaires { troncons: numeros, pistes: neuves };
}

/// Ce que deviennent les pistes d'`avant` qui ont perdu leur nom : celle qui a le plus de leurs tronçons, la première à
/// égalité.
fn renommer(avant: &[Sommaire], apres: &[Sommaire]) -> Vec<PisteRenommee> {
    let perdue = |x: &&Sommaire| apres.iter().all(|y| y.reference != x.reference);
    let suite = |x: &Sommaire| {
        let communs = |y: &Sommaire| y.troncons.iter().filter(|n| x.troncons.binary_search(n).is_ok()).count();
        let parentes = apres.iter().map(|y| (communs(y), y.reference)).filter(|(n, _)| *n > 0);
        parentes.max_by_key(|&(n, r)| (n, Reverse(r))).map(|(_, r)| r)
    };
    avant.iter().filter(perdue).map(|x| PisteRenommee { de: x.reference, vers: suite(x) }).collect()
}

/// Pistes où se rattacherait un emplacement en `p` : en dur, dans les tiles actives autour de lui, et sommaires, parmi
/// `toutes` les constructions.
pub(super) fn proches<'a>(
    catalogue: &Catalogue,
    p: Pos,
    terrain: impl Fn(beta1_common::geo::TileId) -> Option<&'a Terrain>,
    toutes: &[&Construction],
) -> Vec<(RefPiste, beta1_common::piste::Piste)> {
    let sommaires = assembler(troncons(catalogue, toutes.iter().copied()));
    pistes_autour(p, terrain).into_iter().chain(autour(&sommaires, p)).collect()
}

/// Le relief sous l'emprise d'un tronçon est-il trop en pente pour lui (`max` : dénivelé, m) ? Pas sans relief.
pub(super) fn en_pente<'a>(
    emprise: &Emprise,
    max: f32,
    terrain: impl Fn(beta1_common::geo::TileId) -> Option<&'a Terrain>,
) -> bool {
    denivele(emprise, |p| altitude(p, &terrain)).is_some_and(|d| d > max)
}

/// Altitude du sol en `p` (m), là où le relief est connu.
pub(super) fn altitude<'a>(p: Pos, terrain: &impl Fn(beta1_common::geo::TileId) -> Option<&'a Terrain>) -> Option<f32> {
    let p = p.normalized();
    terrain(p.tile)?.altitude(p.local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;
    use beta1_common::piste::{Piste, Rang};

    fn piste(troncons: &[u32]) -> Sommaire {
        let reference = RefPiste { tile: TileId { ix: 146, iy: 6837 }, rang: Rang::Sommaire(troncons[0]) };
        let piste = Piste { centre: [0.0; 2], axe: [1.0, 0.0], longueur: 60.0 * troncons.len() as f32, largeur: 30.0 };
        Sommaire { reference, piste, troncons: troncons.to_vec() }
    }

    #[test]
    fn une_piste_qui_perd_son_nom_garde_ses_avions() {
        let devient = |avant: &[Sommaire], apres: &[Sommaire]| {
            let v = renommer(avant, apres).into_iter();
            v.map(|x| (x.de.rang, x.vers.map(|r| r.rang))).collect::<Vec<_>>()
        };
        let (p5, r) = (piste(&[5, 6, 7, 8, 9]), Rang::Sommaire);
        // Prolongée, ou coupée sans perdre son plus ancien tronçon : elle garde son nom.
        assert_eq!(devient(std::slice::from_ref(&p5), &[piste(&[5, 6, 7, 8, 9, 12])]), []);
        assert_eq!(devient(std::slice::from_ref(&p5), &[piste(&[5, 6]), piste(&[8, 9])]), []);
        // Reliée à une plus ancienne, ou privée de son premier tronçon : elle en change.
        assert_eq!(devient(std::slice::from_ref(&p5), &[piste(&[2, 3, 5, 6, 7, 8, 9])]), [(r(5), Some(r(2)))]);
        assert_eq!(devient(std::slice::from_ref(&p5), &[piste(&[6, 7]), piste(&[8, 9])]), [(r(5), Some(r(6)))]);
        // Disparue : plus personne ne s'y pose.
        assert_eq!(devient(&[p5], &[piste(&[20, 21])]), [(r(5), None)]);
    }
}
