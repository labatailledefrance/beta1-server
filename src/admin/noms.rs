//! Les noms français de ce que montre le panneau : ressources, régiments, lieux.

use std::collections::BTreeMap;

use beta1_common::catalogue::{IdRegiment, IdRessource, UniteCompte};
use beta1_common::geo::{Pos, TileId};

use crate::catalogue::Catalogue;
use crate::lieux::Lieux;

/// Une ressource du catalogue.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Ressource {
    pub(super) nom: String,
    /// Son unité, en abrégé.
    pub(super) unite: &'static str,
    /// Elle se compte à la pièce.
    pub(super) entiere: bool,
}

/// Les noms, relevés une fois pour toutes.
#[derive(Debug)]
pub(super) struct Noms {
    /// Par numéro ([`IdRessource`]).
    ressources: Vec<Ressource>,
    /// Par numéro ([`IdRegiment`]).
    regiments: Vec<String>,
    /// Lieux nommés, par tile.
    lieux: BTreeMap<TileId, Vec<(Pos, String)>>,
}

impl Noms {
    /// Les noms des textes du catalogue ; à défaut, l'identifiant.
    pub(super) fn new(catalogue: &Catalogue, lieux: &Lieux) -> Noms {
        // Un mod remplace les textes de ceux d'avant.
        let lignes = catalogue.textes().iter().flat_map(|t| t.source.lines());
        let textes: BTreeMap<&str, &str> = lignes.filter_map(|l| l.split_once(" = ")).collect();
        let nom = |genre: &str, id: &str| {
            let cle = format!("{genre}-{id}");
            textes.get(cle.as_str()).map_or(id, |t| t.trim()).to_owned()
        };
        let ressource = |t: &beta1_common::catalogue::TypeRessource| Ressource {
            nom: nom("ressource", &t.id),
            unite: match t.unite {
                UniteCompte::Litre => "L",
                UniteCompte::Kilogramme => "kg",
                UniteCompte::Piece => "pièces",
            },
            entiere: t.unite == UniteCompte::Piece,
        };
        let mut par_tile: BTreeMap<TileId, Vec<(Pos, String)>> = BTreeMap::new();
        for (pos, nom) in (0..).map_while(|k| Some((lieux.position(k)?, lieux.nom(k)))).filter(|l| !l.1.is_empty()) {
            par_tile.entry(pos.normalized().tile).or_default().push((pos, nom.to_owned()));
        }
        Noms {
            ressources: catalogue.ressources().iter().map(ressource).collect(),
            regiments: catalogue.regiments().iter().map(|r| nom("regiment", &r.id)).collect(),
            lieux: par_tile,
        }
    }

    /// Toutes les ressources, dans l'ordre de leurs numéros.
    pub(super) fn ressources(&self) -> &[Ressource] {
        &self.ressources
    }

    pub(super) fn ressource(&self, id: IdRessource) -> Option<&Ressource> {
        self.ressources.get(usize::from(id.0))
    }

    pub(super) fn regiment(&self, id: IdRegiment) -> Option<&str> {
        self.regiments.get(usize::from(id.0)).map(String::as_str)
    }

    /// Le lieu le plus proche de `pos` dont le nom contient `mot` ([`plier`]), dans sa tile ou une voisine ; et à quelle
    /// distance il en est (m).
    pub(super) fn lieu(&self, pos: Pos, mot: &str) -> Option<(&str, f32)> {
        let TileId { ix, iy } = pos.normalized().tile;
        (ix - 1..=ix + 1)
            .flat_map(|ix| (iy - 1..=iy + 1).map(move |iy| TileId { ix, iy }))
            .filter_map(|t| self.lieux.get(&t))
            .flatten()
            .filter(|(_, nom)| mot.is_empty() || plier(nom).contains(mot))
            .map(|(p, nom)| (nom.as_str(), pos.distance(*p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// Un texte tel qu'il se cherche : sans majuscule, ni accent, ni trait d'union.
pub(super) fn plier(texte: &str) -> String {
    let sans_accent = |c| match c {
        'à' | 'â' | 'ä' => 'a',
        'ç' => 'c',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' => 'i',
        'ô' | 'ö' => 'o',
        'ù' | 'û' | 'ü' => 'u',
        'ÿ' => 'y',
        '-' | '\'' | '’' => ' ',
        c => c,
    };
    texte.trim().chars().flat_map(char::to_lowercase).map(sans_accent).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::lieux::{CATEGORIES, Lieu, Lieux as Carte};

    #[test]
    fn le_lieu_le_plus_proche_a_un_nom() {
        let mods = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods"));
        let catalogue = crate::catalogue::charger(mods, &["base".to_owned()]).unwrap();
        let ici = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };
        let categorie = CATEGORIES.iter().position(|c| *c == "ports").unwrap() as u8;
        let lieu = |x: f32, nom: &str| Lieu { categorie, pos: ici.offset([x, 0.0]), nom: nom.into() };
        let carte = Carte::new(vec![lieu(20.0, ""), lieu(90.0, "Port de pêche"), lieu(900.0, "Port de L'Aber-Wrac'h")]);
        let noms = Noms::new(&catalogue, &Lieux::new(&catalogue, carte.unwrap()));
        assert_eq!(noms.lieu(ici, ""), Some(("Port de pêche", 90.0)));
        assert_eq!(noms.lieu(ici, &plier("L’ABER WRAC")).map(|l| l.0), Some("Port de L'Aber-Wrac'h"));
        assert_eq!(noms.lieu(ici, "gare"), None);
        assert_eq!(noms.lieu(ici.offset([5000.0, 0.0]), ""), None, "trop loin");
        let gazole = noms.ressource(catalogue.id_ressource("gazole-routier").unwrap()).unwrap();
        assert_eq!((gazole.nom.as_str(), gazole.unite, gazole.entiere), ("Gazole routier", "L", false));
        assert_eq!(noms.ressources().len(), catalogue.ressources().len());
        let rima = catalogue.regiments().iter().position(|r| r.id == "rima-2").unwrap();
        assert_eq!(noms.regiment(IdRegiment(rima as u16)), Some("2e RIMa"));
    }
}
