//! Styles régionaux des bâtiments (B-02) : teintes des murs et des toits par matériau, par
//! département, et façades dessinées par le shader du client. De l'affichage : hors du hash
//! d'état.

use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Teintes d'un matériau : de 1 à 16 couleurs `#rrggbb` (sRGB) ; une est tirée
/// par bâtiment, toujours la même.
pub type Teintes = Vec<String>;

/// Teintes des murs, par matériau principal (code des fichiers fonciers repris
/// par la BD TOPO) ; `inconnu` : la tile ne connaît aucun matériau.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MursStyle {
    /// Matériau inconnu dans toute la tile.
    pub inconnu: Teintes,
    /// Pierre.
    pub pierre: Teintes,
    /// Meulière.
    pub meuliere: Teintes,
    /// Béton.
    pub beton: Teintes,
    /// Briques.
    pub briques: Teintes,
    /// Aggloméré (parpaing).
    pub agglomere: Teintes,
    /// Bois.
    pub bois: Teintes,
}

/// Teintes des toits, par matériau principal.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToitsStyle {
    /// Matériau inconnu dans toute la tile.
    pub inconnu: Teintes,
    /// Tuiles.
    pub tuiles: Teintes,
    /// Ardoises.
    pub ardoises: Teintes,
    /// Zinc, aluminium, tôle.
    pub zinc: Teintes,
    /// Béton (toit-terrasse).
    pub beton: Teintes,
}

/// Style régional des bâtiments (B-02) : les départements qu'il couvre et ses
/// teintes. Le style `defaut` (obligatoire) ne cite aucun département et
/// couvre tous les autres ; un département est dans un seul style.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Style {
    /// Départements couverts (`D029`, `D02A`, `D974`) ; vide pour `defaut`.
    #[serde(default)]
    pub departements: Vec<String>,
    /// Teintes des murs.
    pub murs: MursStyle,
    /// Teintes des toits.
    pub toits: ToitsStyle,
    /// Façades ; absente : valeurs de départ (travées de 3 m, un volet fermé sur cinq).
    #[serde(default)]
    pub facade: FacadeStyle,
}

/// Façades d'un style (B-02) : dessinées par le shader du client.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FacadeStyle {
    /// Largeur visée d'une travée (m) ; chaque mur en compte un nombre entier.
    #[schemars(range(min = 2.0, max = 6.0))]
    pub travee: f64,
    /// Largeur moyenne d'une fenêtre, en part de la travée.
    #[schemars(range(min = 0.15, max = 0.8))]
    pub fenetre_largeur: f64,
    /// Hauteur moyenne d'une fenêtre, en part du niveau (3 m).
    #[schemars(range(min = 0.2, max = 0.8))]
    pub fenetre_hauteur: f64,
    /// Couleurs des volets `#rrggbb` (1 à 4) ; une tirée par bâtiment.
    pub volets: Teintes,
    /// Part des fenêtres aux volets fermés.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub volets_fermes: f64,
    /// Part des vitres brisées.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub vitres_brisees: f64,
    /// Part des fenêtres murées ; les trois parts font 1 au plus.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub fenetres_murees: f64,
    /// Part des bâtiments à balcons filants (deuxième et dernier étages).
    #[schemars(range(min = 0.0, max = 1.0))]
    pub balcons: f64,
}

impl Default for FacadeStyle {
    fn default() -> FacadeStyle {
        let f = beta1_common::affichage::Facade::default();
        let pc = |v: u8| f64::from(v) / 100.0;
        FacadeStyle {
            travee: f64::from(f.travee_dm) / 10.0,
            fenetre_largeur: pc(f.fenetre_largeur),
            fenetre_hauteur: pc(f.fenetre_hauteur),
            volets: f.volets.iter().map(|t| format!("#{:02x}{:02x}{:02x}", t[0], t[1], t[2])).collect(),
            volets_fermes: pc(f.volets_fermes),
            vitres_brisees: pc(f.vitres_brisees),
            fenetres_murees: pc(f.fenetres_murees),
            balcons: pc(f.balcons),
        }
    }
}

