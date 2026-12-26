//! Le plateau d'un porte-char (SYSTEMES, véhicules) : comment le véhicule qu'il prend y monte, s'y tient et en descend,
//! en géométrie pure. Tout se compte dans le repère du porte-char : x vers l'avant, y vers la gauche.
//!
//! Le véhicule monte par l'arrière, au pas : il longe d'abord le porte-char s'il est à côté ou devant. Encore simplifié :
//! rien ne le gêne dans cette manœuvre, ni les murs, ni les autres véhicules.

use beta1_common::catalogue::Plateau;
use beta1_common::codec::{Invalid, Reader, Result, Writer};
use beta1_common::geo::Pos;

use super::{Gabarit, Mobile};
use crate::app::DT;
use crate::etat::format::Sauver;

/// Allure du véhicule dans la manœuvre (m/s) : au pas.
const ALLURE: f32 = 1.5;
/// Il tourne au plus de tant pendant la manœuvre (rad/s).
const ROTATION: f32 = 0.6;
/// Écart entre le porte-char et le véhicule qui le longe, d'un flanc à l'autre (m).
const FLANC: f32 = 1.0;
/// Écart entre le porte-char et le véhicule qui en est descendu (m).
const ARRIERE: f32 = 1.0;
/// À moins de cela d'un point de la manœuvre, il y est (m).
const PRES: f32 = 0.1;

/// Où est le véhicule qu'un dépanneur a attelé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Au bout de la barre de remorquage.
    Barre = 0,
    /// Il monte sur le plateau ; le porte-char attend.
    Monte = 1,
    /// Sur le plateau.
    Porte = 2,
    /// Il en descend ; le porte-char attend.
    Descend = 3,
}

impl Sauver for Place {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => Place::Barre,
            1 => Place::Monte,
            2 => Place::Porte,
            3 => Place::Descend,
            _ => return Err(Invalid),
        })
    }
}

/// Un porte-char et le véhicule qu'il prend.
pub(super) struct Convoi {
    /// Le porte-char.
    pub porteur: Mobile,
    pub plateau: Plateau,
    /// Gabarits du porte-char et du véhicule.
    pub gabarits: [Gabarit; 2],
}

impl Convoi {
    /// Un point du repère du porte-char, dans le monde.
    fn point(&self, [x, y]: [f32; 2]) -> Pos {
        let (s, c) = self.porteur.cap.sin_cos();
        self.porteur.pos.offset([x * c - y * s, x * s + y * c])
    }

    /// Position `p` dans le repère du porte-char.
    fn repere(&self, p: Pos) -> [f32; 2] {
        let (v, (s, c)) = (self.porteur.pos.vector_to(p), self.porteur.cap.sin_cos());
        [v[0] * c + v[1] * s, v[1] * c - v[0] * s]
    }

    /// Où le véhicule attend derrière les rampes, sur l'axe du porte-char.
    fn derriere(&self) -> f32 {
        -(self.gabarits[0].longueur + self.gabarits[1].longueur) / 2.0 - ARRIERE
    }

    /// Prochain point de la montée d'un véhicule en `[x, y]` : sur l'axe, il monte ; à côté, il recule le long du
    /// porte-char ; devant, il en sort d'abord.
    fn vers_le_plateau(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let (derriere, flanc) = (self.derriere(), (self.gabarits[0].largeur + self.gabarits[1].largeur) / 2.0 + FLANC);
        if y.abs() <= PRES && x <= 0.0 {
            [-self.plateau.recul, 0.0]
        } else if x <= derriere + PRES {
            [derriere, 0.0]
        } else if y.abs() >= flanc - PRES {
            [derriere, y]
        } else {
            [x, flanc.copysign(y)]
        }
    }

