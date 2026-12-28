//! Vol en formation (D-01) : les aéronefs qui ont le même ordre et se rejoignent en l'air volent ensemble, sans ordre du
//! joueur.
//!
//! Le premier d'entre eux (le plus petit numéro) mène : il suit l'ordre, un peu moins vite que le plus lent, vire
//! large, et ralentit encore à mesure que l'un des siens est loin derrière, ou tant qu'il roule vers la piste. Les
//! autres tiennent leur place derrière lui : les hélicoptères à la file, en quinconce ; les avions en V. Chacun règle
//! sa vitesse sur celui qu'il suit et prend le virage avec lui ([`suivre`]), à la mesure de ce que permet son inertie
//! ([`super::inertie`]).
//!
//! La formation se défait près du but : chacun choisit alors sa place où se poser, attend son tour de piste ou prend son
//! axe de tir. Elle se refait après, s'ils repartent ensemble. Ceux d'une même patrouille et d'un même type prennent aussi
//! un circuit au même point ([`rangs`]) ; les autres s'y espacent.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::PhaseVol;

use super::avion::{Avion, FINALE};
use super::axe::{ATTEINT, scalaire};
use super::inertie::{ALIGNEMENT, REACTION, VIRAGE, profil, vers_la_hauteur};
use super::soute::Soute;
use super::treuil::allure;
use super::{Aeronef, DEGAGEMENT, OrdreVol, Vol, mene_a};
use crate::catalogue::{Catalogue, IdAeronef, TypeAeronef};

/// Aéronefs au plus dans une formation : au-delà, une autre.
const AU_PLUS: usize = 8;
/// Il ralliera la formation d'un autre s'il en est à moins de cela (m) : hélicoptères, avions.
const RALLIEMENT: (f32, f32) = (5_000.0, 40_000.0);
/// À moins de cela de sa place, il la gagne d'après celui qu'il suit ; plus loin, il va où va son ordre (m).
const EN_VUE: (f32, f32) = (1_500.0, 3_000.0);
/// Allures des deux au plus dans ce rapport : un chasseur n'attend pas un drone.
const MEME_ALLURE: f32 = 0.75;
/// Allure de celui qui mène, en part de celle du plus lent : les autres ont de quoi reprendre leur place ; et quand il en
/// attend un.
const MENE: f32 = 0.95;
const ATTEND: f32 = 0.8;
/// Il ralentit à mesure que l'un d'eux est derrière sa place, et l'attend tout à fait à cela (m).
const RETARD: f32 = 150.0;
/// Un hélicoptère quitte la formation à moins de cela du point où il se pose ; un avion, à moins de cela de l'entrée de
/// son axe, en plus de la longueur d'une approche (m).
const PRES_DU_BUT: (f32, f32) = (350.0, 3.0 * ATTEINT);
/// Écart à celui qu'il suit, en envergures, et au moins (m) ; de côté, sa part de cet écart.
const ECART: (f32, f32) = (3.6, 40.0);
const DE_COTE: (f32, f32) = (0.6, 0.9);
/// Étagement : chacun un peu plus haut que celui qu'il suit (m).
const ETAGE: f32 = 1.5;
/// Vitesse où il reprend sa place, par rapport à celui qu'il suit, au plus (m/s) ; accélération (m/s²) et temps (s) qu'il
/// y met.
const REPRISE: f32 = 40.0;
const SOUPLESSE: f32 = 2.0;
const DOUCEUR: (f32, f32) = (2.0, 4.0);
/// Un hélicoptère à plus de cela de sa place y va tout droit (m), à cela de plus que celui qu'il suit (m/s).
const TOUT_DROIT: (f32, f32) = (60.0, 150.0);
const PLUS_VITE: f32 = 20.0;
/// Part de la vitesse de celui qu'il suit sous laquelle il ne ralentit pas pour l'attendre : hélicoptères, avions.
const AU_MOINS: (f32, f32) = (0.3, 0.75);
/// Part de ce qu'il peut virer qu'il prend quand il mène, hélicoptères et avions : les autres ont de quoi garder leur place.
pub(super) const VIRE_LARGE: (f32, f32) = (0.6, 0.8);
/// Un hélicoptère qui mène vire large tant que son but est à plus de cela, en rayons de ce virage : plus près, il en ferait
/// le tour.
const VIRE_SERRE: f32 = 2.5;

