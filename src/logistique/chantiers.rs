//! Approvisionnement des chantiers (ordre permanent `Approvisionner`, D-03) : ce qui manque aux
//! chantiers d'une zone et qu'aucun dépôt à leur portée n'a ([`besoins_zone`]), le dépôt où le
//! charger ([`depot_pour`]), l'endroit où le livrer ([`livraison`]), et la manutention du
//! véhicule. La marche d'une étape à l'autre est au plugin des unités.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{Fret, IdRessource};
use beta1_common::geo::Pos;

use super::{Cargaison, Contexte, Depot, EtapeFinie, VIDE, emballage, retirer};
use crate::catalogue::Catalogue;
use crate::constructions::{Construction, RAYON_ZONE};
use crate::unites::EtapeAppro;

/// Au-delà de cette distance de sa zone (m), un dépôt ne sert aucun de ses chantiers : plus que
/// la portée des matériaux de toute construction et que le rayon de tout dépôt.
const PORTEE_ZONE: f32 = 5000.0;

/// Ce qui manque à un chantier et qu'aucun dépôt à sa portée n'a.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Besoin {
    /// Position du chantier.
    pub pos: Pos,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité, plus de zéro.
    pub quantite: f32,
}

/// Besoins des chantiers de la zone (centre, rayon) : ceux dont le centre y est. Le service des
/// dépôts libres est simulé, chantier par chantier par numéro, sur une copie de leurs stocks.
pub fn besoins_zone<'a>(
    catalogue: &Catalogue,
    chantiers: impl Iterator<Item = &'a Construction>,
    depots: impl Iterator<Item = &'a Depot>,
    (centre, rayon): (Pos, f32),
) -> Vec<Besoin> {
    let mut liste: Vec<_> = chantiers.filter(|c| !c.manque.is_empty() && c.pos.distance(centre) <= rayon).collect();
    let mut besoins = Vec::new();
    if liste.is_empty() {
        return besoins;
    }
    liste.sort_unstable_by_key(|c| c.numero);
    // (numéro, position, rayon, copie des stocks) des dépôts libres proches de la zone.
    type Stock = (u32, Pos, f32, Vec<(IdRessource, f32)>);
    let mut stocks: Vec<Stock> = depots
        .filter(|d| d.libre && d.navire.is_none() && d.pos.distance(centre) <= rayon + PORTEE_ZONE)
        .map(|d| (d.numero, d.pos, d.rayon, d.disponibles()))
        .collect();
    stocks.sort_unstable_by_key(|d| d.0);
    for c in liste {
        let portee = catalogue.construction(c.genre).map_or(0.0, |t| t.portee_materiaux);
        for &(ressource, q) in &c.manque {
            let mut reste = q;
            for (_, p, rayon, s) in stocks.iter_mut() {
                if reste <= VIDE {
                    break;
                }
                if p.distance(c.pos) <= rayon.max(portee) {
                    reste -= retirer(s, ressource, reste);
                }
            }
            if reste > VIDE {
                besoins.push(Besoin { pos: c.pos, ressource, quantite: reste });
            }
        }
    }
    besoins
}

/// Total des besoins, par ressource.
pub fn totaux(besoins: &[Besoin]) -> BTreeMap<IdRessource, f32> {
    let mut v = BTreeMap::new();
    for b in besoins {
        *v.entry(b.ressource).or_insert(0.0) += b.quantite;
    }
    v
}

/// Dépôt où charger pour des `besoins` : le plus proche du centre de la zone, libre, qui a de
/// l'une de ces ressources (pas un incinérateur) ; à distance égale, le plus petit numéro.
pub fn depot_pour<'a>(besoins: &[Besoin], depots: impl Iterator<Item = &'a Depot>, centre: Pos) -> Option<u32> {
    let voulues: BTreeSet<IdRessource> = besoins.iter().map(|b| b.ressource).collect();
    depots
        .filter(|d| {
            d.libre && d.traites.is_none() && d.navire.is_none() && voulues.iter().any(|&r| d.disponible(r) > VIDE)
        })
        .map(|d| (d.pos.distance(centre), d.numero))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|x| x.1)
}

/// Où livrer, depuis `pos`, ce que le véhicule `porte` ; `None` : rien à bord n'est utile. Un
/// ordre donné en un point se livre au centre de sa zone. Dans la zone d'une pose, plus grande,
/// un seul dépôt au sol ne sert pas tous les chantiers : au plus proche de ceux qui en manquent.
pub fn livraison(
    besoins: &[Besoin],
    (centre, rayon): (Pos, f32),
    pos: Pos,
    porte: impl Fn(IdRessource) -> bool,
) -> Option<Pos> {
    let proche = besoins
        .iter()
        .filter(|b| porte(b.ressource))
        .min_by(|a, b| a.pos.distance(pos).total_cmp(&b.pos.distance(pos)))?;
    Some(if rayon > RAYON_ZONE { proche.pos } else { centre })
}

/// Un ordre `Approvisionner` en cours, pour sa manutention.
pub(super) struct Appro {
    /// Zone (centre, rayon).
    pub(super) zone: (Pos, f32),
    /// Dépôt où il charge.
    pub(super) depot: Option<u32>,
    /// Où en est l'ordre.
    pub(super) etape: EtapeAppro,
    /// Tick du début de l'étape.
    pub(super) depuis: u64,
}

