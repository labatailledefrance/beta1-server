//! Numéros des objets (H-01) : une partie sauvegardée, comme le protocole, désigne un objet par son rang dans la liste de
//! son genre. Le fichier `numeros.toml` d'un mod les fixe, pour qu'une mise à jour qui ajoute un objet ne décale pas les
//! autres.
//!
//! Analogie : les clés primaires d'une base. On en ajoute, on n'en réattribue jamais une.
//!
//! ```toml
//! ressource = ["acier", "bois", "un-ajout-plus-recent"]
//! ```
//!
//! Dans un mod qui a ce fichier, un objet sans numéro est refusé, comme un numéro sans objet. Un mod qui ne l'a pas voit
//! ses objets rangés par nom, après ceux des mods qui le précèdent.

use std::collections::BTreeMap;
use std::path::Path;

use super::{Erreurs, Lu};

/// Fichier des numéros d'un mod, à sa racine.
pub const FICHIER: &str = "numeros.toml";

/// Genres dont une partie ou le protocole désigne les objets par leur numéro.
pub const GENRES: [&str; 22] = [
    "aeronef",
    "arme",
    "bombe",
    "categorie_lieux",
    "combustible",
    "commandement",
    "construction",
    "essence",
    "formation",
    "itineraire",
    "lieu",
    "metier",
    "navire",
    "ouvrage",
    "peuplement",
    "plan",
    "recette",
    "regiment",
    "ressource",
    "train",
    "unite",
    "zombie",
];

/// Genre et identifiant d'un objet.
pub(super) type Cle = (&'static str, String);

/// Objets lus de tous les mods, par genre, puis par numéro ; par nom pour les genres sans numéros.
#[derive(Default)]
pub(super) struct Objets {
    liste: Vec<(Cle, Lu)>,
    rangs: BTreeMap<Cle, usize>,
}

impl Objets {
    /// Range `lus` selon les `numeros` de chaque genre ; un objet sans numéro vient après ceux qui en ont un, par nom.
    pub fn ranger(lus: BTreeMap<Cle, Lu>, numeros: &Numeros) -> Objets {
        let mut liste: Vec<(Cle, Lu)> = lus.into_iter().collect();
        // Tri stable d'une liste déjà par nom.
        liste.sort_by_key(|((genre, id), _)| (*genre, numeros.rang(genre, id).unwrap_or(usize::MAX)));
        let rangs = liste.iter().enumerate().map(|(k, (cle, _))| (cle.clone(), k)).collect();
        Objets { liste, rangs }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Cle, &Lu)> {
        self.liste.iter().map(|(cle, lu)| (cle, lu))
    }

    pub fn values(&self) -> impl Iterator<Item = &Lu> {
        self.liste.iter().map(|(_, lu)| lu)
    }

    pub fn get(&self, cle: &Cle) -> Option<&Lu> {
        self.rangs.get(cle).map(|&k| &self.liste[k].1)
    }
}

impl<'a> IntoIterator for &'a Objets {
    type Item = (&'a Cle, &'a Lu);
    type IntoIter = std::iter::Map<std::slice::Iter<'a, (Cle, Lu)>, fn(&'a (Cle, Lu)) -> (&'a Cle, &'a Lu)>;

    fn into_iter(self) -> Self::IntoIter {
        self.liste.iter().map(|(cle, lu)| (cle, lu))
    }
}

/// Numéros de tous les mods : identifiants de chaque genre, dans l'ordre.
#[derive(Default)]
pub(super) struct Numeros(BTreeMap<String, Vec<String>>);

impl Numeros {
    fn rang(&self, genre: &str, id: &str) -> Option<usize> {
        self.0.get(genre)?.iter().position(|x| x == id)
    }

    /// Ajoute, après ceux des mods précédents, les numéros du mod rangé dans `dossier`, dont `objets` sont les objets.
    pub fn ajouter<'a>(
        &mut self,
        dossier: &Path,
        objets: impl Iterator<Item = &'a Cle> + Clone,
        erreurs: &mut Erreurs,
    ) {
        let chemin = dossier.join(FICHIER);
        let texte = match std::fs::read_to_string(&chemin) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => return erreurs.ajouter(&chemin, format!("lecture impossible : {e}")),
        };
        let lus: BTreeMap<String, Vec<String>> = match toml::from_str(&texte) {
            Ok(x) => x,
            Err(e) => return erreurs.ajouter(&chemin, e.to_string().trim_end()),
        };
        for (genre, ids) in lus {
            if !GENRES.contains(&genre.as_str()) {
                erreurs.ajouter(&chemin, format!("{genre} : ce genre n'a pas de numéros"));
                continue;
            }
            for id in ids {
                if !objets.clone().any(|(g, x)| *g == genre && *x == id) {
                    let m = "les parties en gardent le numéro, il ne se retire pas";
                    erreurs.ajouter(&chemin, format!("{genre} « {id} » a un numéro et n'existe plus : {m}"));
                } else if self.rang(&genre, &id).is_some() {
                    erreurs.ajouter(&chemin, format!("{genre} « {id} » : deux numéros"));
                } else {
                    self.0.entry(genre.clone()).or_default().push(id);
                }
            }
        }
        for (genre, id) in objets.filter(|(g, _)| GENRES.contains(g)) {
            if self.rang(genre, id).is_none() {
                erreurs.ajouter(&chemin, format!("{genre} « {id} » sans numéro : l'ajouter à la fin de sa liste"));
            }
        }
    }
}
