//! Unités amies (UNITS.md, D-01, D-02).
//!
//! Une entité par unité : elles sont des centaines, pas des millions comme les
//! zombies. Chaque unité porte :
//!
//! - [`Unite`] : identité, changements rares (numéro, type, formation, rang) ;
//! - [`Mobile`] : position, cap, vitesse, écrits à chaque tick ;
//! - [`Ordre`] : l'**état désiré**, que seul un ordre d'un joueur change ;
//! - [`Intention`] : ce que l'unité veut faire à ce tick.
//!
//! Comme un controller Kubernetes, l'unité compare à chaque tick l'état
//! observé à l'état désiré et agit pour s'en rapprocher (phase Decision) ;
//! l'état désiré reste en place une fois atteint : poussée hors de sa
//! position, l'unité y revient. Sans ordre, elle tient sa position (D-02).
//!
//! Les groupes du scénario sont déployés quand leur tile entre en service :
//! chaque membre sur la case praticable à pied la plus proche du point donné. Les colons mobilisés le sont
//! devant leur porte ([`recrues`]).
//!
//! Un ordre `Rejoindre` passe par un [`Trajet`] : l'itinéraire est calculé en
//! tâche de fond et repris à un tick fixé ([`trajet`]) ; l'unité suit ses pas
//! (à pied sur la grille, puis par la route, P-26) et attend sans bouger
//! pendant le calcul.
//!
//! Un ordre `Embarquer` l'envoie à une place autour d'un aéronef posé ou d'un
//! véhicule ; arrivée, elle demande à monter ([`crate::aeronefs`],
//! [`crate::vehicules`]). À bord, elle n'a plus de
//! [`Mobile`] : ni vue, ni tir, ni ordre, les zombies ne la voient pas ; elle
//! [`ABord`] note son aéronef. Au débarquement, elle retrouve le sol et tient.
//!
//! Un ordre `Entrer` (B-02) l'envoie devant la porte d'un bâtiment ; arrivée, elle y
//! entre s'il reste de la place ([`entrer`]), sinon elle attend devant. Entrée, elle
//! porte [`Dedans`] et se tient **devant la porte** ([`crate::tiles::terrain::Batiment::porte`]),
//! sans bouger : c'est là que les zombies la voient, par les fenêtres, et qu'elle tire,
//! tout autour ; un zombie qui arrive à la porte entre au lieu de mordre
//! ([`crate::zombies::batiments`]), et le combat à l'intérieur est auto-résolu chaque
//! seconde ([`combat::tirer_dedans`]). Un autre ordre que `Tenir` la fait sortir.
//!
//! Un **véhicule terrestre** est une unité dont le type a une motorisation : il
//! suit les mêmes ordres et les mêmes trajets (hors route à `vitesse_marche`,
//! sur la route jusqu'à `vitesse_course` et à la vitesse de sa classe
//! d'itinéraire), se déploie et se met en formation à l'écart de son type ; il
//! s'arrête réservoir vide ([`crate::vehicules::Carburant`]), n'embarque pas et
//! n'est pas mordu. Plusieurs véhicules envoyés au même point y vont en
//! **colonne**, en file ([`colonne`]) ; un véhicule en marche contourne les
//! véhicules arrêtés sur son chemin ([`evitement`]).
//!
//! Un ordre `Depanner` (dépanneurs seulement) ramène un véhicule immobilisé à l'atelier de
//! maintenance le plus proche ([`depannage`]) ; un véhicule remorqué ne roule pas de lui-même.
//!
//! Un ordre `Batir` (ou `Construire`, qui pose aussi des chantiers : la zone couvre
//! alors toute la pose) envoie les unités qui savent bâtir vers une zone ; chacune y
//! choisit un chantier ouvert : d'abord un chantier commencé qui n'a pas encore son
//! minimum de bâtisseurs, puis un qui n'en a pas encore le double, puis un chantier vide,
//! le plus proche à chaque fois, et va travailler au bord de son emprise ([`crate::constructions`]). Le chantier bâti, elle passe au
//! suivant ; il n'y en a plus, elle attend sur place qu'on en pose un autre dans la zone.
//!
//! **Réflexe d'écartement** (D-02) : une unité dans l'emprise d'un chantier, qui y tient
//! sa position ou y a son point d'arrivée, se range au bord le plus proche, hors des
//! autres constructions, et y tient ([`ecarter`], sur un [`crate::constructions::Degager`]).
//! Elle fuit aussi la mer qui monte ([`maree`]) et le feu qui approche ([`flammes`]).
//!
//! Un ordre `RemettreEnRoute` fait d'une épave un véhicule de la formation ([`remise`]), qu'un de ses passagers conduit
//! ([`conduite`]).
//!
//! Un ordre `Approvisionner` (D-03, véhicules logistiques) enchaîne sans fin le bilan
//! de ce qui manque aux chantiers de la zone ([`crate::logistique::chantiers::besoins_zone`]), le
//! trajet au dépôt le plus proche qui l'a, le chargement, le retour dans la zone et le
//! déchargement ; plus rien n'y manque, il tient.
//!
//! Un ordre `Charger` (D-03, véhicules logistiques seulement) passe par quatre
//! [`Etape`]s : rouler jusqu'au dépôt A, y charger, rouler jusqu'à B (un dépôt, un
//! point, ou une unité, suivie si elle bouge), y décharger ; puis le véhicule tient
//! sur place. Ce plugin fait avancer les étapes ; la manutention elle-même est à la
//! logistique ([`crate::logistique`]), qui annonce la fin d'une étape.
//!
//! **Réapprovisionnement** ([`combat`]) : une unité armée à l'arrêt à portée d'un dépôt
//! (ou d'un véhicule logistique arrêté près d'elle) refait la dotation de ses armes,
//! sans ordre, comme un véhicule fait le plein.
//!
//! Quand des cases se ferment (construction, gravats, arbres), les unités dont le
//! trajet y passe le refont ; quand il s'en ouvre, les unités proches aussi.
//!
//! Les unités au sol activent les tiles autour d'elles (A-13 ; la
//! désactivation viendra avec la sauvegarde des tiles).

mod abri;
mod binomes;
pub mod colonne;
pub mod combat;
pub mod conduite;
mod croisement;
pub mod depannage;
mod equipages;
pub mod evitement;
pub mod explosions;
pub mod flammes;
mod garnisons;
mod instantane;
mod instruction;
mod lances;
pub mod manutention;
pub mod maree;
mod morsures;
mod motorises;
pub mod numeros;
mod plateau;
pub mod postes;
mod ravitaillement;
mod recrues;
mod refuge;
pub mod remise;
pub mod traitement;
pub mod trajet;
pub mod travail;

use bevy::prelude::*;

use beta1_common::catalogue::{Colis, IdFormation, IdRessource, Remise, TypeConstruction};
use beta1_common::geo::{Pos, TileId, cap_radians};
use beta1_common::protocol::{Consigne, Destination, Obus, PhaseVol};

use crate::aeronefs::{Aeronef, Debarque, DemandeEmbarquement, Embarque, ParLeToit, Perdue, Vol};
use crate::app::{DT, Phase, Tick};
use crate::batiments::{self, Degats, FeuxBatiments};
use crate::catalogue::{Catalogue, GroupeInitial, IdUnite};
use crate::commandement::parcours::Marche;
use crate::constructions::zone::ZoneDeTravail;
use crate::constructions::{Construction, ECART_PLACE, Emprise, RAYON_ZONE, ponts};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::quais::{Quai, Quais, Rapatrie};
use crate::rampe::Rampe;
use crate::tiles::terrain::{P_EAU, a_pied, case};
use crate::tiles::{ActiverTile, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives};
use beta1_common::catalogue::MAX_MUNITIONS_ARME as MAX_MUNITIONS;
pub use binomes::Binomes;
pub use colonne::{Colonne, Gabarit, ProchaineColonne};
pub use combat::{Abattu, CoupsEnVol, Feu, TirEffectue, Tirs};
pub use conduite::SansConducteur;
pub use depannage::{Attelages, EtapeDepannage};
pub use garnisons::{Comptage, Garnisons};
pub use instruction::{Eleve, FinInstruction, Instruites, Promotion, Sorties, part_faite};
pub use morsures::{EquipageMordu, EquipagesMordus};
pub use motorises::Motorises;
pub use plateau::Place;
pub use postes::Postee;
pub use recrues::{Corps, Recrue, Recrutee};
pub use trajet::{DELAI_CHEMIN, MAX_LANCEMENTS, Planifications, Trajet};

/// Distance sous laquelle le point visé est atteint (m).
const ARRIVEE: f32 = 0.05;
/// Distance sous laquelle un pas intermédiaire est franchi (m).
const PASSAGE: f32 = 0.3;
/// Écartée de plus que cela de son point d'arrivée, l'unité refait son itinéraire (m).
const ECART_REPLANIFIER: f32 = 2.0;
/// Lissage de la vitesse observée (fraction par tick).
const LISSAGE: f32 = 0.25;
/// Rayon des places autour d'un aéronef où l'on attend pour embarquer (m).
const RAYON_EMBARQUEMENT: f32 = 8.0;
/// Rayon des places autour d'un véhicule terrestre où l'on attend pour embarquer (m).
const RAYON_VEHICULE: f32 = 5.0;
/// À moins de cela de sa place, l'unité demande à monter à bord (m) : avec
/// [`RAYON_EMBARQUEMENT`], elle est à portée de l'aéronef.
const PRES_DE_LA_PLACE: f32 = 6.0;
/// À moins de cela de la porte, l'unité entre dans le bâtiment (m).
const PRES_DE_LA_PORTE: f32 = 3.0;
/// Marge autour des constructions voisines où une place de travail ne se met pas (m).
const MARGE_PLACE: f32 = 0.5;
/// Période où un bâtisseur sans chantier en cherche un (ticks) : 1 s.
const PERIODE_CHANTIER: u64 = crate::app::secondes(1);
/// Distance au centre d'un dépôt sous laquelle un véhicule y est arrivé (m), dans son rayon.
const ARRIVEE_DEPOT: f32 = 30.0;
/// Distance d'un point de déchargement sous laquelle un véhicule y est arrivé (m).
const ARRIVEE_POINT: f32 = 5.0;
/// Distance d'une unité à ravitailler sous laquelle un véhicule s'arrête (m).
const ARRIVEE_UNITE: f32 = 15.0;
/// Une unité à ravitailler qui s'éloigne de plus que cela du but du véhicule le déplace (m).
const SUIVRE_UNITE: f32 = 20.0;
/// Distance à laquelle un véhicule qui tient un groupe ravitaillé le suit (m).
const ESCORTE: f32 = 60.0;

/// Identité d'une unité.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unite {
    /// Numéro unique dans le monde, dans l'ordre de création : il ordonne le hash d'état.
    pub numero: u32,
    /// Type (catalogue).
    pub genre: IdUnite,
    /// Numéro de sa formation (D-01 : un groupe, le plus souvent), dont elle est membre directe
    /// ([`crate::commandement`]).
    pub formation: u32,
    /// Rang dans l'ordre de commandement de sa formation : le plus petit des vivants commande.
    pub rang: u16,
}

/// Position et mouvement, mis à jour ensemble à chaque tick.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Mobile {
    /// Position.
    pub pos: Pos,
    /// Cap (radians, 0 vers l'est).
    pub cap: f32,
    /// Vitesse lissée (m/s), celle que voit un observateur.
    pub vitesse: [f32; 2],
}

