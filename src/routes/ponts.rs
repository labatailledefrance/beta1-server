//! Ponts du réseau routier sous le souffle des explosions (B-02, B-05, G-05).
//!
//! Un pont du jeu est une **traversée** : un seul ouvrage, endommagé, détruit ou réparé d'un
//! bloc. La BD TOPO décrit un pont par tablier, et la chaîne en porte l'identifiant sur chaque
//! arête au-dessus du sol ([`Structure`]) ; la traversée regroupe les arêtes d'un même pont de la
//! BD TOPO et celles des tabliers voisins et parallèles (une route à deux chaussées a un tablier
//! par sens). Elle se calcule à la première explosion qui la touche, depuis le graphe seul : la
//! même à chaque fois, et désignée par sa plus petite arête.
//!
//! Une traversée a une barre de vie (perte sur 255) que la surpression d'une explosion entame
//! contre les seuils de son type d'ouvrage au catalogue, choisi par sa charge limite ; les pertes
//! se cumulent. Endommagée (la moitié perdue), sa charge limite est réduite de moitié : les
//! classes d'itinéraire plus lourdes n'y passent plus ; détruite, elle est coupée à toutes, à
//! pied compris (sur le réseau routier), et les cases d'eau sous ses tabliers redeviennent de
//! l'eau (message [`PontsDetruits`] au domaine des tiles, C-09) ; réparée, elle les rend.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::emprise::Emprise;
use beta1_common::geo::Pos;
use beta1_common::graph::{RoadGraph, Structure};
use beta1_common::nucleaire::PSI;

use super::coupures::{Cause, Coupures, toutes_classes};
use super::grille::depuis_absolue;
use super::{Reseau, Routes};
use beta1_common::catalogue::{ChargePont, IMMOBILISE};

use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::explosions::{Eclair, perte};
use crate::tiles::PontsDetruits;

/// Écart au plus entre deux tabliers d'une même traversée, d'axe à axe (m).
const ECART_TABLIERS: f64 = 40.0;
/// Deux tabliers d'une traversée sont parallèles : cosinus de leur angle, au moins.
const PARALLELES: f64 = 0.95;
/// Arêtes au plus d'une traversée (un viaduc découpé en morceaux reste sous cette borne).
const MAX_ARETES: usize = 512;

/// Une traversée touchée par une explosion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Traversee {
    /// Arêtes, croissantes.
    pub aretes: Vec<u32>,
    /// Barre de vie perdue, sur 255.
    pub perte: u8,
    /// Tick de sa destruction ; 0 : debout.
    pub detruit: u64,
}

/// Traversées touchées, par leur plus petite arête.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct Ponts(pub BTreeMap<u32, Traversee>);

impl Ponts {
    /// Traversées touchées que touche l'emprise `e` (B-05) : une de leurs arêtes y passe.
    pub fn sous(&self, r: &Reseau, e: &Emprise) -> Vec<u32> {
        let pres: BTreeSet<u32> = r
            .aretes_pres(e.centre, f64::from(e.demi[0].hypot(e.demi[1])))
            .into_iter()
            .filter(|&(a, _)| r.graphe().structure_of[a as usize].is_some())
            .map(|x| x.0)
            .collect();
        self.0.iter().filter(|(_, t)| t.aretes.iter().any(|a| pres.contains(a))).map(|(&k, _)| k).collect()
    }
}

/// Charges limites écrites à la main (B-03) : elles remplacent, avant toute métrique, celles que
/// la chaîne estime. Rend le nombre d'ouvrages du graphe qu'elles changent.
pub fn limiter(g: &mut RoadGraph, charges: &[ChargePont]) -> usize {
    let mut n = 0;
    for s in &mut g.structures {
        let Some(c) = s.bridge.and_then(|b| charges.iter().find(|c| c.pont == b)) else { continue };
        s.load_t = c.charge_t;
        n += 1;
    }
    n
}

/// Ponts de la BD TOPO d'une traversée : ceux de ses arêtes, croissants.
pub(super) fn ponts_bdtopo(g: &RoadGraph, aretes: &[u32]) -> Vec<u64> {
    let ponts: BTreeSet<u64> = aretes
        .iter()
        .filter_map(|&a| g.structure_of[a as usize].and_then(|s| g.structures[s as usize].bridge))
        .collect();
    ponts.into_iter().collect()
}

