//! Tours de guet (CONSTRUCTIONS.md, obstacles et défenses). L'ordre [`Ordre::Poster`] envoie des unités à pied au pied
//! d'une construction bâtie qui a un poste ([`Poste`]) ; par numéro croissant, elles y montent tant qu'il y a de la
//! place, les autres attendent en bas.
//!
//! Là-haut, une unité porte [`Postee`] : elle ne bouge plus, voit et tire par-dessus tout ce qui monte moins haut que son
//! regard, sauf un bâtiment ([`crate::routes::grille::Grille::vue_plongeante`]), et les zombies la voient de même. Aucun
//! ne la mord tant que la tour tient : ils frappent la tour ([`crate::constructions`]). Un autre ordre que tenir, la
//! débandade, une morsure reçue en bas, ou la tour détruite ou démontée la ramènent au sol.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::Poste;
use beta1_common::geo::Pos;

use super::{Dedans, Mobile, Mordue, Ordre, Unite, praticable};
use crate::catalogue::Catalogue;
use crate::constructions::{Construction, ECART_PLACE, Emprise};
use crate::sante::Sante;
use crate::tiles::{TileActive, TilesActives};

/// À moins de cela de sa place au pied de la tour, l'unité y monte (m).
const PRES_DU_PIED: f32 = 1.5;
/// Rangées de places cherchées au pied d'une tour, une tous les [`ECART_PLACE`].
const RANGEES: u8 = 3;
/// Où se tiennent les occupants, du milieu de la plateforme (0) à son bord (1).
const AU_BORD: f32 = 0.5;

/// Unité postée en haut d'une tour de guet.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Postee {
    /// Numéro de la tour (une construction).
    pub construction: u32,
    /// Sa place sur la plateforme.
    pub place: u16,
    /// Hauteur de la plateforme (m).
    pub hauteur: f32,
    /// Centre de la tour : ce que visent les zombies.
    pub tour: Pos,
    /// D'où elle est montée : elle y redescend.
    pub pied: Pos,
}

crate::etat::format::sauver_struct!(Postee { construction, place, hauteur, tour, pied });

/// L'emprise et le poste de la construction `c`, si elle est bâtie et en a un.
fn poste(catalogue: &Catalogue, c: &Construction) -> Option<(Emprise, Poste)> {
    let t = catalogue.construction(c.genre).filter(|_| c.batie())?;
    Some((Emprise::de(t, c.pos, c.cap), t.poste?))
}

/// Au pied de la construction `numero`, la place `libre` la plus proche de `pos` ; `None` si elle n'a pas de poste, ou
/// si rien n'est libre autour.
pub(super) fn pied(
    numero: u32,
    pos: Pos,
    (catalogue, constructions): (&Catalogue, &Query<&Construction>),
    libre: impl Fn(Pos) -> bool,
) -> Option<Pos> {
    let (emprise, _) = poste(catalogue, constructions.iter().find(|c| c.numero == numero)?)?;
    let rangees = (1..=RANGEES).flat_map(|k| emprise.places(ECART_PLACE * f32::from(k)));
    rangees.filter(|p| libre(*p)).min_by(|a, b| pos.distance(*a).total_cmp(&pos.distance(*b)))
}

/// Où se tient l'occupant de la place `k` sur `places` : seul au milieu, sinon en cercle.
fn en_haut(emprise: &Emprise, k: u16, places: u16) -> Pos {
    if places <= 1 {
        return emprise.centre;
    }
    let angle = std::f32::consts::TAU * f32::from(k) / f32::from(places);
    let r = emprise.demi[0].min(emprise.demi[1]) * AU_BORD;
    let ([ax, ay], [x, y]) = (emprise.axe, [r * angle.cos(), r * angle.sin()]);
    emprise.centre.offset([x * ax - y * ay, x * ay + y * ax])
}

/// Ce que l'on lit et écrit d'une unité, avec sa place là-haut si elle y est.
type Etat = (
    Entity,
    &'static Unite,
    &'static Ordre,
    &'static mut Mobile,
    Option<&'static Sante>,
    Option<&'static Postee>,
    Has<Mordue>,
);

/// Fait redescendre celles qui n'ont plus à être là-haut, puis monter celles qui sont arrivées au pied, dans l'ordre de
/// leurs numéros (phase Nettoyage). Celle dont la tour a disparu tient là où elle est.
pub(super) fn suivre(
    catalogue: Res<Catalogue>,
    constructions: Query<&Construction>,
    (actives, terrains): (Res<TilesActives>, Query<&TileActive>),
    mut unites: Query<Etat, Without<Dedans>>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> =
        unites.iter_mut().filter(|(_, _, o, .., p, _)| p.is_some() || matches!(o, Ordre::Poster { .. })).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|x| x.1.numero);
    let tours: BTreeMap<u32, (Emprise, Poste)> =
        constructions.iter().filter_map(|c| Some((c.numero, poste(&catalogue, c)?))).collect();
    let inapte = |sante: Option<&Sante>, mordue: bool| mordue || sante.is_some_and(|s| s.debandade.is_some());
    let mut prises: BTreeSet<(u32, u16)> = BTreeSet::new();
    for (e, _, ordre, m, sante, postee, mordue) in &mut liste {
        let Some(p) = postee else { continue };
        let voulu = match **ordre {
            Ordre::Tenir => true,
            Ordre::Poster { construction, .. } => construction == p.construction,
            _ => false,
        };
        if voulu && tours.contains_key(&p.construction) && !inapte(*sante, *mordue) {
            prises.insert((p.construction, p.place));
            continue;
        }
        // Là d'où elle est montée ; si l'on y a bâti depuis, où était la tour, si elle n'est plus là.
        let sol = [p.pied, p.tour].into_iter().find(|q| praticable(&actives, &terrains, *q));
        m.pos = sol.unwrap_or(p.pied);
        commands.entity(*e).remove::<Postee>();
    }
    for (e, _, ordre, m, sante, postee, mordue) in &mut liste {
        let Ordre::Poster { construction, but } = **ordre else { continue };
        let Some((emprise, poste)) = tours.get(&construction) else {
            commands.entity(*e).insert(Ordre::Tenir);
            continue;
        };
        if postee.is_some() || inapte(*sante, *mordue) || m.pos.distance(but) >= PRES_DU_PIED {
            continue;
        }
        let Some(place) = (0..poste.places).find(|k| !prises.contains(&(construction, *k))) else { continue };
        prises.insert((construction, place));
        let pied = m.pos;
        m.pos = en_haut(emprise, place, poste.places);
        m.vitesse = [0.0; 2];
        commands.entity(*e).insert(Postee { construction, place, hauteur: poste.hauteur, tour: emprise.centre, pied });
    }
}