/// État désiré de l'unité (D-02) : un seul ordre à la fois, le dernier l'emporte.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub enum Ordre {
    /// Tenir sa position et se défendre (sans ordre).
    #[default]
    Tenir,
    /// Rejoindre un point et y rester.
    Rejoindre {
        /// Point à rejoindre.
        but: Pos,
    },
    /// Rejoindre sa place près d'un aéronef posé, puis monter à bord.
    Embarquer {
        /// Numéro de l'aéronef.
        vehicule: u32,
        /// Place où attendre, près de lui.
        but: Pos,
    },
    /// Attendre sur une grève l'engin de débarquement qui la portera à un navire (G-06) : il l'appelle d'un ordre
    /// d'embarquer ([`crate::navettes::retour`]).
    Rembarquer {
        /// Numéro du navire.
        navire: u32,
        /// Sa place sur la grève.
        but: Pos,
    },
    /// Entrer dans un bâtiment (B-02) et y rester : rejoindre sa porte, puis entrer s'il
    /// reste de la place.
    Entrer {
        /// Tile qui possède le bâtiment.
        tile: TileId,
        /// Identifiant du bâtiment.
        batiment: u64,
        /// Devant la porte.
        but: Pos,
    },
    /// Bâtir les chantiers ouverts de la zone. L'état désiré est la zone ; le chantier visé et
    /// la place d'où l'on y travaille en découlent, et l'unité les choisit elle-même
    /// ([`choisir_chantiers`]).
    Batir {
        /// Centre de la zone.
        zone: Pos,
        /// Rayon de la zone (m) : [`RAYON_ZONE`], ou de quoi couvrir toute une ligne ou un plan.
        rayon: f32,
        /// Chantier visé.
        chantier: Option<u32>,
        /// Place de travail, au bord de son emprise.
        but: Option<Pos>,
    },
    /// Charger une ressource au dépôt `depot`, la porter à `vers` et l'y décharger (D-03).
    Charger {
        /// Dépôt où charger.
        depot: u32,
        /// Ressource.
        ressource: IdRessource,
        /// Quantité voulue ; 0 : le plein.
        quantite: f32,
        /// Où décharger.
        vers: Destination,
        /// Où en est l'ordre.
        etape: Etape,
        /// Point où il roule (étapes [`Etape::VersA`] et [`Etape::VersB`]).
        but: Option<Pos>,
        /// Tick de l'ordre (ou du tour de navette) : il distingue cet ordre d'un précédent.
        depuis: u64,
        /// Navette (ordre permanent, D-03) : recommencer sans fin.
        navette: bool,
    },
    /// Décontaminer la zone (A-16) : ramasser les corps et les porter en tas au centre. L'état
    /// désiré est la zone ; la case visée en découle, l'unité la choisit elle-même
    /// ([`choisir_corps`]).
    Decontaminer {
        /// Centre de la zone.
        zone: Pos,
        /// Centre de la case de 10 m où elle ramasse.
        but: Option<Pos>,
    },
    /// Mission de feu (D-02) : en batterie là où elle est, tirer `coups` coups dans le disque
    /// de centre `centre` et de rayon `rayon` ([`combat::tirer_indirect`]), puis tenir.
    MissionDeFeu {
        /// Centre de la zone.
        centre: Pos,
        /// Rayon de la zone (m).
        rayon: f32,
        /// Coups qui restent à tirer.
        coups: u16,
        /// Tick de l'ordre : la mise en batterie se compte depuis lui.
        depuis: u64,
        /// Genre des obus.
        obus: Obus,
    },
    /// Affectation à un incinérateur ou à une fosse commune (A-16) : une personne sanitaire cherche
    /// les corps de sa commune et les y porte un à un ; un véhicule qui a du fret est leur camion
    /// ([`traitement`]).
    TraiterCorps {
        /// Numéro du site (une construction).
        site: u32,
        /// Où en est l'ordre.
        etape: EtapeCorps,
        /// Point où elle va : une case de corps, le site, un camion, un point de collecte.
        but: Option<Pos>,
        /// Tick de l'ordre, puis du déchargement en cours : il distingue un déchargement d'un autre.
        depuis: u64,
    },
    /// S'instruire dans le camp où elle est, pour devenir membre d'une formation (G-06, A-18,
    /// [`instruction`]).
    Instruire {
        /// Modèle de la formation.
        modele: IdFormation,
    },
    /// Ordre permanent (D-03, 2026-12-13) : approvisionner les chantiers d'une zone.
    Approvisionner {
        /// Centre de la zone.
        zone: Pos,
        /// Rayon de la zone (m), comme pour [`Ordre::Batir`].
        rayon: f32,
        /// Dépôt où il charge (étapes [`EtapeAppro::VersDepot`] et [`EtapeAppro::Chargement`]).
        depot: Option<u32>,
        /// Où en est l'ordre.
        etape: EtapeAppro,
        /// Point où il roule ; `None` : il attend sur place.
        but: Option<Pos>,
        /// Tick du début de l'étape en cours : il distingue une manutention de la précédente.
        depuis: u64,
    },
    /// Ordre permanent (D-03) : tenir ravitaillé le groupe `groupe` depuis le dépôt `depot`.
    Ravitailler {
        /// Numéro du groupe (D-01).
        groupe: u32,
        /// Dépôt où charger.
        depot: u32,
        /// Où en est l'ordre.
        etape: EtapeRavitaillement,
        /// Point où il roule ; `None` : il attend sur place.
        but: Option<Pos>,
        /// Tick du dernier départ vers le dépôt : il distingue un chargement du précédent.
        depuis: u64,
    },
    /// Emballer une ressource d'un dépôt en caisses, sur palettes ou en conteneurs, ou la
    /// déballer (D-05).
    Emballer {
        /// Dépôt où travailler.
        depot: u32,
        /// Ressource.
        ressource: IdRessource,
        /// Quantité voulue ; 0 : tout.
        quantite: f32,
        /// Colis à faire ; `None` : déballer.
        colis: Option<Colis>,
        /// Où en est l'ordre.
        etape: EtapeTravail,
        /// Point où il roule.
        but: Option<Pos>,
        /// Tick de l'ordre : il distingue ce travail du précédent.
        depuis: u64,
    },
    /// Passer sa cargaison au véhicule `vers`, colis compris (D-05).
    Transvaser {
        /// Numéro du véhicule qui la reçoit.
        vers: u32,
        /// Où en est l'ordre.
        etape: EtapeTravail,
        /// Point où il roule.
        but: Option<Pos>,
        /// Tick de l'ordre.
        depuis: u64,
    },
    /// Éteindre le feu d'une zone (A-06) : l'état désiré est la zone, l'unité choisit elle-même les
    /// flammes et sa place ([`lances`]).
    Eteindre {
        /// Centre de la zone.
        zone: Pos,
        /// Place d'où les arroser ; `None` : elle y est, ou n'a plus d'eau.
        but: Option<Pos>,
    },
    /// Dépanner le véhicule `vehicule` : l'atteler et le ramener à l'atelier ([`depannage`]).
    Depanner {
        /// Numéro du véhicule.
        vehicule: u32,
        /// Où en est l'ordre.
        etape: EtapeDepannage,
        /// Point où il roule ; `None` : pas encore choisi, ou il attelle sur place.
        but: Option<Pos>,
        /// Tick du début de l'étape.
        depuis: u64,
    },
    /// Remettre en route une épave ([`remise`]), puis monter à bord du véhicule qu'elle redevient.
    RemettreEnRoute {
        /// Où elle est.
        pos: Pos,
        /// Son rang dans sa tile.
        epave: u32,
        /// Place de l'unité autour d'elle ; `None` : pas encore choisie.
        but: Option<Pos>,
        /// Ticks du début et de la fin de son travail ; `None` : elle n'y travaille pas.
        travail: Option<(u64, u64)>,
    },
    /// Monter à une tour de guet et y rester ([`postes`]).
    Poster {
        /// Numéro de la tour (une construction).
        construction: u32,
        /// Place à son pied, d'où l'on y monte.
        but: Pos,
    },
    /// Réflexe ([`ravitaillement`]) : à court, elle va se refaire à un dépôt, puis revient à sa place.
    SeRavitailler {
        /// Numéro du dépôt.
        depot: u32,
        /// Place au dépôt.
        but: Pos,
        /// Où elle reviendra.
        place: Pos,
    },
}

/// Étapes d'un ordre [`Ordre::Emballer`] ou [`Ordre::Transvaser`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtapeTravail {
    /// Il roule jusqu'au dépôt ou au véhicule.
    EnRoute = 0,
    /// Il travaille, à l'arrêt.
    Travail = 1,
}

/// Étapes d'un ordre [`Ordre::Ravitailler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtapeRavitaillement {
    /// Il suit le groupe à distance, et s'en approche quand il en a besoin (dépôt mobile).
    Suivre = 0,
    /// Il roule jusqu'au dépôt.
    VersDepot = 1,
    /// Il charge, à l'arrêt.
    Chargement = 2,
}

/// Étapes d'un ordre [`Ordre::Approvisionner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtapeAppro {
    /// Il fait le bilan de ce qui manque à la zone, sur place, une fois par seconde.
    Bilan = 0,
    /// Il roule jusqu'au dépôt.
    VersDepot = 1,
    /// Il charge, à l'arrêt.
    Chargement = 2,
    /// Il roule jusqu'à la zone.
    VersZone = 3,
    /// Il décharge, à l'arrêt.
    Dechargement = 4,
}

/// Étapes d'un ordre [`Ordre::TraiterCorps`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtapeCorps {
    /// Une personne va chercher un corps.
    Cherche = 0,
    /// Une personne porte un corps au point de dépôt.
    Porte = 1,
    /// Un camion va à son point de collecte, ou y attend d'être chargé.
    Collecte = 2,
    /// Un camion rentre au site.
    Retour = 3,
    /// Un camion décharge au site.
    Dechargement = 4,
}

/// Étapes d'un ordre [`Ordre::Charger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Etape {
    /// Il roule jusqu'au dépôt où charger.
    VersA = 0,
    /// Il charge, à l'arrêt.
    Chargement = 1,
    /// Il roule jusqu'à la destination.
    VersB = 2,
    /// Il décharge, à l'arrêt.
    Dechargement = 3,
}

impl Ordre {
    /// Point visé par l'ordre, s'il en a un.
    pub fn but(&self) -> Option<Pos> {
        match *self {
            Ordre::Tenir | Ordre::MissionDeFeu { .. } | Ordre::Instruire { .. } => None,
            Ordre::Rejoindre { but } | Ordre::Embarquer { but, .. } | Ordre::Rembarquer { but, .. } => Some(but),
            Ordre::Entrer { but, .. } | Ordre::Poster { but, .. } | Ordre::SeRavitailler { but, .. } => Some(but),
            Ordre::Batir { but, .. } | Ordre::Decontaminer { but, .. } | Ordre::Eteindre { but, .. } => but,
            Ordre::Charger { etape: Etape::VersA | Etape::VersB, but, .. } => but,
            Ordre::Charger { .. } => None,
            Ordre::Ravitailler { but, .. } | Ordre::TraiterCorps { but, .. } | Ordre::Approvisionner { but, .. } => but,
            Ordre::Emballer { but, .. } | Ordre::Transvaser { but, .. } | Ordre::Depanner { but, .. } => but,
            Ordre::RemettreEnRoute { but, .. } => but,
        }
    }
}

