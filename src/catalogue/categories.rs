//! Catégories de lieux (C-02) : le code de chacune ([`Categories`]), que désignent les types de lieux et les scénarios, et
//! ce qu'on en montre ([`compiler`]).

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::affichage::lieux::CategorieLieux;
use beta1_common::lieux::{CATEGORIES, MAX_CATEGORIES};

use super::objets::Objet;
use super::{Erreurs, Lu};

/// Catégories que les mods ajoutent à celles de la chaîne, par identifiant croissant : leurs codes suivent les siens.
pub(super) struct Categories(pub(super) Vec<String>);

impl Categories {
    /// Code de la catégorie `id`, que nomme le champ `champ` ; signalée si elle n'existe pas.
    pub(super) fn code(&self, id: &str, champ: &str, chemin: &Path, erreurs: &mut Erreurs) -> Option<u8> {
        let mut toutes = CATEGORIES.into_iter().chain(self.0.iter().map(String::as_str));
        let code = toutes.position(|c| c == id).map(|k| k as u8);
        if code.is_none() {
            let ajoutees = if self.0.is_empty() { String::new() } else { format!(" ou {:?}", self.0) };
            erreurs.ajouter(chemin, format!("{champ} « {id} » inconnue, une parmi {CATEGORIES:?}{ajoutees}"));
        }
        code
    }
}

/// Les catégories ajoutées, et l'apparence de toutes, par identifiant croissant.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    erreurs: &mut Erreurs,
) -> (Categories, Vec<CategorieLieux>) {
    let (mut nouvelles, mut vues): (Vec<String>, Vec<CategorieLieux>) = (Vec::new(), Vec::new());
    // Celles de la chaîne d'abord : un symbole déjà pris se signale dans le fichier du mod qui le reprend.
    let mut categories = Vec::new();
    for ((_, id), lu) in objets {
        if let Objet::CategorieLieux(c) = &lu.objet {
            categories.push((!CATEGORIES.contains(&id.as_str()), id, lu, c));
        }
    }
    categories.sort_by_key(|c| c.0);
    for (ajoutee, id, lu, c) in categories {
        if ajoutee {
            nouvelles.push(id.clone());
            if CATEGORIES.len() + nouvelles.len() > MAX_CATEGORIES {
                erreurs.ajouter(&lu.chemin, format!("plus de {MAX_CATEGORIES} catégories de lieux"));
            }
        }
        let Some(vue) = c.compiler(id) else { continue };
        if let Some(meme) = vues.iter().find(|v| v.daltonisme == vue.daltonisme) {
            erreurs.ajouter(&lu.chemin, format!("daltonisme : le symbole de « {} »", meme.id));
        }
        vues.push(vue);
    }
    vues.sort_by(|a, b| a.id.cmp(&b.id));
    (Categories(nouvelles), vues)
}
