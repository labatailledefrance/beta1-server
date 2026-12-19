//! Bombes, obus, roquettes et missiles du catalogue (G-05) : leur vol, leur explosion, leur charge
//! nucléaire.

use schemars::JsonSchema;
use serde::Deserialize;

use super::borne;

/// Bombe guidée, obus, roquette ou missile (G-05). Valeurs publiques approchées, à vérifier ;
/// rayons et bruit : hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bombe {
    /// Munition (identifiant d'un objet `ressource`).
    pub munition: String,
    /// Distance au point visé sous laquelle l'aéronef la largue (km) ; sans objet pour un
    /// missile balistique.
    #[serde(default)]
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub portee_largage: Option<f64>,
    /// Vitesse moyenne de son vol, du largage à l'impact (m/s) ; sans objet pour un missile
    /// balistique.
    #[serde(default)]
    #[schemars(range(min = 10.0, max = 3000.0))]
    pub vitesse: Option<f64>,
    /// Écart de l'impact au point visé, au plus (m), quand un JTAC guide la frappe.
    #[schemars(range(min = 0.0, max = 500.0))]
    pub precision: f64,
    /// Écart de l'impact au point visé, au plus (m), sans JTAC à portée du point visé : au
    /// moins la précision ; la précision par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub ecart_sans_guidage: Option<f64>,
    /// Rendement de sa charge (kg d'équivalent TNT, G-05) ; obligatoire, sauf pour une charge nucléaire.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000000.0))]
    pub rendement: f64,
    /// Rayon de ses éclats (m), qui blessent les humains à découvert ; 0 par défaut : sans éclats.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 2000.0))]
    pub rayon_eclats: f64,
    /// Rayon où elle allume la végétation (m) ; 0 : elle n'allume rien.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_feu: f64,
    /// Portée du bruit de l'explosion (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub portee_bruit: f64,
    /// Charge nucléaire (G-05) : une explosion aérienne au-dessus de chaque point visé.
    #[serde(default)]
    pub nucleaire: Option<ChargeNucleaire>,
}

/// Charge nucléaire d'une bombe ou d'un missile (G-05). Valeurs publiques, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChargeNucleaire {
    /// Rendement d'une tête (kt).
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub kt: f64,
    /// Hauteur de l'explosion au-dessus du sol (m).
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub hauteur: f64,
    /// Têtes (MIRV), une cible chacune ; 1 par défaut.
    #[serde(default = "une_tete")]
    #[schemars(range(min = 1, max = 16))]
    pub tetes: u8,
    /// Missile balistique tiré d'un SNLE, sur ordre transmis par le CTM ; absent : tiré d'un avion.
    #[serde(default)]
    pub balistique: Option<Balistique>,
}

fn une_tete() -> u8 {
    1
}

/// Missile balistique d'un SNLE : délais et ce qu'il faut au CTM pour transmettre l'ordre.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Balistique {
    /// Transmission de l'ordre par le CTM, une fois le vote acquis (min).
    #[schemars(range(min = 0.0, max = 120.0))]
    pub transmission: f64,
    /// Vol du missile, quelle que soit la cible (min).
    #[schemars(range(min = 0.1, max = 120.0))]
    pub vol: f64,
    /// Écart entre l'arrivée de deux têtes (s).
    #[schemars(range(min = 0.0, max = 600.0))]
    pub ecart_tetes: f64,
    /// Rayon de l'emprise du CTM autour du lieu (m).
    #[schemars(range(min = 10.0, max = 5000.0))]
    pub rayon_ctm: f64,
    /// Garnison du génie : au moins ce nombre d'unités de `unites_garnison` dans l'emprise.
    #[schemars(range(min = 0, max = 1000))]
    pub garnison: u16,
    /// Types d'unités qui comptent pour la garnison (identifiants d'objets `unite`).
    pub unites_garnison: Vec<String>,
    /// Carburant des groupes électrogènes du CTM (identifiant d'un objet `ressource`), pris
    /// aux dépôts de l'emprise.
    pub carburant: String,
    /// Carburant consommé par une transmission (unité de la ressource).
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub consommation: f64,
}

impl Bombe {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        let balistique = self.nucleaire.as_ref().is_some_and(|n| n.balistique.is_some());
        match (self.portee_largage, self.vitesse) {
            (Some(p), Some(v)) => {
                borne("portee_largage", p, 0.1, 1000.0, erreurs);
                borne("vitesse", v, 10.0, 3000.0, erreurs);
            }
            _ if balistique => {}
            _ => erreurs.push("portee_largage et vitesse : obligatoires, sauf pour un missile balistique".into()),
        }
        if let Some(n) = &self.nucleaire {
            borne("nucleaire.kt", n.kt, 0.1, 1000.0, erreurs);
            borne("nucleaire.hauteur", n.hauteur, 0.0, 5000.0, erreurs);
            if !(1..=beta1_common::catalogue::MAX_TETES).contains(&usize::from(n.tetes)) {
                erreurs.push(format!("nucleaire.tetes = {} hors des bornes [1, 16]", n.tetes));
            }
            if n.tetes > 1 && n.balistique.is_none() {
                erreurs.push("nucleaire.tetes : plusieurs têtes pour un missile balistique seulement".into());
            }
            if let Some(b) = &n.balistique {
                borne("nucleaire.balistique.transmission", b.transmission, 0.0, 120.0, erreurs);
                borne("nucleaire.balistique.vol", b.vol, 0.1, 120.0, erreurs);
                borne("nucleaire.balistique.ecart_tetes", b.ecart_tetes, 0.0, 600.0, erreurs);
                borne("nucleaire.balistique.rayon_ctm", b.rayon_ctm, 10.0, 5000.0, erreurs);
                borne("nucleaire.balistique.consommation", b.consommation, 0.0, 100000.0, erreurs);
                if b.garnison > 0 && b.unites_garnison.is_empty() {
                    erreurs.push("nucleaire.balistique.unites_garnison vide avec une garnison".into());
                }
            }
        }
        borne("precision", self.precision, 0.0, 500.0, erreurs);
        if let Some(e) = self.ecart_sans_guidage {
            borne("ecart_sans_guidage", e, 0.0, 1000.0, erreurs);
            if e < self.precision {
                erreurs.push("ecart_sans_guidage inférieur à precision".to_owned());
            }
        }
        borne("rendement", self.rendement, 0.0, 1_000_000.0, erreurs);
        borne("rayon_eclats", self.rayon_eclats, 0.0, 2000.0, erreurs);
        borne("rayon_feu", self.rayon_feu, 0.0, 1000.0, erreurs);
        borne("portee_bruit", self.portee_bruit, 0.0, 100000.0, erreurs);
        if (self.rendement > 0.0) == self.nucleaire.is_some() {
            erreurs
                .push("rendement : obligatoire, sauf pour une charge nucléaire (qui a le sien, nucleaire.kt)".into());
        }
        if self.munition.trim().is_empty() {
            erreurs.push("munition vide".to_owned());
        }
    }
}
