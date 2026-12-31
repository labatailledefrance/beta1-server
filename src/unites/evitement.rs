//! Évitement : un véhicule en marche contourne les véhicules arrêtés sur son
//! chemin (SYSTEMES, véhicules), et les cratères s'il est à roues (B-05).
//!
//! Chaque véhicule est une **capsule** : un segment le long de son cap, épaissi
//! de sa demi-largeur ([`Gabarit`]). À chaque tick, un véhicule en marche
//! regarde devant lui le long de son trajet, sur une distance qui croît avec sa
//! vitesse : son centre passe-t-il à moins de la somme des deux demi-largeurs
//! (plus [`MARGE`]) de l'axe d'un véhicule arrêté ?
//!
//! - si oui, il cherche un **détour** : A\* sur la grille de 2 m des tiles
//!   actives, où les cases autour des véhicules arrêtés sont bloquées, de sa
//!   position à un point de son trajet au-delà de la gêne ; ses pas jusque-là
//!   sont remplacés par le détour, roulé à sa vitesse hors route ;
//! - faute de détour (route barrée, but occupé), il freine et s'arrête à
//!   [`DEVANT`] m de la gêne, puis réessaie tous les [`REESSAI_BARRE`] ticks : une
//!   route barrée le reste souvent longtemps, et la recherche qui échoue est la plus
//!   longue. La gêne partie, il repart aussitôt, sans détour à chercher.
//!
//! Un cratère gêne de la même façon, sur tout son rayon, les seuls véhicules à roues : les chenillés le
//! traversent, les unités à pied aussi. Sur une chaussée revêtue, il ne compte pas : le réseau routier a
//! déjà jugé s'il laisse la place de passer ([`crate::routes::coupures`]), et il peut être sous un pont.
//!
//! Ne comptent pas comme obstacles : les véhicules en marche ([`super::croisement`]
//! règle ces rencontres), ceux qui le précèdent dans sa colonne (la colonne les suit
//! déjà, [`super::colonne`]), celui qu'il remorque et ceux qu'il touche déjà (il s'en
//! dégage). Les unités à pied ne sont ni obstacles ni concernées.
//!
//! Calcul dans le tick : ce qui gêne chacun se cherche sur tous les threads de la
//! simulation, puis les détours en ordre de numéro d'unité, au plus [`MAX_DETOURS`]
//! A\* par tick, de [`MAX_CASES`] cases chacun. Le résultat ne dépend que de l'état.

use std::collections::VecDeque;

use bevy::ecs::batching::BatchingStrategy;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::utils::Parallel;

use beta1_common::geo::Pos;

use super::colonne::{Colonne, FREINAGE, Gabarit};
use super::{Attelages, Intention, Mobile, Trajet, Unite};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::explosions::Crateres;
use crate::paquets::en_parallele;
use crate::routes::grille::{Grille, absolue, case_globale, centre};
use crate::routes::itineraire::Pas;
use crate::tiles::terrain::{CASE, P_PIETON};
use crate::tiles::{TileActive, TilesActives};

/// Jeu entre deux véhicules qui se croisent (m).
pub const MARGE: f32 = 0.5;
/// Jeu supplémentaire des cases bloquées pour un détour : le chemin lissé passe
/// entre les centres des cases (m).
const MARGE_DETOUR: f32 = 1.5;
/// Distance regardée devant soi, à l'arrêt (m) ; s'y ajoutent la demi-longueur
/// et [`VUE_TEMPS`] secondes de route.
const VUE_MIN: f32 = 10.0;
/// Secondes de route regardées devant soi.
const VUE_TEMPS: f32 = 2.0;
/// Au-delà de la vue, longueur de trajet où chercher la fin de la gêne (m).
const PORTEE_DETOUR: f32 = 120.0;
/// Sous cette vitesse lissée, un véhicule est arrêté : c'est un obstacle (m/s).
pub(super) const ARRET: f32 = 0.2;
/// Distance gardée entre l'avant du véhicule et la gêne quand il s'arrête (m).
pub const DEVANT: f32 = 2.0;
/// Pas d'échantillonnage du trajet (m).
const ECHANTILLON: f32 = 1.0;
/// Délai entre deux recherches de détour d'un même véhicule (ticks) : 1 s.
pub const REESSAI: u64 = crate::app::secondes(1);
/// Le même délai après une recherche qui n'a rien trouvé : 5 s.
pub const REESSAI_BARRE: u64 = crate::app::secondes(5);
/// Recherches de détour au plus par tick ; les véhicules suivants cherchent aux ticks d'après.
pub const MAX_DETOURS: usize = 4;
/// Cases ouvertes au plus par une recherche de détour.
pub const MAX_CASES: usize = 6_000;
/// Côté des cellules de l'index des obstacles (m).
const CELLULE: f64 = 50.0;
/// Véhicules en marche en deçà desquels un seul thread regarde devant eux.
const SEUIL: usize = 16;

