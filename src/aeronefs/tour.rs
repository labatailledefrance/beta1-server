//! La tour de contrôle (B-07) : qui a chaque piste.
//!
//! Une piste est tenue par l'avion dont [`Avion::piste`] la désigne ; un avion détruit la rend. Libre, elle va à la première
//! demande : l'atterrissage avant le décollage, puis le premier arrivé, puis le plus petit numéro. Coupée par des cratères
//! pour celui qui la demande, elle passe au suivant (B-05).
//!
//! **Un seul partage** : un avion qui se pose la prend à dix kilomètres, deux à trois minutes avant de la toucher ; un
//! chasseur la quitte en une. Un avion au sol et un autre en approche la tiennent donc ensemble quand le premier a le temps
//! d'en partir, [`MARGE`] comprise. S'il y est encore quand l'autre arrive ([`TROP_TARD`]), celui-ci remet les gaz et garde
//! son rang. Les durées sont des estimations, d'après ce que valent les avions ([`Usage`]) : jamais deux avions n'y roulent.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::piste::RefPiste;
use beta1_common::protocol::PhaseVol;

use super::avion::{Avion, Demande, FINALE, Roulage, Taxi, acceleration, vitesse_approche};
use super::pistes::{EtatPiste, Pistes};
use super::{Aeronef, Vol};
use crate::app::Tick;
use crate::catalogue::{Catalogue, TypeAeronef, VoilureFixe};
use crate::meteo::{Ciel, Horloge, Meteo};

/// Entre le départ de l'un et l'arrivée de l'autre, au moins (s).
const MARGE: f32 = 15.0;
/// La piste encore occupée à ce temps du seuil (s), il remet les gaz.
const TROP_TARD: f32 = 12.0;
/// À chaque étape du roulage, il pivote, prend sa vitesse et la perd (s).
const ETAPE: f32 = 15.0;

/// Ce qu'un avion fait d'une piste.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Usage {
    /// Au sol, il l'aura quittée dans ce temps (s) ; l'infini : on ne sait pas.
    AuSol(f32),
    /// En vol, il la touchera dans ce temps (s).
    EnVol(f32),
}

/// Qui tient une piste : dans combien de temps (s) l'avion au sol la quitte, et celui en approche la touche.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Prise {
    au_sol: Option<f32>,
    en_vol: Option<f32>,
    /// Un avion est posé dessus, sans emplacement.
    bloquee: bool,
}

impl Prise {
    /// Un avion de plus s'en sert ; deux au même titre, par un état ancien : le plus gênant des deux compte.
    fn prendre(&mut self, usage: Usage) {
        match usage {
            Usage::AuSol(t) => self.au_sol = Some(self.au_sol.map_or(t, |x| x.max(t))),
            Usage::EnVol(t) => self.en_vol = Some(self.en_vol.map_or(t, |x| x.min(t))),
        }
    }

    /// Celui qui la demande pour en faire cet `usage` peut la prendre maintenant.
    fn accepte(&self, usage: Usage) -> bool {
        let (au_sol, en_vol, autre) = match usage {
            Usage::AuSol(t) => (Some(t), self.en_vol, self.au_sol),
            Usage::EnVol(t) => (self.au_sol, Some(t), self.en_vol),
        };
        autre.is_none() && au_sol.zip(en_vol).is_none_or(|(part, arrive)| part + MARGE <= arrive)
    }

    /// Celui qui arrive la trouvera occupée.
    fn trop_tard(&self) -> bool {
        self.au_sol.is_some() && self.en_vol.is_some_and(|t| t < TROP_TARD)
    }
}

/// Temps (s) pour rouler au sol de `de` au bout des `etapes`.
fn roulage(f: &VoilureFixe, de: Pos, etapes: impl IntoIterator<Item = Pos>) -> f32 {
    let mut la = de;
    etapes.into_iter().map(|e| std::mem::replace(&mut la, e).distance(e) / f.vitesse_roulage + ETAPE).sum()
}

/// Temps (s) de ce qui reste, à `vitesse`, de la course au décollage.
fn envol(f: &VoilureFixe, vitesse: f32) -> f32 {
    2.0 * f.roulage / f.vitesse_min * (1.0 - vitesse / f.vitesse_min).max(0.0)
}

