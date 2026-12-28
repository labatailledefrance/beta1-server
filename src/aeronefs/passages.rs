//! Points de passage des aéronefs (D-02, ordre `Parcourir`) : ils **survolent** chaque point, et vont se poser au dernier.
//! En boucle, c'est une patrouille au tracé libre, jusqu'à leur réserve de carburant.
//!
//! Chacun suit ses points à lui sans attendre les autres, contrairement aux troupes au sol, dont le chef attend les
//! derniers ([`crate::commandement::parcours`]) : en vol, attendre coûte du carburant. En boucle, les aéronefs d'un même
//! ordre partent de points différents, pour ne pas voler l'un sur l'autre ; une patrouille part du même, et ceux qui volent
//! en formation ([`super::escadrille`]) passent un point avec celui qui les mène.
//!
//! Sans rien pour l'accueillir au dernier point, il y va quand même et y tourne, jusqu'à sa réserve.
//!
//! Le parcours ne tient que tant que l'aéronef a l'ordre qui en découle : un autre ordre, un repli ou un retour à la base
//! le lui fait quitter, sans que ceux qui les donnent aient à le savoir.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::Parcours;

use super::escadrille::Escadrilles;
use super::{Aeronef, OrdreVol, SUR_LE_CIRCUIT, Vol};
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::commandement::parcours::Etapes;

/// Un avion a passé un point à cette part de son rayon de virage : plus près, il pourrait tourner autour sans l'atteindre.
/// Celui qui mène une formation vire plus large.
const MARGE_VIRAGE: f32 = 1.4;

/// Parcours que suit un aéronef ; rien la plupart du temps.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Passages(pub Option<Etapes>);

crate::etat::format::sauver_newtype!(Passages);

/// Ce qu'il fait à cette étape : survoler le point, ou s'y poser si c'est le dernier.
fn ordre(e: &Etapes) -> OrdreVol {
    match e.but() {
        Some(but) if e.continue_apres() => OrdreVol::Passer { but, boucle: e.parcours.boucle },
        Some(but) => OrdreVol::Poser { but },
        None => OrdreVol::Tenir,
    }
}

/// Le départ du `rang`-ième des `n` aéronefs qui reçoivent ce parcours.
pub(super) fn depart(parcours: &Parcours, (rang, n): (usize, usize)) -> (Etapes, OrdreVol) {
    let etape = if parcours.boucle { rang * parcours.points.len() / n.max(1) } else { 0 };
    let etapes = Etapes { parcours: parcours.clone(), etape };
    let o = ordre(&etapes);
    (etapes, o)
}

/// Distance à laquelle un aéronef du type `t` a passé un point (m).
fn portee(t: &TypeAeronef) -> f32 {
    t.voilure_fixe.as_ref().map_or(SUR_LE_CIRCUIT, |f| t.vitesse / f.virage * MARGE_VIRAGE)
}

/// Envoie au point suivant ceux qui ont passé le leur (phase Decision, avant les décisions de vol).
pub(super) fn enchainer(
    (catalogue, escadrilles): (Res<Catalogue>, Res<Escadrilles>),
    mut aeronefs: Query<(&Aeronef, &Vol, &mut OrdreVol, &mut Passages)>,
) {
    let chefs: BTreeMap<u32, Pos> =
        aeronefs.iter().filter(|x| escadrilles.mene(x.0.numero)).map(|(a, v, ..)| (a.numero, v.pos)).collect();
    for (a, vol, mut en_cours, mut passages) in &mut aeronefs {
        let Some(etapes) = &passages.0 else { continue };
        let au_dernier = !etapes.continue_apres();
        if *en_cours != ordre(etapes) {
            // Pas de place où se poser au dernier point : il le survole, comme les autres.
            if let (OrdreVol::Tenir, Some(but)) = (*en_cours, etapes.but())
                && au_dernier
                && vol.en_l_air()
            {
                *en_cours = OrdreVol::Passer { but, boucle: false };
            }
            passages.0 = None;
            continue;
        }
        let (Some(t), Some(but)) = (catalogue.aeronef(a.genre), etapes.but()) else { continue };
        let pos = escadrilles.chef(a.numero).and_then(|c| chefs.get(&c)).copied().unwrap_or(vol.pos);
        if au_dernier || !vol.en_l_air() || pos.distance(but) > portee(t) {
            continue;
        }
        let mut suivantes = etapes.clone();
        suivantes.passer();
        *en_cours = ordre(&suivantes);
        passages.0 = Some(suivantes);
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::TileId;

    use super::*;

    fn points(n: usize) -> Vec<Pos> {
        let ici = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };
        (0..n).map(|k| ici.offset([k as f32 * 10.0, 0.0])).collect()
    }

    #[test]
    fn survoler_puis_se_poser_au_dernier() {
        let p = points(3);
        let (mut e, o) = depart(&Parcours { points: p.clone(), boucle: false }, (1, 2));
        assert_eq!(o, OrdreVol::Passer { but: p[0], boucle: false }, "tous partent du premier point");
        e.passer();
        assert_eq!(ordre(&e), OrdreVol::Passer { but: p[1], boucle: false });
        e.passer();
        assert_eq!(ordre(&e), OrdreVol::Poser { but: p[2] });
    }

    #[test]
    fn en_boucle_ils_se_repartissent() {
        let boucle = Parcours { points: points(4), boucle: true };
        let etapes = |n: usize| -> Vec<usize> { (0..n).map(|k| depart(&boucle, (k, n)).0.etape).collect() };
        assert_eq!(etapes(2), [0, 2]);
        assert_eq!(etapes(5), [0, 0, 1, 2, 3]);
        // Le dernier point ramène au premier : on ne s'y pose pas.
        let mut e = Etapes { parcours: boucle, etape: 3 };
        assert!(matches!(ordre(&e), OrdreVol::Passer { boucle: true, .. }));
        e.passer();
        assert_eq!(e.etape, 0);
    }
}
