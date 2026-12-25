//! Atelier de maintenance (SYSTEMES, véhicules ; CONSTRUCTIONS.md) : le seul endroit où l'on répare
//! les véhicules.
//!
//! Un atelier bâti prend les véhicules endommagés qui se tiennent autour de lui, à l'arrêt, dans la
//! limite de ses postes : d'abord ceux qu'il a commencés, puis par numéro ; les autres attendent.
//! Personne ne l'ordonne, comme un véhicule fait son plein près d'un dépôt.
//!
//! Chaque seconde, un véhicule à un poste demande ce que la seconde coûte de pièces, au prorata de la
//! réparation de sa catégorie de blindage ([`Reparation`]), à un dépôt ou à un véhicule logistique à
//! portée des matériaux de l'atelier ; sa barre de vie remonte d'autant qu'il en reçoit. Sans pièces,
//! il attend. Une épave ne se répare pas.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IdConstruction, IdRessource, Reparation, UniteCompte};
use beta1_common::geo::Pos;

use super::{Avaries, Carburant, PERIODE, a_l_arret};
use crate::app::{DT, Tick};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::logistique::{Demande, Demandeur, Livraison, livrees};
use crate::unites::{Mobile, Unite};

/// Barre de vie entière, en points.
const PLEINE: f32 = u8::MAX as f32;

/// Un véhicule à un poste d'atelier.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuPoste {
    /// Numéro de l'atelier.
    pub atelier: u32,
    /// Points rendus depuis qu'il y est.
    pub rendus: u16,
    /// Part faite du point suivant.
    pub fraction: f32,
    /// Pièces reçues et pas encore montées, dans l'ordre du coût de sa réparation.
    pub pieces: Vec<f32>,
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

/// Un atelier bâti, et les postes qui lui restent.
struct Site {
    numero: u32,
    genre: IdConstruction,
    pos: Pos,
    postes: usize,
    rayon: f32,
}

/// Ce qu'un poste coûte de la ressource `r`, `quantite` pour une barre de vie entière, pour rendre
/// `points` : les pièces se comptent entières.
fn besoin(catalogue: &Catalogue, r: IdRessource, quantite: f32, points: f32) -> f32 {
    let q = quantite * points / PLEINE;
    if catalogue.ressource(r).is_some_and(|t| t.unite == UniteCompte::Piece) { q.ceil() } else { q }
}

/// Répartit les véhicules endommagés entre les postes, une fois par seconde, et demande leurs pièces.
pub(super) fn demander_pieces(
    (tick, catalogue, avaries): (Res<Tick>, Res<Catalogue>, Res<Avaries>),
    constructions: Query<&Construction>,
    vehicules: Query<(&Unite, &Mobile), With<Carburant>>,
    mut reparations: ResMut<Reparations>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) || (avaries.0.is_empty() && reparations.0.is_empty()) {
        return;
    }
    let mut sites: Vec<Site> = constructions
        .iter()
        .filter(|c| c.batie())
        .filter_map(|c| {
            let a = catalogue.construction(c.genre)?.atelier?;
            Some(Site { numero: c.numero, genre: c.genre, pos: c.pos, postes: a.postes.into(), rayon: a.rayon })
        })
        .collect();
    if sites.is_empty() && reparations.0.is_empty() {
        return;
    }
    sites.sort_unstable_by_key(|s| s.numero);
    let mut blesses: Vec<(&Unite, Pos)> = vehicules
        .iter()
        .filter(|(u, m)| (1..u8::MAX).contains(&avaries.perte(u.numero)) && a_l_arret(m))
        .map(|(u, m)| (u, m.pos))
        .collect();
    // Ceux qu'un atelier a commencés gardent leur poste.
    blesses.sort_unstable_by_key(|(u, _)| (!reparations.0.contains_key(&u.numero), u.numero));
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
            .map(|s| (avant.is_none_or(|p| p.atelier != s.numero), s.pos.distance(pos), s))
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.numero.cmp(&b.2.numero)));
        let Some((_, _, site)) = site else { continue };
        site.postes -= 1;
        let neuf = AuPoste { pieces: vec![0.0; r.cout.len()], ..default() };
        let poste = AuPoste { atelier: site.numero, ..avant.cloned().unwrap_or(neuf) };
        let reste = f32::from(avaries.perte(u.numero)) - poste.fraction;
        let points = par_periode(r).min(reste);
        let portee = catalogue.construction(site.genre).map_or(0.0, |t| t.portee_materiaux);
        for (&(ressource, q), recu) in r.cout.iter().zip(&poste.pieces) {
            let quantite = besoin(&catalogue, ressource, q, points) - recu;
            if quantite > 0.0 {
                let (demandeur, pos) = (Demandeur::Unite(u.numero), site.pos);
                demandes.write(Demande { demandeur, pos, ressource, secours: None, quantite, portee });
            }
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
        let mut points = par_periode(r).min(f32::from(perte) - p.fraction);
        for (&(ressource, q), recu) in r.cout.iter().zip(&mut p.pieces) {
            *recu += recues.get(&(u.numero, ressource)).copied().unwrap_or(0.0);
            points = points.min(*recu * PLEINE / q);
        }
        for (&(_, q), recu) in r.cout.iter().zip(&mut p.pieces) {
            *recu = (*recu - q * points / PLEINE).max(0.0);
        }
        let faits = p.fraction + points;
        // À un cheveu de la fin, c'est fini : les parts d'un point s'arrondissent.
        let entiers = if f32::from(perte) - faits < 1e-3 { perte } else { faits as u8 };
        p.fraction = (faits - f32::from(entiers)).max(0.0);
        p.rendus += u16::from(entiers);
        if entiers == perte {
            avaries.0.remove(&u.numero);
            reparations.0.remove(&u.numero);
            info!("véhicule {} : réparé", u.numero);
        } else if entiers > 0 {
            avaries.0.insert(u.numero, perte - entiers);
        }
    }
}

crate::etat::format::sauver_newtype!(Reparations);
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
