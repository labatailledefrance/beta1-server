//! Bâtiments retouchés des fichiers au catalogue (B-02, G-06) : ceux d'un objet `surcharge_batiments`, ceux d'un
//! scénario.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    BatimentAjoute, BatimentDesigne, Batiments, MAX_ETENDUE, SurchargeBatiments, contour, contour_valide,
};
use beta1_common::geodesie::Geo;
use beta1_common::tile::codes::{BUILDING_NATURES, USAGES, code};

use super::objets::{self, Objet, ZoneProjection};
use super::{Erreurs, Lu, position};

/// Surcharges des bâtiments des mods, par identifiant croissant.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    erreurs: &mut Erreurs,
) -> Vec<SurchargeBatiments> {
    let mut v = Vec::new();
    for ((_, id), lu) in objets {
        if let Objet::SurchargeBatiments(b) = &lu.objet {
            v.push(SurchargeBatiments { id: id.clone(), batiments: batiments(b, "", &lu.chemin, erreurs) });
        }
    }
    v
}

/// Ce que `b` change aux bâtiments ; `ou` : ce qui précède le nom du champ dans un message.
pub(super) fn batiments(b: &objets::Batiments, ou: &str, chemin: &Path, erreurs: &mut Erreurs) -> Batiments {
    let designe = |zone: ZoneProjection, x: f64, y: f64, batiment: u64| BatimentDesigne {
        tile: position(zone, x, y).tile,
        batiment,
    };
    let mut supprimes: Vec<_> = b.supprimes.iter().map(|x| designe(x.zone, x.x, x.y, x.batiment)).collect();
    supprimes.sort_unstable();
    let mut endommages: Vec<_> =
        b.endommages.iter().map(|x| (designe(x.zone, x.x, x.y, x.batiment), perte(x.degats).max(1))).collect();
    endommages.sort_unstable();
    for p in supprimes.windows(2).filter(|p| p[0] == p[1]) {
        erreurs.ajouter(chemin, format!("{ou}supprimes : bâtiment {} deux fois", p[0].batiment));
    }
    for p in endommages.windows(2).filter(|p| p[0].0 == p[1].0) {
        erreurs.ajouter(chemin, format!("{ou}endommages : bâtiment {} deux fois", p[0].0.batiment));
    }
    for (x, _) in endommages.iter().filter(|x| supprimes.binary_search(&x.0).is_ok()) {
        erreurs.ajouter(chemin, format!("{ou}endommages : bâtiment {} aussi supprimé", x.batiment));
    }
    let mut ajoutes = Vec::with_capacity(b.ajoutes.len());
    for (k, x) in b.ajoutes.iter().enumerate() {
        match ajoute(x) {
            Ok(a) => ajoutes.push(a),
            Err(e) => erreurs.ajouter(chemin, format!("{ou}ajoutes[{k}] : {e}")),
        }
    }
    Batiments { supprimes, ajoutes, endommages }
}

/// Barre de vie perdue (sur 255) d'une part de dégâts.
fn perte(degats: f64) -> u8 {
    (degats * 255.0).round() as u8
}

fn ajoute(x: &objets::BatimentAjoute) -> Result<BatimentAjoute, String> {
    let centre = Geo { lat: x.latitude, lon: x.longitude };
    let (tile, contour) = contour(centre, x.cap, &x.sommets()).ok_or("position hors des territoires")?;
    if !contour_valide(&contour) {
        return Err(format!("contour croisé, trop court, ou de plus de {MAX_ETENDUE} m"));
    }
    let dm = |m: f64| (m * 10.0).round() as u16;
    Ok(BatimentAjoute {
        tile,
        contour,
        porte: x.porte,
        nature: code(BUILDING_NATURES, &x.nature),
        usage: code(USAGES, &x.usage),
        leger: x.leger,
        hauteur_dm: dm(x.hauteur),
        toit_dm: dm(x.toit),
        etages: x.etages,
        logements: x.logements,
        perte: perte(x.degats),
    })
}
