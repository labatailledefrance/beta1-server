//! **Abris** (A-17, A-11) : qui est à l'abri du froid et de la chaleur, et ce que le temps coûte aux
//! autres.
//!
//! - **À l'abri** : à bord d'un véhicule ou d'un aéronef, dans un bâtiment, ou logé par une tente ou un
//!   abri modulaire bâti. Une construction prend ceux qui se tiennent autour d'elle, à l'arrêt, dans
//!   la limite de ses places ([`Loges`]) ; personne n'y entre vraiment, comme dans un hôpital de
//!   campagne.
//! - **Chauffé** : quand il fait froid, chacun demande sa part de bois pour une heure au dépôt à portée
//!   ([`Sante::chauffe`]) ; un abri sans bois protège moins.
//! - **Froid** : il use les vêtements chauds et les couvertures, au hasard des heures passées dehors ;
//!   usés, ils sont redemandés au dépôt.
//! - **Chaleur** : au-dessus d'une température ressentie (humidité comprise), on boit et on se fatigue
//!   davantage.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::ReglesSante;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::MeteoLocale;

use super::{ARRET, Activite, COUVERTURE, Contexte, H, HEURE, Sante, VETEMENTS};
use crate::app::{Tick, secondes, ticks_de};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::tiles::autour;
use crate::unites::{ABord, Dedans, Mobile, Unite};

/// Période où l'on compte qui loge où (ticks) : 10 s.
const PERIODE: u64 = secondes(10);
/// Tick de ce compte dans sa période, à l'écart des autres tâches.
const PHASE: u64 = secondes(7);

/// Personnes logées par une construction : numéro de la personne, puis de la construction.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Loges(pub BTreeMap<u32, u32>);

crate::etat::format::sauver_newtype!(Loges);

/// Une construction bâtie qui loge des gens, et les places qu'il lui reste.
struct Logis {
    numero: u32,
    pos: Pos,
    rayon: f32,
    places: u16,
}

/// Une personne au sol, dehors : ni à bord ni dans un bâtiment.
type Dehors = (With<Sante>, Without<ABord>, Without<Dedans>);

/// Loge ceux qui se tiennent à l'arrêt autour d'une tente ou d'un abri modulaire, par numéro : chacun
/// au plus proche qui a une place.
pub(super) fn loger(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    constructions: Query<&Construction>,
    personnes: Query<(&Unite, &Mobile), Dehors>,
    mut loges: ResMut<Loges>,
) {
    if tick.0 % PERIODE != PHASE {
        return;
    }
    let mut par_tile: BTreeMap<TileId, Vec<Logis>> = BTreeMap::new();
    for c in constructions.iter().filter(|c| c.batie()) {
        if let Some(l) = catalogue.construction(c.genre).and_then(|t| t.logement) {
            let x = Logis { numero: c.numero, pos: c.pos, rayon: l.rayon, places: l.places };
            par_tile.entry(c.pos.tile).or_default().push(x);
        }
    }
    let mut loges_ici = BTreeMap::new();
    if !par_tile.is_empty() {
        let arret = |m: &Mobile| m.vitesse[0].hypot(m.vitesse[1]) < ARRET;
        let mut liste: Vec<(u32, Pos)> =
            personnes.iter().filter(|(_, m)| arret(m)).map(|(u, m)| (u.numero, m.pos)).collect();
        liste.sort_unstable_by_key(|x| x.0);
        for (numero, p) in liste {
            if let Some(n) = au_plus_proche(&mut par_tile, p) {
                loges_ici.insert(numero, n);
            }
        }
    }
    if loges.0 != loges_ici {
        loges.0 = loges_ici;
    }
}

/// Numéro du logis le plus proche de `p` à sa portée où il reste une place, qu'elle prend.
fn au_plus_proche(par_tile: &mut BTreeMap<TileId, Vec<Logis>>, p: Pos) -> Option<u32> {
    let (_, numero, tile) = autour(p.tile)
        .filter_map(|t| Some((t, par_tile.get(&t)?)))
        .flat_map(|(t, logis)| logis.iter().map(move |x| (x.pos.distance(p), x, t)))
        .filter(|(d, x, _)| x.places > 0 && *d <= x.rayon)
        .map(|(d, x, t)| (d, x.numero, t))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))?;
    let logis = par_tile.get_mut(&tile)?.iter_mut().find(|x| x.numero == numero)?;
    logis.places -= 1;
    Some(numero)
}

