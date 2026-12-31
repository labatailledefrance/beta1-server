//! Les pistes d'un avion (B-07) : en dur, dans les tiles, et sommaires, que bâtit le génie ; et ce que les cratères lui en
//! laissent (B-05).
//!
//! Un cratère ne supprime pas une piste, il la raccourcit : il en reste le plus long tronçon intact, avec
//! ses propres seuils. S'il ne suffit plus au roulage d'un avion, la piste est **coupée** pour lui : il
//! ne décolle ni ne se pose tant que le génie ne l'a pas comblée. Un chasseur repart donc d'une piste où
//! un gros porteur attend encore.

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::{MARGE, Rang, RefPiste, sommaire};

use super::avion::{Approche, Avion, Demande};
use crate::catalogue::Catalogue;
use crate::constructions::pistes::{PisteRenommee, PistesSommaires};
use crate::explosions::Crateres;
use crate::tiles::terrain::{Piste, Terrain, pistes_autour};
use crate::tiles::{TileActive, TilesActives};

/// Les pistes des tiles actives et les pistes sommaires, telles que les cratères les laissent.
#[derive(SystemParam)]
pub struct Pistes<'w, 's> {
    /// Tiles actives.
    pub actives: Res<'w, TilesActives>,
    tiles: Query<'w, 's, &'static TileActive>,
    sommaires: Res<'w, PistesSommaires>,
    crateres: Res<'w, Crateres>,
    catalogue: Res<'w, Catalogue>,
}

/// Une piste, pour un avion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EtatPiste {
    /// Ce qu'il en utilise ; coupée, la piste entière, pour savoir où l'attendre.
    pub piste: Piste,
    /// Des cratères ne lui en laissent pas assez pour rouler.
    pub coupee: bool,
}

impl EtatPiste {
    /// La piste `entiere`, dont il `reste` un tronçon, pour un avion qui y roule `roulage` m. Intacte,
    /// elle n'est jamais coupée, même courte : son emplacement l'a acceptée.
    fn new(entiere: Piste, reste: Option<Piste>, roulage: f32) -> EtatPiste {
        let besoin = (roulage * MARGE).min(entiere.longueur);
        match reste.filter(|r| r.longueur >= besoin) {
            Some(piste) => EtatPiste { piste, coupee: false },
            None => EtatPiste { piste: entiere, coupee: true },
        }
    }
}

impl Pistes<'_, '_> {
    /// La piste `r` pour un avion qui y roule `roulage` m ; `None` si sa tile n'est pas lue, ou si l'on vient de la
    /// démonter.
    pub fn pour(&self, r: RefPiste, roulage: f32) -> Option<EtatPiste> {
        let terrain = self.terrain(r.tile)?;
        let p = match r.rang {
            Rang::Dur(k) => *terrain.pistes.get(usize::from(k))?,
            Rang::Sommaire(_) => self.sommaire(r)?,
        };
        Some(EtatPiste::new(p, self.reste(r, p), roulage))
    }

    /// Terrain de la tile `t`, si elle est active.
    pub(super) fn terrain(&self, t: TileId) -> Option<&Terrain> {
        self.actives.0.get(&t).and_then(|&e| self.tiles.get(e).ok()).map(|x| &*x.terrain)
    }

    /// La piste sommaire `r`, entière.
    pub(super) fn sommaire(&self, r: RefPiste) -> Option<Piste> {
        self.sommaires.pistes.iter().find(|x| x.reference == r).map(|x| x.piste)
    }