impl FacadeStyle {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("facade.travee", self.travee, 2.0, 6.0, erreurs);
        borne("facade.fenetre_largeur", self.fenetre_largeur, 0.15, 0.8, erreurs);
        borne("facade.fenetre_hauteur", self.fenetre_hauteur, 0.2, 0.8, erreurs);
        for (n, v) in [
            ("volets_fermes", self.volets_fermes),
            ("vitres_brisees", self.vitres_brisees),
            ("fenetres_murees", self.fenetres_murees),
            ("balcons", self.balcons),
        ] {
            borne(&format!("facade.{n}"), v, 0.0, 1.0, erreurs);
        }
        if self.volets_fermes + self.vitres_brisees + self.fenetres_murees > 1.0 + 1e-9 {
            erreurs.push("facade : volets_fermes + vitres_brisees + fenetres_murees dépasse 1".into());
        }
        if self.volets.is_empty() || self.volets.len() > beta1_common::affichage::VOLETS_MAX {
            erreurs.push(format!("facade.volets : de 1 à {} teintes", beta1_common::affichage::VOLETS_MAX));
        }
        for t in &self.volets {
            if teinte(t).is_none() {
                erreurs.push(format!("facade.volets : teinte « {t} » invalide (#rrggbb)"));
            }
        }
    }

    /// Compilé en petits entiers (décimètres, pourcentages).
    pub fn compiler(&self) -> beta1_common::affichage::Facade {
        let pc = |v: f64| (v * 100.0).round().clamp(0.0, 100.0) as u8;
        beta1_common::affichage::Facade {
            travee_dm: (self.travee * 10.0).round().clamp(20.0, 60.0) as u8,
            fenetre_largeur: pc(self.fenetre_largeur),
            fenetre_hauteur: pc(self.fenetre_hauteur),
            volets: self.volets.iter().filter_map(|t| teinte(t)).collect(),
            volets_fermes: pc(self.volets_fermes),
            vitres_brisees: pc(self.vitres_brisees),
            fenetres_murees: pc(self.fenetres_murees),
            balcons: pc(self.balcons),
        }
    }
}

/// Teinte `#rrggbb` → octets sRGB.
pub fn teinte(t: &str) -> Option<[u8; 3]> {
    let h = t.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let o = |k: usize| u8::from_str_radix(&h[k..k + 2], 16).ok();
    Some([o(0)?, o(2)?, o(4)?])
}

impl MursStyle {
    /// Listes dans l'ordre de `beta1_common::affichage::MURS`.
    pub fn listes(&self) -> [(&'static str, &Teintes); 7] {
        [
            ("inconnu", &self.inconnu),
            ("pierre", &self.pierre),
            ("meuliere", &self.meuliere),
            ("beton", &self.beton),
            ("briques", &self.briques),
            ("agglomere", &self.agglomere),
            ("bois", &self.bois),
        ]
    }
}

impl ToitsStyle {
    /// Listes dans l'ordre de `beta1_common::affichage::TOITS`.
    pub fn listes(&self) -> [(&'static str, &Teintes); 5] {
        [
            ("inconnu", &self.inconnu),
            ("tuiles", &self.tuiles),
            ("ardoises", &self.ardoises),
            ("zinc", &self.zinc),
            ("beton", &self.beton),
        ]
    }
}

impl Style {
    /// Vérifie les départements, les teintes et la façade.
    pub fn verifier(&self, erreurs: &mut Vec<String>) {
        for d in &self.departements {
            if !beta1_common::affichage::departement_valide(d) {
                erreurs
                    .push(format!("département « {d} » invalide (D suivi de trois chiffres ou lettres : D029, D02A)"));
            }
        }
        self.facade.verifier(erreurs);
        let listes = self.murs.listes().map(|(n, l)| (format!("murs.{n}"), l));
        let toits = self.toits.listes().map(|(n, l)| (format!("toits.{n}"), l));
        for (nom, l) in listes.into_iter().chain(toits) {
            if l.is_empty() || l.len() > beta1_common::affichage::TEINTES_MAX {
                erreurs.push(format!("{nom} : de 1 à {} teintes", beta1_common::affichage::TEINTES_MAX));
            }
            for t in l {
                if teinte(t).is_none() {
                    erreurs.push(format!("{nom} : teinte « {t} » invalide (#rrggbb)"));
                }
            }
        }
    }
}
