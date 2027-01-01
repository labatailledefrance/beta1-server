//! Ce que l'affichage reprend des objets du catalogue (E-02) : leurs bruits, leurs signes sur la carte, les saisons des
//! arbres, les monuments, les tutoriels. Hors du hash d'état : changer un son ne remet pas le monde à zéro.

use std::collections::BTreeMap;

use beta1_common::affichage::GenreModele;
use beta1_common::affichage::bruits::{Bruit, Occasion};
use beta1_common::affichage::monuments::Monument;
use beta1_common::affichage::saisons::Saison;
use beta1_common::affichage::signes::{Signe, SigneDeType};
use beta1_common::affichage::tutoriels::Tutoriel;

use super::objets::Objet;
use super::{Erreurs, Objets};

/// Les sons que cite un objet, et quand on les entend.
pub(super) fn sons(objet: &Objet) -> Vec<(Occasion, &String)> {
    let cites = match objet {
        Objet::Arme(a) => [(Occasion::Tir, &a.sons.tir), (Occasion::TirLointain, &a.sons.loin)],
        Objet::Bombe(b) => [(Occasion::Depart, &b.sons.depart), (Occasion::Arrivee, &b.sons.arrivee)],
        Objet::Aeronef(a) => [(Occasion::Vol, &a.sons.vol), (Occasion::Montee, &a.sons.montee)],
        Objet::Itineraire(i) => [(Occasion::Route, &i.son), (Occasion::Route, &None)],
        _ => return Vec::new(),
    };
    cites.into_iter().filter_map(|(o, s)| Some((o, s.as_ref()?))).collect()
}

/// Bruits des objets, triés par (occasion, identifiant).
pub(super) fn bruits(objets: &Objets) -> Vec<Bruit> {
    let mut v: Vec<Bruit> = objets
        .iter()
        .flat_map(|((_, id), lu)| {
            sons(&lu.objet).into_iter().map(|(occasion, s)| Bruit { occasion, id: id.clone(), son: s.clone() })
        })
        .collect();
    v.sort_by(|a, b| (a.occasion, &a.id).cmp(&(b.occasion, &b.id)));
    v
}

/// Signes particuliers de la carte, triés par (genre, identifiant).
pub(super) fn signes(objets: &Objets) -> Vec<SigneDeType> {
    let mut v = Vec::new();
    for ((_, id), lu) in objets {
        let (genre, signe) = match &lu.objet {
            Objet::Unite(u) => (GenreModele::Unite, u.signe.map(|s| s.compiler())),
            Objet::Aeronef(a) => (GenreModele::Aeronef, a.drone.then_some(Signe::Drone)),
            _ => continue,
        };
        v.extend(signe.map(|signe| SigneDeType { genre, id: id.clone(), signe }));
    }
    v.sort_by(|a, b| (a.genre, &a.id).cmp(&(b.genre, &b.id)));
    v
}

/// Saisons des arbres à feuilles caduques, triées par arbre ; un arbre n'est que dans une essence.
pub(super) fn saisons(objets: &Objets, erreurs: &mut Erreurs) -> Vec<Saison> {
    let mut v: Vec<Saison> = Vec::new();
    for lu in objets.values() {
        let Objet::Essence(e) = &lu.objet else { continue };
        for s in e.saisons.iter().filter_map(|s| s.compiler()) {
            if v.iter().any(|x| x.arbre == s.arbre) {
                erreurs.ajouter(&lu.chemin, format!("saisons : « {} » en a déjà", s.arbre));
            } else {
                v.push(s);
            }
        }
    }
    v.sort_by(|a, b| a.arbre.cmp(&b.arbre));
    v
}

/// Monuments (B-02), dans l'ordre des identifiants ; un bâtiment n'est que dans un monument.
pub(super) fn monuments(objets: &Objets, erreurs: &mut Erreurs) -> Vec<Monument> {
    let mut deja: BTreeMap<u64, &String> = BTreeMap::new();
    let mut v = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Monument(m) = &lu.objet else { continue };
        for &b in &m.batiments {
            if let Some(autre) = deja.insert(b, id).filter(|autre| *autre != id) {
                erreurs.ajouter(&lu.chemin, format!("bâtiment {b} déjà dans « {autre} »"));
            }
        }
        v.push(m.compiler(id));
    }
    v
}

/// Tutoriels, dans l'ordre des identifiants : chacun a sa place dans le menu.
pub(super) fn tutoriels(objets: &Objets, erreurs: &mut Erreurs) -> Vec<Tutoriel> {
    let mut places: BTreeMap<u16, &String> = BTreeMap::new();
    let mut v = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Tutoriel(t) = &lu.objet else { continue };
        if let Some(autre) = places.insert(t.ordre, id) {
            erreurs.ajouter(&lu.chemin, format!("ordre {} déjà pris par « {autre} »", t.ordre));
        }
        v.push(t.compiler(id));
    }
    v
}