    /// Ce que les cratères laissent des pistes autour de `p`, sans celles qui n'en sont plus ; `terrain(t)` : le
    /// terrain de la tile `t`, si elle est lue.
    pub fn autour<'a>(&self, p: Pos, terrain: impl Fn(TileId) -> Option<&'a Terrain>) -> Vec<(RefPiste, Piste)> {
        let toutes = pistes_autour(p, terrain).into_iter().chain(sommaire::autour(&self.sommaires.pistes, p));
        toutes.filter_map(|(r, x)| Some((r, self.reste(r, x)?))).collect()
    }

    /// Le plus long tronçon intact de la piste `p`, rangée sous la référence `r`.
    pub(super) fn reste(&self, r: RefPiste, p: Piste) -> Option<Piste> {
        let Some(regles) = self.catalogue.crateres() else { return Some(p) };
        let crateres = self.crateres.autour(p.milieu(r.tile), p.longueur).map(|c| (c.pos, c.rayon));
        p.utilisable(r.tile, crateres, regles.bande)
    }
}

/// Une piste sommaire a changé de nom, ou disparu : les avions qui en dépendent la suivent, ou l'oublient ; en vol, ils
/// attendent qu'on leur en désigne une autre.
pub(super) fn suivre(mut lues: MessageReader<PisteRenommee>, mut avions: Query<&mut Avion>) {
    let renommees: BTreeMap<RefPiste, Option<RefPiste>> = lues.read().map(|x| (x.de, x.vers)).collect();
    if renommees.is_empty() {
        return;
    }
    for mut avion in &mut avions {
        let av = renommer(*avion, |r| renommees.get(&r).copied().unwrap_or(Some(r)));
        if *avion != av {
            *avion = av;
        }
    }
}

/// L'avion, ses pistes devenues ce que dit `suite`.
fn renommer(av: Avion, suite: impl Fn(RefPiste) -> Option<RefPiste>) -> Avion {
    Avion {
        base_piste: av.base_piste.and_then(&suite),
        piste: av.piste.and_then(&suite),
        demande: av.demande.and_then(|d| Some(Demande { piste: suite(d.piste)?, ..d })),
        destination: av.destination.and_then(|(but, r)| Some((but, suite(r)?))),
        approche: av.approche.and_then(|a| Some(Approche { piste: suite(a.piste)?, ..a })),
        ..av
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_avion_suit_sa_piste_ou_l_oublie() {
        let tile = TileId { ix: 146, iy: 6837 };
        let [a, b, dure] = [Rang::Sommaire(5), Rang::Sommaire(2), Rang::Dur(0)].map(|rang| RefPiste { tile, rang });
        let ici = Pos { tile, local: [0.0; 2] };
        let demande = |piste| Some(Demande { piste, depuis: 7, atterrissage: true });
        let approche = Approche { but: ici, piste: a, seuil: ici, axe: [1.0, 0.0], finale: true, arrivee: None };
        let av = Avion {
            piste: Some(a),
            demande: demande(a),
            destination: Some((ici, a)),
            approche: Some(approche),
            ..Avion::sur(3, ici, dure)
        };
        let suivi = renommer(av, |r| Some(if r == a { b } else { r }));
        assert_eq!((suivi.base_piste, suivi.piste, suivi.demande), (Some(dure), Some(b), demande(b)));
        assert_eq!((suivi.destination, suivi.approche.map(|x| x.piste)), (Some((ici, b)), Some(b)));
        let oublie = renommer(av, |r| (r != a).then_some(r));
        assert_eq!(oublie, Avion::sur(3, ici, dure));
    }

    #[test]
    fn coupee_pour_un_gros_porteur_pas_pour_un_chasseur() {
        let p = Piste { centre: [0.0, 0.0], axe: [1.0, 0.0], longueur: 2000.0, largeur: 45.0 };
        let reste = Piste { centre: [-400.0, 0.0], longueur: 1200.0, ..p };
        assert_eq!(EtatPiste::new(p, Some(reste), 1000.0), EtatPiste { piste: reste, coupee: false });
        assert_eq!(EtatPiste::new(p, Some(reste), 1100.0), EtatPiste { piste: p, coupee: true });
        assert_eq!(EtatPiste::new(p, None, 100.0), EtatPiste { piste: p, coupee: true });
        // Intacte, mais plus courte que ce que demande la marge : elle sert.
        assert_eq!(EtatPiste::new(p, Some(p), 1900.0), EtatPiste { piste: p, coupee: false });
    }
}
