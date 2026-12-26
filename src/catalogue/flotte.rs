//! Flotte d'un scénario (G-06) : ses navires, ce qu'ils portent, et ce qu'ils peuvent porter.

use std::path::Path;

use beta1_common::catalogue::cap_scenario;

use super::scenario::quantites;
use super::{
    Echelon, Erreurs, FormationInitiale, GroupeInitial, IdNavire, IdUnite, NavireInitial, TypeFormation, TypeNavire,
    TypeRessource, TypeUnite, objets, position,
};

/// Navires du scénario `s`, dans l'ordre, et le nom de chacun (vide s'il n'en a pas) ; un navire de type
/// inconnu est une erreur, et n'y est pas.
pub(super) fn compiler<'a>(
    s: &'a objets::Scenario,
    navires: &[TypeNavire],
    ressources: &[TypeRessource],
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> (Vec<NavireInitial>, Vec<&'a str>) {
    let mut flotte: Vec<NavireInitial> = Vec::with_capacity(s.navires.len());
    let mut noms: Vec<&str> = Vec::with_capacity(s.navires.len());
    let mut groupes: Vec<&str> = Vec::new();
    for (k, n) in s.navires.iter().enumerate() {
        let Ok(i) = navires.binary_search_by(|t| t.id.as_str().cmp(&n.genre)) else {
            erreurs.ajouter(chemin, format!("navires[{k}] : aucun navire « {} »", n.genre));
            continue;
        };
        let porteur = n.a_bord.as_deref().and_then(|nom| {
            let Some(p) = noms.iter().position(|x| *x == nom) else {
                erreurs.ajouter(chemin, format!("navires[{k}] : aucun navire « {nom} » avant lui"));
                return None;
            };
            let radier = navires[flotte[p].genre.0 as usize].embarcations > 0;
            if !(navires[i].embarcation && radier) {
                let m = format!("« {} » n'est pas une embarcation, ou « {nom} » n'a pas de radier", n.genre);
                erreurs.ajouter(chemin, format!("navires[{k}] : {m}"));
                return None;
            }
            Some(p)
        });
        let nom = n.nom.as_deref().unwrap_or("");
        if !nom.is_empty() && noms.contains(&nom) {
            erreurs.ajouter(chemin, format!("navires[{k}] : nom « {nom} » en double"));
        }
        noms.push(nom);
        let stocks = quantites((ressources, chemin), &n.stocks, &format!("navires[{k}].stocks"), erreurs);
        let masse: f32 = stocks.iter().map(|&(r, q)| ressources[usize::from(r.0)].masse * q).sum();
        if masse > navires[i].charge {
            let (porte, place) = (masse / 1000.0, navires[i].charge / 1000.0);
            let m = format!("navires[{k}].stocks : {porte:.0} t pour {place:.0} t de cales (« {} »)", n.genre);
            erreurs.ajouter(chemin, m);
        }
        for &(r, _) in &stocks {
            let r = &ressources[usize::from(r.0)];
            if !navires[i].cargaison.prend(r.unite) {
                let m = format!("navires[{k}].stocks : « {} » ne prend pas de « {} »", n.genre, r.id);
                erreurs.ajouter(chemin, m);
            }
        }
        let aviation = quantites((ressources, chemin), &n.aviation, &format!("navires[{k}].aviation"), erreurs);
        if !aviation.is_empty() && navires[i].pont.is_none() {
            erreurs.ajouter(chemin, format!("navires[{k}].aviation : « {} » n'a pas de pont d'envol", n.genre));
        }
        if n.colons > navires[i].colons {
            let m = format!("« {} » en prend {} au plus", n.genre, navires[i].colons);
            erreurs.ajouter(chemin, format!("navires[{k}].colons = {} : {m}", n.colons));
        }
        flotte.push(NavireInitial {
            genre: IdNavire(i as u16),
            // À bord : la position du porteur.
            position: porteur.map_or_else(|| position(n.zone, n.x, n.y), |p| flotte[p].position),
            cap: cap_scenario(n.cap),
            porteur: porteur.map(|p| p as u16),
            nom: n.nom_affiche.clone().unwrap_or_default(),
            stocks,
            aviation,
            colons: n.colons,
            groupe: n.groupe.as_deref().map(|g| rang(&mut groupes, g)),
        });
    }
    (flotte, noms)
}

/// Rang de `nom` parmi les groupes déjà vus, où il entre s'il est neuf (D-01).
pub(super) fn rang<'a>(vus: &mut Vec<&'a str>, nom: &'a str) -> u16 {
    let k = vus.iter().position(|x| *x == nom).unwrap_or_else(|| {
        vus.push(nom);
        vus.len() - 1
    });
    k as u16
}

/// Navires du scénario qui portent plus que leur capacité au catalogue (soldats et
/// colons, véhicules, engins) : une erreur par navire et par dépassement.
pub(super) fn surcharges(
    flotte: &[NavireInitial],
    noms: &[&str],
    groupes: &[GroupeInitial],
    posees: &[FormationInitiale],
    navires: &[TypeNavire],
    unites: &[TypeUnite],
    formations: &[TypeFormation],
) -> Vec<String> {
    // (à pied, véhicules) d'une liste de membres, puis de chaque modèle avec ses subordonnées,
    // du plus petit échelon au plus grand.
    let compter = |membres: &[IdUnite]| {
        let v = membres.iter().filter(|m| unites.get(m.0 as usize).is_some_and(|u| u.vehicule.is_some())).count();
        (membres.len() - v, v)
    };
    let mut effectifs: Vec<(usize, usize)> = formations.iter().map(|f| compter(&f.membres)).collect();
    for e in Echelon::TOUS {
        for (k, f) in formations.iter().enumerate().filter(|(_, f)| f.echelon == e) {
            for x in &f.elements {
                let (a, v) = effectifs[x.modele.0 as usize];
                effectifs[k].0 += a * usize::from(x.nombre);
                effectifs[k].1 += v * usize::from(x.nombre);
            }
        }
    }
    let mut charges = vec![(0usize, 0usize, 0usize); flotte.len()];
    let a_bord = groupes
        .iter()
        .map(|g| (g.navire, compter(&g.membres)))
        .chain(posees.iter().map(|f| (f.navire, effectifs[f.modele.0 as usize])));
    for (navire, (a, v)) in a_bord {
        if let Some(c) = navire.and_then(|n| charges.get_mut(usize::from(n))) {
            c.0 += a;
            c.1 += v;
        }
    }
    for (k, n) in flotte.iter().enumerate() {
        charges[k].0 += usize::from(n.colons);
        if let Some(c) = n.porteur.and_then(|p| charges.get_mut(usize::from(p))) {
            c.2 += 1;
        }
    }
    let mut erreurs = Vec::new();
    for (k, (n, (a, v, e))) in flotte.iter().zip(charges).enumerate() {
        let Some(t) = navires.get(n.genre.0 as usize) else { continue };
        let nom = noms.get(k).copied().unwrap_or_default();
        for (quoi, porte, place) in
            [("à pied", a, t.passagers), ("véhicules", v, t.vehicules), ("engins", e, t.embarcations)]
        {
            if porte > usize::from(place) {
                erreurs.push(format!("navires[{k}] « {nom} » ({}) : {porte} {quoi} à bord, {place} places", t.id));
            }
        }
    }
    erreurs
}
