//! Avions embarqués (Rafale M) : catapultage et appontage, ce qui ne passe pas par une piste ([`super::avion`]).
//!
//! - **posé sur le pont**, un avion est catapulté dès qu'un ordre le fait voler : en l'air dans l'axe du navire, à sa
//!   vitesse minimale ;
//! - **en vol vers un pont** (ordre `Apponter`), il réserve un spot, gagne un point dans l'axe derrière le navire,
//!   puis descend en finale et se pose aux brins d'arrêt ; tant que la mer est trop forte, il n'en réserve pas, sauf à
//!   sa réserve de carburant (A-11).

use bevy::prelude::*;

use beta1_common::protocol::PhaseVol;

use super::avion::{Avion, acceleration, sans_ralentir};
use super::axe::{ALIGNE, ATTEINT, DESCENTE, VISEE, scalaire};
use super::inertie::{Elan, PALIER, vers_la_hauteur};
use super::plafond;
use super::pont::{Appontage, Pont, Spots, SurPont};
use super::{Aeronef, Emport, OrdreVol, RESERVE, Vol};
use crate::catalogue::{Catalogue, TypeAeronef, VoilureFixe};
use crate::meteo::Ciel;

/// Distance du point d'approche, dans l'axe du porte-avions et derrière lui (m).
const APPROCHE: f32 = 4000.0;
/// Hauteur à ce point (m).
const HAUTEUR_APPROCHE: f32 = 300.0;
/// Distance au milieu du navire sous laquelle il se pose (brins d'arrêt).
const ARRIVEE: f32 = 150.0;
/// Plus haut que cela au-dessus du pont (m), il n'accroche aucun brin.
const ACCROCHE: f32 = 20.0;
/// Vitesse où il aborde le point d'approche, en multiple de sa vitesse minimale.
const ABORDE: f32 = 1.3;
/// Visée en avant de lui en finale : cette part de la distance au navire, et au moins (m).
const VISEE_FINALE: (f32, f32) = (0.3, 400.0);

/// Ce qui change d'un avion embarqué pendant qu'il décide.
struct Etat {
    vol: Vol,
    avion: Avion,
    ordre: OrdreVol,
    pont: SurPont,
}

/// Décide pour un avion posé sur un pont, ou qui y va. Rend vrai s'il a décidé de ce tick, faux s'il suit la règle des
/// pistes.
#[allow(clippy::type_complexity)]
pub(super) fn decider(
    (ciel, catalogue): (&Ciel, &Catalogue),
    (a, t, f): (&Aeronef, &TypeAeronef, &VoilureFixe),
    (vol, avion, ordre, sur_pont): (&mut Mut<Vol>, &mut Mut<Avion>, &mut Mut<OrdreVol>, &mut Mut<SurPont>),
    (reservoir, emport): (f32, &Emport),
    spots: &mut Spots,
) -> bool {
    let en_l_air = vol.en_l_air();
    // À sec en l'air : la règle commune (panne sèche).
    if en_l_air && reservoir <= 0.0 {
        return false;
    }
    let a_la_reserve = reservoir <= t.reservoir * RESERVE;
    let mut x = Etat { vol: **vol, avion: **avion, ordre: **ordre, pont: **sur_pont };
    let decide = match (x.pont.0, x.ordre) {
        (Some(place), _) if x.vol.phase == PhaseVol::Pose => {
            x.avion.porte_avions = Some(place.navire);
            // Les nuages lui cachent le sol : il garde son ordre.
            let attend = plafond::attend(ciel, catalogue, (a, t), &x.ordre, emport);
            match spots.ponts.get(&place.navire) {
                Some(_) if attend => {}
                Some(p) if !a_la_reserve && fait_voler(x.ordre, place, emport) => {
                    x.catapulter(p, f);
                    spots.rendre(Some(place));
                    info!(numero = a.numero, "avion catapulté du navire {}", place.navire);
                }
                // Sans rien pour voler, ou en haute mer avec son navire (G-01).
                _ => x.ordre = OrdreVol::Tenir,
            }
            true
        }
        (_, OrdreVol::Apponter { navire }) if en_l_air => match spots.ponts.get(&navire).cloned() {
            Some(p) => {
                if x.pont.0.is_none_or(|place| place.navire != navire) {
                    spots.rendre(x.pont.0);
                    x.pont.0 = spots.reserver(navire, ciel, a_la_reserve);
                }
                x.avion.porte_avions = Some(navire);
                if x.approcher(&p, t, f) {
                    x.apponter(&p, navire);
                    info!(numero = a.numero, "avion posé sur le pont du navire {navire}");
                }
                true
            }
            // Le navire n'est plus : il tient en l'air.
            None => {
                (x.ordre, x.pont.0) = (OrdreVol::Tenir, None);
                false
            }
        },
        // Un autre ordre en vol : le spot réservé est rendu.
        (Some(place), _) if en_l_air => {
            spots.rendre(Some(place));
            x.pont.0 = None;
            x.avion.finale_pont = false;
            false
        }
        // Posé ailleurs que sur un pont : il n'a plus de porte-avions.
        (None, _) if x.vol.phase == PhaseVol::Pose => {
            x.avion.porte_avions = None;
            false
        }
        _ => false,
    };
    vol.set_if_neq(x.vol);
    avion.set_if_neq(x.avion);
    ordre.set_if_neq(x.ordre);
    sur_pont.set_if_neq(x.pont);
    decide
}

