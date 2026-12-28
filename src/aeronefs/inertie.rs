//! Inertie des aéronefs (SYSTEMES, véhicules) : les décisions de vol disent la vitesse **voulue** ([`Vol::vitesse`],
//! [`Vol::vz`]), l'appareil la prend à la mesure de ce qu'il peut faire ([`Elan`]).
//!
//! Un hélicoptère prend de la vitesse en piquant du nez, une fois le nez tourné vers où il va ; il s'incline pour virer,
//! ce qui borne son accélération de côté ; il freine avant d'arriver ([`gagner`]). Un avion garde sa vitesse et met du
//! temps à s'incliner ([`tourner`]). Tous changent de hauteur sans à-coup ([`monter`]).

use bevy::prelude::Mut;

use beta1_common::geo::Pos;

use super::Vol;
use super::axe::scalaire;
use crate::app::DT;
use crate::catalogue::TypeAeronef;

/// Accélération d'un hélicoptère le nez vers où il va, et freinage (m/s²).
const ACCELERATION: f32 = 2.5;
const FREINAGE: f32 = 3.0;
/// Accélération de côté d'un hélicoptère incliné de 25° (m/s²).
pub(super) const VIRAGE: f32 = 4.5;
/// La même en vol stationnaire (m/s²), et ce que chaque m/s y ajoute.
const DE_COTE: (f32, f32) = (2.0, 0.15);
/// Part de son accélération qu'il prend le nez ailleurs que vers où il va : il pivote d'abord.
const NEZ_AILLEURS: f32 = 0.25;
/// Il freine et vire à la fois pour faire demi-tour au-dessus de cette vitesse (m/s) ; au-dessous, il recule un peu.
const DEMI_TOUR: f32 = 8.0;
/// Vitesse de rotation d'un hélicoptère sur lui-même (rad/s), et comment elle s'établit (rad/s²).
const LACET: f32 = 0.6;
const LACET_ETABLI: f32 = 0.8;
/// Temps que met un hélicoptère à prendre une petite variation de vitesse, le long de sa marche et de côté (s).
const REACTION_AVANT: f32 = 0.4;
pub(super) const REACTION: f32 = 0.6;
/// Temps où il finit de s'arrêter au point qu'il gagne (s).
const ARRET: f32 = 1.6;
/// Il freine comme s'il était déjà où il sera dans ce temps, celui que met sa vitesse à répondre (s) : il ne dépasse pas.
const ANTICIPE: f32 = 0.25;
/// Au-dessous de cela, il est immobile (m/s) ; à moins de cela d'un point, il y est (m).
const REPOS: f32 = 0.02;
/// Temps que met un avion à prendre son inclinaison (s), et à finir de s'aligner sur un cap (s).
const ROULIS: f32 = 1.5;
pub(super) const ALIGNEMENT: f32 = 1.2;
/// Temps où un aéronef établit sa vitesse de montée (s) ; un avion est plus lourd.
const MONTEE_ETABLIE: (f32, f32) = (2.5, 3.0);
/// Accélération verticale au plus (m/s²).
const RESSOURCE_MAX: f32 = 8.0;
/// Part de ce qu'il peut faire sur laquelle il compte pour s'arrêter à temps.
const PRUDENCE: f32 = 0.8;
/// Temps où il finit de prendre sa hauteur (s) : il traîne d'autant derrière une hauteur qui descend.
pub(super) const PALIER: f32 = 1.2;

/// Ce que fait vraiment un aéronef : son mouvement d'un tick à l'autre.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Elan {
    /// Vitesse horizontale (m/s).
    pub vitesse: [f32; 2],
    /// Vitesse verticale (m/s).
    pub vz: f32,
    /// Vitesse de rotation (rad/s, sens direct).
    pub lacet: f32,
}

crate::etat::format::sauver_struct!(Elan { vitesse, vz, lacet });

/// Vitesse où combler `ecart` sans le dépasser : `max` au plus, en ralentissant à `acceleration`, puis de plus en plus
/// doucement, en `temps` s.
pub(super) fn profil(ecart: f32, max: f32, acceleration: f32, temps: f32) -> f32 {
    let e = ecart.abs();
    max.min((2.0 * acceleration * e).sqrt()).min(e / temps).copysign(ecart)
}