/// Point que l'unité veut rejoindre : sa fuite si elle se débande (A-18), sinon le but de son ordre.
pub fn but_voulu(ordre: &Ordre, sante: Option<&crate::sante::Sante>) -> Option<Pos> {
    match sante.and_then(|s| s.debandade) {
        Some(fuite) => Some(fuite),
        None => ordre.but(),
    }
}

/// Unité à bord d'un aéronef, d'un véhicule ou d'un navire : elle n'a plus de [`Mobile`].
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ABord {
    /// Numéro de l'aéronef, du véhicule ou du navire.
    pub vehicule: u32,
}

/// Unité entrée dans un bâtiment (B-02) : elle se tient devant sa porte, sans bouger.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dedans {
    /// Tile qui possède le bâtiment.
    pub tile: TileId,
    /// Identifiant du bâtiment.
    pub batiment: u64,
}

/// Unité ni entrée dans un bâtiment, ni postée en haut d'une tour.
pub(crate) type AuSol = (Without<Dedans>, Without<Postee>);

/// Ce que l'unité fait à ce tick, décidé en phase Decision.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Intention {
    /// Vitesse voulue (m/s).
    pub vitesse: [f32; 2],
}

/// Ordre d'un joueur (D-02), appliqué en phase Entrees : il remplace l'ordre en cours.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OrdreJoueur {
    /// Auteur : la connexion qui l'a envoyé (0 : le serveur lui-même, un réflexe, un essai) ; seule
    /// la réponse à une pose ([`crate::constructions::PoseJugee`]) s'en sert, jamais la simulation.
    pub origine: u64,
    /// Numéros des unités, croissants.
    pub unites: Vec<u32>,
    /// Consigne.
    pub consigne: Consigne,
}

/// Unité mordue : elle devient zombie au tick `au`, et continue d'ici là (ZOMBIES.md).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mordue {
    /// Tick de la morsure.
    pub depuis: u64,
    /// Tick de la zombification.
    pub au: u64,
    /// Type du zombie qu'elle deviendra.
    pub genre: crate::catalogue::IdZombie,
}

/// Pertes (zombification) : le plugin des zombies relève les nouveaux zombies après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pertes;

/// Réflexes qui donnent un ordre (phase Entrees), avant ceux des joueurs.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reflexes;

/// Réception des ordres des joueurs (réseau) : l'application des ordres se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReceptionOrdres;

/// Morts de blessures ou de maladie, réaffectations (A-18) : en phase Nettoyage.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Deceder;

/// Embarquements, débarquements et entrées dans les bâtiments (phase Nettoyage).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Embarquements;

/// Déploiement des groupes du scénario : qui numérote après eux se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Deploiement;

/// Ce que les explosions font aux humains, là où ils sont ([`explosions`]) : ce qui les porte en est touché après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Victimes;

/// Déplacement des unités (phase Mouvement) : qui lit leur position se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Deplacement;

/// Écart entre deux places d'une formation (m).
pub const ECART_FORMATION: f32 = 3.0;

/// Groupes du scénario pas encore déployés : (numéro du groupe, groupe).
#[derive(Resource, Debug, Clone, Default)]
pub struct GroupesEnAttente(pub Vec<(u32, GroupeInitial)>);

/// Prochain numéro d'unité ou d'aéronef (une seule suite : les ordres les désignent de la même façon).
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct ProchaineUnite(pub u32);

/// Plugin des unités.
pub struct UnitesPlugin;

impl Plugin for UnitesPlugin {
    fn build(&self, app: &mut App) {
        instantane::inscrire(app);
        maree::brancher(app);
        flammes::brancher(app);
        lances::brancher(app);
        ravitaillement::brancher(app);
        recrues::brancher(app);
        remise::brancher(app);
        instruction::brancher(app);
        garnisons::brancher(app);
        numeros::brancher(app);
        // Les groupes à déployer viennent de l'organigramme du départ (posé par l'`App`).
        app.init_resource::<GroupesEnAttente>()
            .init_resource::<ProchaineUnite>()
            .init_resource::<ProchaineColonne>()
            .init_resource::<Planifications>()
            .init_resource::<trajet::EnAttente>()
            .init_resource::<trajet::EnLecture>()
            .init_resource::<Attelages>()
            .init_resource::<SansConducteur>()
            .init_resource::<EquipagesMordus>()
            .init_resource::<Motorises>()
            .init_resource::<Binomes>()
            .add_message::<OrdreJoueur>()
            .add_message::<traitement::CorpsApportes>()
            .add_systems(FixedUpdate, relever_marches.in_set(crate::commandement::parcours::Releve))
            // Les réflexes écrivent leurs ordres avant ceux des joueurs : tous les lecteurs les suivent.
            .add_systems(
                FixedUpdate,
                (motorises::mener, abri::abriter, morsures::descendre)
                    .chain()
                    .in_set(Phase::Entrees)
                    .in_set(Reflexes)
                    .before(ReceptionOrdres),
            )
            .add_systems(FixedUpdate, motorises::noter.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                affecter.in_set(Phase::Entrees).in_set(ReceptionOrdres).after(crate::commandement::Decomposition),
            )
            .add_systems(
                FixedUpdate,
                appliquer_ordres
                    .in_set(Phase::Entrees)
                    .after(ReceptionOrdres)
                    .after(crate::constructions::OrdresDeChantier),
            )
            .add_systems(FixedUpdate, depannage::deteler.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                combat::demander_munitions
                    .in_set(Phase::Logistique)
                    .after(crate::constructions::DemandesChantiers)
                    .before(crate::logistique::Service),
            )
            .add_systems(
                FixedUpdate,
                combat::recevoir_munitions.in_set(Phase::Logistique).after(crate::logistique::Service),
            )
            // Qui travaille, avant le ramassage des corps et les travaux des chantiers.
            .add_systems(
                FixedUpdate,
                travail::signaler
                    .in_set(Phase::Logistique)
                    .before(crate::corps::Ramassage)
                    .before(crate::constructions::Travaux),
            )
            .add_systems(FixedUpdate, deployer.in_set(Phase::Tiles).after(MiseEnService).in_set(Deploiement))
            .add_systems(
                FixedUpdate,
                (
                    trajet::replanifier,
                    trajet::replanifier_coupures,
                    suivre_logistique,
                    manutention::suivre,
                    depannage::suivre,
                    remise::suivre,
                    choisir_chantiers,
                    choisir_corps,
                    ecarter,
                    traitement::traiter,
                    trajet::planifier,
                    colonne::ranger,
                    conduite::relever,
                    reconcilier,
                    colonne::suivre,
                    evitement::eviter,
                    croisement::regler,
                )
                    .chain()
                    .in_set(Phase::Decision)
                    .before(crate::aeronefs::Pilotage),
            )
            .add_systems(FixedUpdate, (avancer, depannage::tirer).chain().in_set(Phase::Mouvement).in_set(Deplacement))
            .add_message::<Abattu>()
            .add_message::<combat::Enflamme>()
            .add_message::<TirEffectue>()
            .add_message::<combat::Impact>()
            .add_message::<combat::Rearmement>()
            .init_resource::<combat::CoupsEnVol>()
            .add_systems(
                FixedUpdate,
                (binomes::former, combat::tirer, combat::tirer_dedans, combat::tirer_indirect, combat::arriver)
                    .chain()
                    .in_set(Phase::Combat)
                    .in_set(Tirs),
            )
            .add_systems(FixedUpdate, morsures::encaisser.in_set(Phase::Combat).after(crate::zombies::chasse::Contacts))
            .add_systems(FixedUpdate, explosions::victimes.in_set(crate::explosions::Effets).in_set(Victimes))
            .add_systems(FixedUpdate, morsures::zombifier.in_set(Phase::Nettoyage).in_set(Pertes))
            .add_systems(
                FixedUpdate,
                (deceder, reaffecter, instruction::promouvoir, equipages::embarquer)
                    .chain()
                    .in_set(Phase::Nettoyage)
                    .in_set(Deceder)
                    .after(Pertes)
                    .before(crate::corps::Comptage),
            )
            .add_systems(
                FixedUpdate,
                (monter, transborder, descendre, perdre, entrer, postes::suivre, activer_autour)
                    .chain()
                    .in_set(Phase::Nettoyage)
                    .in_set(Embarquements)
                    .after(Deceder),
            );
    }
}

/// Tiles où le scénario place des groupes (à terre) : à activer dès le départ.
pub fn tiles_des_groupes<'a>(groupes: impl IntoIterator<Item = &'a GroupeInitial>) -> Vec<TileId> {
    groupes.into_iter().filter(|g| g.navire.is_none()).map(|g| g.position.tile).collect()
}

/// Change la formation des unités détachées ou rattachées (D-01), à la demande du commandement.
fn affecter(mut lus: MessageReader<crate::commandement::Affectation>, mut unites: Query<&mut Unite>) {
    let a: std::collections::BTreeMap<u32, (u32, u16)> = lus.read().map(|a| (a.unite, (a.formation, a.rang))).collect();
    if a.is_empty() {
        return;
    }
    for mut u in &mut unites {
        if let Some(&(formation, rang)) = a.get(&u.numero) {
            u.formation = formation;
            u.rang = rang;
        }
    }
}

/// Déploie les groupes dont la tile vient d'entrer en service, dans l'ordre du scénario.
fn deployer(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    navires: Res<crate::navires::NumerosNavires>,
    mut attente: ResMut<GroupesEnAttente>,
    mut prochain: ResMut<ProchaineUnite>,
    mut commands: Commands,
) {
    if attente.0.is_empty() {
        return;
    }
    let mut restants = Vec::new();
    let mut embarquees: std::collections::BTreeMap<u32, (usize, usize)> = std::collections::BTreeMap::new();
    for (numero, g) in std::mem::take(&mut attente.0) {
        // À bord d'un navire : sans position, dès que le navire a son numéro.
        if let Some(i) = g.navire {
            let Some(navire) = navires.0.get(usize::from(i)).copied().flatten() else {
                restants.push((numero, g));
                continue;
            };
            let cap = cap_radians(g.cap);
            for (rang, &genre) in g.membres.iter().enumerate() {
                let Some(t) = catalogue.unite(genre) else { continue };
                let unite = Unite { numero: prochain.0, genre, formation: numero, rang: rang as u16 };
                prochain.0 += 1;
                let a_bord = ABord { vehicule: navire };
                let mut e = commands.spawn((unite, a_bord, Ordre::Tenir, Intention::default(), Trajet::default()));
                if !t.armes.is_empty() {
                    e.insert(Feu::new(t.armes.iter().map(|d| d.coups), cap));
                }
            }
            let x = embarquees.entry(navire).or_default();
            *x = (x.0 + 1, x.1 + g.membres.len());
            continue;
        }
        let Some(tile) = actives.0.get(&g.position.tile).and_then(|&e| tiles.get(e).ok()) else {
            restants.push((numero, g));
            continue;
        };
        // Des véhicules : à leur écart les uns des autres.
        let ecart = g.membres.iter().map(|&m| ecart(&catalogue, m)).fold(0.0f32, f32::max);
        let places = crate::tiles::terrain::places_espacees(&tile.terrain, g.position, g.membres.len(), ecart, g.cap);
        // Le cap du scénario, en radians depuis l'est (celui du protocole et de l'emprise).
        let cap = cap_radians(g.cap);
        for (rang, (&genre, pos)) in g.membres.iter().zip(places).enumerate() {
            if catalogue.unite(genre).is_none() {
                continue;
            }
            let unite = Unite { numero: prochain.0, genre, formation: numero, rang: rang as u16 };
            prochain.0 += 1;
            let mobile = Mobile { pos, cap, vitesse: [0.0; 2] };
            let mut e = commands.spawn((unite, mobile, Ordre::Tenir, Intention::default(), Trajet::default()));
            if let Some(t) = catalogue.unite(genre).filter(|t| !t.armes.is_empty()) {
                e.insert(Feu::new(t.armes.iter().map(|d| d.coups), mobile.cap));
            }
        }
        info!(
            "formation {numero} : {} unités déployées en ({}, {})",
            g.membres.len(),
            g.position.tile.ix,
            g.position.tile.iy
        );
    }
    for (navire, (formations, unites)) in embarquees {
        info!(numero = navire, "navire : {unites} unités à bord, de {formations} formations");
    }
    attente.0 = restants;
}

