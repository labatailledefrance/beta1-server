//! Métrique d'une classe d'itinéraire (A-07, B-03), reprise de P-09 et P-26.
//!
//! Chaque arête du graphe donne deux arcs : `2e` dans le sens de
//! numérisation (`u` → `v`), `2e + 1` dans l'autre. Le poids d'un arc est son
//! temps de parcours en millisecondes, entier ; [`INFINI`] s'il est interdit.
//!
//! Sens uniques : seulement sur les chaussées physiquement séparées
//! (autoroutes, routes à 2 chaussées, bretelles) ; dans un monde de zombies,
//! le code de la route ne retient plus personne en ville (décision A-07).

use beta1_common::graph::{RoadAttr, RoadGraph, Structure};

use crate::catalogue::ClasseItineraire;

/// Poids d'un arc interdit.
pub const INFINI: u32 = cch::INF_WEIGHT;

/// Accès « physiquement impossible » pour un véhicule léger (BD TOPO).
const ACCES_IMPOSSIBLE: u8 = 3;
/// Sens de numérisation : « sens direct », « sens inverse ».
const SENS_DIRECT: u8 = 1;
const SENS_INVERSE: u8 = 2;

/// Chaussées séparées : autoroute, route à 2 chaussées, bretelle. Largeur donnée
/// par chaussée, accotements et bande d'arrêt en plus ; seuls sens uniques respectés.
fn separee(nature: u8) -> bool {
    matches!(nature, 0 | 1 | 3)
}

/// Nature à partir de laquelle la voie n'est pas revêtue : route empierrée, chemin.
const EMPIERREE: u8 = 5;
/// Une voie de cette nature a une chaussée revêtue : la pluie n'y fait pas de boue (A-11).
pub fn revetue(nature: u8) -> bool {
    nature < EMPIERREE
}

/// En deçà (km/h), la vitesse de la BD TOPO est convenue : elle détourne les voitures d'une rue
/// piétonne ou d'une voie privée, elle ne dit pas à quelle vitesse on peut y rouler.
const VITESSE_CONVENUE: u8 = 20;

/// Vitesse par défaut quand la BD TOPO n'en donne pas (km/h).
fn vitesse_defaut(a: &RoadAttr) -> u16 {
    match a.nature {
        0 => 110,
        1 => 90,
        2 if a.urban => 40,
        2 => 60,
        3 => 50,
        _ => 30,
    }
}

/// Largeur de la chaussée (m) : celle de la BD TOPO, sinon une largeur courante de sa nature
/// (par chaussée sur une route à chaussées séparées).
pub fn largeur(a: &RoadAttr) -> f64 {
    if a.width_dm > 0 {
        return f64::from(a.width_dm) / 10.0;
    }
    match a.nature {
        0 | 1 => 7.0,
        2 | 4 => 5.0,
        3 => 4.0,
        _ => 3.0,
    }
}

/// Pourquoi une arête est interdite à une classe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refus {
    /// Autorisée.
    Aucun,
    /// Nature interdite (sentier, escalier, bac…) ou vitesse nulle pour la classe.
    Nature,
    /// Physiquement impossible pour un véhicule à roues.
    Acces,
    /// Chaussée ou ouvrage trop étroit.
    Largeur,
    /// Hauteur limitée.
    Hauteur,
    /// Poids limité.
    Poids,
    /// Pont trop faible.
    Pont,
}

/// Refus éventuel de l'arête d'attributs `a`, portant l'ouvrage `o`.
pub fn refus(c: &ClasseItineraire, a: &RoadAttr, o: Option<&Structure>) -> Refus {
    if a.nature > 6 || c.vmax[a.nature as usize] == 0 {
        return Refus::Nature;
    }
    if a.access == ACCES_IMPOSSIBLE && !(c.chenille && a.nature >= 5) {
        return Refus::Acces;
    }
    // Chaussée plus étroite que le véhicule : refusée aux roues ; un chenillé déborde.
    if !c.chenille && !separee(a.nature) && a.width_dm > 0 && a.width_dm < c.largeur_dm {
        return Refus::Largeur;
    }
    if a.width_limit_dm > 0 && a.width_limit_dm < c.largeur_dm {
        return Refus::Largeur;
    }
    if a.height_dm > 0 && a.height_dm < c.hauteur_dm {
        return Refus::Hauteur;
    }
    if a.weight_dt > 0 && a.weight_dt < c.masse_t * 10 {
        return Refus::Poids;
    }
    if let Some(o) = o {
        if o.load_t < c.masse_t {
            return Refus::Pont;
        }
        if !separee(a.nature) && o.width_dm > 0 && o.width_dm < c.largeur_dm {
            return Refus::Largeur;
        }
    }
    Refus::Aucun
}