/// Temps (s) pour faire `distance` m depuis `vitesse`, en ralentissant à sa vitesse de finale.
fn finale(f: &VoilureFixe, distance: f32, vitesse: f32) -> f32 {
    let (v, a) = (vitesse.max(f.vitesse_min), acceleration(f));
    let freine = (v * v - f.vitesse_min * f.vitesse_min) / (2.0 * a);
    if freine < distance { (v - f.vitesse_min) / a + (distance - freine) / f.vitesse_min } else { distance / v }
}

/// Temps (s) avant qu'un avion en approche touche la piste ; sans approche, aucun.
fn arrivee(v: &Vol, av: &Avion, (t, f): (&TypeAeronef, &VoilureFixe)) -> f32 {
    let Some(ap) = av.approche else { return 0.0 };
    if ap.finale {
        return finale(f, v.pos.distance(ap.seuil), av.vitesse);
    }
    let vitesse = vitesse_approche(t, f);
    v.pos.distance(ap.entree()) / vitesse.max(av.vitesse) + finale(f, FINALE, vitesse)
}

/// Ce que fait de la piste `r` (`etat`, si sa tile est lue) l'avion qui la tient ou la demande, le vent étant `vent`.
fn usage(
    r: RefPiste,
    (v, av): (&Vol, &Avion),
    (t, f): (&TypeAeronef, &VoilureFixe),
    etat: Option<EtatPiste>,
    vent: impl Fn(Pos) -> [f32; 2],
) -> Usage {
    if v.en_l_air() {
        return Usage::EnVol(arrivee(v, av, (t, f)));
    }
    Usage::AuSol(match (v.phase, av.taxi) {
        (PhaseVol::Roulage, _) if av.roulage == Some(Roulage::Decollage) => envol(f, av.vitesse),
        // Il la rend sur l'axe, au bout de sa première étape.
        (PhaseVol::Taxi, Some(x)) if x.vers_emplacement => roulage(f, v.pos, restantes(&x).take(1)),
        (PhaseVol::Taxi, Some(x)) => roulage(f, v.pos, restantes(&x)) + envol(f, 0.0),
        (PhaseVol::Pose, None) if av.emplacement.is_some() => etat.map_or(f32::INFINITY, |e| {
            let seuil = e.piste.seuil(r.tile, e.piste.face_au_vent(vent(v.pos)));
            roulage(f, v.pos, [e.piste.entree(r.tile, v.pos), seuil]) + envol(f, 0.0)
        }),
        _ => f32::INFINITY,
    })
}

/// Étapes qui restent à un roulage.
fn restantes(x: &Taxi) -> impl Iterator<Item = Pos> {
    x.etapes.into_iter().take(x.nombre.into()).skip(x.suivante.into())
}

