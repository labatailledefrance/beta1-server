//! Un stock tel que le client le voit : ses lots, leur part emballée, ses conteneurs. Les mêmes pour un dépôt, un
//! véhicule, les cales d'un navire et les wagons d'un train.

use beta1_common::catalogue::IdRessource;
use beta1_common::protocol::{ConteneurVue, EmballeVue, MAX_CONTENEURS_VUS, MAX_LOTS_CONTENEUR};

use super::{Conteneur, Emballe};

/// Lots, `max` au plus, jamais négatifs.
pub fn lots_vus(lots: &[(IdRessource, f32)], max: usize) -> Vec<(u16, f32)> {
    lots.iter().take(max).map(|&(r, q)| (r.0, if q > 0.0 { q } else { 0.0 })).collect()
}

/// Leur part emballée, `max` ressources au plus.
pub fn emballes_vus(emballes: &[Emballe], max: usize) -> Vec<EmballeVue> {
    let vue = |e: &Emballe| EmballeVue { ressource: e.ressource.0, caisses: e.caisses, palettes: e.palettes };
    emballes.iter().take(max).map(vue).collect()
}

/// Conteneurs pleins, ceux qui contiennent la même chose ensemble, [`MAX_CONTENEURS_VUS`] sortes au plus.
pub fn conteneurs_vus(conteneurs: &[Conteneur]) -> Vec<ConteneurVue> {
    let mut sortes: Vec<(&Conteneur, u32)> = Vec::new();
    for k in conteneurs {
        if let Some(i) = sortes.iter().position(|x| x.0 == k) {
            sortes[i].1 += 1;
        } else if sortes.len() < MAX_CONTENEURS_VUS {
            sortes.push((k, 1));
        }
    }
    let vue =
        |(k, nombre): (&Conteneur, u32)| ConteneurVue { nombre, contenu: lots_vus(&k.contenu, MAX_LOTS_CONTENEUR) };
    sortes.into_iter().map(vue).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_conteneurs_pareils_se_comptent() {
        let k = |r, q| Conteneur { contenu: vec![(IdRessource(r), q)] };
        let vus = conteneurs_vus(&[k(1, 5.0), k(2, 5.0), k(1, 5.0), k(1, 4.0)]);
        let vus: Vec<_> = vus.into_iter().map(|x| (x.nombre, x.contenu)).collect();
        assert_eq!(vus, [(2, vec![(1, 5.0)]), (1, vec![(2, 5.0)]), (1, vec![(1, 4.0)])]);
        let varies: Vec<Conteneur> = (0..200u16).map(|r| k(r % 100, 1.0)).collect();
        let vus = conteneurs_vus(&varies);
        assert_eq!((vus.len(), vus[0].nombre), (MAX_CONTENEURS_VUS, 2));
    }
}