/// Écart d'un cap à un autre, dans ]-π, π].
pub(super) fn ecart_de_cap(de: f32, a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (a - de + PI).rem_euclid(TAU) - PI
}

/// Rapproche `valeur` de `voulue`, de `pas` au plus.
fn rapprocher(valeur: &mut f32, voulue: f32, pas: f32) {
    *valeur += (voulue - *valeur).clamp(-pas, pas);
}

/// Vitesse voulue de l'hélicoptère `v` pour gagner `a`, à `allure` m/s au plus, et s'y arrêter.
pub(super) fn gagner(v: &Vol, a: Pos, allure: f32) -> [f32; 2] {
    passer(v, a, allure, 0.0)
}

/// La même, sans ralentir sous `au_moins` : il passe le point.
pub(super) fn passer(v: &Vol, a: Pos, allure: f32, au_moins: f32) -> [f32; 2] {
    combler(v.pos.vector_to(a), v.elan.vitesse, allure, au_moins)
}

/// La même pour un point `a` qui avance à la vitesse `avec` : il le gagne, à `allure` m/s de plus que lui, et l'accompagne.
pub(super) fn rejoindre(v: &Vol, (a, avec): (Pos, [f32; 2]), allure: f32) -> [f32; 2] {
    let elan = [v.elan.vitesse[0] - avec[0], v.elan.vitesse[1] - avec[1]];
    let w = combler(v.pos.vector_to(a), elan, allure, 0.0);
    [w[0] + avec[0], w[1] + avec[1]]
}

/// Vitesse où combler l'écart `e` (m), déjà lancé à la vitesse `elan`.
fn combler(e: [f32; 2], elan: [f32; 2], allure: f32, au_moins: f32) -> [f32; 2] {
    let d = e[0].hypot(e[1]);
    if d < REPOS {
        return [0.0; 2];
    }
    let approche = (scalaire(elan, e) / d).max(0.0);
    let reste = (d - approche * ANTICIPE).max(0.0);
    let k = profil(reste, allure, FREINAGE * PRUDENCE, ARRET).max(au_moins.min(allure)) / d;
    [e[0] * k, e[1] * k]
}

/// Vitesse verticale voulue pour voler à `hauteur`.
pub(super) fn vers_la_hauteur(t: &TypeAeronef, v: &Vol, hauteur: f32) -> f32 {
    profil(hauteur - v.hauteur, t.vitesse_verticale, PRUDENCE * ressource(t), PALIER)
}

/// Accélération verticale d'un aéronef du type `t` (m/s²).
fn ressource(t: &TypeAeronef) -> f32 {
    let temps = if t.voilure_fixe.is_some() { MONTEE_ETABLIE.1 } else { MONTEE_ETABLIE.0 };
    (t.vitesse_verticale / temps).min(RESSOURCE_MAX)
}

/// Un tick de montée ou de descente vers la vitesse verticale voulue.
pub(super) fn monter(v: &mut Vol, t: &TypeAeronef) {
    rapprocher(&mut v.elan.vz, v.vz, ressource(t) * DT);
    if v.vz.abs() < REPOS && v.elan.vz.abs() < REPOS {
        v.elan.vz = 0.0;
    }
    let h = v.hauteur + v.elan.vz * DT;
    v.hauteur = h.clamp(0.0, t.hauteur_croisiere);
    if v.hauteur != h {
        v.elan.vz = 0.0;
    }
}

/// Un tick de virage d'un avion vers le cap `voulu`, à `virage` rad/s au plus ; `inclinaison` : le taux qu'il prend en
/// [`ROULIS`] s.
pub(super) fn tourner(v: &mut Vol, voulu: f32, virage: f32, inclinaison: f32) {
    let roulis = inclinaison / ROULIS;
    let taux = profil(ecart_de_cap(v.cap, voulu), virage, roulis, ALIGNEMENT);
    rapprocher(&mut v.elan.lacet, taux, roulis * DT);
    v.cap += v.elan.lacet * DT;
}

/// Posé, il n'a plus d'élan ; il ne change que s'il en avait.
pub(super) fn arreter(v: &mut Mut<'_, Vol>) {
    if v.elan != Elan::default() {
        v.elan = Elan::default();
    }
}