/// Froid ressenti avant protection : 0 au-dessus de la température de froid, 1 un écart
/// d'échelle plus bas. Le vent et la pluie refroidissent.
pub(super) fn froid_brut(r: &ReglesSante, m: MeteoLocale) -> f32 {
    let vent = (f32::from(m.vent[0]).hypot(f32::from(m.vent[1]))) * 0.5;
    let mouille = if m.pluie > 0 || m.neige > 0 { 3.0 } else { 0.0 };
    let ressentie = f32::from(m.temperature) - 0.5 * vent - mouille;
    ((r.temperature_froid - ressentie) / r.echelle_froid.max(0.1)).max(0.0)
}

/// Température ressentie (°C) d'un air chaud et humide : l'**humidex** du service météorologique
/// canadien, la température plus 5/9 de ce que la pression de vapeur (hPa) dépasse 10.
fn humidex(m: MeteoLocale) -> f32 {
    let t = f32::from(m.temperature);
    let vapeur = 6.112 * 10f32.powf(7.5 * t / (237.7 + t)) * f32::from(m.humidite) / 100.0;
    t + (5.0 / 9.0 * (vapeur - 10.0)).max(0.0)
}

/// Chaleur ressentie avant protection : 0 sous la température chaude, 1 un écart d'échelle plus haut.
fn chaleur_brute(r: &ReglesSante, m: MeteoLocale) -> f32 {
    ((humidex(m) - r.temperature_chaude) / r.echelle_chaleur.max(0.1)).max(0.0)
}

/// Le froid et la chaleur que ressent une personne là où elle est, son abri et ce qu'elle porte
/// compris. Le froid qui passe use ses vêtements chauds et sa couverture. À bord, ni l'un ni l'autre.
pub(super) fn temps(c: &Contexte, numero: u32, a: &Activite, s: &mut Sante) -> (f32, f32) {
    let Some(p) = a.pos else { return (0.0, 0.0) };
    let (r, m) = (&c.r, c.meteo.au_point(p, c.heure));
    let abri = |protection: f32| if a.logee { 1.0 - protection } else { 1.0 };
    let froid = froid_brut(r, m) * abri(if s.chauffe > c.t { r.protection_chauffage } else { r.protection_abri });
    let froid = porter(r, froid, &mut s.equipement, [c.alea(numero, 8), c.alea(numero, 9)]);
    (froid, chaleur_brute(r, m) * abri(r.protection_abri))
}

/// Ce qui reste du `froid` à qui porte cet `equipement`. Les vêtements chauds, puis la couverture, sont
/// usés quand leur tirage tombe sous leur chance d'une seconde de froid.
fn porter(r: &ReglesSante, mut froid: f32, equipement: &mut u8, tirages: [f32; 2]) -> f32 {
    let portes = [
        (VETEMENTS, r.protection_vetements, r.usure_vetements_par_heure),
        (COUVERTURE, r.protection_couvertures, r.usure_couvertures_par_heure),
    ];
    for ((bit, protection, usure), tirage) in portes.into_iter().zip(tirages) {
        if froid <= 0.0 || *equipement & bit == 0 {
            continue;
        }
        if tirage < usure * H {
            *equipement &= !bit;
        }
        froid *= 1.0 - protection;
    }
    froid
}

/// Tick jusqu'où `bois` chauffe sa part d'un abri, brûlé à partir de `t`.
pub(super) fn chauffe_jusqua(r: &ReglesSante, t: u64, bois: f32) -> u64 {
    if r.bois_par_heure > 0.0 { t + ticks_de(HEURE * bois / r.bois_par_heure) } else { t }
}

#[cfg(test)]
mod tests {
    use beta1_common::catalogue::IdRessource;

    use super::*;

