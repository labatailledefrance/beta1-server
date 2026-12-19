//! Les explosions sur les unités (G-05, A-18) : le souffle des bombes sur les fantassins, l'éclair
//! et le souffle d'une explosion nucléaire sur tous les humains.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::nucleaire::Explosion;
use beta1_common::protocol::ExplosionNucleaire;

use super::{ABord, Dedans, Mobile, Planifications, Unite, est_vehicule};
use crate::catalogue::Catalogue;
use crate::explosions::{Eclair, effets_en, seuils_victimes};

/// Le souffle des explosions de ce tick tue les fantassins à pied à moins du rayon
/// létal, puis de moins en moins jusqu'au rayon de souffle (tirs amis : la zone de la
/// frappe est celle que le joueur a désignée). Les véhicules ne sont pas touchés (à venir).
pub(super) fn souffler(
    catalogue: Res<Catalogue>,
    planifications: Res<Planifications>,
    mut lues: MessageReader<crate::frappes::Explosion>,
    unites: Query<(Entity, &Unite, &Mobile), Without<ABord>>,
    mut commands: Commands,
    (mut tombes, mut pertes, mut blesses): (
        MessageWriter<crate::corps::Tombe>,
        MessageWriter<crate::sante::UnitePerdue>,
        MessageWriter<crate::sante::Blesse>,
    ),
) {
    let explosions: Vec<_> = lues.read().copied().collect();
    if explosions.is_empty() {
        return;
    }
    let mut liste: Vec<_> = unites.iter().filter(|(_, u, _)| !est_vehicule(&catalogue, u.genre)).collect();
    liste.sort_unstable_by_key(|(_, u, _)| u.numero);
    let mut tuees = std::collections::BTreeSet::new();
    for x in explosions {
        let Some(b) = catalogue.bombe(x.bombe) else { continue };
        for (e, u, m) in &liste {
            let d = x.pos.distance(m.pos);
            // Dans le rayon létal, la mort ; au-delà, jusqu'au rayon de souffle, une blessure
            // (grave près du centre, légère au bord), de moins en moins probable (A-18).
            let x_ = beta1_common::rng::uniform(beta1_common::rng::hash3(x.id, u64::from(u.numero), 11));
            if d <= b.rayon_letal {
                if tuees.insert(u.numero) {
                    planifications.oublier(u.numero);
                    commands.entity(*e).despawn();
                    tombes.write(crate::corps::Tombe { pos: m.pos, nombre: 1 });
                    pertes.write(crate::sante::UnitePerdue {
                        numero: u.numero,
                        formation: u.formation,
                        rang: u.rang,
                        pos: m.pos,
                    });
                    info!("unité {} tuée par le souffle d'une explosion à {d:.0} m", u.numero);
                }
            } else if d <= b.rayon_souffle && !tuees.contains(&u.numero) {
                let f = (b.rayon_souffle - d) / (b.rayon_souffle - b.rayon_letal).max(1e-3);
                if x_ < f {
                    blesses.write(crate::sante::Blesse { unite: u.numero, grave: x_ < f * f });
                    info!("unité {} blessée par le souffle d'une explosion à {d:.0} m", u.numero);
                }
            }
        }
    }
}

/// Humains touchés par les explosions nucléaires de ce tick : tués (décès) ou blessés, par
/// l'éclair (à découvert : pas dans un bâtiment) et par le souffle. Un humain à bord d'un véhicule
/// terrestre est là où est le véhicule, qui ne le protège pas ; à bord d'un aéronef ou d'un
/// navire, épargné.
pub(super) fn victimes(
    catalogue: Res<Catalogue>,
    mut eclairs: MessageReader<Eclair>,
    unites: Query<(&Unite, &Mobile, Option<&Dedans>, Option<&ABord>)>,
    mut deces: MessageWriter<crate::sante::Deces>,
    mut blesses: MessageWriter<crate::sante::Blesse>,
) {
    let explosions: Vec<ExplosionNucleaire> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    let s = seuils_victimes(&catalogue);
    let mut liste: Vec<_> = unites.iter().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    // Position des véhicules terrestres, pour leurs passagers.
    let vehicules: BTreeMap<u32, Pos> =
        liste.iter().filter(|(u, ..)| est_vehicule(&catalogue, u.genre)).map(|(u, m, ..)| (u.numero, m.pos)).collect();
    let mut touches: BTreeMap<u32, u8> = BTreeMap::new();
    for x in &explosions {
        let e = Explosion::new(x.kt, x.hauteur);
        for (u, m, dedans, abord) in &liste {
            if catalogue.unite(u.genre).is_none_or(|t| t.vehicule.is_some()) {
                continue;
            }
            let pos = match abord {
                None => m.pos,
                Some(b) => match vehicules.get(&b.vehicule) {
                    Some(&p) => p,
                    None => continue,
                },
            };
            let (q, psi) = effets_en(x, &e, pos);
            let eclair = if dedans.is_some() { 0.0 } else { q };
            // 2 : tué ; 1 : blessé grave ; le pire des deux effets, et des explosions.
            let effet = if eclair >= s[0] || psi >= s[2] {
                2
            } else if eclair >= s[1] || psi >= s[3] {
                1
            } else {
                0
            };
            if effet > 0 {
                let k = touches.entry(u.numero).or_default();
                *k = (*k).max(effet);
            }
        }
    }
    let (mut tues, mut blesses_) = (0, 0);
    for (numero, effet) in touches {
        if effet == 2 {
            deces.write(crate::sante::Deces { unite: numero });
            tues += 1;
        } else {
            blesses.write(crate::sante::Blesse { unite: numero, grave: true });
            blesses_ += 1;
        }
    }
    if tues + blesses_ > 0 {
        info!("explosion nucléaire : {tues} humains tués, {blesses_} blessés");
    }
}