/// Écart d'un type d'unité en formation : celui de sa motorisation, ou [`ECART_FORMATION`].
fn ecart(catalogue: &Catalogue, genre: IdUnite) -> f32 {
    catalogue.unite(genre).and_then(|t| t.vehicule.as_ref()).map_or(ECART_FORMATION, |v| v.ecart)
}

/// Le type d'unité est un véhicule logistique : il a du fret (D-03).
fn a_du_fret(catalogue: &Catalogue, genre: IdUnite) -> bool {
    catalogue.unite(genre).and_then(|t| t.vehicule.as_ref()).is_some_and(|v| v.fret.is_some())
}

/// Cases de l'anneau carré de rayon `r`, dans un ordre fixe (celui de la formation de départ).
pub use beta1_common::formation::anneau;

/// Écart entre l'emprise d'un chantier et la place où s'y range une unité qui s'en écarte (m),
/// en plus de sa demi-longueur.
const ECART_DEGAGER: f32 = 1.5;

/// Passage de la case de `p` ; `None` hors des tiles actives.
fn passage(actives: &TilesActives, terrains: &Query<&TileActive>, p: Pos) -> Option<u8> {
    let p = p.normalized();
    let t = actives.0.get(&p.tile).and_then(|&e| terrains.get(e).ok())?;
    t.terrain.passage.get(case(p.local)?).copied()
}

/// On marche sur la case de `p` : ni bâtiment, ni eau, ni construction ; oui hors des tiles actives.
fn praticable(actives: &TilesActives, terrains: &Query<&TileActive>, p: Pos) -> bool {
    passage(actives, terrains, p).is_none_or(a_pied)
}

/// Réflexe d'écartement (D-02, CONSTRUCTIONS.md) : une unité dans l'emprise d'un chantier
/// ([`crate::constructions::Degager`]), qui y tient sa position ou y a son point d'arrivée, va
/// tenir à la place libre la plus proche autour de l'emprise : hors des autres constructions,
/// sur une case où l'on marche. Les autres (en route, au travail) passent leur chemin.
fn ecarter(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<crate::constructions::Degager>,
    constructions: Query<&Construction>,
    (actives, terrains): (Res<TilesActives>, Query<&TileActive>),
    mut unites: Query<(&Unite, &Mobile, &mut Ordre), AuSol>,
) {
    let mut liste: Vec<crate::constructions::Degager> = lus.read().copied().collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|d| d.chantier);
    // On ne s'écarte pas dans une autre construction ; sur un pont du génie, si : il se replie de proche en proche.
    let ferme = |t: &&TypeConstruction| !t.par_dessus() && t.pont.is_none();
    let emprises: Vec<Emprise> = constructions
        .iter()
        .filter_map(|c| catalogue.construction(c.genre).filter(ferme).map(|t| Emprise::de(t, c.pos, c.cap)))
        .collect();
    for d in liste {
        let voisines: Vec<&Emprise> = emprises.iter().filter(|e| e.centre.distance(d.emprise.centre) < 80.0).collect();
        for (u, m, mut o) in &mut unites {
            let gabarit = Gabarit::de(&catalogue, u.genre);
            if !travail::gene(&d.emprise, m.pos, m.cap, gabarit) {
                continue;
            }
            let reste = match *o {
                Ordre::Tenir => true,
                Ordre::Rejoindre { but } => travail::gene(&d.emprise, but, m.cap, gabarit),
                _ => false,
            };
            if !reste {
                continue;
            }
            let demi = gabarit.map_or(0.5, |g| g.longueur.max(g.largeur) / 2.0);
            let ecart = ECART_DEGAGER + demi;
            let place = d
                .emprise
                .places(ecart)
                .into_iter()
                .filter(|p| !voisines.iter().any(|e| e.contient(*p, demi)) && praticable(&actives, &terrains, *p))
                .min_by(|a, b| m.pos.distance(*a).total_cmp(&m.pos.distance(*b)))
                .unwrap_or_else(|| d.emprise.place(m.pos, 2.0 * ecart));
            debug!(numero = u.numero, "unité : s'écarte du chantier {}", d.chantier);
            *o = Ordre::Rejoindre { but: place };
        }
    }
}

/// Où se placer pour monter à bord.
#[derive(Debug, Clone, Copy)]
enum Abord {
    /// Autour d'un aéronef posé ou d'un véhicule : centre et rayon d'un cercle ; la rampe où montent les
    /// véhicules, s'il en a une.
    Cercle(Pos, f32, Option<Rampe>),
    /// Sur la terre ferme d'un port ou d'une gare, devant un navire ou un train.
    Quai(Pos),
    /// Sous un hélicoptère au treuil.
    Treuil(Pos),
}

impl Abord {
    /// Place de l'unité de ce rang parmi `n` : en cercle, ou en `carre` dans le port, là où le sol est `libre`.
    fn place(self, (rang, n): (usize, usize), carre: &mut colonne::Carre, libre: impl Fn(Pos) -> bool) -> Pos {
        match self {
            Abord::Cercle(centre, rayon, _) => {
                let angle = std::f32::consts::TAU * rang as f32 / n as f32;
                centre.offset([rayon * angle.cos(), rayon * angle.sin()])
            }
            Abord::Quai(centre) | Abord::Treuil(centre) => {
                Some(carre.prochaine(centre)).filter(|p| libre(*p)).unwrap_or(centre)
            }
        }
    }

    /// Où y monte le véhicule de ce rang ; `None` : il ne peut pas.
    fn vehicule(self, rang: usize) -> Option<Pos> {
        match self {
            Abord::Cercle(.., rampe) => rampe.map(|r| r.place(rang)),
            Abord::Quai(terre) => Some(terre),
            Abord::Treuil(_) => None,
        }
    }

    /// Au treuil, juste au-dessus du bâtiment dont la porte est en `porte` : on y monte par le toit, sans en sortir.
    fn par_le_toit(self, porte: Pos) -> bool {
        matches!(self, Abord::Treuil(p) if p.distance(porte) < PRES_DE_LA_PORTE)
    }
}

/// Où monter à bord de l'aéronef, du véhicule, du navire ou du train de ce numéro ; `None` : on ne le peut pas maintenant.
fn abords(
    vehicule: u32,
    (catalogue, quais): (&Catalogue, &Quais),
    aeronefs: &Query<(&Aeronef, &Vol)>,
    vehicules: &Query<(&Unite, &Mobile), With<crate::vehicules::Passagers>>,
) -> Option<Abord> {
    if let Some(q) = quais.a_quai.get(&vehicule) {
        return q.terre.map(Abord::Quai);
    }
    let aeronef = aeronefs.iter().find(|(a, _)| a.numero == vehicule).and_then(|(a, v)| match v.phase {
        PhaseVol::Pose => {
            // Par la rampe d'une soute, ou à l'élingue.
            let t = catalogue.aeronef(a.genre).filter(|t| t.soute.is_some() || t.elingue.is_some());
            Some(Abord::Cercle(v.pos, RAYON_EMBARQUEMENT, t.map(|t| Rampe::de(v.pos, v.cap, t.longueur))))
        }
        PhaseVol::Treuil => Some(Abord::Treuil(v.pos)),
        _ => None,
    });
    let roulant = || vehicules.iter().find(|(u, _)| u.numero == vehicule);
    aeronef.or_else(|| roulant().map(|(_, m)| Abord::Cercle(m.pos, RAYON_VEHICULE, None)))
}

/// Porte du bâtiment `batiment` de la tile `tile`, si elle est active et l'a.
fn porte(actives: &TilesActives, terrains: &Query<&TileActive>, tile: TileId, batiment: u64) -> Option<Pos> {
    let t = terrains.get(*actives.0.get(&tile)?).ok()?;
    Some(Pos { tile, local: t.terrain.batiment(batiment)?.porte })
}

/// L'ordre d'une unité entrée dans le bâtiment `d`, quand elle reçoit `nouveau` à la place d'`ancien` :
/// tenir, entrer dans ce même bâtiment, ou embarquer `par_le_toit`, c'est y rester ; `None` : elle en sort.
fn rester(d: &Dedans, ancien: Ordre, nouveau: Ordre, par_le_toit: bool) -> Option<Ordre> {
    let ici = |o: Ordre| matches!(o, Ordre::Entrer { tile, batiment, .. } if (tile, batiment) == (d.tile, d.batiment));
    match nouveau {
        Ordre::Tenir if ici(ancien) => Some(ancien),
        Ordre::Tenir => Some(Ordre::Tenir),
        Ordre::Embarquer { .. } if par_le_toit => Some(nouveau),
        _ => ici(nouveau).then_some(nouveau),
    }
}

/// Donne l'ordre `nouveau` à une unité (à bord `par_le_toit` ?) : elle sort du bâtiment où elle est, sauf s'il l'y laisse
/// ([`rester`]), et quitte sa colonne pour la `colonne`, s'il y en a une.
fn donner(
    commands: &mut Commands,
    (e, ordre, dedans): (Entity, &mut Mut<Ordre>, Option<&Dedans>),
    (nouveau, par_le_toit): (Ordre, bool),
    colonne: Option<u32>,
) {
    let reste = dedans.map(|d| rester(d, **ordre, nouveau, par_le_toit));
    if reste == Some(None) {
        commands.entity(e).remove::<Dedans>();
    }
    match colonne {
        Some(numero) => commands.entity(e).insert(Colonne { numero, rang: colonne::NON_RANGE }),
        None => commands.entity(e).remove::<Colonne>(),
    };
    ordre.set_if_neq(reste.flatten().unwrap_or(nouveau));
}