/// Un tick de manutention d'un ordre `Approvisionner` du véhicule `qui` (numéro, position), au
/// débit de son fret `f` : au dépôt, il charge ce qui manque aux chantiers de la zone, moins ce
/// qu'il porte ; dans la zone, il décharge ce qui leur manque encore dans le dépôt où il est, ou
/// dans un dépôt au sol qui naît sous lui. Une ressource à la fois ; [`EtapeFinie`] quand il n'y
/// a plus rien à charger ou à décharger.
pub(super) fn approvisionner(
    ctx: &mut Contexte,
    (numero, pos): (u32, Pos),
    f: &Fret,
    c: &mut Cargaison,
    ordre: Appro,
    chantiers: &Query<&Construction>,
) {
    let catalogue = ctx.catalogue;
    let fin = EtapeFinie { unite: numero, depuis: ordre.depuis };
    let debit = |r: IdRessource| emballage::debits(catalogue, f, r).vrac;
    match ordre.etape {
        EtapeAppro::Chargement => {
            let besoins =
                totaux(&besoins_zone(catalogue, chantiers.iter(), ctx.stocks.iter().map(|d| &**d), ordre.zone));
            let Some(d) = ordre.depot.and_then(|n| {
                ctx.stocks.iter_mut().find(|d| d.numero == n && d.libre && pos.distance(d.pos) <= d.rayon)
            }) else {
                ctx.finies.push(fin);
                return;
            };
            let suivante = besoins.iter().find_map(|(&r, &q)| {
                let manque = (q - c.disponible(r)).min(c.place(catalogue, f, r)).min(d.disponible(r));
                (manque > VIDE).then_some((r, manque))
            });
            let Some((r, manque)) = suivante else {
                info!("véhicule {numero} : chargé au dépôt {} pour les chantiers : {:?}", d.numero, c.tout());
                ctx.finies.push(fin);
                return;
            };
            let pris = d.puiser(r, debit(r).min(manque));
            c.ajouter(catalogue, f, r, pris);
            c.transfert.1 += pris;
        }
        EtapeAppro::Dechargement => {
            // Ce qui manque encore aux chantiers de la zone, quel que soit le dépôt qui l'a.
            let (centre, rayon) = ordre.zone;
            let voulues: BTreeSet<IdRessource> = chantiers
                .iter()
                .filter(|x| x.pos.distance(centre) <= rayon)
                .flat_map(|x| x.manque.iter().map(|m| m.0))
                .collect();
            let utile = |r: &IdRessource| voulues.contains(r) && c.disponible(*r) > VIDE;
            let Some(r) = c.tout().into_iter().map(|x| x.0).find(utile) else {
                info!("véhicule {numero} : {:.1} déchargés pour les chantiers", c.transfert.1);
                ctx.finies.push(fin);
                return;
            };
            let donne = c.puiser(r, debit(r));
            c.transfert.1 += donne;
            match ctx.stocks.iter_mut().find(|d| d.libre && d.traites.is_none() && d.pos.distance(pos) <= d.rayon) {
                Some(d) => d.ajouter(r, donne),
                None => match ctx.nouveaux.iter_mut().find(|d| d.pos.distance(pos) <= d.rayon) {
                    Some(d) => d.ajouter(r, donne),
                    None => {
                        let n = ctx.prochain.0;
                        ctx.prochain.0 += 1;
                        info!("dépôt au sol {n} posé par le véhicule {numero} pour les chantiers");
                        ctx.nouveaux.push(Depot::au_sol(n, pos, vec![(r, donne)]));
                    }
                },
            }
        }
        EtapeAppro::Bilan | EtapeAppro::VersDepot | EtapeAppro::VersZone => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    #[test]
    fn livrer_au_centre_ou_au_chantier_le_plus_proche() {
        let en = |x: f32| Pos { tile: TileId { ix: 146, iy: 6837 }, local: [x, 0.0] };
        let (gabion, gazole) = (IdRessource(1), IdRessource(2));
        let besoin = |x, ressource| Besoin { pos: en(x), ressource, quantite: 1.0 };
        let besoins = [besoin(-100.0, gabion), besoin(100.0, gabion), besoin(90.0, gazole)];
        let grande = (en(0.0), RAYON_ZONE + 50.0);
        let porte = |r| r == gabion;
        // Ordre donné en un point : au centre de la zone, où que soient ses chantiers.
        assert_eq!(livraison(&besoins, (en(0.0), RAYON_ZONE), en(80.0), porte), Some(en(0.0)));
        // Zone d'une pose : au plus proche de ceux qui manquent de ce qu'il porte.
        assert_eq!(livraison(&besoins, grande, en(80.0), porte), Some(en(100.0)));
        assert_eq!(livraison(&besoins, grande, en(-80.0), porte), Some(en(-100.0)));
        // Rien d'utile à bord.
        assert_eq!(livraison(&besoins, grande, en(80.0), |_| false), None);
        assert_eq!(livraison(&[], grande, en(80.0), porte), None);
        assert_eq!(totaux(&besoins), BTreeMap::from([(gabion, 2.0), (gazole, 1.0)]));
    }
}
