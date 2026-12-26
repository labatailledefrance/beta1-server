//! Ce qu'un scénario pose (G-06) : ses groupes et ses formations, au sol ou à bord de ses navires ([`ABord`]) ; puis ce
//! dont aucun autre objet du scénario ne dépend ([`completer`]) : dépôts, stocks des lieux, constructions, SNLE, sites et
//! poches de survivants.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    FormationInitiale, GroupeInitial, IdFormation, IdRegiment, IdUnite, NavireInitial, PocheInitiale, Regiment,
    SiteInitial, TypeFormation, TypeLieu, TypeUnite, cap_scenario,
};
use beta1_common::geo::Pos;

use super::{
    ConstructionInitiale, DepotInitial, Erreurs, IdBombe, IdConstruction, IdRessource, Scenario, SnleInitial,
    StocksLieux, TypeBombe, TypeConstruction, TypeRessource, a_bord, id_regiment, id_ressource, objets, position,
};

/// De quoi placer les unités d'un scénario : ses navires et leurs noms, les régiments triés par identifiant, son fichier.
pub(super) struct ABord<'a> {
    pub regiments: &'a [Regiment],
    pub flotte: &'a [NavireInitial],
    pub noms: &'a [&'a str],
    pub chemin: &'a Path,
}

impl ABord<'_> {
    /// Régiment, navire et position de ce que le scénario pose (`champ`) : à bord, il est où est le navire.
    fn placer(
        &self,
        (regiment, bord): (Option<&String>, Option<&String>),
        au_sol: Pos,
        champ: &str,
        erreurs: &mut Erreurs,
    ) -> (Option<IdRegiment>, Option<u16>, Pos) {
        let regiment = regiment.and_then(|r| id_regiment(self.regiments, r, champ, self.chemin, erreurs));
        let navire = a_bord(bord.map(String::as_str), self.noms, champ, self.chemin, erreurs);
        (regiment, navire, navire.map_or(au_sol, |p| self.flotte[usize::from(p)].position))
    }

    /// Groupes ad hoc du scénario ; `unites` : tous les types, triés par identifiant.
    pub fn groupes(&self, s: &objets::Scenario, unites: &[TypeUnite], erreurs: &mut Erreurs) -> Vec<GroupeInitial> {
        let mut groupes = Vec::with_capacity(s.groupes.len());
        for (k, g) in s.groupes.iter().enumerate() {
            let champ = format!("groupes[{k}]");
            let noms = (g.regiment.as_ref(), g.a_bord.as_ref());
            let (regiment, navire, pos) = self.placer(noms, position(g.zone, g.x, g.y), &champ, erreurs);
            let mut membres = Vec::with_capacity(g.membres.len());
            for m in &g.membres {
                match unites.binary_search_by(|u| u.id.as_str().cmp(m)) {
                    Ok(i) => membres.push(IdUnite(i as u16)),
                    Err(_) => erreurs.ajouter(self.chemin, format!("{champ} : aucune unité « {m} »")),
                }
            }
            groupes.push(GroupeInitial {
                position: pos,
                cap: cap_scenario(g.cap),
                membres,
                rayon_degage: g.rayon_degage as f32,
                regiment,
                navire,
            });
        }
        groupes
    }

    /// Formations du scénario ; `modeles` : tous les modèles, triés par identifiant.
    pub fn formations(
        &self,
        s: &objets::Scenario,
        modeles: &[TypeFormation],
        erreurs: &mut Erreurs,
    ) -> Vec<FormationInitiale> {
        let mut posees = Vec::with_capacity(s.formations.len());
        for (k, f) in s.formations.iter().enumerate() {
            let champ = format!("formations[{k}]");
            let Ok(i) = modeles.binary_search_by(|x| x.id.as_str().cmp(&f.formation)) else {
                erreurs.ajouter(self.chemin, format!("{champ} : aucune formation « {} »", f.formation));
                continue;
            };
            let noms = (f.regiment.as_ref(), f.a_bord.as_ref());
            let (regiment, navire, pos) = self.placer(noms, position(f.zone, f.x, f.y), &champ, erreurs);
            posees.push(FormationInitiale {
                modele: IdFormation(i as u16),
                position: pos,
                cap: cap_scenario(f.cap),
                rayon_degage: f.rayon_degage as f32,
                regiment,
                navire,
            });
        }
        posees
    }
}

/// Les objets que ces listes nomment, triés par identifiant, et le fichier du scénario.
pub(super) struct Contexte<'a> {
    pub ressources: &'a [TypeRessource],
    pub constructions: &'a [TypeConstruction],
    pub bombes: &'a [TypeBombe],
    pub lieux: &'a [TypeLieu],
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

/// Stocks des lieux, par catégorie puis par type croissants ; une catégorie inconnue est déjà une erreur.
fn stocks_lieux(s: &objets::Scenario, c: &Contexte, erreurs: &mut Erreurs) -> Vec<StocksLieux> {
    let mut v = Vec::with_capacity(s.stocks_lieux.len());
    for (k, x) in s.stocks_lieux.iter().enumerate() {
        let Some(categorie) = beta1_common::lieux::CATEGORIES.iter().position(|c| *c == x.categorie) else {
            continue;
        };
        let stocks = stocks((c.ressources, c.chemin), &x.stocks, &format!("stocks_lieux[{k}].stocks"), erreurs);
        let en_est = |t: &TypeLieu| usize::from(t.categorie) == categorie;
        let genre = x.lieu.as_ref().and_then(|nom| c.lieux.iter().position(|t| t.id == *nom && en_est(t)));
        if let (Some(nom), None) = (&x.lieu, genre) {
            let m = format!("stocks_lieux[{k}].lieu « {nom} » : aucun type de lieu « {} » de ce nom", x.categorie);
            erreurs.ajouter(c.chemin, m);
        }
        let genre = genre.map(|g| g as u8);
        v.push(StocksLieux { categorie: categorie as u8, genre, rayon: x.rayon as f32, stocks });
    }
    v.sort_by_key(|x| (x.categorie, x.genre));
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