/// Applique les ordres reçus, dans l'ordre de réception ; numéros inconnus ignorés,
/// unités à bord aussi. Plusieurs unités à pied envoyées au même point s'y placent
/// en formation, par numéro croissant : en carré, le premier au centre du premier
/// rang (vers le nord). Plusieurs véhicules y vont en colonne, la tête au point
/// visé ([`colonne`]) ; l'infanterie qui les accompagne se forme alors au sud, à
/// l'écart de la colonne. Pour embarquer, sous l'hélicoptère au treuil, en cercle autour de l'aéronef posé ou
/// du véhicule, ou dans le port d'un navire, la gare d'un train ([`Abord`]) ; un véhicule n'embarque que là, ou par la
/// rampe d'un avion.
/// Une unité qui reçoit un ordre quitte sa colonne.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn appliquer_ordres(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    depots: crate::logistique::Depots,
    mut lus: MessageReader<OrdreJoueur>,
    mut unites: Query<(Entity, &Unite, &mut Ordre, Option<&Dedans>, &Mobile)>,
    (actives, terrains, constructions): (Res<TilesActives>, Query<&TileActive>, Query<&Construction>),
    (aeronefs, quais): (Query<(&Aeronef, &Vol)>, Res<Quais>),
    vehicules: Query<(&Unite, &Mobile), With<crate::vehicules::Passagers>>,
    mut colonnes: ResMut<ProchaineColonne>,
    mut commands: Commands,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<(Entity, &Unite, Mut<Ordre>, Option<&Dedans>, &Mobile)> = unites.iter_mut().collect();
    let index: std::collections::BTreeMap<u32, usize> =
        liste.iter().enumerate().map(|(k, (_, u, ..))| (u.numero, k)).collect();
    // Groupe de chaque unité au sol (ordre Ravitailler).
    let groupes: std::collections::BTreeMap<u32, u32> =
        liste.iter().map(|(_, u, ..)| (u.numero, u.formation)).collect();
    for o in ordres {
        let mut connues: Vec<usize> = o.unites.iter().filter_map(|n| index.get(n).copied()).collect();
        let abord = match o.consigne {
            Consigne::Embarquer { vehicule } => abords(vehicule, (&catalogue, &quais), &aeronefs, &vehicules),
            _ => None,
        };
        // Un véhicule ne monte que sur un navire ou un train, à quai, ou dans un avion qui a une soute pour lui.
        if abord.is_some_and(|x| x.vehicule(0).is_none()) {
            connues.retain(|&k| !catalogue.est_vehicule(liste[k].1.genre));
        }
        let n = connues.len();
        let (a_pied, roulants): (Vec<usize>, Vec<usize>) =
            connues.iter().partition(|&&k| !catalogue.est_vehicule(liste[k].1.genre));
        // Colonne : plusieurs véhicules envoyés au même point.
        let en_colonne = matches!(o.consigne, Consigne::Rejoindre { .. } | Consigne::Rembarquer { .. });
        let colonne = (en_colonne && roulants.len() > 1).then(|| {
            colonnes.0 += 1;
            colonnes.0
        });
        let genres = |rangs: &[usize]| rangs.iter().map(|&k| liste[k].1.genre).collect::<Vec<IdUnite>>();
        let mut carre = colonne::Carre::new(&catalogue, &genres(&a_pied), &genres(&roulants));
        let zone = ZoneDeTravail::de(&o.consigne, &catalogue, &constructions);
        for (rang, k) in connues.into_iter().enumerate() {
            let vehicule = catalogue.est_vehicule(liste[k].1.genre);
            let nouveau = match o.consigne {
                Consigne::Tenir => Ordre::Tenir,
                Consigne::Rejoindre { but } if vehicule => Ordre::Rejoindre { but },
                Consigne::Rejoindre { but } => Ordre::Rejoindre { but: carre.prochaine(but) },
                Consigne::Rembarquer { navire, plage } => {
                    Ordre::Rembarquer { navire, but: if vehicule { plage } else { carre.prochaine(plage) } }
                }
                Consigne::Embarquer { vehicule: porteur } => {
                    let Some(abord) = abord else { continue };
                    let libre = |p| praticable(&actives, &terrains, p);
                    let but = roulants.iter().position(|&x| x == k).and_then(|rang| abord.vehicule(rang));
                    let but = but.unwrap_or_else(|| abord.place((rang, n), &mut carre, libre));
                    Ordre::Embarquer { vehicule: porteur, but }
                }
                Consigne::Construire { .. } | Consigne::Batir { .. } | Consigne::Demonter { .. } => {
                    let zone = zone.as_ref().filter(|z| z.emploie(&catalogue, liste[k].1.genre));
                    let Some(z) = zone else { continue };
                    Ordre::Batir { zone: z.centre, rayon: z.rayon, chantier: None, but: None }
                }
                Consigne::Decontaminer { zone } => {
                    if vehicule {
                        continue;
                    }
                    Ordre::Decontaminer { zone, but: None }
                }
                Consigne::TraiterCorps { site } => {
                    let t = catalogue.unite(liste[k].1.genre);
                    let Some(ordre) = traitement::affecter(site, t, *liste[k].2, tick.0) else { continue };
                    ordre
                }
                Consigne::Approvisionner { .. }
                | Consigne::Ravitailler { .. }
                | Consigne::Charger { .. }
                | Consigne::Emballer { .. }
                | Consigne::Deballer { .. }
                | Consigne::Transvaser { .. } => {
                    let u = liste[k].1;
                    let ordre =
                        manutention::ordre(&o.consigne, zone.as_ref(), &catalogue, u, &groupes, &depots, tick.0);
                    let Some(ordre) = ordre else { continue };
                    ordre
                }
                Consigne::Depanner { .. } | Consigne::Deteler | Consigne::RemettreEnRoute { .. } => {
                    let remorque = || depannage::ordre(&o.consigne, &catalogue, liste[k].1, tick.0);
                    let Some(ordre) = remise::ordre(&o.consigne, vehicule).or_else(remorque) else { continue };
                    ordre
                }
                Consigne::Eteindre { zone } if lances::lance(&catalogue, liste[k].1.genre).is_some() => {
                    Ordre::Eteindre { zone, but: None }
                }
                Consigne::Entrer { tile, batiment } => {
                    let (false, Some(but)) = (vehicule, porte(&actives, &terrains, tile, batiment)) else { continue };
                    Ordre::Entrer { tile, batiment, but }
                }
                Consigne::Poster { construction } if !vehicule => {
                    let libre = |p| praticable(&actives, &terrains, p);
                    let pied = postes::pied(construction, liste[k].4.pos, (&catalogue, &constructions), libre);
                    let Some(but) = pied else { continue };
                    Ordre::Poster { construction, but }
                }
                Consigne::MissionDeFeu { centre, rayon, coups, obus } => {
                    if !combat::a_portee_de_mission(&catalogue, liste[k].1.genre, (liste[k].4.pos, centre), obus) {
                        continue;
                    }
                    Ordre::MissionDeFeu { centre, rayon: f32::from(rayon), coups, depuis: tick.0, obus }
                }
                Consigne::Debarquer
                | Consigne::Patrouiller(_)
                | Consigne::Parcourir(_)
                | Consigne::Frapper { .. }
                | Consigne::Larguer { .. }
                | Consigne::Detacher
                | Consigne::Rattacher { .. }
                | Consigne::NavetteLargage { .. }
                | Consigne::Transborder { .. }
                | Consigne::Reprendre { .. }
                | Consigne::Fret(_)
                | Consigne::Eteindre { .. }
                | Consigne::Poster { .. }
                | Consigne::Installer { .. }
                | Consigne::ChercherColons { .. }
                | Consigne::Securiser { .. }
                | Consigne::Mobiliser { .. }
                | Consigne::Produire { .. }
                // Le camp en juge ([`instruction`]).
                | Consigne::Instruire { .. }
                | Consigne::Armer { .. } => continue,
            };
            let (e, _, ordre, dedans, m) = &mut liste[k];
            let par_le_toit = abord.is_some_and(|x| x.par_le_toit(m.pos));
            donner(&mut commands, (*e, ordre, *dedans), (nouveau, par_le_toit), colonne.filter(|_| vehicule));
        }
    }
}

/// Ce que la réconciliation lit et écrit d'une unité.
type EtatReconcilie = (
    &'static Unite,
    &'static Mobile,
    &'static Ordre,
    &'static mut Trajet,
    &'static mut Intention,
    Option<&'static crate::vehicules::Carburant>,
    Option<&'static crate::sante::Sante>,
    Has<Dedans>,
    Has<Postee>,
);

/// Boucle de réconciliation : de l'ordre (état désiré) et du trajet à l'intention de ce tick.
/// Arrivée à sa place près d'un aéronef, l'unité demande à monter à bord.
fn reconcilier(
    (catalogue, avaries): (Res<Catalogue>, Res<crate::vehicules::Avaries>),
    (attelages, sans_conducteur, motorises): (Res<Attelages>, Res<SansConducteur>, Res<Motorises>),
    (quais, actives, terrains): (Res<Quais>, Res<TilesActives>, Query<&TileActive>),
    (tick, horloge, meteo): (Res<Tick>, Res<Horloge>, Res<Meteo>),
    mut unites: Query<EtatReconcilie>,
    mut embarquements: MessageWriter<DemandeEmbarquement>,
) {
    let mut demandes = Vec::new();
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    // On passe un gué au ralenti (A-08) : la seule eau où l'on avance.
    let gue = catalogue.eaux().map_or(1.0, |e| e.allure);
    let dans_l_eau = |p: Pos| passage(&actives, &terrains, p).is_some_and(|x| x & P_EAU != 0);
    for (u, m, ordre, mut trajet, mut intention, carburant, sante, dedans, postee) in &mut unites {
        let Some(t) = catalogue.unite(u.genre) else { continue };
        // Entrée dans un bâtiment (B-02) ou postée en haut d'une tour : elle ne bouge plus.
        if dedans || postee {
            if intention.vitesse != [0.0; 2] {
                intention.vitesse = [0.0; 2];
            }
            // Un hélicoptère au treuil la prend par le toit.
            if let (true, Ordre::Embarquer { vehicule, .. }) = (dedans, *ordre) {
                demandes.push(DemandeEmbarquement { unite: u.numero, vehicule, pos: m.pos });
            }
            continue;
        }
        let debandade = sante.is_some_and(|s| s.debandade.is_some());
        if let Ordre::Embarquer { vehicule, but } = *ordre
            && arrivee_a_bord(quais.a_quai.get(&vehicule), m.pos, but)
            && !debandade
        {
            demandes.push(DemandeEmbarquement { unite: u.numero, vehicule, pos: m.pos });
        }
        // Blessé, malade : plus lent ; en débandade, il court vers sa fuite (A-18).
        let facteur = sante.map_or(1.0, |s| s.vitesse);
        let vitesse = match but_voulu(ordre, sante) {
            None => [0.0; 2],
            // Véhicule à sec, au plein, immobilisé par le souffle, sans conducteur, ou que des passagers font attendre :
            // l'ordre reste.
            Some(_)
                if carburant.is_some_and(|c| c.immobile())
                    || avaries.immobilise(u.numero)
                    || sans_conducteur.0.contains(&u.numero)
                    || motorises.attend(u.numero) =>
            {
                [0.0; 2]
            }
            // Trajet pas encore calculé, ou sans chemin : on attend sur place.
            Some(but) if trajet.pour != Some(but) || trajet.echec => [0.0; 2],
            Some(_) => {
                // Pas franchis.
                croisement::franchir(&mut trajet, m.pos);
                match (trajet.pas.front().copied(), trajet.arrivee) {
                    (Some(p), _) => {
                        if trajet.pas.len() == 1 && m.pos.distance(p.pos) < ARRIVEE {
                            trajet.franchir();
                        }
                        // Le pas porte la vitesse permise : hors route, celle de l'unité ; sur la route,
                        // celle de sa classe d'itinéraire, bornée par la sienne.
                        let vitesse = if debandade { p.vitesse.max(t.vitesse_course) } else { p.vitesse };
                        // La boue, la neige et le verglas ralentissent les véhicules (A-11).
                        let classe = t.vehicule.as_ref().and(catalogue.itineraire(t.itineraire));
                        let allure = classe.map_or(1.0, |c| c.allure(p.revetu, &ciel.meteo(m.pos)));
                        croisement::vers_le_pas(&mut trajet, m, p.pos, vitesse * allure)
                    }
                    // Arrivée : l'état désiré reste. Poussée loin, l'unité refait son itinéraire.
                    (None, Some(a)) if m.pos.distance(a) > ECART_REPLANIFIER => {
                        trajet.pour = None;
                        [0.0; 2]
                    }
                    (None, Some(a)) => vers(m.pos, a, t.vitesse_marche),
                    (None, None) => [0.0; 2],
                }
            }
        };
        let facteur = if vitesse != [0.0; 2] && dans_l_eau(m.pos) { facteur * gue } else { facteur };
        let vitesse = attelages.brider(&catalogue, u, [vitesse[0] * facteur, vitesse[1] * facteur]);
        if intention.vitesse != vitesse {
            intention.vitesse = vitesse;
        }
    }
    demandes.sort_unstable_by_key(|d| d.unite);
    embarquements.write_batch(demandes);
}