    /// Le véhicule `m` un tick plus tard, et où il en est.
    pub fn avancer(&self, m: &Mobile, place: Place) -> (Mobile, Place) {
        let pose = |place| {
            let pos = self.point([-self.plateau.recul, 0.0]);
            (Mobile { pos, cap: self.porteur.cap, vitesse: self.porteur.vitesse }, place)
        };
        // Le porte-char s'arrête avant de baisser ses rampes.
        let arrete = crate::vehicules::a_l_arret(&self.porteur);
        let ici = self.repere(m.pos);
        let but = match place {
            Place::Porte | Place::Barre => return pose(place),
            Place::Descend if !arrete => return pose(place),
            Place::Monte if !arrete => return (*m, place),
            Place::Monte => self.vers_le_plateau(ici),
            Place::Descend => [self.derriere(), 0.0],
        };
        let v = [but[0] - ici[0], but[1] - ici[1]];
        let (d, pas) = (v[0].hypot(v[1]), ALLURE * DT);
        let suite = if d <= pas { but } else { [ici[0] + v[0] / d * pas, ici[1] + v[1] / d * pas] };
        if place == Place::Monte && suite == [-self.plateau.recul, 0.0] {
            return pose(Place::Porte);
        }
        let pos = self.point(suite);
        let ecart = (self.porteur.cap - m.cap).sin().atan2((self.porteur.cap - m.cap).cos());
        let cap = m.cap + ecart.clamp(-ROTATION * DT, ROTATION * DT);
        let deplace = m.pos.vector_to(pos);
        (Mobile { pos, cap, vitesse: deplace.map(|x| x / DT) }, place)
    }

    /// Le véhicule `m` est au bas des rampes : le porte-char est vide.
    pub fn descendu(&self, m: &Mobile) -> bool {
        self.repere(m.pos)[0] <= self.derriere() + PRES
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::secondes;
    use beta1_common::catalogue::IdItineraire;
    use beta1_common::geo::TileId;

    fn convoi() -> Convoi {
        let pos = Pos { tile: TileId { ix: 1, iy: 2 }, local: [100.0, 50.0] };
        Convoi {
            porteur: Mobile { pos, cap: 1.2, vitesse: [0.0; 2] },
            plateau: Plateau { charge: IdItineraire(0), recul: 3.6, hauteur: 1.1 },
            gabarits: [Gabarit { longueur: 18.8, largeur: 3.2 }, Gabarit { longueur: 9.9, largeur: 3.7 }],
        }
    }

    /// D'où qu'il parte, le véhicule monte par l'arrière sans traverser le porte-char, sans saut ; puis il en descend.
    #[test]
    fn il_monte_par_l_arriere_et_redescend() {
        let c = convoi();
        for depart in [[-20.0, 0.0], [15.5, 0.0], [2.0, 7.0], [-3.0, -9.0], [-30.0, 12.0]] {
            let mut m = Mobile { pos: c.point(depart), cap: -2.0, vitesse: [0.0; 2] };
            let mut place = Place::Monte;
            let mut ticks = 0;
            while place == Place::Monte {
                let (n, p) = c.avancer(&m, place);
                assert!(m.pos.distance(n.pos) <= 2.0 * PRES, "un saut de {} m", m.pos.distance(n.pos));
                let [x, y] = c.repere(n.pos);
                let dessus = x.abs() < 9.4 && y.abs() < 3.4 && y.abs() > 2.0 * PRES;
                assert!(!dessus, "il traverse le porte-char en {x} ; {y}");
                (m, place, ticks) = (n, p, ticks + 1);
                assert!(ticks < secondes(60), "parti de {depart:?}, il n'est pas monté");
            }
            assert_eq!(place, Place::Porte);
            assert!(m.pos.distance(c.point([-3.6, 0.0])) < 1e-3);
            assert_eq!(m.cap, 1.2);
            let mut ticks = 0;
            while !c.descendu(&m) {
                m = c.avancer(&m, Place::Descend).0;
                ticks += 1;
                assert!(ticks < secondes(20));
            }
            assert!(m.pos.distance(c.point([c.derriere(), 0.0])) <= PRES + 1e-3);
        }
    }

    #[test]
    fn il_suit_son_porteur_et_attend_l_arret() {
        let mut c = convoi();
        c.porteur.vitesse = [3.0, 4.0];
        let m = Mobile { pos: c.point([-3.6, 0.0]), cap: 1.2, vitesse: [0.0; 2] };
        // En route, il reste sur le plateau, même s'il doit descendre.
        c.porteur.pos = c.porteur.pos.offset([0.15, 0.2]);
        for place in [Place::Porte, Place::Descend] {
            let (n, p) = c.avancer(&m, place);
            assert_eq!((p, n.vitesse, n.cap), (place, [3.0, 4.0], 1.2));
            assert!(n.pos.distance(c.point([-3.6, 0.0])) < 1e-3);
        }
        // Pas encore monté : il attend que le porte-char s'arrête.
        assert_eq!(c.avancer(&m, Place::Monte), (m, Place::Monte));
    }
}
