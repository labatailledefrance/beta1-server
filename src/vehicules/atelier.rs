//! Atelier de maintenance (SYSTEMES, véhicules ; CONSTRUCTIONS.md), et base militaire tenue (LOCATIONS) : les seuls endroits
//! où l'on répare les véhicules.
//!
//! Un atelier prend les véhicules endommagés qui se tiennent autour de lui, à l'arrêt, dans la
//! limite de ses postes : d'abord ceux qu'il a commencés, puis par numéro ; les autres attendent.
//! Personne ne l'ordonne, comme un véhicule fait son plein près d'un dépôt.
//!
//! Chaque seconde, un véhicule à un poste demande ce que la seconde coûte de pièces, au prorata de la
//! réparation de son type ([`Reparation`]), à un dépôt ou à un véhicule logistique à
//! portée de l'atelier ; sa barre de vie remonte d'autant qu'il en reçoit ([`Pieces`]). Sans pièces,
//! il attend. Une épave ne se répare pas.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{Atelier, Reparation};
use beta1_common::geo::Pos;

use super::{Avaries, Carburant, PERIODE, a_l_arret};
use crate::app::{DT, Tick};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::lieux::Tenue;
use crate::logistique::travail::Pieces;
use crate::logistique::{Demande, Demandeur, Livraison, livrees};
use crate::unites::{Mobile, Unite};

/// Barre de vie entière, en points.
const PLEINE: f32 = u8::MAX as f32;

/// Quel atelier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Siege {
    /// Une base militaire tenue ; sinon, une construction.
    pub base: bool,
    /// Numéro de la construction, ou indice du lieu.
    pub numero: u32,
}

/// Un véhicule à un poste d'atelier.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuPoste {
    /// Son atelier.
    pub atelier: Siege,
    /// Points rendus depuis qu'il y est.
    pub rendus: u16,
    /// Part faite du point suivant.
    pub fraction: f32,
    /// Pièces reçues et pas encore montées.
    pub pieces: Pieces,
}

/// Véhicules en réparation, par numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Reparations(pub BTreeMap<u32, AuPoste>);

impl Reparations {
    /// Part faite (0 à 1) de la réparation du véhicule `numero`, à qui il manque encore `perte` points ;
    /// `None` : il n'est pas à un poste.
    pub fn part(&self, numero: u32, perte: u8) -> Option<f32> {
        let p = self.0.get(&numero)?;
        let faits = f32::from(p.rendus) + p.fraction;
        Some(faits / (f32::from(p.rendus) + f32::from(perte)).max(1.0))
    }
}

/// Points qu'une seconde de travail rend.
fn par_periode(r: &Reparation) -> f32 {
    PLEINE / r.duree * PERIODE as f32 * DT
}

/// Un atelier qui sert, et les postes qui lui restent.
struct Site {
    siege: Siege,
    pos: Pos,
    postes: usize,
    rayon: f32,
    /// Distance où il prend ses pièces (m).
    portee: f32,
}

/// L'atelier du lieu `k`, s'il en a un et qu'il est tenu.
fn atelier_du_lieu(catalogue: &Catalogue, tenue: &Tenue, k: u32) -> Option<Atelier> {
    tenue.lieux.genre(catalogue, k)?.atelier.filter(|_| tenue.tenu(k))
}

/// Une base tenue qui répare les véhicules, `p` dans son rayon.
pub fn dans_une_base(catalogue: &Catalogue, tenue: &Tenue, p: Pos) -> bool {
    tenue.lieux.autour(p).any(|(k, d)| atelier_du_lieu(catalogue, tenue, k).is_some_and(|a| d <= a.rayon))
}

/// Les bases tenues qui réparent les véhicules : où, et leur rayon.
pub fn bases<'a>(catalogue: &'a Catalogue, tenue: &'a Tenue) -> impl Iterator<Item = (Pos, f32)> + 'a {
    tenue.lieux.types(catalogue).filter(|(_, t)| t.atelier.is_some()).filter_map(|(k, _)| {
        let a = atelier_du_lieu(catalogue, tenue, k)?;
        Some((tenue.lieux.position(k)?, a.rayon))
    })
}

/// Les ateliers bâtis, et les bases tenues autour des véhicules `blesses`.
fn sites<'a>(
    catalogue: &Catalogue,
    constructions: impl Iterator<Item = &'a Construction>,
    tenue: &Tenue,
    blesses: &[(&Unite, Pos)],
) -> Vec<Site> {
    let batis = constructions.filter(|c| c.batie()).filter_map(|c| {
        let t = catalogue.construction(c.genre)?;
        let a = t.atelier?;
        let siege = Siege { base: false, numero: c.numero };
        Some(Site { siege, pos: c.pos, postes: a.postes.into(), rayon: a.rayon, portee: t.portee_materiaux })
    });
    let mut voisines: Vec<u32> = blesses.iter().flat_map(|&(_, p)| tenue.lieux.autour(p)).map(|(k, _)| k).collect();
    voisines.sort_unstable();
    voisines.dedup();
    let bases = voisines.into_iter().filter_map(|k| {
        let a = atelier_du_lieu(catalogue, tenue, k)?;
        let (siege, pos) = (Siege { base: true, numero: k }, tenue.lieux.position(k)?);
        Some(Site { siege, pos, postes: a.postes.into(), rayon: a.rayon, portee: a.rayon })
    });
    let mut v: Vec<Site> = batis.chain(bases).collect();
    v.sort_unstable_by_key(|s| s.siege);
    v
}

