//! Le froid et la chaleur tels qu'un humain les ressent, et ce qu'il boit faute de mieux (A-11, A-17) : fonctions
//! pures des règles de santé et de la météo, les mêmes pour un soldat ([`crate::sante`]) et pour un colon
//! ([`crate::colons`]).

use beta1_common::catalogue::ReglesSante;
use beta1_common::protocol::MeteoLocale;

use crate::app::ticks_de;

/// Équipement contre le froid : vêtements chauds.
pub const VETEMENTS: u8 = 1;
/// Équipement contre le froid : couverture.
pub const COUVERTURE: u8 = 2;
/// Une heure en secondes : les taux du catalogue sont par heure.
pub const HEURE: f32 = 3600.0;

/// Froid ressenti avant protection : 0 au-dessus de la température de froid, 1 un écart
/// d'échelle plus bas. Le vent et la pluie refroidissent.
pub fn froid_brut(r: &ReglesSante, m: MeteoLocale) -> f32 {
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
pub fn chaleur_brute(r: &ReglesSante, m: MeteoLocale) -> f32 {
    ((humidex(m) - r.temperature_chaude) / r.echelle_chaleur.max(0.1)).max(0.0)
}

/// Ce qui reste du `froid` à qui porte cet `equipement`. Les vêtements chauds, puis la couverture, sont
/// usés quand leur tirage tombe sous leur chance de `heures` de froid.
pub fn porter(r: &ReglesSante, mut froid: f32, equipement: &mut u8, tirages: [f32; 2], heures: f32) -> f32 {
    let portes = [
        (VETEMENTS, r.protection_vetements, r.usure_vetements_par_heure),
        (COUVERTURE, r.protection_couvertures, r.usure_couvertures_par_heure),
    ];
    for ((bit, protection, usure), tirage) in portes.into_iter().zip(tirages) {
        if froid <= 0.0 || *equipement & bit == 0 {
            continue;
        }
        if tirage < usure * heures {
            *equipement &= !bit;
        }
        froid *= 1.0 - protection;
    }
    froid
}

/// Boit `eau` litres d'eau non potable : la `soif` s'apaise d'autant ; rend si le `tirage` en rend malade.
pub fn boire(r: &ReglesSante, soif: &mut f32, eau: f32, tirage: f32) -> bool {
    let part = (eau / r.eau_par_prise.max(f32::EPSILON)).clamp(0.0, 1.0);
    *soif *= 1.0 - part;
    tirage < r.maladie_eau * part
}

/// Tick jusqu'où `bois` chauffe sa part d'un abri, brûlé à partir de `t`.
pub fn chauffe_jusqua(r: &ReglesSante, t: u64, bois: f32) -> u64 {
    if r.bois_par_heure > 0.0 { t + ticks_de(HEURE * bois / r.bois_par_heure) } else { t }
}

#[cfg(test)]
mod tests {
    use beta1_common::catalogue::IdRessource;

    use super::*;
    use crate::app::secondes;

    /// Une seconde, en heures.
    const SECONDE: f32 = 1.0 / HEURE;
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
        assert!((porter(&r, 1.0, &mut e, [0.9; 2], SECONDE) - 0.3).abs() < 1e-6);
        assert_eq!(e, VETEMENTS | COUVERTURE);
        // Sans froid, rien ne s'use ; au tirage qui tombe, le vêtement protège encore cette fois.
        assert_eq!((porter(&r, 0.0, &mut e, [0.0; 2], SECONDE), e), (0.0, VETEMENTS | COUVERTURE));
        assert!((porter(&r, 1.0, &mut e, [0.0, 0.9], SECONDE) - 0.3).abs() < 1e-6);
        assert_eq!(e, COUVERTURE);
        assert!((porter(&r, 1.0, &mut e, [0.0, 0.9], SECONDE) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn une_heure_de_bois() {
        let r = ReglesSante { bois_par_heure: 2.0, ..regles() };
        assert_eq!(chauffe_jusqua(&r, 100, 2.0), 100 + secondes(3600));
        assert_eq!(chauffe_jusqua(&r, 100, 1.0), 100 + secondes(1800));
        assert_eq!(chauffe_jusqua(&ReglesSante { bois_par_heure: 0.0, ..r }, 100, 1.0), 100);
    }

    #[test]
    fn l_eau_non_potable_desaltere_et_rend_parfois_malade() {
        let r = ReglesSante { eau_par_prise: 2.0, maladie_eau: 0.1, ..regles() };
        let bue = |eau: f32, tirage: f32| {
            let mut soif = 0.8;
            (boire(&r, &mut soif, eau, tirage), soif)
        };
        assert_eq!(bue(2.0, 0.05), (true, 0.0));
        assert_eq!(bue(2.0, 0.15), (false, 0.0));
        assert_eq!(bue(1.0, 0.07), (false, 0.4), "à moitié servi, moitié moins de risque");
    }
}