/// Véhicule arrêté.
pub(super) struct Obstacle {
    pub(super) unite: u32,
    pub(super) pos: Pos,
    cap: f32,
    pub(super) gabarit: Gabarit,
    /// Colonne active : (numéro, rang).
    colonne: Option<(u32, u16)>,
}

impl Obstacle {
    /// Le véhicule `u`, s'il est arrêté : les autres l'évitent.
    pub(super) fn arrete(catalogue: &Catalogue, u: &Unite, m: &Mobile, c: Option<&Colonne>) -> Option<Obstacle> {
        let gabarit = Gabarit::de(catalogue, u.genre).filter(|_| norme(m.vitesse) < ARRET)?;
        let colonne = c.filter(|c| c.active()).map(|c| (c.numero, c.rang));
        Some(Obstacle { unite: u.numero, pos: m.pos, cap: m.cap, gabarit, colonne })
    }

    /// Les bouts du segment de sa capsule, vus de `p`.
    pub(super) fn segment(&self, p: Pos) -> ([f32; 2], [f32; 2]) {
        let (c, h) = (p.vector_to(self.pos), self.gabarit.demi_axe());
        let (ux, uy) = (self.cap.cos() * h, self.cap.sin() * h);
        ([c[0] - ux, c[1] - uy], [c[0] + ux, c[1] + uy])
    }
}

/// Zone interdite au centre d'un véhicule, relative à lui : à moins de `rayon` du segment `a`-`b`.
struct Gene {
    a: [f32; 2],
    b: [f32; 2],
    rayon: f32,
}

impl Gene {
    fn contient(&self, p: [f32; 2], jeu: f32) -> bool {
        distance_segment(p, self.a, self.b) < self.rayon + jeu
    }
}

/// Distance d'un point à un segment.
pub fn distance_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (ab, ap) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if l2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (ap[0] - ab[0] * t, ap[1] - ab[1] * t);
    (dx * dx + dy * dy).sqrt()
}