    const DOUX: MeteoLocale =
        MeteoLocale { temperature: 20, humidite: 50, vent: [0, 0], pluie: 0, neige: 0, ..MeteoLocale::CALME };

    fn regles() -> ReglesSante {
        ReglesSante {
            temperature_froid: 5.0,
            echelle_froid: 10.0,
            temperature_chaude: 30.0,
            echelle_chaleur: 10.0,
            ..ReglesSante::uniformes(IdRessource(0), 0.5)
        }
    }

    #[test]
    fn froid_vent_et_pluie() {
        let r = regles();
        assert_eq!(froid_brut(&r, DOUX), 0.0);
        let gel = MeteoLocale { temperature: -5, ..DOUX };
        assert!((froid_brut(&r, gel) - 1.0).abs() < 1e-6);
        let tempete = MeteoLocale { vent: [20, 0], pluie: 5, ..gel };
        assert!(froid_brut(&r, tempete) > 1.5);
    }

    #[test]
    fn une_chaleur_humide_pese_plus() {
        let r = regles();
        assert_eq!(chaleur_brute(&r, DOUX), 0.0);
        let (sec, moite) = (
            MeteoLocale { temperature: 35, humidite: 20, ..DOUX },
            MeteoLocale { temperature: 30, humidite: 85, ..DOUX },
        );
        // Tables de l'humidex : environ 36 à 35 °C et 20 %, 45 à 30 °C et 85 %.
        assert!((humidex(sec) - 36.0).abs() < 2.0, "{}", humidex(sec));
        assert!((humidex(moite) - 45.0).abs() < 2.0, "{}", humidex(moite));
        assert!(chaleur_brute(&r, moite) > chaleur_brute(&r, sec));
        // Le froid n'est pas une chaleur négative.
        assert_eq!(chaleur_brute(&r, MeteoLocale { temperature: -20, ..DOUX }), 0.0);
    }

    #[test]
    fn le_froid_use_ce_que_l_on_porte() {
        let r = ReglesSante { protection_vetements: 0.4, protection_couvertures: 0.5, ..regles() };
        let mut e = VETEMENTS | COUVERTURE;
        assert!((porter(&r, 1.0, &mut e, [0.9; 2]) - 0.3).abs() < 1e-6);
        assert_eq!(e, VETEMENTS | COUVERTURE);
        // Sans froid, rien ne s'use ; au tirage qui tombe, le vêtement protège encore cette fois.
        assert_eq!((porter(&r, 0.0, &mut e, [0.0; 2]), e), (0.0, VETEMENTS | COUVERTURE));
        assert!((porter(&r, 1.0, &mut e, [0.0, 0.9]) - 0.3).abs() < 1e-6);
        assert_eq!(e, COUVERTURE);
        assert!((porter(&r, 1.0, &mut e, [0.0, 0.9]) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn chacun_au_plus_proche_qui_a_une_place() {
        let t = TileId { ix: 146, iy: 6837 };
        let en = |x: f32| Pos { tile: t, local: [x, 0.0] };
        let logis = |numero, x, places| Logis { numero, pos: en(x), rayon: 15.0, places };
        let mut par_tile = BTreeMap::from([(t, vec![logis(4, 0.0, 1), logis(9, 20.0, 2)])]);
        let mut loge = |x| au_plus_proche(&mut par_tile, en(x));
        assert_eq!(loge(8.0), Some(4));
        // La tente la plus proche est pleine : la suivante, à portée.
        assert_eq!(loge(8.0), Some(9));
        assert_eq!(loge(-8.0), None);
        assert_eq!([loge(30.0), loge(30.0)], [Some(9), None]);
    }

    #[test]
    fn une_heure_de_bois() {
        let r = ReglesSante { bois_par_heure: 2.0, ..regles() };
        assert_eq!(chauffe_jusqua(&r, 100, 2.0), 100 + secondes(3600));
        assert_eq!(chauffe_jusqua(&r, 100, 1.0), 100 + secondes(1800));
        assert_eq!(chauffe_jusqua(&ReglesSante { bois_par_heure: 0.0, ..r }, 100, 1.0), 100);
    }
}
