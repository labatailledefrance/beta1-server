//! **L'eau contre le feu** (A-06) : lances à incendie ([`crate::unites::lances`]) et largages des
//! bombardiers d'eau ([`crate::frappes`]).
//!
//! Un [`Arrosage`] mouille un disque. Une case en feu s'y éteint, brûlée comme sous une forte pluie ;
//! les autres restent **mouillées** pour un temps, court pour l'eau, bien plus long pour le retardant,
//! et ne prennent pas feu : une ligne mouillée arrête un front.
//!
//! Le feu qui arrive sur une case mouillée n'est pas oublié, il attend : son arrivée est reportée au
//! tick où la case sèche. Elle ne prend alors que si une voisine brûle encore. L'éclair d'une
//! explosion nucléaire passe outre.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::Extinction;
use beta1_common::geo::Pos;
use beta1_common::protocol::Plages;
use beta1_common::tile::sections::GRID;

use super::{Incendies, VOISINES, disque, lire, voisine};
use crate::app::{Tick, ticks_de};
use crate::tiles::terrain::case;

/// Arrivée du feu reportée au séchage de sa case.
const REPORTEE: u64 = 1 << 44;

/// De l'eau ou du retardant tombe ici (phase Combat, avant [`super::Propagation`]) : la végétation, et
/// les bâtiments en feu ([`crate::batiments`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Arrosage {
    /// Où.
    pub pos: Pos,
    /// Litres versés.
    pub litres: f32,
    /// Ce qu'ils mouillent.
    pub extinction: Extinction,
}

/// Cases mouillées d'une tile : le tick où chacune sèche, et si c'est du retardant.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mouillees(BTreeMap<u32, (u64, bool)>);

crate::etat::format::sauver_newtype!(Mouillees);

impl Mouillees {
    /// Tick où sèche la case `k`, si elle est encore mouillée au tick `t`.
    pub fn seche(&self, k: u32, t: u64) -> Option<u64> {
        self.0.get(&k).map(|x| x.0).filter(|&quand| quand > t)
    }

    /// Mouille la case `k` jusqu'au tick `quand` ; déjà mouillée, elle l'est jusqu'au plus tard des
    /// deux. Rend si cela change quelque chose à voir.
    fn mouiller(&mut self, k: u32, quand: u64, retardant: bool) -> bool {
        let nouvelle = !self.0.contains_key(&k);
        let x = self.0.entry(k).or_default();
        let rougit = retardant && !x.1;
        *x = (x.0.max(quand), x.1 || retardant);
        nouvelle || rougit
    }

    /// Oublie les cases sèches au tick `t` ; rend s'il y en avait.
    pub(super) fn secher(&mut self, t: u64) -> bool {
        let avant = self.0.len();
        self.0.retain(|_, x| x.0 > t);
        self.0.len() != avant
    }

    /// Cases mouillées à l'eau, ou couvertes de retardant.
    pub fn plages(&self, retardant: bool) -> Plages {
        Plages::depuis(self.0.iter().filter(|(_, x)| x.1 == retardant).map(|(&k, _)| k))
    }
}

impl Incendies {
    /// Éteint et mouille ce que touche `a`.
    fn arroser(&mut self, a: &Arrosage, t: u64) {
        let quand = t + ticks_de(a.extinction.duree);
        for p in disque(a.pos, a.extinction.rayon) {
            let Some(k) = case(p.local).map(|k| k as u32) else { continue };
            let i = self.indice(p.tile);
            let f = &mut self.tuiles[i as usize];
            if !f.eteindre(k, t) && !f.brulee(k) && f.mouillees.mouiller(k, quand, a.extinction.retardant) {
                f.version = t;
            }
        }
    }

    /// Une voisine de la case `k` de la tile d'indice `ti` est en feu.
    fn voisine_en_feu(&self, ti: u32, k: u32) -> bool {
        let id = self.tuiles[ti as usize].id;
        let (i, j) = ((k as usize % GRID) as i32, (k as usize / GRID) as i32);
        VOISINES.iter().any(|&(di, dj)| {
            let (t, k) = voisine(id, i, j, di, dj);
            self.en_feu(t, k)
        })
    }

    /// Au tick `t`, l'événement `e` n'a pas lieu : le feu arrive sur une case mouillée (il est reporté à
    /// son séchage), ou y avait été reporté, et plus rien ne brûle autour.
    pub(super) fn retenir(&mut self, t: u64, e: u64) -> bool {
        let (precalcule, eteindre, ti, k) = lire(e);
        if precalcule || eteindre {
            return false;
        }
        if let Some(quand) = self.tuiles[ti as usize].mouillees.seche(k, t) {
            self.agenda.programmer(t, quand, e | REPORTEE);
            return true;
        }
        e & REPORTEE != 0 && !self.voisine_en_feu(ti, k)
    }
}

/// L'eau de ce tick.
pub(super) fn arroser(tick: Res<Tick>, mut arrosages: MessageReader<Arrosage>, mut incendies: ResMut<Incendies>) {
    for a in arrosages.read() {
        incendies.arroser(a, tick.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::incendies::evenement;
    use beta1_common::geo::TileId;

    #[test]
    fn eau_et_retardant() {
        let mut m = Mouillees::default();
        assert!(m.mouiller(7, 100, false));
        assert!(!m.mouiller(7, 50, false), "déjà mouillée, rien à voir");
        assert_eq!((m.seche(7, 99), m.seche(7, 100), m.seche(8, 0)), (Some(100), None, None));
        assert!(m.mouiller(7, 300, true) && m.mouiller(8, 200, false));
        assert_eq!((m.plages(true), m.plages(false)), (Plages(vec![(7, 8)]), Plages(vec![(8, 9)])));
        assert!(!m.secher(199) && m.secher(200));
        assert_eq!(m.seche(7, 200), Some(300));
    }

    /// Le feu qui arrive sur une case mouillée attend qu'elle sèche ; il n'y prend alors que si une voisine brûle encore, y
    /// compris de l'autre côté d'un bord de tile.
    #[test]
    fn le_feu_attend_que_la_case_seche() {
        let t = TileId { ix: 10, iy: 20 };
        let mut x = Incendies::default();
        let (ti, voisin) = (x.indice(t), x.indice(TileId { ix: 9, iy: 20 }));
        let e = evenement(false, ti, 0);
        assert!(!x.retenir(5, e), "sèche : elle prend, même sans voisine en feu");

        x.tuiles[ti as usize].mouillees.mouiller(0, 100, false);
        assert!(x.retenir(5, e));
        assert_eq!((x.agenda.prendre(99), x.agenda.prendre(100)), (vec![], vec![e | REPORTEE]));
        assert!(!x.retenir(5, evenement(true, ti, 0)), "l'eau n'empêche pas de s'éteindre");

        assert!(x.retenir(100, e | REPORTEE), "plus rien ne brûle autour");
        x.tuiles[voisin as usize].allumer(499, 50);
        assert!(!x.retenir(100, e | REPORTEE));
        x.tuiles[voisin as usize].eteindre(499, 99);
        assert!(x.retenir(100, e | REPORTEE));
    }
}