/// Une unité en `pos`, envoyée à sa place `but`, peut demander à monter à bord : à un quai, dès l'emprise du
/// lieu ; ailleurs, à sa place.
fn arrivee_a_bord(quai: Option<&Quai>, pos: Pos, but: Pos) -> bool {
    match quai {
        Some(q) => pos.distance(q.centre) <= q.rayon,
        None => pos.distance(but) < PRES_DE_LA_PLACE,
    }
}

/// Le trajet vers `but` est fini (ou n'a pas de chemin).
fn trajet_fini(t: &Trajet, but: Pos) -> bool {
    t.pour == Some(but) && (t.echec || t.pas.is_empty())
}

/// L'unité tient sa place, sans autre ordre à suivre : aucun, ou celui d'aller là où elle est arrivée.
fn en_place(ordre: &Ordre, trajet: &Trajet) -> bool {
    match *ordre {
        Ordre::Tenir => true,
        Ordre::Rejoindre { but } => trajet_fini(trajet, but),
        _ => false,
    }
}

/// Dit au chef qui suit un parcours où en sont celles qui rejoignent un point (D-02).
pub(crate) fn relever_marches(
    unites: Query<(&Unite, &Ordre, &Trajet), With<Mobile>>,
    mut marches: MessageWriter<Marche>,
) {
    marches.write_batch(unites.iter().filter_map(|(u, o, t)| match *o {
        Ordre::Rejoindre { but } => Some(Marche { numero: u.numero, arrivee: trajet_fini(t, but) }),
        _ => None,
    }));
}

/// Arrivé à un dépôt (position, rayon) par le trajet vers `but` : dans son rayon, près du centre
/// ou au bout du trajet.
fn au_depot((pos, rayon): (Pos, f32), m: &Mobile, t: &Trajet, but: Pos) -> bool {
    let d = m.pos.distance(pos);
    d <= rayon && (d <= ARRIVEE_DEPOT || trajet_fini(t, but))
}

/// Ce que [`suivre_logistique`] lit des unités au sol : identité, position, munitions, carburant,
/// provisions.
type EtatMembre = (
    &'static Unite,
    &'static Mobile,
    Option<&'static combat::Feu>,
    Option<&'static crate::vehicules::Carburant>,
    Option<&'static crate::sante::Sante>,
);

/// Fait avancer les ordres logistiques (D-03).
///
/// `Charger` : arrivé au dépôt A, le véhicule charge ; chargé, il part vers B ; arrivé, il
/// décharge ; déchargé, il tient, ou, en navette, repart vers A. Vers une unité, son but la
/// suit, une fois par seconde. Un dépôt ou une unité disparus, un trajet sans chemin : l'ordre
/// s'arrête là, il tient.
///
/// `Ravitailler` : il suit le chef du groupe à [`ESCORTE`] ; quand un membre à l'arrêt manque de
/// ce qu'il porte (munitions, provisions, carburant), il s'en approche à [`ARRIVEE_UNITE`] (dépôt
/// mobile) ; s'il n'a plus rien pour le groupe, ou pas ce qui manque quand le dépôt l'a, il y
/// retourne charger de quoi refaire la dotation complète du groupe, puis revient.
#[allow(clippy::too_many_arguments)]
fn suivre_logistique(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut finies: MessageReader<crate::logistique::EtapeFinie>,
    depots: crate::logistique::Depots,
    membres: Query<EtatMembre>,
    cargaisons: Query<(&Unite, &crate::logistique::Cargaison)>,
    chantiers: Query<&Construction>,
    mut unites: Query<(&Unite, &Mobile, &Trajet, &mut Ordre)>,
) {
    let finies: std::collections::BTreeSet<(u32, u64)> = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let mut liste: Vec<_> = unites
        .iter_mut()
        .filter(|(.., o)| {
            matches!(**o, Ordre::Charger { .. } | Ordre::Ravitailler { .. } | Ordre::Approvisionner { .. })
        })
        .collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let depot = |n: u32| depots.de(n).map(|d| (d.pos, d.rayon));
    let unite = |n: u32| membres.iter().find(|(u, ..)| u.numero == n).map(|(_, m, ..)| m.pos);
    let fini = trajet_fini;
    let au_depot = |n: u32, m: &Mobile, t: &Trajet, but: Pos| depot(n).is_some_and(|d| au_depot(d, m, t, but));
    let seconde = tick.0.is_multiple_of(PERIODE_CHANTIER);
    for (u, m, trajet, ordre) in liste.iter_mut() {
        let nouveau = match **ordre {
            Ordre::Charger { depot: a, ressource, quantite, vers, etape, but, depuis, navette } => {
                let fin = finies.contains(&(u.numero, depuis));
                let avec =
                    |etape, but| Ordre::Charger { depot: a, ressource, quantite, vers, etape, but, depuis, navette };
                // Position de B : un dépôt, un point, une unité.
                let b = || match vers {
                    Destination::Depot(n) => depot(n).map(|d| d.0),
                    Destination::Point(p) => Some(p),
                    Destination::Unite(n) => unite(n),
                    // Il garde tout à bord : chargé, il tient.
                    Destination::ABord => None,
                };
                match (etape, but) {
                    (Etape::VersA, Some(but)) => match depot(a) {
                        None => Ordre::Tenir,
                        Some(_) if trajet.pour == Some(but) && trajet.echec => Ordre::Tenir,
                        Some(_) if au_depot(a, m, trajet, but) => avec(Etape::Chargement, None),
                        Some(_) => continue,
                    },
                    (Etape::Chargement, _) if fin => match b() {
                        Some(p) => avec(Etape::VersB, Some(p)),
                        None => Ordre::Tenir,
                    },
                    (Etape::VersB, Some(but)) => match b() {
                        None => Ordre::Tenir,
                        Some(_) if trajet.pour == Some(but) && trajet.echec => Ordre::Tenir,
                        Some(p) => {
                            let d = m.pos.distance(p);
                            let arrive = match vers {
                                Destination::Depot(n) => au_depot(n, m, trajet, but),
                                Destination::Point(_) => d <= ARRIVEE_POINT || fini(trajet, but),
                                Destination::Unite(_) => {
                                    d <= ARRIVEE_UNITE || (fini(trajet, but) && d <= crate::logistique::RAYON_MOBILE)
                                }
                                Destination::ABord => true,
                            };
                            if arrive {
                                avec(Etape::Dechargement, None)
                            } else if seconde && p.distance(but) > SUIVRE_UNITE {
                                avec(Etape::VersB, Some(p))
                            } else {
                                continue;
                            }
                        }
                    },
                    // En navette, un nouveau tour : vers A, sous un nouveau tick.
                    (Etape::Dechargement, _) if fin && navette => match depot(a) {
                        Some((pos, _)) => Ordre::Charger {
                            depot: a,
                            ressource,
                            quantite,
                            vers,
                            etape: Etape::VersA,
                            but: Some(pos),
                            depuis: tick.0,
                            navette,
                        },
                        None => Ordre::Tenir,
                    },
                    (Etape::Dechargement, _) if fin => Ordre::Tenir,
                    _ => continue,
                }
            }
            Ordre::Approvisionner { .. } => {
                let suite = manutention::approvisionner(
                    **ordre,
                    (*u, *m, *trajet),
                    &finies,
                    tick.0,
                    &catalogue,
                    (&depots, &chantiers),
                    &cargaisons,
                );
                let Some(suite) = suite else { continue };
                suite
            }
            Ordre::Ravitailler { groupe, depot: a, etape, but, depuis } => {
                let avec = |etape, but, depuis| Ordre::Ravitailler { groupe, depot: a, etape, but, depuis };
                let Some((pos_depot, _)) = depot(a) else {
                    **ordre = Ordre::Tenir;
                    continue;
                };
                let mut groupe_: Vec<_> =
                    membres.iter().filter(|(x, ..)| x.formation == groupe && x.numero != u.numero).collect();
                groupe_.sort_unstable_by_key(|(x, ..)| (x.rang, x.numero));
                let Some(chef) = groupe_.first().map(|(_, x, ..)| x.pos) else {
                    // Plus personne à ravitailler.
                    **ordre = Ordre::Tenir;
                    continue;
                };
                match etape {
                    EtapeRavitaillement::Suivre => {
                        let cargo = cargaisons.iter().find(|(x, _)| x.numero == u.numero).map(|(_, c)| c);
                        let porte = |r| cargo.map_or(0.0, |c| c.disponible(r));
                        let besoins = manutention::besoins_des_membres(&catalogue, groupe_.iter().copied());
                        let dotation =
                            crate::logistique::dotation_du_groupe(&catalogue, groupe_.iter().map(|x| x.0), u.numero);
                        let vide = dotation.keys().all(|&r| porte(r) <= 0.0);
                        let sert = besoins.iter().any(|&r| porte(r) > 0.0);
                        // Ce que le dépôt n'a pas non plus ne vaut pas le voyage.
                        let au_depot_a = |r| depots.de(a).is_some_and(|d| d.disponible(r) > 0.0);
                        if vide || (!sert && besoins.iter().any(|&r| au_depot_a(r))) {
                            info!(numero = u.numero, "véhicule : retour au dépôt {a} pour le groupe {groupe}");
                            avec(EtapeRavitaillement::VersDepot, Some(pos_depot), tick.0)
                        } else {
                            let cible = if sert { ARRIVEE_UNITE } else { ESCORTE };
                            let but = manutention::but_d_escorte(m.pos, chef, cible, but, seconde);
                            avec(EtapeRavitaillement::Suivre, but, depuis)
                        }
                    }
                    EtapeRavitaillement::VersDepot => match but {
                        Some(b) if trajet.pour == Some(b) && trajet.echec => Ordre::Tenir,
                        Some(b) if au_depot(a, m, trajet, b) => avec(EtapeRavitaillement::Chargement, None, depuis),
                        Some(_) => continue,
                        None => avec(EtapeRavitaillement::VersDepot, Some(pos_depot), depuis),
                    },
                    EtapeRavitaillement::Chargement if finies.contains(&(u.numero, depuis)) => {
                        avec(EtapeRavitaillement::Suivre, None, depuis)
                    }
                    EtapeRavitaillement::Chargement => continue,
                }
            }
            _ => continue,
        };
        if **ordre != nouveau {
            if nouveau == Ordre::Tenir {
                info!(numero = u.numero, "véhicule : ordre logistique terminé");
            }
            **ordre = nouveau;
        }
    }
}

