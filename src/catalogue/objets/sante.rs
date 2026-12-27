//! Règles de santé, de moral et d'usure (A-16 à A-18) : l'objet `sante` du catalogue.

use schemars::JsonSchema;
use serde::Deserialize;

use super::{borne, parametres};

/// Déclare [`ParametresSante`] (réels bornés, comme [`parametres!`]) et sa compilation : mêmes
/// noms que dans [`beta1_common::catalogue::ReglesSante`].
macro_rules! parametres_sante {
    ( $( #[doc = $doc:literal] $champ:ident : [$min:literal, $max:literal], )* ) => {
        parametres! {
            /// Paramètres de santé : jauges dans [0, 1], taux par heure de jeu, durées en
            /// secondes, distances en mètres. Hypothèses, à régler en tests de jeu (D-06).
            pub struct ParametresSante {
                $( #[doc = $doc] $champ: [$min, $max], )*
            }
        }

        impl ParametresSante {
            /// Règles compilées : ces paramètres, et les ressources de `ressources`.
            pub fn regles(
                &self,
                ressources: beta1_common::catalogue::ReglesSante,
            ) -> beta1_common::catalogue::ReglesSante {
                beta1_common::catalogue::ReglesSante { $( $champ: self.$champ as f32, )* ..ressources }
            }
        }
    };
}

parametres_sante! {
    /// Faim gagnée par heure.
    faim_par_heure: [0.0, 1.0],
    /// Soif gagnée par heure.
    soif_par_heure: [0.0, 1.0],
    /// Faim à laquelle une personne logée demande un repas chaud ; sous `seuil_vivres`, il passe avant la ration.
    faim_cuisine: [0.0, 1.0],
    /// Au-delà, la personne demande une ration ou de l'eau ; une prise remet la jauge à zéro.
    seuil_vivres: [0.0, 1.0],
    /// Eau bue par prise (L).
    eau_par_prise: [0.0, 20.0],
    /// Fatigue gagnée par heure de marche.
    fatigue_marche_par_heure: [0.0, 10.0],
    /// Fatigue gagnée par heure de course.
    fatigue_course_par_heure: [0.0, 10.0],
    /// Fatigue gagnée par heure de travail (chantier, corps).
    fatigue_travail_par_heure: [0.0, 10.0],
    /// Fatigue gagnée par heure de combat.
    fatigue_combat_par_heure: [0.0, 10.0],
    /// Fatigue perdue par heure de repos.
    repos_par_heure: [0.0, 10.0],
    /// Moral regagné par heure hors combat, besoins satisfaits.
    moral_repos_par_heure: [0.0, 10.0],
    /// Moral que rend un repas chaud.
    moral_repas_chaud: [0.0, 1.0],
    /// Moral regagné en plus par heure, chef de groupe vivant à portée.
    moral_chef_par_heure: [0.0, 10.0],
    /// Moral perdu par heure de combat.
    moral_combat_par_heure: [0.0, 10.0],
    /// Moral perdu par heure quand un besoin est pressant.
    moral_besoins_par_heure: [0.0, 10.0],
    /// Seuil des besoins pressants (faim, soif, fatigue).
    seuil_besoins: [0.0, 1.0],
    /// Moral perdu à la mort d'un ami à portée.
    moral_perte_ami: [0.0, 1.0],
    /// Moral perdu à la mort d'un civil à portée (`rayon_pertes`) ; pas plus, d'un coup, que pour un ami.
    moral_perte_civil: [0.0, 1.0],
    /// Moral perdu par le groupe à la mort de son chef.
    moral_perte_chef: [0.0, 1.0],
    /// Moral perdu par heure de manipulation des corps ; un site de traitement le multiplie.
    moral_corps_par_heure: [0.0, 10.0],
    /// Part de cette perte, et de l'usure, qui reste à qui met les corps en sac, dans [0, 1].
    moral_en_sac: [0.0, 1.0],
    /// Portée où la mort d'un ami se ressent (m).
    rayon_pertes: [0.0, 5000.0],
    /// Sous ce moral, la personne se débande.
    seuil_debandade: [0.0, 1.0],
    /// Moral à retrouver pour cesser la débandade.
    sortie_debandade: [0.0, 1.0],
    /// Distance de fuite d'une débandade (m).
    distance_fuite: [10.0, 5000.0],
    /// Portée du chef de groupe (m).
    rayon_chef: [0.0, 1000.0],
    /// Précision en plus, chef de groupe à portée (fraction).
    precision_chef: [0.0, 1.0],
    /// Usure gagnée par heure de combat.
    usure_combat_par_heure: [0.0, 10.0],
    /// Usure gagnée à la mort d'un ami à portée.
    usure_perte_ami: [0.0, 1.0],
    /// Usure gagnée par le groupe à la mort de son chef.
    usure_perte_chef: [0.0, 1.0],
    /// Usure gagnée par heure de manipulation des corps.
    usure_corps_par_heure: [0.0, 10.0],
    /// Usure perdue par heure de repos en tile sûre.
    usure_repos_par_heure: [0.0, 10.0],
    /// Usure de l'alerte « relève ».
    seuil_releve: [0.0, 1.0],
    /// Au-delà, la personne devient blessé psychique.
    seuil_psychique: [0.0, 1.0],
    /// Le blessé psychique revient avec cette usure de moins que le seuil.
    marge_retour: [0.0, 1.0],
    /// Inaptitude d'un blessé psychique, en tile sûre (s).
    duree_psychique: [0.0, 2592000.0],
    /// Chance d'accident par heure de travail sur un chantier.
    accident_chantier_par_heure: [0.0, 1.0],
    /// Chance d'accident par heure à bord d'un véhicule terrestre en marche.
    accident_vehicule_par_heure: [0.0, 1.0],
    /// Le risque d'accident est multiplié par (1 + ce facteur × fatigue).
    facteur_fatigue: [0.0, 100.0],
    /// Chance d'une blessure par un éclat d'obus ami, au point d'impact.
    eclats: [0.0, 1.0],
    /// Part des blessures qui sont graves.
    part_grave: [0.0, 1.0],
    /// Délai où un blessé grave doit être opéré (s).
    delai_chirurgie: [60.0, 604800.0],
    /// Durée d'une opération (s).
    duree_chirurgie: [1.0, 86400.0],
    /// Inaptitude d'un blessé grave opéré (s).
    duree_convalescence: [0.0, 2592000.0],
    /// Part des blessés graves opérés qui sont amputés.
    part_amputation: [0.0, 1.0],
    /// Guérison d'une blessure légère soignée (s).
    duree_legere: [0.0, 2592000.0],
    /// Médicaments d'une opération (kg).
    medicaments_chirurgie: [0.0, 100.0],
    /// Matériel médical d'une opération (kg).
    materiel_chirurgie: [0.0, 100.0],
    /// Sang d'une opération (poches).
    sang_chirurgie: [0.0, 100.0],
    /// Eau d'une opération (L), là où elle n'arrive pas au robinet.
    eau_chirurgie: [0.0, 1000.0],
    /// Matériel médical d'une blessure légère (kg).
    materiel_legere: [0.0, 100.0],
    /// Facteur de vitesse d'un blessé grave (porté par ses camarades).
    vitesse_grave: [0.0, 1.0],
    /// Facteur de précision et de vitesse d'un blessé léger ou d'un malade.
    malus: [0.0, 1.0],
    /// Lits d'un hôpital fixe.
    lits_hopital: [0.0, 1000.0],
    /// Rayon où un hôpital fixe prend les blessés (m).
    rayon_hopital: [0.0, 2000.0],
    /// Lits que tient un soignant présent dans un hôpital fixe.
    lits_par_soignant: [0.0, 1000.0],
    /// Un lieu est repris s'il n'a aucun zombie à moins de cette distance (m).
    rayon_tenu: [0.0, 5000.0],
    /// Expérience gagnée par zombie abattu.
    xp_abattu: [0.0, 1.0],
    /// Expérience gagnée par heure de combat.
    xp_combat_par_heure: [0.0, 1.0],
    /// Expérience gagnée par heure de travail.
    xp_travail_par_heure: [0.0, 1.0],
    /// Précision en plus à expérience 1 (fraction).
    precision_xp: [0.0, 2.0],
    /// Usure gagnée en moins à expérience 1 (fraction).
    resistance_xp: [0.0, 1.0],
    /// Rendement en plus au travail à expérience 1 (fraction).
    rendement_xp: [0.0, 2.0],
    /// Risque sanitaire partout, sans source.
    risque_fond: [0.0, 10.0],
    /// Risque sanitaire par corps dans la case de 100 m.
    risque_corps: [0.0, 10.0],
    /// Risque sanitaire par colon logé dans la case de 100 m, là où il n'y a pas d'eau courante : ses eaux usées.
    risque_eaux_usees: [0.0, 10.0],
    /// Part du risque d'une case qui déborde sur chacune de ses voisines.
    flou: [0.0, 0.125],
    /// Chance de tomber malade par heure, à risque 1, sans froid, ni faim ni fatigue.
    maladie_par_heure: [0.0, 1.0],
    /// Chance de tomber malade en étanchant sa soif d'eau non potable.
    maladie_eau: [0.0, 1.0],
    /// Température ressentie (°C) sous laquelle on a froid.
    temperature_froid: [-50.0, 40.0],
    /// Écart de température (°C) qui double la chance de tomber malade.
    echelle_froid: [0.1, 100.0],
    /// Part du froid qu'enlèvent les vêtements chauds.
    protection_vetements: [0.0, 1.0],
    /// Part du froid qu'enlèvent les couvertures.
    protection_couvertures: [0.0, 1.0],
    /// Part du froid et de la chaleur qu'enlève un abri (bâtiment, tente, abri modulaire).
    protection_abri: [0.0, 1.0],
    /// Part du froid qu'enlève un abri chauffé, au lieu de `protection_abri`.
    protection_chauffage: [0.0, 1.0],
    /// Bois brûlé par heure et par personne pour chauffer un abri (kg).
    bois_par_heure: [0.0, 100.0],
    /// Chance par heure de froid que des vêtements chauds soient usés, à remplacer.
    usure_vetements_par_heure: [0.0, 1.0],
    /// Chance par heure de froid qu'une couverture soit usée, à remplacer.
    usure_couvertures_par_heure: [0.0, 1.0],
    /// Température ressentie, humidité comprise (humidex, °C), au-dessus de laquelle on a chaud.
    temperature_chaude: [0.0, 60.0],
    /// Écart de température (°C) qui vaut une chaleur de 1.
    echelle_chaleur: [0.1, 100.0],
    /// Soif gagnée en plus à une chaleur de 1 (part).
    soif_chaleur: [0.0, 10.0],
    /// Fatigue gagnée en plus à une chaleur de 1 (part).
    fatigue_chaleur: [0.0, 10.0],
    /// Médicaments pour soigner un malade (kg).
    medicaments_maladie: [0.0, 100.0],
    /// Guérison d'un malade soigné (s).
    duree_guerison: [0.0, 2592000.0],
    /// Chance de mourir par heure d'un malade sans médicaments.
    mortalite_par_heure: [0.0, 1.0],
    /// Risque sanitaire en plus en manipulant les corps sans sac (hors équipes sanitaires).
    risque_decontamination: [0.0, 100.0],
    /// Corps ramassés par minute et par personne qui décontamine.
    debit_decontamination: [0.0, 100.0],
    /// Portée des soins d'un infirmier (m).
    rayon_soins: [0.0, 1000.0],
    /// Vitesse du délai avant la mort d'un blessé grave stabilisé par un infirmier, dans [0, 1].
    stabilisation: [0.0, 1.0],
    /// Matériel médical par heure pour stabiliser un blessé grave.
    materiel_stabilisation_par_heure: [0.0, 100.0],
    /// Explosion (G-05) : fluence (cal/cm²) qui tue un humain exposé (brûlures).
    brulure_mortelle: [0.1, 1000.0],
    /// Fluence (cal/cm²) qui blesse un humain exposé, sous la mortelle.
    brulure_blessure: [0.1, 1000.0],
    /// Surpression de crête (psi) qui tue un humain.
    souffle_mortel: [0.1, 1000.0],
    /// Surpression de crête (psi) qui blesse gravement un humain, sous la mortelle.
    souffle_blessure: [0.1, 1000.0],
    /// Surpression de crête (psi) qui blesse légèrement un humain, sous la grave : la distance de sécurité des tirs.
    souffle_leger: [0.1, 1000.0],
    /// Fluence (cal/cm²) qui enflamme un zombie exposé.
    brulure_zombie: [0.1, 1000.0],
    /// Marée (A-11) : une unité sans ordre quitte l'estran ce temps avant que la mer n'y vienne (s) ; 0 : jamais.
    avance_maree: [0.0, 21600.0],
    /// Profondeur d'eau où un humain à pied perd pied (m).
    profondeur_noyade: [0.0, 10.0],
    /// Temps qu'il y tient avant de se noyer (s).
    delai_noyade: [0.0, 21600.0],
    /// Feu (A-06, A-18) : une unité sans ordre s'écarte d'un feu plus proche que cela (m) ; 0 : jamais.
    distance_feu: [0.0, 200.0],
    /// Chance par seconde d'être brûlé, à pied dans une case en feu.
    risque_brulure: [0.0, 1.0],
    /// Visibilité (m) sous laquelle la fumée d'un incendie intoxique qui la respire à pied ; 0 : jamais.
    fumee_dense: [0.0, 1000.0],
    /// Chance par minute d'y être intoxiqué.
    risque_fumee: [0.0, 1.0],
    /// Portée des débris d'un bâtiment qui s'effondre, depuis ses murs (m).
    rayon_effondrement: [0.0, 100.0],
    /// Chance d'être blessé contre ses murs, nulle au bout de cette portée.
    risque_effondrement: [0.0, 1.0],
    /// Nuit (A-11) : piles usées par heure de nuit par une optique.
    piles_par_heure: [0.0, 100.0],
    /// Piles usées par heure de vol par les drones d'un télépilote, de jour comme de nuit.
    piles_drone_par_heure: [0.0, 100.0],
    /// Piles rechargées par heure, à l'arrêt là où il y a du courant.
    recharge_par_heure: [0.0, 100.0],
}

/// Ressources des règles de santé (identifiants d'objets `ressource`).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RessourcesSante {
    /// Ration consommée quand la faim passe le seuil.
    pub ration: String,
    /// Eau bue quand la soif passe le seuil (en litres).
    pub eau: String,
    /// Eau non potable, bue par qui a grand soif et n'a pas d'eau potable à portée : elle rend malade.
    pub eau_douteuse: String,
    /// Médicaments : malades, chirurgie.
    pub medicaments: String,
    /// Matériel médical : chirurgie, blessures légères.
    pub materiel: String,
    /// Vêtements chauds (un par personne).
    pub vetements: String,
    /// Couvertures (une par personne).
    pub couvertures: String,
    /// Bois : chauffe un abri quand il fait froid (en kilogrammes).
    pub bois: String,
    /// Corps : ce que ramasse la décontamination.
    pub corps: String,
    /// Sang et produits sanguins : chirurgie (en poches).
    pub sang: String,
    /// Batteries et piles : optiques de nuit, drones d'un télépilote.
    pub piles: String,
    /// Sacs mortuaires : un par corps ramassé.
    pub sacs: String,
}

/// Règles de santé, de moral et d'usure (A-16 à A-18) : un objet `sante` au plus dans le catalogue.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sante {
    /// Ressources consommées : `[sante.ressources]`.
    pub ressources: RessourcesSante,
    /// Paramètres : `[sante.parametres]`.
    pub parametres: ParametresSante,
}
