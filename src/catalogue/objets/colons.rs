//! Colons (A-14, A-15) : l'objet `colons` du catalogue. Hypothèses, à régler en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{IdItineraire, IdRessource, Journee, ReglesColons};

use super::{ZoneProjection, borne, parametres};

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

/// Réfugiés d'un territoire d'outre-mer au départ (A-14) : les navires viennent y chercher les colons (A-15).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Refugies {
    /// Territoire, par sa zone de projection ; pas la métropole.
    pub zone: ZoneProjection,
    /// Combien ils sont.
    pub nombre: u32,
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
    /// Leur journée : `[colons.journee]` ; sans elle, on ne les voit pas dans les rues.
    pub journee: Option<JourneeColons>,
}

/// La journée d'un colon dans une tile sûre (A-14, A-15) : ses sorties, à pied par les rues, aux heures légales. Elles ne
/// font que se voir : le travail et les provisions se comptent sans elles.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct JourneeColons {
    /// Classe d'itinéraire des rues où ils marchent (identifiant d'un objet `itineraire`).
    pub itineraire: String,
    /// Heures où les trois équipes d'un site se relaient, croissantes, dans [0, 24[.
    pub releves: [f64; 3],
    /// Entre quelles heures on part à la mairie chercher ses provisions, dans [0, 24].
    pub mairie: [f64; 2],
    /// Part des colons qui y vont un jour donné.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub part_mairie: f64,
    /// Temps qu'ils y passent (s).
    #[schemars(range(min = 0.0, max = 21600.0))]
    pub attente: f64,
    /// Entre quelles heures on part voir un voisin, dans [0, 24].
    pub visites: [f64; 2],
    /// Part des colons qui le font un jour donné.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub part_visites: f64,
    /// Temps qu'ils y passent (s).
    #[schemars(range(min = 0.0, max = 21600.0))]
    pub visite: f64,
}

impl JourneeColons {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        for (nom, heures) in
            [("releves", &self.releves[..]), ("mairie", &self.mairie[..]), ("visites", &self.visites[..])]
        {
            let croissantes = heures.windows(2).all(|h| h[0] < h[1]);
            let max = if nom == "releves" { 23.99 } else { 24.0 };
            if !croissantes || heures.iter().any(|h| !(0.0..=max).contains(h)) {
                erreurs.push(format!("journee.{nom} = {heures:?} : des heures croissantes, de 0 à 24"));
            }
        }
        borne("journee.part_mairie", self.part_mairie, 0.0, 1.0, erreurs);
        borne("journee.attente", self.attente, 0.0, 21_600.0, erreurs);
        borne("journee.part_visites", self.part_visites, 0.0, 1.0, erreurs);
        borne("journee.visite", self.visite, 0.0, 21_600.0, erreurs);
    }

    fn compiler(&self, itineraire: IdItineraire) -> Journee {
        Journee {
            itineraire,
            releves: self.releves.map(|h| h as f32),
            mairie: self.mairie.map(|h| h as f32),
            part_mairie: self.part_mairie as f32,
            attente: self.attente as f32,
            visites: self.visites.map(|h| h as f32),
            part_visites: self.part_visites as f32,
            visite: self.visite as f32,
        }
    }
}

impl Colons {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        self.parametres.verifier(erreurs);
        if let Some(j) = &self.journee {
            j.verifier(erreurs);
        }
    }

    /// Règles compilées ; `vivres` : la ressource qu'ils mangent ; `rues` : la classe d'itinéraire de leur journée.
    pub fn compiler(&self, vivres: IdRessource, rues: Option<IdItineraire>) -> ReglesColons {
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
            journee: self.journee.as_ref().zip(rues).map(|(j, rues)| j.compiler(rues)),
        }
    }
}