/// Un tick de vol d'un hélicoptère du type `t` vers la vitesse voulue ; son nez suit sa marche, ou prend le cap imposé
/// ([`Vol::nez`]).
pub(super) fn helicoptere(v: &mut Vol, t: &TypeAeronef) {
    let voulue = v.vitesse[0].hypot(v.vitesse[1]);
    let allure = v.elan.vitesse[0].hypot(v.elan.vitesse[1]);
    let vers = |x: [f32; 2], n: f32| [x[0] / n, x[1] / n];
    let sens = match (allure > 0.5, voulue > 1e-3) {
        (true, _) => vers(v.elan.vitesse, allure),
        (_, true) => vers(v.vitesse, voulue),
        _ => [v.cap.cos(), v.cap.sin()],
    };
    let cote = [-sens[1], sens[0]];
    let (avant, de_cote) = (scalaire(v.vitesse, sens), scalaire(v.vitesse, cote));
    // Presque arrêté, sa marche n'est plus tout à fait dans ce sens.
    let (va, glisse) = (scalaire(v.elan.vitesse, sens), scalaire(v.elan.vitesse, cote));
    let nez = if voulue > 3.0 {
        let face = scalaire([v.cap.cos(), v.cap.sin()], v.vitesse) / voulue;
        NEZ_AILLEURS + (1.0 - NEZ_AILLEURS) * face.max(0.0)
    } else {
        1.0
    };
    let virage = VIRAGE.min(DE_COTE.0 + DE_COTE.1 * allure);
    let vire = if avant < 0.0 && allure > DEMI_TOUR {
        virage.copysign(de_cote)
    } else {
        ((de_cote - glisse) / REACTION).clamp(-virage, virage)
    };
    let pousse = ((avant - va) / REACTION_AVANT).clamp(-FREINAGE, ACCELERATION * nez);
    for k in 0..2 {
        v.elan.vitesse[k] += (sens[k] * pousse + cote[k] * vire) * DT;
    }
    if voulue < REPOS && v.elan.vitesse[0].hypot(v.elan.vitesse[1]) < REPOS {
        v.elan.vitesse = [0.0; 2];
    }
    let allure = v.elan.vitesse[0].hypot(v.elan.vitesse[1]);
    let but = match v.nez {
        Some(cap) => Some(cap),
        None if allure > 4.0 => Some(v.elan.vitesse[1].atan2(v.elan.vitesse[0])),
        None if voulue > 1.0 => Some(v.vitesse[1].atan2(v.vitesse[0])),
        None => None,
    };
    let lacet = but.map_or(0.0, |c| profil(ecart_de_cap(v.cap, c), LACET, LACET, LACET_ETABLI));
    rapprocher(&mut v.elan.lacet, lacet, LACET_ETABLI * DT);
    v.cap += v.elan.lacet * DT;
    v.pos = v.pos.offset([v.elan.vitesse[0] * DT, v.elan.vitesse[1] * DT]);
    monter(v, t);
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::TileId;

    use super::*;

    const ICI: Pos = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };

    fn nh90() -> TypeAeronef {
        let c = crate::logistique::stock::tests::base();
        c.aeronef(c.id_aeronef("nh90-caiman-tth").unwrap()).unwrap().clone()
    }

    fn norme(v: [f32; 2]) -> f32 {
        v[0].hypot(v[1])
    }

    /// Vole `ticks` ticks vers `a` ; rend les accélérations horizontales au plus (m/s²).
    fn voler(v: &mut Vol, t: &TypeAeronef, a: Pos, ticks: u32) -> f32 {
        let mut max: f32 = 0.0;
        for _ in 0..ticks {
            v.vitesse = gagner(v, a, t.vitesse);
            let avant = v.elan.vitesse;
            helicoptere(v, t);
            max = max.max(norme([v.elan.vitesse[0] - avant[0], v.elan.vitesse[1] - avant[1]]) / DT);
        }
        max
    }

    #[test]
    fn il_accelere_freine_et_s_arrete_au_point() {
        let t = nh90();
        let mut v = Vol::pose(ICI, 100.0, 0.0);
        let but = ICI.offset([3000.0, 0.0]);
        let acceleration = voler(&mut v, &t, but, 200);
        // Dix secondes après, il est loin de sa vitesse de croisière ; à trente, il y est.
        assert!((15.0..30.0).contains(&norme(v.elan.vitesse)), "{:?}", v.elan);
        assert!(acceleration < ACCELERATION + 0.01, "{acceleration} m/s²");
        voler(&mut v, &t, but, 420);
        assert!(norme(v.elan.vitesse) > 60.0, "{:?}", v.elan);
        assert!(voler(&mut v, &t, but, 1200) < FREINAGE + 0.01);
        assert!(v.pos.distance(but) < 0.1 && v.elan == Elan::default(), "au point, plus rien ne bouge : {v:?}");
    }

    /// Une petite correction, le nez ailleurs que vers le point : il y va droit, sans le dépasser ni en repartir.
    #[test]
    fn il_corrige_sa_position_sans_osciller() {
        let t = nh90();
        for cap in [0.0, 1.5, 3.0, -2.0] {
            let mut v = Vol::pose(ICI, 100.0, cap);
            let but = ICI.offset([2.0, 1.5]);
            let mut avant = v.pos.distance(but);
            for k in 0..400 {
                voler(&mut v, &t, but, 1);
                let d = v.pos.distance(but);
                assert!(d < avant + 1e-3, "au tick {k}, il s'en éloigne : {avant} puis {d} m");
                avant = d;
            }
            assert!(avant < 0.1 && v.elan == Elan::default(), "{v:?}");
        }
    }

    /// Un pont qui avance et tourne : il le rejoint, et reste au-dessus.
    #[test]
    fn il_accompagne_un_navire() {
        let t = nh90();
        let mut v = Vol::pose(ICI.offset([-2000.0, 500.0]), 80.0, 0.0);
        let (mut pont, mut cap): (Pos, f32) = (ICI, 0.3);
        for k in 0..4000 {
            let avec = [13.0 * cap.cos(), 13.0 * cap.sin()];
            cap += 0.014 * DT;
            pont = pont.offset(avec.map(|x| x * DT));
            v.vitesse = rejoindre(&v, (pont, avec), t.vitesse);
            helicoptere(&mut v, &t);
            assert!(k < 1600 || v.pos.distance(pont) < 1.5, "au tick {k}, à {} m", v.pos.distance(pont));
        }
    }

    #[test]
    fn il_ne_fait_pas_demi_tour_sur_place() {
        let t = nh90();
        let mut v = Vol::pose(ICI, 100.0, 0.0);
        v.elan.vitesse = [t.vitesse, 0.0];
        let but = ICI.offset([-200.0, 0.0]);
        let max = voler(&mut v, &t, but, 60);
        assert!(max < VIRAGE.hypot(FREINAGE) + 0.01, "{max} m/s²");
        assert!(v.pos.distance(ICI) > 100.0 && v.elan.vitesse[0] > 30.0, "il file encore : {v:?}");
        voler(&mut v, &t, but, 1500);
        assert!(v.pos.distance(but) < 0.5, "{v:?}");
    }

    #[test]
    fn la_vitesse_verticale_s_etablit_puis_s_annule_a_la_hauteur_voulue() {
        let t = nh90();
        let mut v = Vol::pose(ICI, 0.0, 0.0);
        let mut avant = 0.0;
        for _ in 0..1200 {
            v.vz = vers_la_hauteur(&t, &v, 100.0);
            monter(&mut v, &t);
            assert!((v.elan.vz - avant).abs() <= ressource(&t) * DT + 1e-4);
            assert!(v.hauteur <= 100.1, "il la dépasse : {} m", v.hauteur);
            avant = v.elan.vz;
        }
        assert!((v.hauteur - 100.0).abs() < 0.05 && v.elan.vz == 0.0, "{v:?}");
    }

    #[test]
    fn un_avion_s_incline_puis_se_redresse_sur_son_cap() {
        let mut v = Vol::pose(ICI, 1000.0, 0.0);
        let (voulu, virage) = (1.5, 0.14);
        let mut max: f32 = 0.0;
        for _ in 0..600 {
            let avant = v.elan.lacet;
            tourner(&mut v, voulu, virage, virage);
            assert!((v.elan.lacet - avant).abs() <= virage / ROULIS * DT + 1e-6);
            max = max.max(v.cap);
        }
        assert!((v.cap - voulu).abs() < 0.01 && max < voulu + 0.02, "cap {} rad, au plus {max}", v.cap);
    }
}
