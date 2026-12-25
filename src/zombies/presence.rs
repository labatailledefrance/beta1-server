//! Où sont les zombies, vu des autres domaines (A-14) : autour d'un point, dans une tile, active ou non.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};

use super::batiments::ZombiesDedans;
use super::{Stocks, Zombies};
use crate::tiles::{Donnees, TilesActives, autour};

/// Les zombies des tiles actives, un par un, des tiles inertes, par leur compteur, et des bâtiments où ils
/// sont entrés.
#[derive(SystemParam)]
pub struct Presence<'w, 's> {
    actives: Res<'w, TilesActives>,
    zombies: Query<'w, 's, &'static Zombies>,
    stocks: Res<'w, Stocks>,
    dedans: Res<'w, ZombiesDedans>,
    donnees: Res<'w, Donnees>,
}

impl Presence<'_, '_> {
    /// Aucun zombie dans la tile `t`, active ou inerte, ni dans ses bâtiments.
    pub fn vide(&self, t: TileId) -> bool {
        let entres = self.dedans.0.range((t, 0)..=(t, u64::MAX)).any(|(_, v)| !v.is_empty());
        let dehors = match self.actives.0.get(&t) {
            Some(&e) => self.zombies.get(e).is_ok_and(|z| z.total() == 0),
            None => self.donnees.0.as_ref().and_then(|x| x.national.rank(t)).is_none_or(|k| self.stocks.n(k) == 0),
        };
        dehors && !entres
    }

    /// La tile `t` est **sûre** (A-14) : ni elle ni ses huit voisines n'ont de zombie.
    pub fn sure(&self, t: TileId) -> bool {
        autour(t).all(|x| self.vide(x))
    }

    /// Zombie des tiles actives le plus proche de `p`, à moins de `rayon` (1 km au plus).
    pub fn plus_proche(&self, p: Pos, rayon: f32) -> Option<Pos> {
        let mut meilleur: Option<(f32, Pos)> = None;
        for t in autour(p.tile) {
            let Some(z) = self.actives.0.get(&t).and_then(|&e| self.zombies.get(e).ok()) else { continue };
            for x in &z.liste {
                let q = Pos { tile: t, local: x.local };
                let d = p.distance(q);
                if d < rayon && meilleur.is_none_or(|(m, _)| d < m) {
                    meilleur = Some((d, q));
                }
            }
        }
        meilleur.map(|(_, q)| q)
    }

    /// Un lieu est **tenu** : sa tile est active, sans zombie à moins de `rayon` de lui.
    pub fn tenu(&self, p: Pos, rayon: f32) -> bool {
        self.actives.0.contains_key(&p.tile) && self.plus_proche(p, rayon).is_none()
    }

    /// Un lieu est **repris** : tenu, ou, si sa tile est inerte, dans une tile sûre.
    pub fn repris(&self, p: Pos, rayon: f32) -> bool {
        if self.actives.0.contains_key(&p.tile) { self.tenu(p, rayon) } else { self.sure(p.tile) }
    }

    /// Un lieu `deja` tenu le reste quand sa tile s'endort, tant qu'elle n'a pas de zombie (A-14).
    pub fn toujours_tenu(&self, p: Pos, rayon: f32, deja: bool) -> bool {
        let endormie = !self.actives.0.contains_key(&p.tile);
        if endormie { deja && self.vide(p.tile) } else { self.tenu(p, rayon) }
    }
}
