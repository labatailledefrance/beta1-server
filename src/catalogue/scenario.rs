//! Ce qu'un scénario pose sans qu'un autre objet du scénario en dépende (G-06) : dépôts, stocks des lieux,
//! constructions, SNLE, sites et poches de survivants.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{PocheInitiale, SiteInitial, cap_scenario};

use super::{
    ConstructionInitiale, DepotInitial, Erreurs, IdBombe, IdConstruction, IdRessource, Scenario, SnleInitial,
    StocksLieux, TypeBombe, TypeConstruction, TypeRessource, id_ressource, objets, position,
};

/// Les objets que ces listes nomment, triés par identifiant, et le fichier du scénario.
pub(super) struct Contexte<'a> {
    pub ressources: &'a [TypeRessource],
    pub constructions: &'a [TypeConstruction],
    pub bombes: &'a [TypeBombe],
    pub chemin: &'a Path,
}

/// Remplit ces listes de `sc` d'après le fichier `s`.
pub(super) fn completer(sc: &mut Scenario, s: &objets::Scenario, c: &Contexte, erreurs: &mut Erreurs) {
    let r = (c.ressources, c.chemin);
    sc.depots = Vec::with_capacity(s.depots.len());
    for (k, d) in s.depots.iter().enumerate() {
        let stocks = stocks(r, &d.stocks, &format!("depots[{k}].stocks"), erreurs);
        sc.depots.push(DepotInitial { position: position(d.zone, d.x, d.y), rayon: d.rayon as f32, stocks });
    }
    sc.stocks_lieux = stocks_lieux(s, c, erreurs);
    sc.constructions = constructions(s, c, erreurs);
    sc.snle = snle(s, c, erreurs);
    let site = |x: &objets::SitePose| SiteInitial { nom: x.nom.clone(), position: position(x.zone, x.x, x.y) };
    sc.fob = s.fob.iter().map(site).collect();
    sc.poches = Vec::with_capacity(s.poches.len());
    for (k, p) in s.poches.iter().enumerate() {
        sc.poches.push(PocheInitiale {
            site: SiteInitial { nom: p.nom.clone(), position: position(p.zone, p.x, p.y) },
            batiment: p.batiment,
            survivants: p.survivants,
            stocks: quantites(r, &p.stocks, &format!("poches[{k}].stocks"), erreurs),
        });
    }
}

/// Le stock `liste` du champ `champ`, par ressource croissante (l'ordre de leurs identifiants) ;
/// `ressources` : toutes les ressources, et le fichier à citer.
fn stocks(
    (ressources, chemin): (&[TypeRessource], &Path),
    liste: &BTreeMap<String, f64>,
    champ: &str,
    erreurs: &mut Erreurs,
) -> Vec<(IdRessource, f32)> {
    let id = |r: &str, erreurs: &mut Erreurs| id_ressource(ressources, r, champ, chemin, erreurs);
    liste.iter().filter_map(|(r, &q)| id(r, erreurs).map(|x| (x, q as f32))).collect()
}

/// Comme [`stocks`], sans quantité nulle ni négative.
pub(super) fn quantites(
    (ressources, chemin): (&[TypeRessource], &Path),
    liste: &BTreeMap<String, f64>,
    champ: &str,
    erreurs: &mut Erreurs,
) -> Vec<(IdRessource, f32)> {
    for (r, q) in liste.iter().filter(|(_, q)| !(**q > 0.0 && q.is_finite())) {
        erreurs.ajouter(chemin, format!("{champ}.{r} = {q} : quantité nulle ou négative"));
    }
    stocks((ressources, chemin), liste, champ, erreurs)
}

/// Stocks des lieux, par catégorie croissante ; une catégorie inconnue est déjà une erreur.
fn stocks_lieux(s: &objets::Scenario, c: &Contexte, erreurs: &mut Erreurs) -> Vec<StocksLieux> {
    let mut v = Vec::with_capacity(s.stocks_lieux.len());
    for (k, x) in s.stocks_lieux.iter().enumerate() {
        let Some(categorie) = beta1_common::lieux::CATEGORIES.iter().position(|c| *c == x.categorie) else {
            continue;
        };
        let stocks = stocks((c.ressources, c.chemin), &x.stocks, &format!("stocks_lieux[{k}].stocks"), erreurs);
        v.push(StocksLieux { categorie: categorie as u8, rayon: x.rayon as f32, stocks });
    }
    v.sort_by_key(|x| x.categorie);
    v
}

/// Constructions déjà bâties d'un scénario (G-06).
fn constructions(s: &objets::Scenario, c: &Contexte, erreurs: &mut Erreurs) -> Vec<ConstructionInitiale> {
    let (constructions, chemin) = (c.constructions, c.chemin);
    let mut posees = Vec::with_capacity(s.constructions.len());
    for (k, c) in s.constructions.iter().enumerate() {
        match constructions.binary_search_by(|t| t.id.as_str().cmp(&c.genre)) {
            Ok(i) if c.niveau < constructions[i].niveaux => posees.push(ConstructionInitiale {
                genre: IdConstruction(i as u16),
                position: position(c.zone, c.x, c.y),
                cap: cap_scenario(c.cap),
                niveau: c.niveau,
            }),
            Ok(i) => erreurs.ajouter(
                chemin,
                format!(
                    "constructions[{k}] : niveau {} pour « {} », qui a {} niveau(x)",
                    c.niveau, c.genre, constructions[i].niveaux
                ),
            ),
            Err(_) => erreurs.ajouter(chemin, format!("constructions[{k}] : aucune construction « {} »", c.genre)),
        }
    }
    posees
}

/// SNLE en patrouille d'un scénario (G-05), chacun avec un missile balistique.
fn snle(s: &objets::Scenario, c: &Contexte, erreurs: &mut Erreurs) -> Vec<SnleInitial> {
    let (bombes, chemin) = (c.bombes, c.chemin);
    let mut posees = Vec::with_capacity(s.snle.len());
    for (k, x) in s.snle.iter().enumerate() {
        let missile = bombes
            .binary_search_by(|b| b.id.as_str().cmp(&x.missile))
            .ok()
            .filter(|&i| bombes[i].nucleaire.as_ref().is_some_and(|n| n.balistique.is_some()));
        match missile {
            Some(i) => posees.push(SnleInitial { nom: x.nom.clone(), missile: IdBombe(i as u16), nombre: x.nombre }),
            None => erreurs.ajouter(chemin, format!("snle[{k}] : « {} » n'est pas un missile balistique", x.missile)),
        }
    }
    if posees.len() > beta1_common::catalogue::MAX_SNLE {
        erreurs.ajouter(chemin, "plus de 8 SNLE");
    }
    posees
}