/// Répartit les véhicules endommagés entre les postes, une fois par seconde, et demande leurs pièces.
pub(super) fn demander_pieces(
    (tick, catalogue, avaries): (Res<Tick>, Res<Catalogue>, Res<Avaries>),
    (constructions, tenue): (Query<&Construction>, Tenue),
    vehicules: Query<(&Unite, &Mobile), With<Carburant>>,
    mut reparations: ResMut<Reparations>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) || (avaries.0.is_empty() && reparations.0.is_empty()) {
        return;
    }
    let mut blesses: Vec<(&Unite, Pos)> = vehicules
        .iter()
        .filter(|(u, m)| (1..u8::MAX).contains(&avaries.perte(u.numero)) && a_l_arret(m))
        .map(|(u, m)| (u, m.pos))
        .collect();
    // Ceux qu'un atelier a commencés gardent leur poste.
    blesses.sort_unstable_by_key(|(u, _)| (!reparations.0.contains_key(&u.numero), u.numero));
    let mut sites = sites(&catalogue, constructions.iter(), &tenue, &blesses);
    let mut aux_postes: BTreeMap<u32, AuPoste> = BTreeMap::new();
    for (u, pos) in blesses {
        let Some(r) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).map(|v| &v.reparation) else {
            continue;
        };
        let avant = reparations.0.get(&u.numero);
        // Le sien d'abord, puis le plus proche.
        let site = sites
            .iter_mut()
            .filter(|s| s.postes > 0 && s.pos.distance(pos) <= s.rayon)
            .map(|s| (avant.is_none_or(|p| p.atelier != s.siege), s.pos.distance(pos), s))
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.siege.cmp(&b.2.siege)));
        let Some((_, _, site)) = site else { continue };
        site.postes -= 1;
        let neuf = AuPoste { pieces: Pieces::neuves(r), ..default() };
        let poste = AuPoste { atelier: site.siege, ..avant.cloned().unwrap_or(neuf) };
        let reste = f32::from(avaries.perte(u.numero)) - poste.fraction;
        let points = par_periode(r).min(reste);
        for (ressource, quantite) in poste.pieces.manque(&catalogue, r, points / PLEINE) {
            let (demandeur, pos, portee) = (Demandeur::Unite(u.numero), site.pos, site.portee);
            demandes.write(Demande { demandeur, pos, ressource, secours: None, quantite, portee });
        }
        aux_postes.insert(u.numero, poste);
    }
    if reparations.0 != aux_postes {
        reparations.0 = aux_postes;
    }
}

/// Monte les pièces livrées : la barre de vie remonte de ce qu'elles permettent.
pub(super) fn reparer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut livraisons: MessageReader<Livraison>,
    vehicules: Query<&Unite, With<Carburant>>,
    mut reparations: ResMut<Reparations>,
    mut avaries: ResMut<Avaries>,
) {
    let recues = livrees(livraisons.read());
    if !tick.0.is_multiple_of(PERIODE) || reparations.0.is_empty() {
        return;
    }
    let mut genres: Vec<&Unite> = vehicules.iter().filter(|u| reparations.0.contains_key(&u.numero)).collect();
    genres.sort_unstable_by_key(|u| u.numero);
    for u in genres {
        let Some(r) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).map(|v| &v.reparation) else {
            continue;
        };
        let perte = avaries.perte(u.numero);
        let Some(p) = reparations.0.get_mut(&u.numero) else { continue };
        p.pieces.recevoir(r, |x| recues.get(&(u.numero, x)).copied().unwrap_or(0.0));
        let points = p.pieces.monter(r, par_periode(r).min(f32::from(perte) - p.fraction) / PLEINE) * PLEINE;
        let faits = p.fraction + points;
        // À un cheveu de la fin, c'est fini : les parts d'un point s'arrondissent.
        let entiers = if f32::from(perte) - faits < 1e-3 { perte } else { faits as u8 };
        p.fraction = (faits - f32::from(entiers)).max(0.0);
        p.rendus += u16::from(entiers);
        if entiers == perte {
            avaries.0.remove(&u.numero);
            reparations.0.remove(&u.numero);
            info!(numero = u.numero, "véhicule : réparé");
        } else if entiers > 0 {
            avaries.0.insert(u.numero, perte - entiers);
        }
    }
}

crate::etat::format::sauver_newtype!(Reparations);
crate::etat::format::sauver_struct!(Siege { base, numero });
crate::etat::format::sauver_struct!(AuPoste { atelier, rendus, fraction, pieces });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_part_faite_compte_ce_qui_a_ete_rendu() {
        let mut r = Reparations::default();
        assert_eq!(r.part(7, 100), None);
        r.0.insert(7, AuPoste { rendus: 25, ..default() });
        assert_eq!(r.part(7, 75), Some(0.25));
        // Touché de nouveau à l'atelier, la part recule.
        assert_eq!(r.part(7, 175), Some(0.125));
    }
}