/// Les bâtisseurs choisissent leur chantier : ceux dont le chantier vient d'être bâti (ou n'est
/// plus ouvert) tout de suite, ceux qui n'en ont pas une fois par seconde. Par numéro, parmi les
/// chantiers ouverts de la zone, réparations et démontages compris : d'abord un chantier commencé
/// sous son minimum, puis un sous le double de son minimum, puis un démontage, dont les matériaux resservent, puis un
/// vide, le plus proche à chaque fois. Un déblaiement (B-02), la reconstruction d'une mairie ou un pont du génie (A-08) attend qu'on puisse se tenir à
/// côté : une ruine se dégage de proche en proche, depuis ses bords ; un pont avance depuis sa berge.
fn choisir_chantiers(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    chantiers: Query<&Construction>,
    (actives, terrains): (Res<TilesActives>, Query<&TileActive>),
    mut unites: Query<(&Unite, &Mobile, &mut Ordre, Option<&crate::sante::Sante>)>,
) {
    let mut toutes: Vec<&Construction> = chantiers.iter().collect();
    toutes.sort_unstable_by_key(|c| c.numero);
    let ouverts: Vec<(&Construction, Emprise)> = toutes
        .iter()
        .filter(|c| c.ouverte(toutes.iter().copied()) && ponts::a_son_tour(&catalogue, c, &toutes))
        .filter_map(|c| catalogue.construction(c.genre).map(|t| (*c, Emprise::de(t, c.pos, c.cap))))
        .collect();
    let ouvert = |n: u32| ouverts.binary_search_by_key(&n, |(c, _)| c.numero).ok();
    // Emprises de toutes les constructions : une place de travail n'est dans aucune autre, sauf sur un pont du génie.
    let emprise = |c: &&Construction| {
        let t = catalogue.construction(c.genre).filter(|t| t.pont.is_none())?;
        Some((c.numero, Emprise::de(t, c.pos, c.cap)))
    };
    let emprises: Vec<(u32, Emprise)> = toutes.iter().filter_map(emprise).collect();
    // Bras déjà affectés à chaque chantier : une personne, un ; un engin du génie, plusieurs.
    let mut affectes: std::collections::BTreeMap<u32, u16> = std::collections::BTreeMap::new();
    let affecter_bras = |chantier: u32, genre: IdUnite, affectes: &mut std::collections::BTreeMap<u32, u16>| {
        let n = affectes.entry(chantier).or_insert(0);
        *n = n.saturating_add(travail::batisseur(&catalogue, genre).0);
    };
    let mut a_choisir = Vec::new();
    let cherche = tick.0.is_multiple_of(PERIODE_CHANTIER);
    for (u, m, o, s) in &unites {
        let Ordre::Batir { chantier, .. } = *o else { continue };
        match chantier.and_then(ouvert) {
            Some(_) => affecter_bras(chantier.unwrap_or_default(), u.genre, &mut affectes),
            None if chantier.is_some() || cherche => {
                a_choisir.push((u.numero, (u.genre, s.and_then(|s| s.regiment)), m.pos));
            }
            None => {}
        }
    }
    if a_choisir.is_empty() {
        return;
    }
    a_choisir.sort_unstable_by_key(|x| x.0);
    let encombre = |t: &TypeConstruction| {
        t.pont.is_some() || matches!(t.remise, Some(Remise::Gravats | Remise::Epaves | Remise::Mairie))
    };
    let de_proche = |c: &Construction| catalogue.construction(c.genre).is_some_and(encombre);
    let debout = |p: &Pos| praticable(&actives, &terrains, *p);
    let abordables: Vec<&(&Construction, Emprise)> =
        ouverts.iter().filter(|(c, e)| !de_proche(c) || e.places(ECART_PLACE).iter().any(debout)).collect();
    let mut choix: std::collections::BTreeMap<u32, Option<(u32, Pos)>> = std::collections::BTreeMap::new();
    for (numero, (genre, regiment), pos) in a_choisir {
        let zone = unites.iter().find(|(u, ..)| u.numero == numero).and_then(|(_, _, o, _)| match *o {
            Ordre::Batir { zone, rayon, .. } => Some((zone, rayon)),
            _ => None,
        });
        let Some((zone, rayon)) = zone else { continue };
        let meilleur = abordables
            .iter()
            .filter(|(c, _)| {
                c.pos.distance(zone) <= rayon
                    && catalogue.construction(c.genre).is_some_and(|t| t.batie_par(genre, regiment))
            })
            .map(|(c, e)| {
                let min = catalogue.construction(c.genre).map_or(1, |t| t.batisseurs_min);
                // D'abord un chantier commencé sous son minimum (il attend), puis un sous le double
                // (il ira plus vite), puis un vide, démontage d'abord ; au-delà du double, un bâtisseur
                // n'ajoute rien. Pas de bâtisseur seul sur un chantier quand un autre en manque.
                let n = affectes.get(&c.numero).copied().unwrap_or(0);
                let complet = match n {
                    n if n > 0 && n < min => 0u8,
                    n if n > 0 && n < min.saturating_mul(2) => 1,
                    0 if c.demontage => 2,
                    0 => 3,
                    _ => 4,
                };
                (complet, e.distance(pos), c.numero, *e, de_proche(c))
            })
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let ecart = travail::batisseur(&catalogue, genre).1;
        let retenu = meilleur.map(|(_, _, n, e, de_proche)| {
            affecter_bras(n, genre, &mut affectes);
            let voisines: Vec<&Emprise> = emprises
                .iter()
                .filter(|(m, o)| *m != n && o.centre.distance(e.centre) < 40.0)
                .map(|(_, o)| o)
                .collect();
            // La caisse d'un engin tient hors des voisines, elle aussi.
            let marge = MARGE_PLACE + ecart - ECART_PLACE;
            let libre = |p: &Pos| !voisines.iter().any(|o| o.contient(*p, marge)) && (!de_proche || debout(p));
            let place = Some(e.place(pos, ecart))
                .filter(libre)
                .or_else(|| {
                    e.places(ecart)
                        .into_iter()
                        .filter(libre)
                        .min_by(|a, b| pos.distance(*a).total_cmp(&pos.distance(*b)))
                })
                .unwrap_or_else(|| e.place(pos, ecart));
            (n, place)
        });
        choix.insert(numero, retenu);
    }
    for (u, _, mut o, _) in &mut unites {
        let Some(retenu) = choix.get(&u.numero) else { continue };
        let Ordre::Batir { zone, rayon, .. } = *o else { continue };
        let nouveau = Ordre::Batir { zone, rayon, chantier: retenu.map(|r| r.0), but: retenu.map(|r| r.1) };
        if *o != nouveau {
            *o = nouveau;
        }
    }
}

/// Période où une unité qui décontamine choisit sa case (ticks) : 1 s.
const PERIODE_CORPS: u64 = crate::app::secondes(1);

/// Les unités qui décontaminent choisissent, une fois par seconde, la case de 10 m de la zone
/// qui a des corps la plus proche d'elles (sauf la case du tas, au centre) ; sans corps, elles
/// attendent sur place qu'il en tombe.
fn choisir_corps(tick: Res<Tick>, corps: Res<crate::corps::Corps>, mut unites: Query<(&Unite, &Mobile, &mut Ordre)>) {
    if !tick.0.is_multiple_of(PERIODE_CORPS) {
        return;
    }
    for (_, m, mut o) in &mut unites {
        let Ordre::Decontaminer { zone, but } = *o else { continue };
        if but.is_some_and(|b| corps.en(b) > 0) {
            continue;
        }
        let tas = crate::corps::case(zone.local);
        let mut meilleur: Option<(f32, Pos)> = None;
        for (centre, _) in corps.autour(zone, RAYON_ZONE) {
            if centre.tile == zone.tile && crate::corps::case(centre.local) == tas {
                continue;
            }
            let d = centre.distance(m.pos);
            if meilleur.is_none_or(|(x, _)| d < x) {
                meilleur = Some((d, centre));
            }
        }
        let nouveau = Ordre::Decontaminer { zone, but: meilleur.map(|(_, p)| p) };
        if *o != nouveau {
            *o = nouveau;
        }
    }
}

/// Les morts de blessures ou de maladie (A-17, A-18) : retirés, leur corps reste ; ils ne se
/// relèvent pas. Les blessés de guerre rapatriés quittent la partie de même, d'un navire : sans corps.
fn deceder(
    planifications: Res<Planifications>,
    (mut lus, mut rapatries): (MessageReader<crate::sante::Deces>, MessageReader<Rapatrie>),
    unites: Query<(Entity, &Unite, Option<&Mobile>)>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
    mut pertes: MessageWriter<crate::sante::UnitePerdue>,
    mut commands: Commands,
) {
    let morts: std::collections::BTreeSet<u32> =
        lus.read().map(|d| d.unite).chain(rapatries.read().map(|r| r.unite)).collect();
    if morts.is_empty() {
        return;
    }
    let mut liste: Vec<_> = unites.iter().filter(|(_, u, _)| morts.contains(&u.numero)).collect();
    liste.sort_unstable_by_key(|(_, u, _)| u.numero);
    for (e, u, m) in liste {
        planifications.oublier(u.numero);
        commands.entity(e).despawn();
        // À bord, son corps reste dans l'aéronef ou le véhicule : pas de tas au sol.
        if let Some(m) = m {
            tombes.write(crate::corps::Tombe { pos: m.pos, nombre: 1 });
            pertes.write(crate::sante::UnitePerdue {
                numero: u.numero,
                genre: u.genre,
                formation: u.formation,
                rang: u.rang,
                pos: m.pos,
            });
        }
    }
}

/// Un amputé prend son poste à l'arrière (A-18) : il change de type, et prend les armes du
/// nouveau, sans munitions.
fn reaffecter(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<crate::sante::Reaffectation>,
    mut unites: Query<(Entity, &mut Unite, Option<&Mobile>)>,
    mut commands: Commands,
) {
    for r in lus.read() {
        let Some((e, mut u, m)) = unites.iter_mut().find(|(_, u, _)| u.numero == r.unite) else { continue };
        u.genre = r.genre;
        armer(&catalogue, &mut commands, e, r.genre, m.map_or(0.0, |m| m.cap));
    }
}

/// Les armes d'une unité qui change de type : celles du nouveau, sans munitions.
fn armer(catalogue: &Catalogue, commands: &mut Commands, e: Entity, genre: IdUnite, cap: f32) {
    let Some(t) = catalogue.unite(genre) else { return };
    if t.armes.is_empty() {
        commands.entity(e).remove::<Feu>();
    } else {
        commands.entity(e).insert(Feu::new(t.armes.iter().map(|_| [0; MAX_MUNITIONS]), cap));
    }
}

/// Index des unités par numéro (ordre déterministe).
fn par_numero<'a>(unites: impl Iterator<Item = (Entity, &'a Unite)>) -> std::collections::BTreeMap<u32, Entity> {
    unites.map(|(e, u)| (u.numero, e)).collect()
}