/// Contrôle des pistes (phase Decision, avant les décisions des avions).
pub(super) fn controler(
    (tick, horloge, meteo): (Res<Tick>, Res<Horloge>, Res<Meteo>),
    catalogue: Res<Catalogue>,
    pistes: Pistes,
    mut avions: Query<(&Aeronef, &Vol, &mut Avion)>,
) {
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let vent = |p: Pos| ciel.meteo(p).vent_ms();
    let mut liste: Vec<_> = avions.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    let voilure = |a: &Aeronef| catalogue.aeronef(a.genre).and_then(|t| Some((t, t.voilure_fixe.as_ref()?)));
    let mut tenues: BTreeMap<RefPiste, Prise> = BTreeMap::new();
    for (a, v, av) in &liste {
        let Some((r, (t, f))) = av.piste.zip(voilure(a)) else { continue };
        let prise = tenues.entry(r).or_default();
        prise.prendre(usage(r, (v, av), (t, f), pistes.pour(r, f.roulage), vent));
        prise.bloquee |= v.phase == PhaseVol::Pose && av.emplacement.is_none() && av.taxi.is_none();
    }
    for (_, v, av) in &mut liste {
        // Retirée à celui qui arrive : il remettra les gaz ([`super::avion`]).
        if v.en_l_air()
            && let Some(prise) = av.piste.and_then(|r| tenues.get_mut(&r)).filter(|p| p.trop_tard())
        {
            prise.en_vol = None;
            av.piste = None;
        }
    }
    let mut demandes: Vec<(usize, Demande)> = liste
        .iter()
        .enumerate()
        .filter(|(_, (_, _, av))| av.piste.is_none())
        .filter_map(|(k, (_, _, av))| Some((k, av.demande?)))
        .collect();
    demandes.sort_unstable_by_key(|(k, d)| (!d.atterrissage, d.depuis, liste[*k].0.numero));
    let mut bloques: BTreeSet<usize> = BTreeSet::new();
    for (k, d) in demandes {
        let (a, v, av) = &mut liste[k];
        let Some((t, f)) = voilure(a) else { continue };
        let etat = pistes.pour(d.piste, f.roulage);
        if etat.is_some_and(|p| p.coupee) {
            bloques.insert(k);
            continue;
        }
        let prise = tenues.entry(d.piste).or_default();
        let voulu = usage(d.piste, (v, av), (t, f), etat, vent);
        if prise.accepte(voulu) {
            prise.prendre(voulu);
            av.piste = Some(d.piste);
            av.demande = None;
            info!(numero = a.numero, "avion : piste accordée");
        } else if prise.bloquee {
            bloques.insert(k);
        }
    }
    for (k, (_, _, av)) in liste.iter_mut().enumerate() {
        let b = bloques.contains(&k);
        if av.bloque != b {
            av.bloque = b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::Gabarit;
    use beta1_common::geo::TileId;

    /// Un chasseur : 72 m/s en finale, 450 m de course.
    fn chasseur() -> VoilureFixe {
        VoilureFixe {
            vitesse_min: 72.0,
            roulage: 450.0,
            virage: 0.14,
            vitesse_roulage: 11.0,
            gabarit: Gabarit::Chasseur,
            sommaire: false,
            embarque: false,
            portee_bruit: 3000.0,
        }
    }

    fn en(x: f32) -> Pos {
        Pos { tile: TileId { ix: 146, iy: 6837 }, local: [x, 0.0] }
    }

    #[test]
    fn les_durees_sont_celles_du_jeu() {
        let f = chasseur();
        // Le jeu : 120 à 140 s de dix kilomètres au seuil, 12 s de course.
        assert!((115.0..140.0).contains(&finale(&f, FINALE, 144.0)), "{}", finale(&f, FINALE, 144.0));
        assert!((12.0..13.0).contains(&envol(&f, 0.0)) && envol(&f, 72.0) == 0.0);
        // Tout près, il n'a plus le temps de ralentir.
        assert_eq!(finale(&f, 288.0, 144.0), 2.0);
        assert_eq!(roulage(&f, en(0.0), [en(110.0), en(0.0)]), 20.0 + 2.0 * ETAPE);
    }

    /// Un décollage passe pendant l'approche d'un autre s'il en a le temps ; jamais deux au sol, ni deux en approche.
    #[test]
    fn une_piste_se_partage_entre_un_depart_et_une_arrivee() {
        let mut p = Prise::default();
        assert!(p.accepte(Usage::AuSol(f32::INFINITY)) && p.accepte(Usage::EnVol(10.0)));
        p.prendre(Usage::EnVol(130.0));
        assert!(p.accepte(Usage::AuSol(130.0 - MARGE)) && !p.accepte(Usage::AuSol(131.0 - MARGE)));
        assert!(!p.accepte(Usage::EnVol(300.0)) && !p.accepte(Usage::AuSol(f32::INFINITY)));
        p.prendre(Usage::AuSol(60.0));
        assert!(!p.accepte(Usage::AuSol(1.0)) && !p.trop_tard());
        p.en_vol = Some(TROP_TARD - 1.0);
        assert!(p.trop_tard());
        // L'inverse : il se présente pendant que l'autre roule vers le seuil.
        let part = Prise { au_sol: Some(60.0), ..Prise::default() };
        assert!(part.accepte(Usage::EnVol(130.0)) && !part.accepte(Usage::EnVol(60.0)));
        let pose = Prise { au_sol: Some(f32::INFINITY), bloquee: true, ..Prise::default() };
        assert!(!pose.accepte(Usage::EnVol(1_000.0)));
    }
}
