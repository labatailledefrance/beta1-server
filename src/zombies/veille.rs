//! Veille profonde (A-01, A-03) : loin de tout humain, un zombie n'a rien à voir ni à poursuivre. Il ne
//! marche plus qu'à sa période de perception, une fois par seconde, d'un pas aussi long que ceux qu'il
//! saute : il va aussi loin, pour vingt fois moins de calcul.
//!
//! « Loin » se juge par maille de 250 m de la tile ([`Eveil`]), à la distance de vue de la tile de jour et
//! par temps clair : la nuit, qui voit moins loin, n'endort personne de plus. Une maille s'éveille au tick
//! où un humain en approche. Un zombie qui court, qui brûle ou qui finit de ralentir n'y dort pas.
//!
//! Aucune caméra n'y entre : le serveur simule pareil, qu'on regarde ou non (A-12). Un joueur qui regarde
//! une foule endormie la voit marcher comme les autres ([`montre`]). C'est un serveur qui passe de
//! l'interrogation continue au relevé par lots : le tableau de bord, lui, reste lissé.
//!
//! L'éveil se recalcule à chaque tick, en phase Perception : il n'est pas dans l'instantané.

use beta1_common::fumee::maille;
use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::tempete::MAILLES;

use super::{Etat, Zombie};
use crate::app::DT;
use crate::catalogue::TypeZombie;
use crate::tiles::terrain::CASE;

/// Côté d'une maille (m).
const COTE: f32 = TILE_SIZE / MAILLES as f32;
const _: () = assert!(MAILLES * MAILLES <= u16::BITS as usize);
/// Toutes les mailles d'une tile.
const TOUTES: u16 = u16::MAX >> (u16::BITS as usize - MAILLES * MAILLES);

/// Mailles d'une tile assez près d'un humain pour que ses zombies veillent : un bit par maille.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Eveil(u16);

impl Eveil {
    /// Toute la tile veille.
    pub const PARTOUT: Eveil = Eveil(TOUTES);

    /// Éveil d'une tile autour de ces humains (m, depuis son centre), à moins de `vue` m.
    pub fn autour(humains: impl IntoIterator<Item = [f32; 2]>, vue: f32) -> Eveil {
        let mut e = 0u16;
        for p in humains {
            // De l'humain au bord le plus proche de la rangée `n` de mailles.
            let ecart = |x: f32, n: usize| {
                let bas = n as f32 * COTE - TILE_SIZE / 2.0;
                x - x.clamp(bas, bas + COTE)
            };
            for k in 0..MAILLES * MAILLES {
                let d = [ecart(p[0], k % MAILLES), ecart(p[1], k / MAILLES)];
                e |= u16::from(d[0] * d[0] + d[1] * d[1] <= vue * vue) << k;
            }
            if e == TOUTES {
                break;
            }
        }
        Eveil(e)
    }

    /// Personne n'approche la tile.
    pub fn nul(self) -> bool {
        self.0 == 0
    }

    /// Un humain est assez près de la maille où se trouve `local` (m, dans la tile).
    pub fn en(self, local: [f32; 2]) -> bool {
        // La tile n'importe pas : la maille ne dépend que de la position dans la sienne.
        self.0 == TOUTES || (self.0 != 0 && self.0 & (1 << maille(Pos { tile: TileId { ix: 0, iy: 0 }, local })) != 0)
    }
}

/// Rythme de la veille profonde d'un type de zombie.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rythme {
    /// Il fait un pas tous les tant de ticks.
    pub periode: u32,
    /// Vitesse (m/s) au-dessus de laquelle il court ou ralentit encore : il ne dort pas.
    lent: f32,
}

impl Rythme {
    /// Celui du type `tz` : sa période de perception en errance, et jamais un pas de plus d'une case, qui
    /// sauterait par-dessus un obstacle.
    pub fn new(tz: &TypeZombie) -> Rythme {
        let lent = tz.vitesse_errance * (1.0 + tz.ecart_vitesse);
        let une_case = (CASE / (lent * DT)) as u32;
        Rythme { periode: tz.perception_errance.min(une_case).max(1), lent }
    }

    /// Rythmes de ces types, dans leur ordre.
    pub fn tous(types: &[TypeZombie]) -> Vec<Rythme> {
        types.iter().map(Rythme::new).collect()
    }

    /// Le zombie `z`, dans une tile dont l'éveil est `eveil`, dort.
    pub fn dort(&self, z: &Zombie, eveil: Eveil) -> bool {
        z.etat == Etat::Errance
            && z.brule == 0
            && z.vitesse[0] * z.vitesse[0] + z.vitesse[1] * z.vitesse[1] <= self.lent * self.lent
            && !eveil.en(z.local)
    }

    /// Ticks que couvre le pas de `z` au tick `tick` : un seul éveillé ; endormi, sa période quand vient son
    /// tour, et rien entre-temps.
    pub fn pas(&self, z: &Zombie, eveil: Eveil, tick: u64) -> Option<u32> {
        match self.dort(z, eveil) {
            false => Some(1),
            true => (u64::from(z.id) + tick).is_multiple_of(u64::from(self.periode)).then_some(self.periode),
        }
    }