/// Celui que suit un aéronef en formation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Suivi {
    /// Numéro de celui qui mène.
    pub chef: u32,
    /// Hauteur de croisière de celui-ci (m) : il ne vole pas plus haut.
    pub hauteur: f32,
}

/// Ceux qui volent en formation à ce tick, par leur numéro ; celui qui mène n'y est pas.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Escadrilles(pub BTreeMap<u32, Suivi>);

crate::etat::format::sauver_struct!(Suivi { chef, hauteur });
crate::etat::format::sauver_newtype!(Escadrilles);

impl Escadrilles {
    /// Celui que suit l'aéronef `numero`.
    pub fn chef(&self, numero: u32) -> Option<u32> {
        self.0.get(&numero).map(|s| s.chef)
    }

    /// Hauteur que ne dépasse pas l'aéronef `numero`, s'il en suit un autre (m).
    pub fn hauteur(&self, numero: u32) -> Option<f32> {
        self.0.get(&numero).map(|s| s.hauteur)
    }

    /// D'autres suivent l'aéronef `numero`.
    pub fn mene(&self, numero: u32) -> bool {
        self.0.values().any(|s| s.chef == numero)
    }
}

/// Rang de chacun des aéronefs d'un ordre (sa formation, son type), et nombre de rangs : ceux d'une même formation et d'un
/// même type ont le même.
pub(super) fn rangs(aeronefs: impl Iterator<Item = (Option<u32>, IdAeronef)>) -> (Vec<usize>, usize) {
    let (mut vus, mut n) = (BTreeMap::new(), 0);
    let mut suivant = || {
        n += 1;
        n - 1
    };
    let rangs = aeronefs
        .map(|(formation, genre)| match formation {
            Some(f) => *vus.entry((f, genre)).or_insert_with(&mut suivant),
            None => suivant(),
        })
        .collect();
    (rangs, n)
}

/// Un aéronef en l'air, ou qui va décoller, au début du tick.
struct Appareil<'a> {
    /// Son rang dans la liste.
    k: usize,
    numero: u32,
    vol: Vol,
    ordre: OrdreVol,
    t: &'a TypeAeronef,
    /// Son allure de croisière (m/s).
    allure: f32,
    avion: bool,
}

impl Appareil<'_> {
    /// Les deux peuvent voler ensemble : même ordre, même nature, allures voisines, assez près.
    fn va_avec(&self, o: &Appareil) -> bool {
        let rapport = self.allure.min(o.allure) / self.allure.max(o.allure).max(1.0);
        let portee = if self.avion { RALLIEMENT.1 } else { RALLIEMENT.0 };
        self.avion == o.avion
            && self.ordre == o.ordre
            && rapport >= MEME_ALLURE
            && self.vol.pos.distance(o.vol.pos) <= portee
    }

    /// Écart d'un appareil à celui qu'il suit (m) : derrière, et de côté.
    fn ecart(&self) -> [f32; 2] {
        let e = (self.t.envergure * ECART.0).max(ECART.1);
        [e, e * if self.avion { DE_COTE.1 } else { DE_COTE.0 }]
    }
}

/// Il va quelque part où d'autres peuvent aller avec lui.
fn en_route(o: &OrdreVol) -> bool {
    !matches!(o, OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Apponter { .. })
}

/// Il est loin de son but : il peut mener. Près de lui, chacun fait sa manœuvre.
fn loin_du_but(v: &Vol, o: &OrdreVol, avion: Option<&Avion>) -> bool {
    match (avion, *o) {
        (None, OrdreVol::Poser { but } | OrdreVol::Treuiller { but, .. }) => v.pos.distance(but) > PRES_DU_BUT.0,
        (None, _) => true,
        (Some(av), OrdreVol::Poser { but }) => {
            let attend = av.demande.is_some() || av.piste.is_some() || av.approche.is_some_and(|a| a.finale);
            !attend && v.pos.distance(but) > FINALE + PRES_DU_BUT.1
        }
        (Some(av), OrdreVol::Frapper { de, .. } | OrdreVol::Larguer { de, .. }) => {
            av.frappe.is_none_or(|f| !f.sur_axe) && v.pos.distance(de) > FINALE + PRES_DU_BUT.1
        }
        (Some(_), _) => true,
    }
}

/// Celui que suit le `rang`-ième d'une formation, et le côté où il se tient (1 : à droite).
fn place(rang: usize, avion: bool) -> (usize, f32) {
    let cote = if rang % 2 == 1 { 1.0 } else { -1.0 };
    // En V, chacun suit celui de son aile ; à la file, le précédent.
    (if avion { rang.saturating_sub(2) } else { rang - 1 }, cote)
}