/// Corde d'une arête : premier et dernier point (1/16 m).
fn corde(g: &RoadGraph, e: u32) -> ([f64; 2], [f64; 2]) {
    let p = g.edge_points(e as usize);
    let f = |q: &[i32; 2]| [f64::from(q[0]), f64::from(q[1])];
    match (p.first(), p.last()) {
        (Some(a), Some(b)) => (f(a), f(b)),
        _ => {
            let (u, v) = (g.nodes[g.u[e as usize] as usize], g.nodes[g.v[e as usize] as usize]);
            ([u[0] as f64, u[1] as f64], [v[0] as f64, v[1] as f64])
        }
    }
}

/// Le tablier `f` est-il voisin et parallèle à `e`, vu de `e` : milieu de `f` à moins de
/// [`ECART_TABLIERS`] de l'axe de `e`, et les deux se recouvrent le long de cet axe ?
fn a_cote(g: &RoadGraph, e: u32, f: u32) -> bool {
    let ((a, b), (c, d)) = (corde(g, e), corde(g, f));
    let (ux, uy) = (b[0] - a[0], b[1] - a[1]);
    let (vx, vy) = (d[0] - c[0], d[1] - c[1]);
    let (lu, lv) = (ux.hypot(uy), vx.hypot(vy));
    if lu <= 0.0 || lv <= 0.0 || ((ux * vx + uy * vy) / (lu * lv)).abs() < PARALLELES {
        return false;
    }
    let m = [(c[0] + d[0]) / 2.0 - a[0], (c[1] + d[1]) / 2.0 - a[1]];
    let lateral = (m[0] * uy - m[1] * ux).abs() / lu / 16.0;
    let le_long = |p: [f64; 2]| ((p[0] - a[0]) * ux + (p[1] - a[1]) * uy) / lu;
    let (t0, t1) = (le_long(c), le_long(d));
    lateral <= ECART_TABLIERS && t0.max(t1) > 0.0 && t0.min(t1) < lu
}

/// Deux arêtes sur ouvrage font-elles partie de la même traversée ? Même pont de la BD TOPO,
/// ou deux tabliers côte à côte (sans bout commun : deux ponts à la suite restent deux).
fn meme_traversee(g: &RoadGraph, e: u32, f: u32) -> bool {
    let ouvrage = |x: u32| g.structure_of[x as usize].map(|k| g.structures[k as usize]);
    let (Some(Structure { bridge: Some(x), .. }), Some(Structure { bridge: Some(y), .. })) = (ouvrage(e), ouvrage(f))
    else {
        return false;
    };
    if x == y {
        return true;
    }
    let bouts = |x: u32| [g.u[x as usize], g.v[x as usize]];
    let commun = bouts(e).iter().any(|n| bouts(f).contains(n));
    !commun && a_cote(g, e, f) && a_cote(g, f, e)
}

/// Arêtes de la traversée de l'arête sur ouvrage `e0`, croissantes : composante connexe de
/// [`meme_traversee`], indépendante de l'arête de départ.
pub fn traversee(r: &Reseau, e0: u32) -> Vec<u32> {
    let g = r.graphe();
    let mut groupe = BTreeSet::from([e0]);
    let mut file = vec![e0];
    while let Some(e) = file.pop() {
        if groupe.len() >= MAX_ARETES {
            break;
        }
        let (a, b) = corde(g, e);
        let milieu = depuis_absolue((a[0] + b[0]) / 32.0, (a[1] + b[1]) / 32.0);
        let demi = (b[0] - a[0]).hypot(b[1] - a[1]) / 32.0;
        for (f, _) in r.aretes_pres(milieu, demi + ECART_TABLIERS) {
            if g.structure_of[f as usize].is_some() && !groupe.contains(&f) && meme_traversee(g, e, f) {
                groupe.insert(f);
                file.push(f);
            }
        }
    }
    groupe.into_iter().collect()
}

/// Classes d'itinéraire (bits) coupées sur une traversée de charge limite `charge` (t) qui a
/// perdu `perte` de sa barre de vie : toutes si elle est détruite ; endommagée, celles qui
/// pèsent plus de la moitié de sa charge.
fn classes_coupees(catalogue: &Catalogue, charge: u16, perte: u8) -> u64 {
    match perte {
        u8::MAX => toutes_classes(catalogue),
        p if p >= IMMOBILISE => {
            let classes = catalogue.itineraires().iter().take(64).enumerate();
            classes.filter(|(_, c)| 2 * u32::from(c.masse_t) > u32::from(charge)).fold(0, |m, (k, _)| m | 1 << k)
        }
        _ => 0,
    }
}

