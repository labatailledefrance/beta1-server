//! Itinéraire d'une unité, de sa position à son but (P-26) : une fonction
//! pure de ses entrées, que la simulation lance en tâche de fond et reprend à
//! un tick fixé.
//!
//! - **court** (moins de [`COURT`]) : à pied sur la grille des tiles actives ;
//! - **long** : par la route (accroche à moins de 800 m, puis 4 km), à pied
//!   sur la grille jusqu'au premier point et depuis le dernier ;
//! - sans route : à pied, si c'est à moins de [`SANS_ROUTE`].
//!
//! L'eau large arrête tout le monde (A-08) : on ne quitte la route, et on ne l'atteint, que du même côté. Un **pont du
//! génie** sert de raccourci à un long itinéraire, s'il y fait gagner du temps ; un court le trouve sur la grille.

use beta1_common::geo::Pos;

use super::grille::Grille;
use super::reseau::{PointRoute, Portee, Reseau};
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
/// Rayons où l'on cherche une route autour du départ et du but (m).
const RAYONS_ROUTE: [f64; 2] = [800.0, 4000.0];
/// Ponts du génie essayés au plus par itinéraire, les plus courts à vol d'oiseau d'abord.
const MAX_PONTS: usize = 2;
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
    /// Ponts du génie bâtis : leurs deux bouts, à terre.
    pub ponts: std::sync::Arc<Vec<[Pos; 2]>>,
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
/// pied peut fouiller, qui croît comme le carré de la distance, jusqu'à [`COURT`] ; toute l'aire si de
/// l'eau les sépare, dont elle suit la rive. Il ne dépend que des deux points et du terrain, jamais du temps
/// passé : on peut s'en servir pour décider combien de calculs lancer (A-12).
pub fn cout(grille: &Grille, depart: Pos, but: Pos) -> u32 {
    let d = depart.distance(but) / COURT;
    let d = if d < 1.0 && grille.eau_entre(depart, but) { 1.0 } else { d.min(1.0) };
    1 + (COUT_MAX * d * d) as u32
}

/// Itinéraire de `d.depart` à `d.but` ; le dernier pas est le but ramené sur
/// une case praticable, hors d'une poche fermée (cour, recoin) : l'unité s'arrête
/// au plus près. `None` : pas de chemin.
pub fn calculer(d: &Demande) -> Option<Itineraire> {
    let g = &d.grille;
    let a = g.case_proche(d.depart, RAYON_CASE, P_PIETON).unwrap_or(d.depart);
    let b = g.case_accessible(a, d.but, RAYON_CASE, P_PIETON)?;
    let direct = troncon(d, a, b);
    // À pied, il a déjà pris les ponts de la grille.
    if direct.as_ref().is_some_and(|i| i.arcs.is_empty()) {
        return direct;
    }
    par_un_pont(d, a, b, direct.as_ref().map(|i| duree(a, &i.pas))).or(direct)
}

/// Itinéraire de `a` à `b`, sans pont du génie qui ne soit sur la grille : à pied s'il est court, sinon par la route.
fn troncon(d: &Demande, a: Pos, b: Pos) -> Option<Itineraire> {
    let court = a.distance(b) < COURT;
    match court.then(|| d.grille.chemin(a, b, P_PIETON, MAX_CASES)).flatten() {
        Some(l) => Some(Itineraire { pas: d.a_pied(l), arcs: Vec::new() }),
        None => par_la_route(d, a, b),
    }
}

/// Durée des `pas` depuis `a` (s), sans la météo.
fn duree(a: Pos, pas: &[Pas]) -> f32 {
    let mut de = a;
    pas.iter().map(|p| std::mem::replace(&mut de, p.pos).distance(p.pos) / p.vitesse.max(0.1)).sum()
}

impl Demande {
    /// Les pas d'un chemin hors route.
    fn a_pied(&self, points: Vec<Pos>) -> Vec<Pas> {
        points.into_iter().map(|pos| Pas { pos, vitesse: self.vitesse, revetu: false }).collect()
    }

    /// De `a` à `b`, d'un bord de la route à l'autre : à pied sur la grille ; sinon tout droit (la route peut sortir des
    /// tiles actives), sauf à travers l'eau.
    fn jusqu_a(&self, a: Pos, b: Pos) -> Option<Vec<Pas>> {
        let chemin = self.grille.chemin(a, b, P_PIETON, MAX_CASES);
        chemin.or_else(|| (!self.grille.eau_entre(a, b)).then(|| vec![b])).map(|l| self.a_pied(l))
    }
}

/// Itinéraire de `a` à `b` par la route, accrochée du côté de l'eau où ils sont ; à pied s'il n'y en a pas.
fn par_la_route(d: &Demande, a: Pos, b: Pos) -> Option<Itineraire> {
    let g = &d.grille;
    let separes = |p: Pos, q: Pos| g.eau_entre(p, q);
    let route = d.reseau.as_ref().and_then(|r| {
        RAYONS_ROUTE
            .iter()
            .find_map(|&rayon| r.itineraire_depuis(&Portee { classe: d.classe, rayon, separes: &separes }, a, b))
    });
    let Some((route, arcs)) = route else {
        let l = (a.distance(b) < SANS_ROUTE).then(|| g.chemin(a, b, P_PIETON, MAX_CASES)).flatten()?;
        return Some(Itineraire { pas: d.a_pied(l), arcs: Vec::new() });
    };
    let mut pas = d.jusqu_a(a, route.first()?.pos)?;
    let sur_route = |p: &PointRoute| Pas { pos: p.pos, vitesse: p.vitesse.min(d.vitesse_route), revetu: p.revetue };
    pas.extend(route.iter().skip(1).map(sur_route));
    pas.extend(d.jusqu_a(route.last()?.pos, b)?);
    Some(Itineraire { pas, arcs })
}

/// Le plus rapide des itinéraires de `a` à `b` par un pont du génie, s'il prend moins de temps que le `direct` (s ; `None` :
/// il n'y en a pas) ; un seul pont par itinéraire.
fn par_un_pont(d: &Demande, a: Pos, b: Pos, direct: Option<f32>) -> Option<Itineraire> {
    let vite = d.vitesse_route.max(d.vitesse).max(0.1);
    // À vol d'oiseau et à pleine vitesse : aucun itinéraire par ce pont ne fait mieux.
    let au_mieux = |[x, y]: [Pos; 2]| (a.distance(x) + x.distance(y) + y.distance(b)) / vite;
    let mut ponts: Vec<(f32, [Pos; 2])> =
        d.ponts.iter().flat_map(|&[x, y]| [[x, y], [y, x]]).map(|p| (au_mieux(p), p)).collect();
    ponts.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut meilleur: Option<Itineraire> = None;
    let mut a_battre = direct.unwrap_or(f32::INFINITY);
    for (au_mieux, [x, y]) in ponts.into_iter().take(MAX_PONTS) {
        if au_mieux >= a_battre {
            break;
        }
        let Some(mut i) = troncon(d, a, x) else { continue };
        let Some(suite) = troncon(d, y, b) else { continue };
        i.pas.extend(d.a_pied(vec![y]));
        i.pas.extend(suite.pas);
        i.arcs.extend(suite.arcs);
        let t = duree(a, &i.pas);
        if t < a_battre {
            (a_battre, meilleur) = (t, Some(i));
        }
    }
    meilleur
}

crate::etat::format::sauver_struct!(Pas { pos, vitesse, revetu });