/// Ce que doit faire `x` pour tenir sa place derrière `g`, du côté `cote`.
struct Tenue {
    /// Vitesse voulue (m/s).
    vitesse: [f32; 2],
    /// Distance à sa place (m) ; sa part le long de la marche de `g`, positive s'il est en retard.
    distance: f32,
    retard: f32,
}

/// Vitesse où `x` tient sa place derrière `g` : celle de cette place, qui tourne avec `g`, prise à temps pour virer avec
/// lui, plus de quoi la rejoindre.
fn suivre(x: &Appareil, g: &Appareil, cote: f32) -> Tenue {
    let [derriere, lateral] = x.ecart();
    let marche = g.vol.elan.vitesse;
    let allure = marche[0].hypot(marche[1]);
    // Son nez, plutôt que sa marche : en vol lent, elle n'a pas de sens.
    let axe = [g.vol.cap.cos(), g.vol.cap.sin()];
    let gauche = [-axe[1], axe[0]];
    let place = [0, 1].map(|k| -derriere * axe[k] - cote * lateral * gauche[k]);
    let vers = x.vol.pos.vector_to(g.vol.pos.offset(place));
    let distance = vers[0].hypot(vers[1]);
    let retard = scalaire(vers, axe);
    let lacet = g.vol.elan.lacet;
    let tourne = [marche[0] - lacet * place[1], marche[1] + lacet * place[0]];
    let (s, c) = (lacet * if x.avion { ALIGNEMENT } else { REACTION }).sin_cos();
    let place = [tourne[0] * c - tourne[1] * s, tourne[0] * s + tourne[1] * c];
    let douceur = if x.avion { DOUCEUR.1 } else { DOUCEUR.0 };
    let mut v = place;
    if x.avion {
        let avance = profil(retard, REPRISE, SOUPLESSE, douceur);
        let de_cote = profil(scalaire(vers, gauche), 0.3 * allure, SOUPLESSE, douceur);
        v = [0, 1].map(|k| place[k] + avance * axe[k] + de_cote * gauche[k]);
    } else if distance > 0.01 {
        let droit = ((distance - TOUT_DROIT.0) / (TOUT_DROIT.1 - TOUT_DROIT.0)).clamp(0.0, 1.0);
        let reprise = profil(distance, REPRISE, SOUPLESSE, douceur);
        v = [0, 1].map(|k| {
            let u = vers[k] / distance;
            (1.0 - droit) * (place[k] + reprise * u) + droit * (allure + PLUS_VITE) * u
        });
    }
    // Il attend celui qu'il suit sans faire demi-tour vers lui.
    let au_moins = allure * if x.avion { AU_MOINS.1 } else { AU_MOINS.0 };
    let long = scalaire(v, axe);
    if long < au_moins && allure > PLUS_VITE {
        v = [0, 1].map(|k| v[k] + (au_moins - long) * axe[k]);
    }
    let n = v[0].hypot(v[1]);
    if n > x.allure {
        v = v.map(|w| w / n * x.allure);
    }
    Tenue { vitesse: v, distance, retard }
}

/// Les formations des `volants` : chacun rejoint la première où il a sa place, ou en mène une s'il le peut.
fn rassembler<'a, 't>(
    volants: &'a [Appareil<'t>],
    peut_mener: impl Fn(&Appareil) -> bool,
) -> Vec<Vec<&'a Appareil<'t>>> {
    let mut formations: Vec<Vec<&Appareil>> = Vec::new();
    for x in volants {
        match formations.iter().position(|f| f.len() < AU_PLUS && f[0].va_avec(x)) {
            Some(i) => formations[i].push(x),
            None if peut_mener(x) => formations.push(vec![x]),
            None => {}
        }
    }
    formations
}

