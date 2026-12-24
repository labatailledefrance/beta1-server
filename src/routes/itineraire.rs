//! Itinéraire d'une unité, de sa position à son but (P-26) : une fonction
//! pure de ses entrées, que la simulation lance en tâche de fond et reprend à
//! un tick fixé.
//!
//! - **court** (moins de [`COURT`]) : à pied sur la grille des tiles actives ;
//! - **long** : par la route (accroche à moins de 800 m, puis 4 km), à pied
//!   sur la grille jusqu'au premier point et depuis le dernier ;
//! - sans route : à pied, si c'est à moins de [`SANS_ROUTE`].

use beta1_common::geo::Pos;

use super::grille::Grille;
use super::reseau::{PointRoute, Reseau};
use crate::catalogue::IdItineraire;
use crate::tiles::terrain::P_PIETON;

/// En deçà, on va à pied sur la grille sans chercher la route (m).
pub const COURT: f32 = 2000.0;
/// Sans route, on va à pied jusqu'à cette distance (m).
pub const SANS_ROUTE: f32 = 3000.0;
/// Cases ouvertes au plus par une recherche sur la grille.
const MAX_CASES: usize = 300_000;
/// Coût d'une recherche sur la grille qui ouvre [`MAX_CASES`] cases (ms), arrondi au-dessus
/// (mesuré : 33 ms sur le Ryzen 7 5700X des mesures, F-02).
const COUT_MAX: f32 = 35.0;
/// Rayon de recherche d'une case praticable autour du départ et du but (cases de 2 m).
const RAYON_CASE: i32 = 100;

/// Pas d'un itinéraire : point à atteindre, vitesse permise pour y aller (m/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pas {
    /// Point.
    pub pos: Pos,
    /// Vitesse permise (m/s) ; l'unité va au plus à la sienne.
    pub vitesse: f32,
    /// On y va par une chaussée revêtue : ce que la météo en ralentit (A-11).
    pub revetu: bool,
}

/// Itinéraire calculé : ses pas, et les arcs routiers qu'il emprunte (aucun à pied) ; une
/// coupure de l'un d'eux le fait recalculer (B-05).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Itineraire {
    /// Pas, du départ au but.
    pub pas: Vec<Pas>,
    /// Arcs du réseau routier empruntés, dans l'ordre (`2e`, `2e + 1`).
    pub arcs: Vec<u32>,
}

/// Ce dont un itinéraire a besoin : instantané pris au lancement.
pub struct Demande {
    /// Terrains des tiles actives.
    pub grille: Grille,
    /// Réseau routier, s'il est en service.
    pub reseau: Option<std::sync::Arc<Reseau>>,
    /// Classe d'itinéraire de l'unité.
    pub classe: IdItineraire,
    /// Vitesse de l'unité (m/s), hors route.
    pub vitesse: f32,
    /// Vitesse maximale de l'unité sur la route (m/s), bornée par sa classe d'itinéraire.
    pub vitesse_route: f32,
    /// Départ.
    pub depart: Pos,
    /// But.
    pub but: Pos,
}

/// Coût estimé du calcul d'un itinéraire de `depart` à `but` (ms) : l'aire que la recherche à
/// pied peut fouiller, qui croît comme le carré de la distance, jusqu'à [`COURT`]. Il ne dépend
/// que des deux points, jamais du temps passé : on peut s'en servir pour décider combien de
/// calculs lancer (A-12).
pub fn cout(depart: Pos, but: Pos) -> u32 {
    let d = (depart.distance(but) / COURT).min(1.0);
    1 + (COUT_MAX * d * d) as u32
}

/// Itinéraire de `d.depart` à `d.but` ; le dernier pas est le but ramené sur
/// une case praticable, hors d'une poche fermée (cour, recoin) : l'unité s'arrête
/// au plus près. `None` : pas de chemin.
pub fn calculer(d: &Demande) -> Option<Itineraire> {
    let g = &d.grille;
    let a = g.case_proche(d.depart, RAYON_CASE, P_PIETON).unwrap_or(d.depart);
    let b = g.case_accessible(a, d.but, RAYON_CASE, P_PIETON)?;
    let hors = |l: Vec<Pos>| l.into_iter().map(|pos| Pas { pos, vitesse: d.vitesse, revetu: false });
    let dist = a.distance(b);
    let a_pied = |l: Vec<Pos>| Itineraire { pas: hors(l).collect(), arcs: Vec::new() };
    if dist < COURT
        && let Some(l) = g.chemin(a, b, P_PIETON, MAX_CASES)
    {
        return Some(a_pied(l));
    }
    let route = d
        .reseau
        .as_ref()
        .and_then(|r| r.itineraire(d.classe, a, b, 800.0).or_else(|| r.itineraire(d.classe, a, b, 4000.0)));
    let Some((route, arcs)) = route else {
        return if dist < SANS_ROUTE { g.chemin(a, b, P_PIETON, MAX_CASES).map(a_pied) } else { None };
    };
    let (premier, dernier) = (route.first()?.pos, route.last()?.pos);
    let mut out = Vec::new();
    // Jusqu'à la route : à pied si on peut, sinon tout droit (la route peut sortir des tiles actives).
    match g.chemin(a, premier, P_PIETON, MAX_CASES) {
        Some(l) => out.extend(hors(l)),
        None => out.push(Pas { pos: premier, vitesse: d.vitesse, revetu: false }),
    }
    let sur_route = |p: &PointRoute| Pas { pos: p.pos, vitesse: p.vitesse.min(d.vitesse_route), revetu: p.revetue };
    out.extend(route.iter().skip(1).map(sur_route));
    match g.chemin(dernier, b, P_PIETON, MAX_CASES) {
        Some(l) => out.extend(hors(l)),
        None => out.push(Pas { pos: b, vitesse: d.vitesse, revetu: false }),
    }
    Some(Itineraire { pas: out, arcs })
}

crate::etat::format::sauver_struct!(Pas { pos, vitesse, revetu });