/// Cet ordre fait décoller un avion posé en `place`.
fn fait_voler(ordre: OrdreVol, place: Appontage, emport: &Emport) -> bool {
    match ordre {
        OrdreVol::Patrouiller { .. } | OrdreVol::Passer { .. } | OrdreVol::Poser { .. } => true,
        OrdreVol::Frapper { .. } => emport.nombre > 0,
        OrdreVol::Apponter { navire } => navire != place.navire,
        OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Treuiller { .. } | OrdreVol::Larguer { .. } => false,
    }
}

impl Etat {
    /// Catapulté du pont `p` : dans l'axe du navire, à sa vitesse minimale.
    fn catapulter(&mut self, p: &Pont, f: &VoilureFixe) {
        self.vol.phase = PhaseVol::Montee;
        (self.vol.cap, self.vol.hauteur) = (p.cap, p.hauteur);
        (self.avion.vitesse, self.avion.finale_pont) = (f.vitesse_min, false);
        self.pont.0 = None;
    }

    /// Vole vers le pont `p`, par le point d'approche puis en finale. Vrai : il est aux brins d'arrêt.
    fn approcher(&mut self, p: &Pont, t: &TypeAeronef, f: &VoilureFixe) -> bool {
        let (v, av) = (&mut self.vol, &mut self.avion);
        let axe = [p.cap.cos(), p.cap.sin()];
        // Le long de l'axe, depuis le milieu du navire ; négatif : derrière lui.
        let le_long = |d: f32| p.centre.offset([axe[0] * d, axe[1] * d]);
        let porte = le_long(-APPROCHE);
        let s = scalaire(p.centre.vector_to(v.pos), axe);
        let (d_centre, d_porte) = (v.pos.distance(p.centre), v.pos.distance(porte));
        let aligne = scalaire([v.cap.cos(), v.cap.sin()], axe) >= ALIGNE;
        let assez_bas = v.hauteur < 1.5 * HAUTEUR_APPROCHE;
        if !av.finale_pont && self.pont.0.is_some() && d_porte < ATTEINT / 2.0 && aligne && assez_bas {
            av.finale_pont = true;
        }
        // Finale manquée (navire dépassé, trop loin, plus de spot) : il reprend le circuit.
        if av.finale_pont && (s > -ARRIVEE / 2.0 || d_centre > APPROCHE * 1.5 || self.pont.0.is_none()) {
            av.finale_pont = false;
        }
        if av.finale_pont && d_centre <= ARRIVEE && v.hauteur - p.hauteur < ACCROCHE {
            return true;
        }
        let (cible, vitesse, hauteur) = if av.finale_pont {
            // La hauteur de la pente là où il sera le temps de la prendre.
            let k = ((d_centre - av.vitesse * PALIER) / APPROCHE).clamp(0.0, 1.0);
            let visee = s + (-s * VISEE_FINALE.0).clamp(VISEE_FINALE.1, VISEE);
            (le_long(visee), f.vitesse_min, p.hauteur + (HAUTEUR_APPROCHE - p.hauteur) * k)
        } else {
            let rayon = t.vitesse / f.virage.max(1e-3);
            // Près du point mais pas dans l'axe : il va assez en amont pour y faire demi-tour et revenir aligné.
            let en_amont = d_porte < 3.0 * rayon && !aligne;
            let cible = if en_amont { le_long(-APPROCHE - 4.0 * rayon) } else { porte };
            // Il ralentit et descend à temps : à la moitié de ce qu'il peut freiner, et avant de tourner près du point.
            let vitesse = (ABORDE * f.vitesse_min).hypot((acceleration(f) * d_porte).sqrt()).min(t.vitesse);
            let pente = DESCENTE * t.vitesse_verticale / t.vitesse.max(1.0);
            let hauteur = HAUTEUR_APPROCHE + (d_porte - 3.0 * rayon).max(0.0) * pente;
            (cible, vitesse, hauteur.min(v.hauteur.max(HAUTEUR_APPROCHE)).min(t.hauteur_croisiere))
        };
        v.vitesse = sans_ralentir(v.pos, cible, vitesse);
        v.vz = vers_la_hauteur(t, v, hauteur);
        v.phase = if v.hauteur > hauteur + 1.0 { PhaseVol::Descente } else { PhaseVol::Croisiere };
        false
    }