/// Ceux qui suivent le premier de la formation `f` tiennent leur place : leur vol voulu dans `voulues`. Rend de combien
/// celui qui mène les attend : de 0, tous sont à leur place, à 1, l'un d'eux est loin derrière la sienne.
fn tenir_les_rangs(f: &[&Appareil], suivis: &mut BTreeMap<u32, Suivi>, voulues: &mut Vec<(usize, Vol)>) -> f32 {
    let chef = f[0];
    let mut attend: f32 = 0.0;
    for (rang, x) in f.iter().enumerate().skip(1) {
        let (guide, cote) = place(rang, x.avion);
        let tenue = suivre(x, f[guide], cote);
        attend = attend.max((tenue.retard / RETARD).min(1.0));
        suivis.insert(x.numero, Suivi { chef: chef.numero, hauteur: chef.t.hauteur_croisiere });
        let en_vue = tenue.distance <= if x.avion { EN_VUE.1 } else { EN_VUE.0 };
        // Un hélicoptère qui décolle monte d'abord droit.
        if !en_vue || (!x.avion && x.vol.hauteur < 2.0 * DEGAGEMENT) {
            continue;
        }
        let mut v = x.vol;
        v.vitesse = tenue.vitesse;
        let hauteur = (chef.vol.hauteur + ETAGE * rang as f32).min(x.t.hauteur_croisiere);
        let max = x.t.vitesse_verticale;
        v.vz = (chef.vol.elan.vz + vers_la_hauteur(x.t, &v, hauteur)).clamp(-max, max);
        // Celui qui mène parti, il reprendra le circuit où il en est.
        (v.avance, v.circuit) = (chef.vol.avance, chef.vol.circuit);
        voulues.push((x.k, v));
    }
    attend
}

/// Vitesse voulue de l'hélicoptère `v` qui en mène d'autres vers `but`, d'après celle qu'il voudrait seul : sans virer si
/// serré que les siens s'écarteraient, ni ralentir pour virer.
fn virer_large(v: &Vol, but: Pos, voulue: [f32; 2]) -> [f32; 2] {
    let (allure, n) = (v.elan.vitesse[0].hypot(v.elan.vitesse[1]), voulue[0].hypot(voulue[1]));
    let virage = VIRE_LARGE.0 * VIRAGE;
    if allure < PLUS_VITE || n < 1.0 || v.pos.distance(but) < VIRE_SERRE * allure * allure / virage {
        return voulue;
    }
    let sens = v.elan.vitesse.map(|x| x / allure);
    let cote = [-sens[1], sens[0]];
    let (max, de_cote) = (virage * REACTION, scalaire(voulue, cote));
    if de_cote.abs() <= max && scalaire(voulue, sens) > 0.0 {
        return voulue;
    }
    let de_cote = max.min(0.9 * n).copysign(de_cote);
    let avant = (n * n - de_cote * de_cote).sqrt();
    [0, 1].map(|k| sens[k] * avant + cote[k] * de_cote)
}

/// Le vol voulu de celui qui mène la formation `f`, s'il va trop vite pour les siens ou vire trop serré ; `attend` : de
/// combien il les attend, de 0 à 1.
fn mener(f: &[&Appareil], attend: f32) -> Option<(usize, Vol)> {
    let chef = f[0];
    let plus_lent = f.iter().map(|x| x.allure).fold(f32::INFINITY, f32::min);
    let au_moins = chef.t.voilure_fixe.as_ref().map_or(0.0, |x| x.vitesse_min);
    let allure = (plus_lent * (MENE - (MENE - ATTEND) * attend)).max(au_moins);
    let mut v = chef.vol;
    let n = v.vitesse[0].hypot(v.vitesse[1]);
    if n > allure {
        v.vitesse = v.vitesse.map(|w| w / n * allure);
    }
    if let Some(but) = mene_a(&v, &chef.ordre).filter(|_| !chef.avion) {
        v.vitesse = virer_large(&v, but, v.vitesse);
    }
    (v != chef.vol).then_some((chef.k, v))
}