/// Les ponts dans le souffle des explosions de ce tick : chaque traversée touchée perd une part de
/// sa barre de vie, selon la plus forte surpression sur ses arêtes, contre les seuils de son type
/// d'ouvrage ; endommagée ou détruite, elle est coupée (B-05).
pub fn souffler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    routes: Res<Routes>,
    mut eclairs: MessageReader<Eclair>,
    mut ponts: ResMut<Ponts>,
    mut coupures: ResMut<Coupures>,
    mut detruits: MessageWriter<PontsDetruits>,
) {
    let explosions: Vec<_> = eclairs.read().map(|x| x.0).collect();
    let Some(r) = routes.0.as_ref() else { return };
    // La plus faible surpression qui entame un ouvrage : la moitié de son premier seuil.
    let Some(psi_min) = catalogue.ouvrages().iter().map(|o| 0.5 * o.seuils[0]).min_by(f32::total_cmp) else {
        return;
    };
    let g = r.graphe();
    for x in explosions {
        // Par traversée : la plus forte surpression sur ses arêtes, et ses arêtes.
        let mut touchees: BTreeMap<u32, (f32, Vec<u32>)> = BTreeMap::new();
        let mut cle: BTreeMap<u32, u32> = BTreeMap::new();
        for (e, d) in r.aretes_pres(x.pos, f64::from(x.portee(psi_min))) {
            if g.structure_of[e as usize].is_none() {
                continue;
            }
            let psi = x.loi.surpression(d as f32) / PSI;
            let k = match cle.get(&e) {
                Some(&k) => k,
                None => {
                    let aretes = traversee(r, e);
                    let k = aretes[0];
                    cle.extend(aretes.iter().map(|&a| (a, k)));
                    touchees.entry(k).or_insert((0.0, aretes));
                    k
                }
            };
            if let Some(t) = touchees.get_mut(&k) {
                t.0 = t.0.max(psi);
            }
        }
        for (k, (psi, aretes)) in touchees {
            let charge = aretes
                .iter()
                .filter_map(|&a| g.structure_of[a as usize].map(|s| g.structures[s as usize].load_t))
                .min()
                .unwrap_or(0);
            let Some(o) = catalogue.ouvrage(f32::from(charge)) else { continue };
            let p = perte(psi, o.seuils);
            if p == 0 {
                continue;
            }
            let t = ponts.0.entry(k).or_insert(Traversee { aretes, perte: 0, detruit: 0 });
            let debout = t.perte < u8::MAX;
            t.perte = t.perte.saturating_add(p);
            if debout && t.perte == u8::MAX {
                t.detruit = tick.0;
                detruits.write(PontsDetruits { ponts: ponts_bdtopo(g, &t.aretes), detruits: true });
            }
            info!(
                "pont {k} ({} arêtes) touché par le souffle : {}/255 de sa barre de vie perdue",
                t.aretes.len(),
                t.perte
            );
            let masque = classes_coupees(&catalogue, charge, t.perte);
            coupures.poser(Cause::Pont(k), t.aretes.iter().map(|&a| (a, masque)).collect());
        }
    }
}

/// Les remises en état bâties de ce tick (B-05) : les ponts qu'une réparation touche retrouvent
/// toute leur barre de vie, et leur coupure est levée ; celle des cratères comblés aussi.
pub fn remettre(
    routes: Res<Routes>,
    mut faites: MessageReader<crate::explosions::RemiseFaite>,
    mut combles: MessageReader<crate::explosions::Comble>,
    mut ponts: ResMut<Ponts>,
    mut coupures: ResMut<Coupures>,
    mut detruits: MessageWriter<PontsDetruits>,
) {
    for c in combles.read() {
        coupures.poser(Cause::Cratere(c.0), Vec::new());
    }
    let reparations = faites.read().filter(|f| f.quoi == beta1_common::catalogue::Remise::Pont);
    let Some(r) = routes.0.as_ref() else { return };
    for f in reparations {
        for k in ponts.sous(r, &f.emprise) {
            if let Some(t) = ponts.0.remove(&k)
                && t.perte == u8::MAX
            {
                detruits.write(PontsDetruits { ponts: ponts_bdtopo(r.graphe(), &t.aretes), detruits: false });
            }
            coupures.poser(Cause::Pont(k), Vec::new());
            info!("pont {k} réparé");
        }
    }
}

/// Position du milieu d'une traversée (alertes, essais).
pub fn milieu(r: &Reseau, t: &Traversee) -> Option<Pos> {
    let g = r.graphe();
    let n = t.aretes.len() as f64;
    let s = t.aretes.iter().map(|&e| corde(g, e)).fold([0.0; 2], |s, (a, b)| [s[0] + a[0] + b[0], s[1] + a[1] + b[1]]);
    (n > 0.0).then(|| depuis_absolue(s[0] / (32.0 * n), s[1] / (32.0 * n)))
}

crate::etat::format::sauver_struct!(Traversee { aretes, perte, detruit });
crate::etat::format::sauver_newtype!(Ponts);