    /// Où montrer `z` au tick `tick` (m, dans sa tile, ou juste au-delà de son bord) : endormi, il a fait
    /// d'un coup le pas d'une seconde, et on le montre en chemin, à son allure.
    pub fn montre(&self, z: &Zombie, eveil: Eveil, tick: u64) -> [f32; 2] {
        if !self.dort(z, eveil) {
            return z.local;
        }
        let periode = u64::from(self.periode);
        let reste = (periode - 1 - (u64::from(z.id) + tick) % periode) as f32 * DT;
        [z.local[0] - z.vitesse[0] * reste, z.local[1] - z.vitesse[1] * reste]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::IdZombie;

    fn rythme() -> Rythme {
        Rythme { periode: 20, lent: 0.6 }
    }

    #[test]
    fn les_mailles_s_eveillent_a_portee_de_vue() {
        // Un humain à 300 m du bord est de la tile, vu à 380 m : la dernière colonne seulement.
        let e = Eveil::autour([[800.0, 0.0]], 380.0);
        for y in [-400.0, -100.0, 100.0, 400.0] {
            assert_eq!([-400.0, -100.0, 100.0].map(|x| e.en([x, y])), [false; 3]);
        }
        assert!(e.en([300.0, -100.0]) && e.en([499.9, 100.0]));
        // Trop loin en diagonale : les coins dorment.
        assert!(!e.en([300.0, 490.0]) && !e.en([300.0, -490.0]));
        // Personne n'est vu d'une maille qui dort.
        for (x, y) in (-49..50).flat_map(|i| (-49..50).map(move |j| (i as f32 * 10.0, j as f32 * 10.0))) {
            assert!(e.en([x, y]) || (x - 800.0).hypot(y) > 380.0, "{x} {y}");
        }
        assert!(Eveil::autour([], 400.0).nul() && Eveil::autour([[2000.0, 0.0]], 800.0).nul());
        assert_eq!(Eveil::autour([[0.0; 2]], 800.0), Eveil(TOUTES));
        assert_eq!(Eveil::autour([[-900.0, 0.0], [900.0, 0.0]], 800.0), Eveil(TOUTES));
    }

    #[test]
    fn il_ne_dort_que_calme_et_loin_de_tous() {
        let (r, loin, pres) = (rythme(), Eveil::default(), Eveil(TOUTES));
        let z = Zombie { vitesse: [0.3, -0.4], ..Zombie::new(3, IdZombie(0), [10.0, 20.0], 0.0) };
        assert!(r.dort(&z, loin) && !r.dort(&z, pres));
        assert!(!r.dort(&Zombie { etat: Etat::Attire, ..z.clone() }, loin), "un bruit le réveille");
        assert!(!r.dort(&Zombie { brule: 1, ..z.clone() }, loin), "le feu aussi");
        assert!(!r.dort(&Zombie { vitesse: [2.0, 0.0], ..z.clone() }, loin), "il finit de ralentir");
        // Un pas par seconde, étalés par identifiant.
        let pas = |eveil| (0..40).filter_map(|t| r.pas(&z, eveil, t).map(|n| (t, n))).collect::<Vec<_>>();
        assert_eq!(pas(loin), [(17, 20), (37, 20)]);
        assert_eq!(pas(pres), (0..40).map(|t| (t, 1)).collect::<Vec<_>>());
    }

    #[test]
    fn a_l_ecran_il_marche_sans_a_coup() {
        let r = rythme();
        let mut z = Zombie::new(3, IdZombie(0), [10.0, 20.0], 0.0);
        let mut avant: Option<[f32; 2]> = None;
        for t in 0..200u64 {
            // Son pas, comme le déplacement le fait : une vitesse, puis une autre.
            if let Some(n) = r.pas(&z, Eveil::default(), t) {
                z.vitesse = if t < 100 { [0.5, 0.0] } else { [0.0, 0.5] };
                for k in 0..2 {
                    z.local[k] += z.vitesse[k] * n as f32 * DT;
                }
            }
            let vu = r.montre(&z, Eveil::default(), t);
            if let Some(a) = avant.filter(|_| t > 17) {
                let d = (vu[0] - a[0]).hypot(vu[1] - a[1]);
                assert!((d - 0.5 * DT).abs() < 1e-3, "tick {t} : {d} m");
            }
            avant = Some(vu);
        }
        // Éveillé, on le montre où il est.
        assert_eq!(r.montre(&z, Eveil(TOUTES), 7), z.local);
    }

    #[test]
    fn un_pas_ne_saute_pas_d_obstacle() {
        let racine = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods"));
        let mut tz = crate::catalogue::charger(racine, &["base".to_owned()]).unwrap().zombies()[0].clone();
        assert_eq!(Rythme::new(&tz).periode, tz.perception_errance);
        tz.perception_errance = crate::app::secondes(60) as u32;
        let r = Rythme::new(&tz);
        assert!(r.periode >= 1 && r.lent * r.periode as f32 * DT <= CASE);
    }
}