/// Range en formation ceux qui vont au même endroit, et corrige leur vitesse (phase Decision, après les décisions de vol).
#[allow(clippy::type_complexity)]
pub(super) fn voler_ensemble(
    catalogue: Res<Catalogue>,
    mut escadrilles: ResMut<Escadrilles>,
    mut aeronefs: Query<(&Aeronef, &mut Vol, &OrdreVol, Option<&Avion>, &Soute)>,
) {
    let mut liste: Vec<_> = aeronefs.iter_mut().filter(|x| en_route(x.2)).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    let en_vol = |v: &Vol| matches!(v.phase, PhaseVol::Montee | PhaseVol::Croisiere);
    let appareil = |k: usize| {
        let (a, vol, ordre, avion, soute) = &liste[k];
        let t = catalogue.aeronef(a.genre)?;
        let (numero, vol, ordre, avion) = (a.numero, **vol, **ordre, avion.is_some());
        Some(Appareil { k, numero, vol, ordre, t, allure: allure(t, soute), avion })
    };
    let volants: Vec<Appareil> = (0..liste.len()).filter(|&k| en_vol(&liste[k].1)).filter_map(appareil).collect();
    // Avions du même ordre qui roulent, ou attendent la piste : on les attend.
    let au_sol = |k: &usize| {
        let (_, v, _, avion, _) = &liste[*k];
        let demande = avion.is_some_and(|a| a.demande.is_some() && !a.bloque);
        matches!(v.phase, PhaseVol::Taxi | PhaseVol::Roulage) || (v.phase == PhaseVol::Pose && demande)
    };
    let attendus: Vec<Appareil> = (0..liste.len()).filter(au_sol).filter_map(appareil).collect();
    let peut_mener = |x: &Appareil| loin_du_but(&x.vol, &x.ordre, liste[x.k].3);
    let mut suivis = BTreeMap::new();
    let mut voulues: Vec<(usize, Vol)> = Vec::new();
    for f in rassembler(&volants, peut_mener) {
        let attend = attendus.iter().any(|x| f[0].va_avec(x));
        if f.len() > 1 || attend {
            let retard = tenir_les_rangs(&f, &mut suivis, &mut voulues);
            voulues.extend(mener(&f, if attend { 1.0 } else { retard }));
        }
    }
    for (k, v) in voulues {
        *liste[k].1 = v;
    }
    escadrilles.set_if_neq(Escadrilles(suivis));
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::TileId;

    use super::*;
    use crate::aeronefs::inertie::{helicoptere, passer};

    const ICI: Pos = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };

    fn nh90() -> TypeAeronef {
        let c = crate::logistique::stock::tests::base();
        c.aeronef(c.id_aeronef("nh90-caiman-tth").unwrap()).unwrap().clone()
    }

    #[test]
    fn une_patrouille_prend_le_circuit_au_meme_point() {
        let (a, b) = (IdAeronef(1), IdAeronef(2));
        let v = [(Some(4), a), (None, a), (Some(4), a), (Some(4), b), (None, a)];
        assert_eq!(rangs(v.into_iter()), (vec![0, 1, 0, 2, 3], 4));
    }

    #[test]
    fn a_la_file_ou_en_v() {
        let places = |avion| [1, 2, 3, 4].map(|r| place(r, avion));
        assert_eq!(places(false), [(0, 1.0), (1, -1.0), (2, 1.0), (3, -1.0)]);
        assert_eq!(places(true), [(0, 1.0), (0, -1.0), (1, 1.0), (2, -1.0)]);
    }

    /// Deux hélicoptères prennent leur place derrière un troisième, et la gardent quand il vire.
    #[test]
    fn ils_prennent_leur_place_et_la_gardent_en_virage() {
        let t = nh90();
        let mut vols = [[0.0, 0.0], [-400.0, 150.0], [-700.0, -100.0]].map(|p| Vol::pose(ICI.offset(p), 100.0, 0.0));
        let buts = [ICI.offset([6000.0, 0.0]), ICI.offset([6000.0, 9000.0])];
        let mut au_plus: f32 = 0.0;
        for tick in 0..4000 {
            let but = buts[usize::from(tick > 1600)];
            vols[0].vitesse = passer(&vols[0], but, t.vitesse, t.vitesse);
            let ordre = OrdreVol::Passer { but, boucle: false };
            let x: Vec<Appareil> = (0..3)
                .map(|k| Appareil { k, numero: k as u32, vol: vols[k], ordre, t: &t, allure: t.vitesse, avion: false })
                .collect();
            if tick > 1500 {
                let places = [suivre(&x[1], &x[0], 1.0), suivre(&x[2], &x[1], -1.0)];
                au_plus = places.iter().fold(au_plus, |m, p| m.max(p.distance));
            }
            let mut voulues = Vec::new();
            let f: Vec<&Appareil> = x.iter().collect();
            let attend = tenir_les_rangs(&f, &mut BTreeMap::new(), &mut voulues);
            voulues.extend(mener(&f, attend));
            for (k, v) in voulues {
                vols[k] = v;
            }
            vols.iter_mut().for_each(|v| helicoptere(v, &t));
        }
        assert!(au_plus < 25.0, "jusqu'à {au_plus} m de leur place");
        assert!(vols[0].pos.distance(vols[1].pos) > 40.0, "ils gardent leurs distances");
    }
}