/// Vitesse de la classe sur l'arête (km/h) : celle de la BD TOPO, bornée par la classe. Hors des
/// voies revêtues, celle de la classe seule : la BD TOPO y donne celle d'une voiture (10 km/h sur
/// une route empierrée, 1 km/h sur presque tous les chemins).
pub fn vitesse(c: &ClasseItineraire, a: &RoadAttr) -> u16 {
    let classe = c.vmax[a.nature.min(6) as usize];
    let v = match a.speed {
        _ if !revetue(a.nature) => classe,
        0 => vitesse_defaut(a),
        v => u16::from(v.max(VITESSE_CONVENUE)),
    };
    v.min(classe)
}

/// Temps de parcours en ms, arrondi au-dessus, au moins 1 : ⌈3,6 × longueur_mm / v⌉.
pub fn temps_ms(longueur_mm: u32, v_kmh: u16) -> u32 {
    let n = 36 * u64::from(longueur_mm);
    let d = 10 * u64::from(v_kmh.max(1));
    n.div_ceil(d).clamp(1, u64::from(INFINI - 1)) as u32
}

/// Poids des arcs de la classe : arc `2e` = `u` → `v`, arc `2e + 1` = `v` → `u`.
pub fn metrique(g: &RoadGraph, c: &ClasseItineraire) -> Vec<u32> {
    (0..g.edge_count()).flat_map(|e| <[u32; 2]>::from(poids_arete(g, c, e))).collect()
}

/// Poids des deux arcs de l'arête `e` pour la classe : `u` → `v`, puis `v` → `u`, sans coupure.
pub fn poids_arete(g: &RoadGraph, c: &ClasseItineraire, e: usize) -> (u32, u32) {
    let a = &g.attrs[e];
    let o = g.structure_of[e].map(|k| &g.structures[k as usize]);
    if refus(c, a, o) != Refus::Aucun {
        return (INFINI, INFINI);
    }
    let t = temps_ms(g.length_mm[e], vitesse(c, a));
    match (separee(a.nature), a.direction) {
        (true, SENS_DIRECT) => (t, INFINI),
        (true, SENS_INVERSE) => (INFINI, t),
        _ => (t, t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camion() -> ClasseItineraire {
        ClasseItineraire {
            id: "camion".into(),
            masse_t: 32,
            largeur_dm: 26,
            hauteur_dm: 36,
            chenille: false,
            vmax: [90, 90, 80, 60, 40, 30, 20],
            pluie: 1.0,
            neige: 1.0,
        }
    }

    fn route(nature: u8) -> RoadAttr {
        RoadAttr { nature, importance: 3, ..Default::default() }
    }

    #[test]
    fn refus_et_vitesses() {
        let c = camion();
        assert_eq!(refus(&c, &route(2), None), Refus::Aucun);
        assert_eq!(refus(&c, &route(7), None), Refus::Nature, "sentier");
        assert_eq!(refus(&c, &RoadAttr { access: 3, ..route(6) }, None), Refus::Acces);
        assert_eq!(refus(&c, &RoadAttr { width_dm: 20, ..route(2) }, None), Refus::Largeur);
        assert_eq!(refus(&c, &RoadAttr { width_dm: 20, ..route(1) }, None), Refus::Aucun, "chaussée séparée");
        assert_eq!(refus(&c, &RoadAttr { height_dm: 35, ..route(2) }, None), Refus::Hauteur);
        assert_eq!(refus(&c, &RoadAttr { weight_dt: 190, ..route(2) }, None), Refus::Poids);
        let pont = Structure { bridge: Some(1), load_t: 26, width_dm: 0 };
        assert_eq!(refus(&c, &route(2), Some(&pont)), Refus::Pont);
        // Vitesse : celle de la BD TOPO, bornée par la classe.
        assert_eq!(vitesse(&c, &RoadAttr { speed: 130, ..route(0) }), 90);
        assert_eq!(vitesse(&c, &RoadAttr { urban: true, ..route(2) }), 40);
        // Valeurs convenues de la BD TOPO : un chemin à 1 km/h se roule à la vitesse de la classe.
        assert_eq!(vitesse(&c, &RoadAttr { speed: 1, ..route(6) }), 20);
        assert_eq!(vitesse(&c, &RoadAttr { speed: 10, ..route(5) }), 30);
        assert_eq!(vitesse(&c, &RoadAttr { speed: 5, ..route(2) }), 20);
        assert_eq!(temps_ms(1000, 36), 100);
        assert_eq!(temps_ms(1, 130), 1);
    }
}
