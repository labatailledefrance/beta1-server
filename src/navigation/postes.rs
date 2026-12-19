//! Postes des navettes (engins de débarquement en rotation) le long de leur navire, et leur
//! point d'échouage à la grève : de la géométrie en mer, comme les mouillages ([`super::route`]),
//! que les navires, les navettes et le routeur lisent chacun.

use std::collections::BTreeMap;

use beta1_common::geo::Pos;

use crate::catalogue::{Catalogue, TypeNavire};
use crate::navires::{Nage, Navire, OrdreNavire};

/// Écart entre la coque du navire et l'embarcation bord à bord (m).
const BORD_A_BORD: f32 = 2.0;
/// Écart entre deux embarcations le long du même bord (m).
const ECART_LE_LONG: f32 = 10.0;
/// Écart en travers de la route entre les buts d'engins de débarquement envoyés ensemble (m) :
/// ils s'échouent côte à côte.
pub const ECART_REJOINDRE: f32 = 30.0;

/// Poste d'une navette : sa place bord à bord du navire et le cap de celui-ci, et le point de
/// la grève où elle s'échoue, à côté des autres navettes du même navire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Poste {
    /// Place le long du navire (milieu de l'embarcation).
    pub bord: Pos,
    /// Cap du navire (radians depuis l'est).
    pub cap: f32,
    /// Point de débarquement, décalé en travers de la route.
    pub greve: Pos,
}

/// Postes des navettes en cours, par numéro d'embarcation : celles d'un même navire se
/// partagent ses deux bords, tribord d'abord, puis se suivent le long de la coque. Une navette
/// dont le navire n'est pas à flot n'en a pas.
pub fn postes<'a>(
    catalogue: &Catalogue,
    navires: impl Iterator<Item = (&'a Navire, &'a Nage, &'a OrdreNavire)>,
) -> BTreeMap<u32, Poste> {
    let liste: Vec<_> = navires.collect();
    let mut navettes: BTreeMap<u32, Vec<(u32, &TypeNavire, Pos)>> = BTreeMap::new();
    for (n, _, o) in &liste {
        if let (OrdreNavire::Navette(x), Some(t)) = (o, catalogue.navire(n.genre)) {
            navettes.entry(x.navire).or_default().push((n.numero, t, x.plage));
        }
    }
    let mut postes = BTreeMap::new();
    if navettes.is_empty() {
        return postes;
    }
    for (n, nage, _) in &liste {
        let (Some(mut v), Some(t)) = (navettes.remove(&n.numero), catalogue.navire(n.genre)) else { continue };
        v.sort_unstable_by_key(|x| x.0);
        let dir = [nage.cap.cos(), nage.cap.sin()];
        let total = v.len() as f32;
        for (k, (numero, e, plage)) in v.into_iter().enumerate() {
            let pas = e.longueur + ECART_LE_LONG;
            let rangs = ((t.longueur * 0.8 / pas) as usize).max(1);
            let bord = if k % 2 == 0 { -1.0 } else { 1.0 };
            let lateral = bord * ((t.largeur + e.largeur) / 2.0 + BORD_A_BORD);
            let long = ((k / 2 % rangs) as f32 - (rangs - 1) as f32 / 2.0) * pas;
            let place = nage.pos.offset([dir[0] * long - dir[1] * lateral, dir[1] * long + dir[0] * lateral]);
            // Côte à côte à la grève, en travers de la route du navire à la grève.
            let v = nage.pos.vector_to(plage);
            let d = v[0].hypot(v[1]).max(1.0);
            let ecart = (k as f32 - (total - 1.0) / 2.0) * ECART_REJOINDRE;
            let greve = plage.offset([-v[1] / d * ecart, v[0] / d * ecart]);
            postes.insert(numero, Poste { bord: place, cap: nage.cap, greve });
        }
    }
    postes
}
