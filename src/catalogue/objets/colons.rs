//! Colons (A-14, A-15) : l'objet `colons` du catalogue. Hypothèses, à régler en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdRessource, ReglesColons};

use super::{borne, parametres};

parametres! {
    /// Paramètres des colons.
    pub struct ParametresColons {
        /// Vivres mangés quand la faim passe `seuil_vivres` (objet `sante`), dans l'unité de la ressource.
        repas: [0.01, 100.0],
        /// Plancher d'un logement par colon (m²).
        surface: [1.0, 1000.0],
        /// Distance où l'on cherche des logements autour du point choisi (m).
        rayon: [50.0, 3000.0],
        /// Colons qu'un navire débarque par minute.
        debit: [1.0, 10000.0],
        /// Vitesse de marche jusqu'au logement (m/s).
        marche: [0.1, 10.0],
        /// Longueur d'un trajet par rapport à la ligne droite.
        detour: [1.0, 5.0],
        /// Ce que la faim ou la soif, à son comble, ajoute au risque de tomber malade, et d'en mourir.
        privation: [0.0, 1000.0],
        /// Distance où une unité secourt une poche de survivants, d'elle à leur porte (m).
        secours: [1.0, 300.0],
        /// Une poche alerte quand son stock ne dure plus que cela (s).
        preavis: [0.0, 2592000.0],
        /// Colons par place, au plus, dans un logement où se serrent ceux qui n'ont nulle part ailleurs où aller.
        entassement: [1.0, 20.0],
        /// Risque sanitaire en plus d'un logement qui a deux fois plus de colons que de places ; il croît avec leur nombre.
        risque_entassement: [0.0, 10.0],
        /// Part de malades parmi les colons d'une commune à laquelle une alerte le dit.
        alerte_malades: [0.001, 1.0],
        /// Distance où l'on va travailler, de chez soi au lieu (m).
        embauche: [100.0, 5000.0],
        /// Ce que fait au travail qui n'est pas du métier, en part de ce que fait un colon qui en est.
        novice: [0.0, 1.0],
        /// Allure qu'un site gagne quand des gens du métier tiennent tous ses postes, en parts de celle que donne juste sa garnison.
        plein_emploi: [0.0, 100.0],
    }
}

/// Règles des colons (A-15) : où ils logent, ce qu'ils mangent, comment ils arrivent. Le reste de leur
/// vie (soif, froid, maladie) suit les règles de l'objet `sante`.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Colons {
    /// Vivres qu'ils consomment (identifiant d'un objet `ressource`).
    pub vivres: String,
    /// Paramètres : `[colons.parametres]`.
    pub parametres: ParametresColons,
}

impl Colons {
    /// Règles compilées ; `vivres` : la ressource qu'ils mangent.
    pub fn compiler(&self, vivres: IdRessource) -> ReglesColons {
        let p = &self.parametres;
        ReglesColons {
            vivres,
            repas: p.repas as f32,
            surface: p.surface as f32,
            rayon: p.rayon as f32,
            debit: p.debit as f32,
            marche: p.marche as f32,
            detour: p.detour as f32,
            privation: p.privation as f32,
            secours: p.secours as f32,
            preavis: p.preavis as f32,
            entassement: p.entassement as f32,
            risque_entassement: p.risque_entassement as f32,
            alerte_malades: p.alerte_malades as f32,
            embauche: p.embauche as f32,
            novice: p.novice as f32,
            plein_emploi: p.plein_emploi as f32,
        }
    }
}