    /// Posé sur son spot du pont `p`, que le pont tient ensuite à jour ([`super::pont::suivre`]).
    fn apponter(&mut self, p: &Pont, navire: u32) {
        let place = self.pont.0.unwrap_or(Appontage { navire, spot: 0 });
        let v = &mut self.vol;
        v.phase = PhaseVol::Pose;
        v.pos = p.spots.get(usize::from(place.spot)).copied().unwrap_or(p.centre);
        (v.hauteur, v.cap) = (p.hauteur, p.cap);
        (v.vitesse, v.vz, v.elan) = ([0.0; 2], 0.0, Elan::default());
        (self.avion.vitesse, self.avion.finale_pont) = (0.0, false);
        (self.avion.frappe, self.avion.attente) = (None, None);
        self.ordre = OrdreVol::Tenir;
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::{Pos, TileId};

    use super::*;
    use crate::aeronefs::Reservoir;
    use crate::aeronefs::avion::piloter;

    const ICI: Pos = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };

    /// D'où qu'il vienne, il finit dans l'axe du navire, à la hauteur du pont et à sa vitesse d'approche.
    #[test]
    fn il_apponte_d_ou_qu_il_vienne() {
        let c = crate::logistique::stock::tests::base();
        let t = c.aeronef(c.id_aeronef("rafale-m").unwrap()).unwrap();
        let f = t.voilure_fixe.as_ref().unwrap();
        let place = Appontage { navire: 0, spot: 0 };
        for k in 0..48u8 {
            let (loin, angle) = ([800.0, 4_000.0, 9_000.0, 30_000.0][usize::from(k % 4)], f32::from(k) * 0.9);
            let (de, cap) = (ICI.offset([loin * angle.cos(), loin * angle.sin()]), f32::from(k) * 2.3);
            let mut x = Etat {
                vol: Vol { phase: PhaseVol::Croisiere, ..Vol::pose(de, t.hauteur_croisiere, cap) },
                avion: Avion { vitesse: t.vitesse, ..Avion::hors_piste(ICI) },
                ordre: OrdreVol::Apponter { navire: 0 },
                pont: SurPont(Some(place)),
            };
            let vitesse = [12.0 * 0.4f32.cos(), 12.0 * 0.4f32.sin()];
            let mut p = Pont { centre: ICI, cap: 0.4, hauteur: 17.0, spots: vec![], vitesse, largeur: 64.0, mer: 0.0 };
            let mut ticks = 0;
            while !x.approcher(&p, t, f) {
                piloter((&mut x.vol, &mut x.avion), &mut Reservoir(t.reservoir), (t, f), false);
                p.centre = p.centre.offset(vitesse.map(|w| w * crate::app::DT));
                ticks += 1;
                assert!(ticks < 12_000, "de {loin} m, essai {k} : il tourne encore, {:?}", x.vol);
            }
            let v = p.centre.vector_to(x.vol.pos);
            let ecart = (v[0] * p.cap.sin() - v[1] * p.cap.cos()).abs();
            assert!(ecart < 15.0, "essai {k} : à {ecart} m de l'axe");
            assert!(x.vol.hauteur - p.hauteur < ACCROCHE, "essai {k} : à {} m", x.vol.hauteur);
            assert!(x.avion.vitesse < 1.1 * f.vitesse_min, "essai {k} : à {} m/s", x.avion.vitesse);
        }
    }
}