/// Les unités montées à bord quittent le sol : plus de position, plus d'ordre ni de trajet.
fn monter(
    planifications: Res<Planifications>,
    mut lus: MessageReader<Embarque>,
    unites: Query<(Entity, &Unite), With<Mobile>>,
    mut commands: Commands,
) {
    let embarques: Vec<Embarque> = lus.read().copied().collect();
    if embarques.is_empty() {
        return;
    }
    let index = par_numero(unites.iter());
    for x in embarques {
        let Some(&e) = index.get(&x.unite) else { continue };
        planifications.oublier(x.unite);
        commands.entity(e).remove::<(Mobile, Dedans)>().insert((
            ABord { vehicule: x.vehicule },
            Ordre::Tenir,
            Trajet::default(),
            Intention::default(),
        ));
    }
}

/// Les unités arrivées devant la porte du bâtiment de leur ordre `Entrer` y entrent, par
/// numéro croissant, tant qu'il reste de la place ; les autres attendent devant (B-02).
/// On n'entre pas dans un bâtiment en feu ou perdu. Entrée, une unité se tient devant la porte.
#[allow(clippy::type_complexity)]
fn entrer(
    (feux, degats): (Res<FeuxBatiments>, Res<Degats>),
    actives: Res<TilesActives>,
    terrains: Query<&TileActive>,
    mut unites: Query<(Entity, &Unite, &Ordre, &mut Mobile, Option<&crate::sante::Sante>), Without<Dedans>>,
    dedans: Query<&Dedans>,
    mut commands: Commands,
) {
    let mut candidates: Vec<_> = unites
        .iter_mut()
        .filter(|(_, _, o, m, sante)| {
            matches!(o, Ordre::Entrer { but, .. } if m.pos.distance(*but) < PRES_DE_LA_PORTE)
                && !sante.is_some_and(|s| s.debandade.is_some())
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    candidates.sort_unstable_by_key(|(_, u, ..)| u.numero);
    let mut occupants: std::collections::BTreeMap<(TileId, u64), u32> = std::collections::BTreeMap::new();
    for d in &dedans {
        *occupants.entry((d.tile, d.batiment)).or_default() += 1;
    }
    for (e, _, ordre, mut m, _) in candidates {
        let Ordre::Entrer { tile, batiment, but } = *ordre else { continue };
        if !batiments::habitable(&feux, &degats, tile, batiment) {
            continue;
        }
        let Some(b) = actives
            .0
            .get(&tile)
            .and_then(|&x| terrains.get(x).ok())
            .and_then(|t| t.terrain.batiment(batiment).copied())
        else {
            continue;
        };
        let n = occupants.entry((tile, batiment)).or_default();
        if *n >= b.capacite {
            continue;
        }
        *n += 1;
        m.pos = but;
        m.vitesse = [0.0; 2];
        commands.entity(e).insert(Dedans { tile, batiment });
    }
}

/// Les unités qu'une embarcation prend à un navire passent à son bord.
fn transborder(mut lus: MessageReader<crate::navires::Transborde>, mut unites: Query<(&Unite, &mut ABord)>) {
    let passees: std::collections::BTreeMap<u32, u32> = lus.read().map(|x| (x.unite, x.navire)).collect();
    if passees.is_empty() {
        return;
    }
    for (u, mut b) in &mut unites {
        if let Some(&n) = passees.get(&u.numero) {
            b.vehicule = n;
        }
    }
}

/// Les unités débarquées retrouvent le sol, à leur place, et tiennent ; celles que le treuil descend sur un toit entrent
/// dans le bâtiment (B-02).
fn descendre(
    (mut lus, mut toits): (MessageReader<Debarque>, MessageReader<ParLeToit>),
    unites: Query<(Entity, &Unite), With<ABord>>,
    mut commands: Commands,
) {
    let debarques: Vec<Debarque> = lus.read().copied().collect();
    if debarques.is_empty() {
        return;
    }
    let index = par_numero(unites.iter());
    let toits: std::collections::BTreeMap<u32, u64> = toits.read().map(|x| (x.unite, x.batiment)).collect();
    for x in debarques {
        let Some(&e) = index.get(&x.unite) else { continue };
        let mut unite = commands.entity(e);
        unite.remove::<ABord>().insert(Mobile { pos: x.pos, cap: 0.0, vitesse: [0.0; 2] });
        if let Some(&batiment) = toits.get(&x.unite) {
            unite.insert(Ordre::Entrer { tile: x.pos.tile, batiment, but: x.pos });
        }
    }
}

/// Les unités perdues avec leur aéronef disparaissent (sans corps ni zombie), et ceux que portaient ses véhicules.
fn perdre(mut lus: MessageReader<Perdue>, unites: Query<(Entity, &Unite, &ABord)>, mut commands: Commands) {
    let perdues: std::collections::BTreeSet<u32> = lus.read().map(|x| x.unite).collect();
    if perdues.is_empty() {
        return;
    }
    for (e, u, _) in unites.iter().filter(|(_, u, b)| perdues.contains(&u.numero) || perdues.contains(&b.vehicule)) {
        commands.entity(e).despawn();
        info!(numero = u.numero, "unité perdue avec son aéronef");
    }
}

/// Une fois par seconde, les tiles autour des unités au sol (elle et ses 8 voisines) sont demandées ;
/// autour d'une unité qui a des drones de reconnaissance (télépilote) et des piles pour eux, toutes celles que
/// touche le disque de leur rayon, comme si un soldat y était : ses drones y repèrent les zombies.
/// Une tile déjà active est demandée aussi : la demande renouvelle son bail (A-01).
fn activer_autour(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: Query<(&Unite, &Mobile, Option<&crate::sante::Sante>)>,
    mut activer: MessageWriter<ActiverTile>,
) {
    if !tick.0.is_multiple_of(PERIODE_DEMANDE) {
        return;
    }
    let mut voulues = std::collections::BTreeSet::new();
    for (u, m, sante) in &unites {
        let piles = sante.map_or(0.0, |s| s.provisions.piles);
        let drones = catalogue.unite(u.genre).map_or(0.0, |t| t.drones(piles));
        voulues.extend(tiles_autour(m.pos, drones));
    }
    activer.write_batch(voulues.into_iter().map(ActiverTile));
}

/// Tiles à activer autour de `p` : sa tile et ses 8 voisines, plus celles que touche le disque
/// de rayon `rayon` (m).
pub(crate) fn tiles_autour(p: Pos, rayon: f32) -> Vec<TileId> {
    let n = 1.max((rayon / 1000.0).ceil() as i32 + 1);
    let mut v = Vec::new();
    for dy in -n..=n {
        for dx in -n..=n {
            let t = TileId { ix: p.tile.ix + dx, iy: p.tile.iy + dy };
            // Le point de la tile le plus proche de p (tile de 1 km centrée en local 0).
            let c = Pos { tile: t, local: [0.0; 2] }.vector_to(p);
            let proche = [c[0].clamp(-500.0, 500.0), c[1].clamp(-500.0, 500.0)];
            let d = (c[0] - proche[0]).hypot(c[1] - proche[1]);
            if (dx.abs() <= 1 && dy.abs() <= 1) || d < rayon {
                v.push(t);
            }
        }
    }
    v
}

/// Vitesse pour aller de `de` à `a`, sans le dépasser en un tick.
fn vers(de: Pos, a: Pos, vitesse: f32) -> [f32; 2] {
    let v = de.vector_to(a);
    let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if d < ARRIVEE {
        return [0.0; 2];
    }
    let s = vitesse.min(d / DT) / d;
    [v[0] * s, v[1] * s]
}

/// Déplacement : l'intention appliquée pendant un tick, et ce qui écarte un véhicule de l'axe de son trajet
/// ([`croisement::glisser`]).
fn avancer(mut unites: Query<(&Intention, &mut Mobile, Option<&mut Trajet>)>) {
    for (i, mut m, trajet) in &mut unites {
        let mut v = i.vitesse;
        if v == [0.0; 2] && m.vitesse == [0.0; 2] {
            continue;
        }
        if v != [0.0; 2] {
            let cote = trajet.map_or([0.0; 2], |mut t| croisement::glisser(&mut t, &m));
            v = [v[0] + cote[0], v[1] + cote[1]];
            m.pos = m.pos.offset([v[0] * DT, v[1] * DT]);
            m.cap = v[1].atan2(v[0]);
        }
        let l = |a: f32, b: f32| {
            let x = a + (b - a) * LISSAGE;
            if x.abs() < 1e-3 { 0.0 } else { x }
        };
        m.vitesse = [l(m.vitesse[0], v[0]), l(m.vitesse[1], v[1])];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entree_elle_reste_ou_sort() {
        let d = Dedans { tile: TileId { ix: 1, iy: 2 }, batiment: 7 };
        let but = Pos { tile: d.tile, local: [0.0; 2] };
        let entrer = |batiment| Ordre::Entrer { tile: d.tile, batiment, but };
        assert_eq!(rester(&d, entrer(7), Ordre::Tenir, false), Some(entrer(7)));
        assert_eq!(rester(&d, Ordre::Tenir, Ordre::Tenir, false), Some(Ordre::Tenir));
        assert_eq!(rester(&d, Ordre::Tenir, entrer(7), false), Some(entrer(7)));
        assert_eq!(rester(&d, entrer(7), entrer(8), false), None);
        assert_eq!(rester(&d, entrer(7), Ordre::Rejoindre { but }, false), None);
        // Par le toit, elle attend dedans ; vers un hélicoptère posé, elle sort.
        let monter = Ordre::Embarquer { vehicule: 3, but };
        assert_eq!(rester(&d, entrer(7), monter, true), Some(monter));
        assert_eq!(rester(&d, entrer(7), monter, false), None);
    }

    #[test]
    fn debandade_suit_la_fuite() {
        let p = Pos { tile: TileId { ix: 1, iy: 2 }, local: [0.0, 0.0] };
        let q = p.offset([100.0, 0.0]);
        let mut s = crate::sante::Sante::neuve(None);
        assert_eq!(but_voulu(&Ordre::Rejoindre { but: q }, Some(&s)), Some(q));
        s.debandade = Some(p);
        assert_eq!(but_voulu(&Ordre::Rejoindre { but: q }, Some(&s)), Some(p));
        assert_eq!(but_voulu(&Ordre::Tenir, None), None);
    }

    #[test]
    fn les_drones_couvrent_les_tiles_de_leur_rayon() {
        let p = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        // Sans drones : la tile et ses 8 voisines.
        assert_eq!(tiles_autour(p, 0.0).len(), 9);
        // 2 km au centre d'une tile : le carré de 5 × 5 tiles sans ses coins (à 2,1 km).
        let v = tiles_autour(p, 2000.0);
        assert_eq!(v.len(), 21);
        assert!(v.contains(&TileId { ix: 106, iy: 6848 }) && !v.contains(&TileId { ix: 106, iy: 6850 }));
        assert!(!v.contains(&TileId { ix: 107, iy: 6848 }));
    }

    #[test]
    fn anneaux_sans_doublon() {
        let mut vues = std::collections::BTreeSet::new();
        for r in 0..5 {
            let a = anneau(r);
            assert_eq!(a.len(), if r == 0 { 1 } else { 8 * r as usize });
            for c in a {
                assert_eq!(c.0.abs().max(c.1.abs()), r);
                assert!(vues.insert(c));
            }
        }
    }

    #[test]
    fn places_en_mer_en_ligne() {
        let t = TileId { ix: 146, iy: 6837 };
        let p = crate::tiles::terrain::places_a_pied(
            &crate::tiles::terrain::Terrain::mer(t),
            Pos { tile: t, local: [0.0; 2] },
            3,
        );
        assert_eq!(p.len(), 3);
        assert_eq!(p[2].local, [0.0, -4.0]);
    }
}
