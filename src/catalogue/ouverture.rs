//! Ce que font au départ les groupes, les formations, les groupes navals et les patrouilles d'un scénario (G-06), et de
//! quel régiment sont ces derniers.

use beta1_common::catalogue::{ConsigneInitiale, Destinataire, IdRegiment, OrdreInitial};
use beta1_common::protocol::{Consigne, Forme, MAX_POINTS_PARCOURS, Parcours, Patrouille, RAYON_PATROUILLE};

use super::objets::{self, ConstituePose, OrdreDepart, PointOrdre, ZoneProjection};
use super::scenario::Contexte;
use super::{Erreurs, id_regiment, id_ressource, position};

/// Les ordres du scénario `s`, dans l'ordre : aux groupes, aux formations et à leurs groupes, aux groupes navals et aux
/// patrouilles ; et le régiment de chacun de ces derniers, par rang.
pub(super) fn compiler(
    s: &objets::Scenario,
    ici: Contexte,
    erreurs: &mut Erreurs,
) -> (Vec<OrdreInitial>, Vec<Option<IdRegiment>>) {
    let mut ordres = Vec::new();
    let mut donner = |qui, o: Option<&OrdreDepart>, zone, champ: String, erreurs: &mut Erreurs| {
        let consigne = o.and_then(|o| consigne(o, zone, &champ, ici, erreurs));
        ordres.extend(consigne.map(|consigne| OrdreInitial { qui, consigne }));
    };
    for (k, g) in s.groupes.iter().enumerate() {
        donner(Destinataire::Groupe(k as u16), g.ordre.as_ref(), g.zone, format!("groupes[{k}].ordre"), erreurs);
    }
    for (k, f) in s.formations.iter().enumerate() {
        let champ = format!("formations[{k}]");
        donner(Destinataire::Formation(k as u16), f.ordre.as_ref(), f.zone, format!("{champ}.ordre"), erreurs);
        for (i, p) in f.places.iter().enumerate() {
            let qui = Destinataire::Place(k as u16, i as u16);
            donner(qui, p.ordre.as_ref(), f.zone, format!("{champ}.places[{i}].ordre"), erreurs);
        }
    }
    let constitues = constitues(s);
    let mut regiments = vec![None; constitues.len()];
    for (k, x) in s.constitues.iter().enumerate() {
        let champ = format!("constitues[{k}]");
        let Some(rang) = constitues.iter().position(|(nom, _)| *nom == x.nom) else {
            erreurs.ajouter(ici.1, format!("{champ} : aucun navire, aucun aéronef n'est de « {} »", x.nom));
            continue;
        };
        if s.constitues[..k].iter().any(|y: &ConstituePose| y.nom == x.nom) {
            erreurs.ajouter(ici.1, format!("{champ} : « {} » y est déjà", x.nom));
        }
        regiments[rang] = x
            .regiment
            .as_ref()
            .and_then(|r| id_regiment(ici.0.regiments, r, &format!("{champ}.regiment"), ici.1, erreurs));
        let zone = constitues[rang].1;
        donner(Destinataire::Constitue(rang as u16), x.ordre.as_ref(), zone, format!("{champ}.ordre"), erreurs);
    }
    (ordres, regiments)
}

/// Nom de chaque groupe naval puis de chaque patrouille, par rang, et zone de son premier membre.
fn constitues(s: &objets::Scenario) -> Vec<(&str, ZoneProjection)> {
    let mut navals = Vec::new();
    for n in &s.navires {
        ajouter(&mut navals, n.groupe.as_deref(), n.zone);
    }
    let mut patrouilles = Vec::new();
    for a in &s.aeronefs {
        ajouter(&mut patrouilles, a.patrouille.as_deref(), a.zone);
    }
    navals.append(&mut patrouilles);
    navals
}

fn ajouter<'a>(vus: &mut Vec<(&'a str, ZoneProjection)>, nom: Option<&'a str>, zone: ZoneProjection) {
    if let Some(nom) = nom.filter(|nom| vus.iter().all(|(x, _)| x != nom)) {
        vus.push((nom, zone));
    }
}

/// Ce que demande l'ordre `o`, donné dans la zone `zone` ; `None`, et une erreur, s'il ne tient pas.
fn consigne(
    o: &OrdreDepart,
    zone: ZoneProjection,
    champ: &str,
    (c, chemin): Contexte,
    erreurs: &mut Erreurs,
) -> Option<ConsigneInitiale> {
    let point = |p: &PointOrdre| position(zone, p.x, p.y);
    let telle = |c| Some(ConsigneInitiale::Telle(c));
    match o {
        OrdreDepart::Rejoindre(p) => telle(Consigne::Rejoindre { but: point(p) }),
        OrdreDepart::Batir(p) => telle(Consigne::Batir { zone: point(p) }),
        OrdreDepart::Approvisionner(p) => telle(Consigne::Approvisionner { zone: point(p) }),
        OrdreDepart::Parcourir(p) => {
            if !(2..=MAX_POINTS_PARCOURS).contains(&p.points.len()) {
                erreurs.ajouter(chemin, format!("{champ} : {} points, de 2 à {MAX_POINTS_PARCOURS}", p.points.len()));
                return None;
            }
            telle(Consigne::Parcourir(Parcours { points: p.points.iter().map(point).collect(), boucle: p.boucle }))
        }
        OrdreDepart::Patrouiller(p) => {
            if !RAYON_PATROUILLE.contains(&p.rayon) {
                erreurs.ajouter(chemin, format!("{champ} : rayon de {} m, de 200 à 20 000", p.rayon));
                return None;
            }
            let centre = position(zone, p.x, p.y);
            telle(Consigne::Patrouiller(Patrouille { centre, rayon: p.rayon, axe: 0, forme: Forme::Cercle }))
        }
        OrdreDepart::Poster(p) => Some(ConsigneInitiale::Poster(point(p))),
        OrdreDepart::TraiterCorps(p) => Some(ConsigneInitiale::TraiterCorps(point(p))),
        OrdreDepart::Navette(n) => Some(ConsigneInitiale::Navette {
            de: point(&n.de),
            ressource: id_ressource(c.ressources, &n.ressource, champ, chemin, erreurs)?,
            vers: point(&n.vers),
        }),
    }
}
