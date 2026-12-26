//! Catégories de lieux (C-02) : leur symbole sur la carte, et ce qu'on en montre. Celles de la chaîne de données ont chacune
//! un objet du mod `base` ; un mod en ajoute, pour les lieux que son scénario pose.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::lieux::{CategorieLieux as Compilee, FORMES, PALETTE};

use super::styles::teinte;

/// Catégorie de lieux : ce que le joueur en voit sur la carte. Son nom est le texte `categorie_lieux-<identifiant>`.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CategorieLieux {
    /// Icône : `icones/lieux/<icone>.png` de beta1-assets.
    pub icone: String,
    /// Couleur de son symbole (`#rrggbb`).
    pub couleur: String,
    /// Son symbole pour daltoniens : deux catégories n'ont pas le même.
    pub daltonisme: Symbole,
    /// Montrée tant que le joueur n'en décide pas autrement.
    #[serde(default = "oui")]
    pub visible: bool,
    /// Le nom de ses lieux est écrit sur la carte.
    #[serde(default)]
    pub nommee: bool,
    /// Pixels entre un de ses lieux et tout autre plus important : de loin, on ne voit que les grands. 0 : ils se
    /// montrent tous.
    #[serde(default)]
    pub ecart: u8,
}

/// Symbole pour daltoniens : la forme s'ajoute à la couleur, qui ne suffit jamais (WCAG 1.4.1).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Symbole {
    /// Couleur de la palette d'Okabe et Ito : `blanc`, `orange`, `bleu-ciel`, `vert-bleu`, `jaune`, `bleu`, `vermillon` ou
    /// `pourpre`.
    pub couleur: String,
    /// Forme : `rond`, `carre`, `triangle`, `losange`, `plus`, `sautoir` ou `hexagone`.
    pub forme: String,
}

fn oui() -> bool {
    true
}

impl Symbole {
    /// Rangs de la couleur et de la forme ; `None` : l'une n'existe pas.
    fn rangs(&self) -> Option<(u8, u8)> {
        let rang = |liste: &[&str], x: &str| liste.iter().position(|y| *y == x).map(|k| k as u8);
        Some((rang(&PALETTE, &self.couleur)?, rang(&FORMES, &self.forme)?))
    }
}

impl CategorieLieux {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        if !beta1_common::catalogue::identifiant_valide(&self.icone) {
            erreurs.push(format!("icone « {} » : minuscules, chiffres et tirets", self.icone));
        }
        if teinte(&self.couleur).is_none() {
            erreurs.push(format!("couleur « {} » : `#rrggbb` attendu", self.couleur));
        }
        if self.daltonisme.rangs().is_none() {
            erreurs.push(format!("daltonisme : une couleur parmi {PALETTE:?} et une forme parmi {FORMES:?}"));
        }
    }

    /// Catégorie de l'affichage ; `None` : déjà refusée par la vérification.
    pub fn compiler(&self, id: &str) -> Option<Compilee> {
        Some(Compilee {
            id: id.to_owned(),
            icone: self.icone.clone(),
            couleur: teinte(&self.couleur)?,
            daltonisme: self.daltonisme.rangs()?,
            visible: self.visible,
            nommee: self.nommee,
            ecart: self.ecart,
        })
    }
}