pub(super) fn norme(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

pub(super) fn cellule(p: Pos, cote: f64) -> [i64; 2] {
    let a = absolue(p);
    [(a[0] / cote).floor() as i64, (a[1] / cote).floor() as i64]
}

/// Ce que l'évitement lit et écrit d'une unité.
type Roulant = (&'static Unite, &'static Mobile, Option<&'static Colonne>, &'static mut Trajet, &'static mut Intention);

/// Unités relues au moins par tâche : toute l'armée y passe à chaque tick, pour les quelques véhicules qui roulent.
pub(super) const LOT: usize = 1_000;

/// Ce que des threads ont relevé chacun de son côté, dans un ordre quelconque, rangé par numéro.
pub(super) fn ranger<T>(releves: impl Iterator<Item = Vec<T>>, numero: impl Fn(&T) -> u32) -> Vec<T> {
    let mut tous: Vec<T> = releves.flatten().collect();
    tous.sort_unstable_by_key(numero);
    tous
}

/// Une liste, rangée par cellules carrées selon la position de chacun.
pub(super) struct Index<'a, T> {
    liste: &'a [T],
    /// Côté d'une cellule (m).
    cote: f64,
    /// Rang du dernier de chaque cellule ; `precedents` donne, pour chacun, celui d'avant lui dans la sienne. Refait à
    /// chaque tick pour des milliers d'unités : une liste par cellule, ce serait autant d'allocations.
    cellules: HashMap<[i64; 2], u32>,
    precedents: Vec<Option<u32>>,
}

impl<'a, T> Index<'a, T> {
    /// Range `liste`, dont `pos` donne les positions, par cellules de [`CELLULE`] m.
    pub(super) fn new(liste: &'a [T], pos: impl Fn(&T) -> Pos) -> Index<'a, T> {
        Index::par(CELLULE, liste, pos)
    }

    /// Range `liste` par cellules de `cote` m : petites, pour chercher tout près dans une foule.
    pub(super) fn par(cote: f64, liste: &'a [T], pos: impl Fn(&T) -> Pos) -> Index<'a, T> {
        let mut cellules: HashMap<[i64; 2], u32> = HashMap::default();
        let precedents = (0u32..).zip(liste).map(|(k, x)| cellules.insert(cellule(pos(x), cote), k)).collect();
        Index { liste, cote, cellules, precedents }
    }

    /// Ceux des cellules à moins de `portee` m de `p`, dans l'ordre de la liste.
    pub(super) fn autour(&self, p: Pos, portee: f32) -> impl Iterator<Item = &'a T> + use<'a, T> {
        let n = (f64::from(portee) / self.cote).ceil() as i64;
        let c0 = cellule(p, self.cote);
        let mut rangs = Vec::new();
        for dy in -n..=n {
            for dx in -n..=n {
                let dernier = self.cellules.get(&[c0[0] + dx, c0[1] + dy]).copied();
                rangs.extend(std::iter::successors(dernier, |&k| self.precedents[k as usize]));
            }
        }
        rangs.sort_unstable();
        let liste = self.liste;
        rangs.into_iter().map(move |k| &liste[k as usize])
    }
}

/// Gênes que font les cratères à un véhicule à roues en `pos`, à moins de `portee` m de lui (B-05).
fn trous(crateres: &Crateres, pos: Pos, portee: f32, g: &Gabarit) -> Vec<Gene> {
    crateres
        .autour(pos, portee)
        .map(|c| (pos.vector_to(c.pos), c.rayon))
        .filter(|(c, rayon)| norme(*c) <= portee + rayon)
        .map(|(c, rayon)| Gene { a: c, b: c, rayon: rayon + g.rayon() })
        .collect()
}

/// Ce qui barre la route d'un véhicule.
struct Barrage {
    /// Les gênes autour de lui, relatives à lui.
    genes: Vec<Gene>,
    /// Son trajet : points relatifs à lui et longueur cumulée, jusqu'à la portée d'un détour.
    points: Vec<([f32; 2], f32)>,
    /// Longueur de trajet jusqu'à la première gêne.
    s0: f32,
}

/// Ce que les véhicules en marche ont à éviter.
struct Abords<'a> {
    catalogue: &'a Catalogue,
    attelages: &'a Attelages,
    crateres: &'a Crateres,
    arretes: Index<'a, Obstacle>,
}

impl Abords<'_> {
    /// Ce qui barre la route de `u`, qui veut rouler à `vitesse` m/s ; `None` : rien, aussi loin qu'il regarde.
    fn barrage(&self, u: &Unite, m: &Mobile, c: Option<&Colonne>, trajet: &Trajet, vitesse: f32) -> Option<Barrage> {
        let (catalogue, attelages, crateres) = (self.catalogue, self.attelages, self.crateres);
        let g = Gabarit::de(catalogue, u.genre)?;
        let vue = VUE_MIN + vitesse * VUE_TEMPS + g.longueur / 2.0;
        let portee = vue + PORTEE_DETOUR;
        let moi = c.filter(|c| c.active()).map(|c| (c.numero, c.rang));
        let classe = attelages.itineraire(catalogue, u).and_then(|i| catalogue.itineraire(i));
        let hors_route = !crateres.is_empty() && trajet.pas.front().is_some_and(|p| !p.revetu);
        let roues = hors_route && classe.is_some_and(|c| !c.chenille);
        let trous = if roues { trous(crateres, m.pos, portee, &g) } else { Vec::new() };
        let genes: Vec<Gene> = self
            .arretes
            .autour(m.pos, portee + 30.0)
            .filter(|o| o.unite != u.numero && attelages.remorque(u.numero) != Some(o.unite))
            // Ceux qui le précèdent dans sa colonne : la colonne s'en charge.
            .filter(|o| !matches!((moi, o.colonne), (Some((c, r)), Some((oc, or))) if c == oc && or < r))
            .filter_map(|o| {
                let (a, b) = o.segment(m.pos);
                (norme(m.pos.vector_to(o.pos)) <= portee + 30.0).then(|| Gene {
                    a,
                    b,
                    rayon: o.gabarit.rayon() + g.rayon() + MARGE,
                })
            })
            .chain(trous)
            // Déjà au contact : il s'en dégage.
            .filter(|x| !x.contient([0.0; 2], 0.0))
            .collect();
        if genes.is_empty() {
            return None;
        }
        let mut points: Vec<([f32; 2], f32)> = vec![([0.0; 2], 0.0)];
        for p in &trajet.pas {
            let (q, (dernier, s)) = (m.pos.vector_to(p.pos), points[points.len() - 1]);
            let s = s + norme([q[0] - dernier[0], q[1] - dernier[1]]);
            points.push((q, s));
            if s >= portee {
                break;
            }
        }
        let gene = |p: [f32; 2]| genes.iter().any(|x| x.contient(p, 0.0));
        let (s0, _) = echantillons(&points).take_while(|(s, _)| *s <= vue).find(|(_, p)| gene(*p))?;
        Some(Barrage { genes, points, s0 })
    }
}

/// Évitement des véhicules arrêtés et des cratères, après la colonne (phase Decision).
pub fn eviter(
    tick: Res<Tick>,
    (catalogue, attelages, crateres): (Res<Catalogue>, Res<Attelages>, Res<Crateres>),
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut unites: Query<Roulant>,
) {
    let mut releves = Parallel::<(Vec<_>, Vec<Obstacle>)>::default();
    let lots = BatchingStrategy::new().min_batch_size(LOT);
    unites.par_iter_mut().batching_strategy(lots).for_each_init(
        || releves.borrow_local_mut(),
        |releves, roulant| {
            let (u, m, c, t, i) = &roulant;
            if catalogue.unite(u.genre).is_none_or(|t| t.vehicule.is_none()) {
                return;
            }
            releves.1.extend(Obstacle::arrete(&catalogue, u, m, *c));
            if i.vitesse != [0.0; 2] && !t.pas.is_empty() {
                releves.0.push((roulant, None::<Barrage>));
            }
        },
    );
    let obstacles = ranger(releves.iter_mut().map(|r| std::mem::take(&mut r.1)), |o| o.unite);
    if obstacles.is_empty() && crateres.is_empty() {
        return;
    }
    let abords = Abords {
        catalogue: &catalogue,
        attelages: &attelages,
        crateres: &crateres,
        arretes: Index::new(&obstacles, |o| o.pos),
    };
    let mut roulants = ranger(releves.iter_mut().map(|r| std::mem::take(&mut r.0)), |((u, ..), _)| u.numero);
    en_parallele(
        &mut roulants,
        SEUIL,
        |_| 1,
        |((u, m, c, t, i), barrage)| *barrage = abords.barrage(u, m, *c, t, norme(i.vitesse)),
    );
    let mut grille: Option<Grille> = None;
    let mut detours = 0;
    for ((u, m, _, mut trajet, mut intention), barrage) in roulants {
        let Some(Barrage { genes, points, s0 }) = barrage else { continue };
        let (Some(g), Some(type_unite)) = (Gabarit::de(&catalogue, u.genre), catalogue.unite(u.genre)) else {
            continue;
        };
        let jusqu_au_bout = points.len() == trajet.pas.len() + 1;
        let total = points[points.len() - 1].1;
        let gene = |p: [f32; 2]| genes.iter().any(|x| x.contient(p, 0.0));
        let mut frein = ((s0 - g.longueur / 2.0 - DEVANT) / FREINAGE).clamp(0.0, 1.0);
        if tick.0 >= trajet.detour_apres && detours < MAX_DETOURS {
            detours += 1;
            trajet.detour_apres = tick.0 + REESSAI_BARRE;
            // Fin de la gêne : début d'une portion libre assez longue pour s'y remettre,
            // ou libre jusqu'au bout du trajet.
            let besoin = g.longueur + 2.0 * DEVANT;
            let mut libre_depuis: Option<f32> = None;
            let mut fin = None;
            for (s, p) in echantillons(&points).filter(|(s, _)| *s > s0) {
                if gene(p) {
                    libre_depuis = None;
                } else if s - *libre_depuis.get_or_insert(s) >= besoin {
                    fin = libre_depuis;
                    break;
                }
            }
            if fin.is_none() && jusqu_au_bout {
                fin = libre_depuis;
            }
            if let Some(fin) = fin {
                let s_jonction = (fin + g.longueur / 2.0 + DEVANT).min(total);
                let jonction = m.pos.offset(point_a(&points, s_jonction));
                let base = grille
                    .get_or_insert_with(|| Grille::active(&actives, |e| tiles.get(e).ok().map(|t| t.terrain.clone())));
                let detour = base
                    .bloquee(&cases_bloquees(m.pos, &genes))
                    .chemin(m.pos, jonction, P_PIETON, MAX_CASES)
                    // Un détour qui fait le tour du pâté de maisons ne vaut pas mieux que l'attente.
                    .filter(|d| longueur(m.pos, d) <= 3.0 * s_jonction + 30.0);
                if let Some(detour) = detour {
                    let (vitesse, revetu) =
                        trajet.pas.front().map_or((type_unite.vitesse_marche, false), |p| (p.vitesse, p.revetu));
                    let vitesse = vitesse.min(type_unite.vitesse_marche);
                    let detour = detour.into_iter().map(|pos| Pas { pos, vitesse, revetu });
                    let mut pas: VecDeque<Pas> = detour.collect();
                    pas.extend(
                        trajet
                            .pas
                            .iter()
                            .enumerate()
                            .filter(|(k, _)| points.get(k + 1).is_none_or(|x| x.1 > s_jonction))
                            .map(|(_, p)| *p),
                    );
                    trajet.pas = pas;
                    trajet.detour_apres = tick.0 + REESSAI;
                    // Le détour part d'où il est : c'est son nouvel axe.
                    (trajet.ecart, trajet.serre) = (0.0, 0.0);
                    trajet.version = trajet.version.wrapping_add(1);
                    trajet.mesurer();
                    frein = 1.0;
                }
            }
        }
        if frein < 1.0 {
            intention.vitesse = [intention.vitesse[0] * frein, intention.vitesse[1] * frein];
        }
    }
}

/// Points tous les [`ECHANTILLON`] m le long de la ligne, et son dernier point : (longueur, point).
fn echantillons(points: &[([f32; 2], f32)]) -> impl Iterator<Item = (f32, [f32; 2])> {
    let (bout, total) = points[points.len() - 1];
    std::iter::successors(Some(0.0f32), |s| Some(s + ECHANTILLON))
        .take_while(move |s| *s < total)
        .map(move |s| (s, point_a(points, s)))
        .chain(std::iter::once((total, bout)))
}

/// Point de la ligne à la longueur `s`.
pub(super) fn point_a(points: &[([f32; 2], f32)], s: f32) -> [f32; 2] {
    let k = points.partition_point(|x| x.1 < s).clamp(1, points.len() - 1);
    let ((a, sa), (b, sb)) = (points[k - 1], points[k]);
    let t = if sb > sa { ((s - sa) / (sb - sa)).clamp(0.0, 1.0) } else { 1.0 };
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Longueur d'une ligne partie de `de`.
fn longueur(de: Pos, ligne: &[Pos]) -> f32 {
    let mut prec = de;
    ligne
        .iter()
        .map(|&p| {
            let d = prec.distance(p);
            prec = p;
            d
        })
        .sum()
}

/// Cases globales dont le centre est dans une gêne élargie de [`MARGE_DETOUR`] ;
/// la case du véhicule reste libre.
fn cases_bloquees(origine: Pos, genes: &[Gene]) -> Vec<[i32; 2]> {
    let (sienne, mut cases) = (case_globale(origine), Vec::new());
    for x in genes {
        let r = x.rayon + MARGE_DETOUR + CASE;
        let (bas, haut) = (
            case_globale(origine.offset([x.a[0].min(x.b[0]) - r, x.a[1].min(x.b[1]) - r])),
            case_globale(origine.offset([x.a[0].max(x.b[0]) + r, x.a[1].max(x.b[1]) + r])),
        );
        for j in bas[1]..=haut[1] {
            for i in bas[0]..=haut[0] {
                if [i, j] != sienne && x.contient(origine.vector_to(centre([i, j])), MARGE_DETOUR) {
                    cases.push([i, j]);
                }
            }
        }
    }
    cases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_au_segment() {
        assert_eq!(distance_segment([0.0, 1.0], [-1.0, 0.0], [1.0, 0.0]), 1.0);
        assert_eq!(distance_segment([3.0, 0.0], [-1.0, 0.0], [1.0, 0.0]), 2.0);
        assert_eq!(distance_segment([0.0, 2.0], [0.0, 0.0], [0.0, 0.0]), 2.0);
    }

    /// Quel que soit le côté des cellules, l'index rend tous ceux à portée, dans l'ordre de la liste, à cheval sur
    /// des cellules et sur des tiles : le choix d'un chantier et sa gêne ne dépendent pas de lui.
    #[test]
    fn l_index_n_oublie_personne_a_portee() {
        let tile = beta1_common::geo::TileId { ix: 146, iy: 6837 };
        let bords = [-500.0, -499.96, -3.0, -0.02, 0.0, 0.98, 12.5, 499.95];
        let ecarts = [0.0, 0.04, -0.09, 0.11, 7.3];
        let positions: Vec<Pos> = bords
            .iter()
            .flat_map(|&x| bords.map(|y| Pos { tile, local: [x, y] }))
            .flat_map(|p| ecarts.map(|d| p.offset([d, -d])))
            .collect();
        for cote in [1.0, 10.0, CELLULE] {
            let index = Index::par(cote, &positions, |p| *p);
            for portee in [0.1, 3.0, 24.0] {
                for &p in &positions {
                    let trouves: Vec<Pos> =
                        index.autour(p, portee).copied().filter(|o| p.distance(*o) < portee).collect();
                    let attendus: Vec<Pos> = positions.iter().copied().filter(|o| p.distance(*o) < portee).collect();
                    assert_eq!(trouves, attendus, "cellules de {cote} m, à {portee} m de {p:?}");
                }
            }
        }
    }

    #[test]
    fn points_le_long_de_la_ligne() {
        let l = [([0.0, 0.0], 0.0), ([10.0, 0.0], 10.0), ([10.0, 5.0], 15.0)];
        assert_eq!(point_a(&l, 4.0), [4.0, 0.0]);
        assert_eq!(point_a(&l, 12.0), [10.0, 2.0]);
        assert_eq!(point_a(&l, 99.0), [10.0, 5.0]);
        let e: Vec<_> = echantillons(&l).collect();
        assert_eq!(e.len(), 16);
        assert_eq!(e[15], (15.0, [10.0, 5.0]));
    }
}
