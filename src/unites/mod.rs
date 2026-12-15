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
//! chaque membre sur la case praticable à pied la plus proche du point donné.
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
//!
//! Un ordre `Approvisionner` (D-03, véhicules logistiques) enchaîne sans fin le bilan
//! de ce qui manque aux chantiers de la zone ([`crate::logistique::besoins_zone`]), le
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
//! Quand une construction ferme des cases, les unités proches qui suivent un
//! trajet le refont : il passait peut-être par là.
//!
//! Les unités au sol activent les tiles autour d'elles (A-13 ; la
//! désactivation viendra avec la sauvegarde des tiles).

pub mod colonne;
pub mod combat;
pub mod evitement;
pub mod incineration;
pub mod trajet;

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Destination};
use beta1_common::tile::sections::GRID;

use crate::aeronefs::{Aeronef, Debarque, DemandeEmbarquement, Embarque, Perdue, Vol};
use crate::app::{Phase, Tick};
use crate::catalogue::{Catalogue, GroupeInitial, IdConstruction, IdUnite};
use crate::constructions::{Construction, ECART_PLACE, Emprise, RAYON_ZONE, dessous_bati};
use crate::tiles::terrain::{CASE, P_EAU, P_PIETON, Terrain, case};
use crate::tiles::{ActiverTile, Bloquer, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives};
use crate::zombies::DT;
use beta1_common::catalogue::MAX_MUNITIONS_ARME as MAX_MUNITIONS;
pub use colonne::{Colonne, Gabarit, ProchaineColonne};
pub use combat::{Abattu, Feu, TirEffectue, Tirs};
pub use trajet::{DELAI_CHEMIN, MAX_LANCEMENTS, Planifications, Trajet};

/// Rayon de recherche d'une case praticable autour du point de déploiement (cases de 2 m).
const RAYON_DEPLOIEMENT: i32 = 50;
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
/// Période du réflexe d'abri (ticks) : 1 s.
const PERIODE_ABRI: u64 = 20;
/// Le réflexe d'abri cherche un véhicule ou un bâtiment à moins de cela du chef (m).
const RAYON_ABRI: f32 = 150.0;
/// Rayon autour du chef où l'on compte les zombies qui chargent, pour juger la menace (m).
const RAYON_MENACE: f32 = 60.0;
/// Un groupe est au combat s'il a tiré, ou été mordu, depuis moins que cela (ticks) : 10 s.
const COMBAT_RECENT: u64 = 200;
/// À moins de cela de la porte, l'unité entre dans le bâtiment (m).
const PRES_DE_LA_PORTE: f32 = 3.0;
/// Marge autour des constructions voisines où une place de travail ne se met pas (m).
const MARGE_PLACE: f32 = 0.5;
/// Période où un bâtisseur sans chantier en cherche un (ticks) : 1 s.
const PERIODE_CHANTIER: u64 = 20;
/// Distance d'une tile dont des cases ferment, sous laquelle une unité refait son trajet (m).
const RAYON_REPLANIFIER: f32 = 2000.0;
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
    },
    /// Affectation à un incinérateur (A-16) : une personne sanitaire cherche les corps de sa
    /// commune et les y porte un à un ; un véhicule qui a du fret est leur camion
    /// ([`incineration`]).
    Incinerer {
        /// Numéro de l'incinérateur (une construction).
        site: u32,
        /// Où en est l'ordre.
        etape: EtapeIncineration,
        /// Point où elle va : une case de corps, l'incinérateur, un camion, un point de collecte.
        but: Option<Pos>,
        /// Tick de l'ordre, puis du déchargement en cours : il distingue un déchargement d'un autre.
        depuis: u64,
    },
    /// Ordre permanent (D-03, 2026-12-13) : approvisionner les chantiers de la zone autour de
    /// `zone` ([`crate::constructions::RAYON_ZONE`]).
    Approvisionner {
        /// Centre de la zone.
        zone: Pos,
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

impl crate::sauvegarde::format::Sauver for EtapeAppro {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => EtapeAppro::Bilan,
            1 => EtapeAppro::VersDepot,
            2 => EtapeAppro::Chargement,
            3 => EtapeAppro::VersZone,
            4 => EtapeAppro::Dechargement,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

/// Étapes d'un ordre [`Ordre::Incinerer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtapeIncineration {
    /// Une personne va chercher un corps.
    Cherche = 0,
    /// Une personne porte un corps au point de dépôt.
    Porte = 1,
    /// Un camion va à son point de collecte, ou y attend d'être chargé.
    Collecte = 2,
    /// Un camion rentre à l'incinérateur.
    Retour = 3,
    /// Un camion décharge à l'incinérateur.
    Dechargement = 4,
}

impl crate::sauvegarde::format::Sauver for EtapeIncineration {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => EtapeIncineration::Cherche,
            1 => EtapeIncineration::Porte,
            2 => EtapeIncineration::Collecte,
            3 => EtapeIncineration::Retour,
            4 => EtapeIncineration::Dechargement,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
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

impl crate::sauvegarde::format::Sauver for Etape {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => Etape::VersA,
            1 => Etape::Chargement,
            2 => Etape::VersB,
            3 => Etape::Dechargement,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

impl Ordre {
    /// Point visé par l'ordre, s'il en a un.
    pub fn but(&self) -> Option<Pos> {
        match *self {
            Ordre::Tenir | Ordre::MissionDeFeu { .. } => None,
            Ordre::Rejoindre { but } | Ordre::Embarquer { but, .. } | Ordre::Entrer { but, .. } => Some(but),
            Ordre::Batir { but, .. } | Ordre::Decontaminer { but, .. } => but,
            Ordre::Charger { etape: Etape::VersA | Etape::VersB, but, .. } => but,
            Ordre::Charger { .. } => None,
            Ordre::Ravitailler { but, .. } | Ordre::Incinerer { but, .. } | Ordre::Approvisionner { but, .. } => but,
        }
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
        // Les groupes à déployer viennent de l'organigramme du départ (posé par l'`App`).
        app.init_resource::<GroupesEnAttente>()
            .init_resource::<ProchaineUnite>()
            .init_resource::<ProchaineColonne>()
            .init_resource::<Planifications>()
            .add_message::<OrdreJoueur>()
            .add_message::<incineration::CorpsApportes>()
            // Le réflexe d'abri écrit ses ordres avant ceux des joueurs : tous les lecteurs le suivent.
            .add_systems(FixedUpdate, abriter.in_set(Phase::Entrees).before(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                affecter.in_set(Phase::Entrees).in_set(ReceptionOrdres).after(crate::commandement::Decomposition),
            )
            .add_systems(FixedUpdate, appliquer_ordres.in_set(Phase::Entrees).after(ReceptionOrdres))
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
            .add_systems(FixedUpdate, deployer.in_set(Phase::Tiles).after(MiseEnService).in_set(Deploiement))
            .add_systems(
                FixedUpdate,
                (
                    replanifier,
                    suivre_logistique,
                    choisir_chantiers,
                    choisir_corps,
                    ecarter,
                    incineration::incinerer,
                    trajet::planifier,
                    colonne::ranger,
                    reconcilier,
                    colonne::suivre,
                    evitement::eviter,
                )
                    .chain()
                    .in_set(Phase::Decision)
                    .before(crate::aeronefs::Pilotage),
            )
            .add_systems(FixedUpdate, avancer.in_set(Phase::Mouvement).in_set(Deplacement))
            .add_message::<Abattu>()
            .add_message::<combat::Enflamme>()
            .add_message::<TirEffectue>()
            .add_systems(
                FixedUpdate,
                (combat::tirer, combat::tirer_dedans, combat::tirer_indirect)
                    .chain()
                    .in_set(Phase::Combat)
                    .in_set(Tirs),
            )
            .add_systems(FixedUpdate, encaisser_morsures.in_set(Phase::Combat).after(crate::zombies::chasse::Contacts))
            // Après les morts des zombies : les corps (`Tombe`) arrivent toujours dans le même ordre.
            .add_systems(
                FixedUpdate,
                souffler
                    .in_set(Phase::Combat)
                    .after(crate::frappes::Explosions)
                    .after(crate::zombies::chasse::Contacts),
            )
            .add_systems(FixedUpdate, zombifier.in_set(Phase::Nettoyage).in_set(Pertes))
            .add_systems(
                FixedUpdate,
                (deceder, reaffecter)
                    .chain()
                    .in_set(Phase::Nettoyage)
                    .in_set(Deceder)
                    .after(Pertes)
                    .before(crate::corps::Comptage),
            )
            .add_systems(
                FixedUpdate,
                (monter, transborder, descendre, perdre, entrer, activer_autour)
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
            let cap = f32::from(g.cap) / 256.0 * std::f32::consts::TAU;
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
        let places = places_espacees(&tile.terrain, g.position, g.membres.len(), ecart, g.cap);
        // Le cap du scénario, en radians depuis l'est (celui du protocole et de l'emprise).
        let cap = f32::from(g.cap) / 256.0 * std::f32::consts::TAU;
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
        info!("navire {navire} : {unites} unités à bord, de {formations} formations");
    }
    attente.0 = restants;
}

/// Écart d'un type d'unité en formation : celui de sa motorisation, ou [`ECART_FORMATION`].
fn ecart(catalogue: &Catalogue, genre: IdUnite) -> f32 {
    catalogue.unite(genre).and_then(|t| t.vehicule.as_ref()).map_or(ECART_FORMATION, |v| v.ecart)
}

/// Le type d'unité est un véhicule.
fn est_vehicule(catalogue: &Catalogue, genre: IdUnite) -> bool {
    catalogue.unite(genre).is_some_and(|t| t.vehicule.is_some())
}

/// `n` places sur des cases praticables à pied, hors de l'eau, les plus proches
/// de `centre` (spirale carrée, ordre fixe). Faute de cases (hors des données),
/// en ligne derrière le centre, une case par membre.
pub fn places_a_pied(terrain: &Terrain, centre: Pos, n: usize) -> Vec<Pos> {
    places_espacees(terrain, centre, n, 0.0, beta1_common::formation::NORD)
}

/// Comme [`places_a_pied`], à `ecart` m au moins les unes des autres (véhicules), les
/// anneaux tournés du cap `cap` du groupe (1/256 de tour depuis l'est ; G-06) ; faute de
/// cases, en ligne derrière le centre, à `ecart` les unes des autres.
pub fn places_espacees(terrain: &Terrain, centre: Pos, n: usize, ecart: f32, cap: u8) -> Vec<Pos> {
    let mut places: Vec<Pos> = Vec::with_capacity(n);
    if let Some(k) = case(centre.local) {
        let (i0, j0) = ((k % GRID) as i32, (k / GRID) as i32);
        for (di, dj) in beta1_common::formation::cases(cap, RAYON_DEPLOIEMENT) {
            let (i, j) = (i0 + di, j0 + dj);
            if !(0..GRID as i32).contains(&i) || !(0..GRID as i32).contains(&j) {
                continue;
            }
            let p = terrain.passage(i as usize, j as usize);
            if p & P_PIETON != 0 && p & P_EAU == 0 {
                let local = [(i as f32 + 0.5) * CASE - 500.0, (j as f32 + 0.5) * CASE - 500.0];
                let q = Pos { tile: centre.tile, local };
                if places.iter().any(|x| x.distance(q) < ecart) {
                    continue;
                }
                places.push(q);
                if places.len() == n {
                    break;
                }
            }
        }
    }
    while places.len() < n {
        let k = places.len() as f32;
        places.push(centre.offset([0.0, -k * CASE.max(ecart)]));
    }
    places
}

/// Cases de l'anneau carré de rayon `r`, dans un ordre fixe (celui de la formation de départ).
pub use beta1_common::formation::anneau;

/// Morsures de ce tick : la première compte, une unité déjà mordue ne l'est pas deux fois.
fn encaisser_morsures(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut lues: MessageReader<crate::zombies::chasse::Morsure>,
    unites: Query<(Entity, &Unite), Without<Mordue>>,
    mut commands: Commands,
) {
    let morsures: Vec<_> = lues.read().copied().collect();
    if morsures.is_empty() {
        return;
    }
    // Un véhicule n'est pas mordu : l'équipage est à l'abri.
    let par_numero: std::collections::BTreeMap<u32, Entity> =
        unites.iter().filter(|(_, u)| !est_vehicule(&catalogue, u.genre)).map(|(e, u)| (u.numero, e)).collect();
    let mut deja = std::collections::BTreeSet::new();
    for m in morsures {
        let Some(&e) = par_numero.get(&m.unite) else { continue };
        if !deja.insert(m.unite) {
            continue;
        }
        let delai = catalogue.zombie(m.genre).map_or(0, |z| u64::from(z.delai_zombification));
        commands.entity(e).insert(Mordue { depuis: tick.0, au: tick.0 + delai, genre: m.genre });
        info!("unité {} mordue au tick {} : zombie dans {delai} ticks", m.unite, tick.0);
    }
}

/// Le souffle des explosions de ce tick tue les fantassins à pied à moins du rayon
/// létal, puis de moins en moins jusqu'au rayon de souffle (tirs amis : la zone de la
/// frappe est celle que le joueur a désignée). Les véhicules ne sont pas touchés (à venir).
fn souffler(
    catalogue: Res<Catalogue>,
    planifications: Res<Planifications>,
    mut lues: MessageReader<crate::frappes::Explosion>,
    unites: Query<(Entity, &Unite, &Mobile), Without<ABord>>,
    mut commands: Commands,
    (mut tombes, mut pertes, mut blesses): (
        MessageWriter<crate::corps::Tombe>,
        MessageWriter<crate::sante::UnitePerdue>,
        MessageWriter<crate::sante::Blesse>,
    ),
) {
    let explosions: Vec<_> = lues.read().copied().collect();
    if explosions.is_empty() {
        return;
    }
    let mut liste: Vec<_> = unites.iter().filter(|(_, u, _)| !est_vehicule(&catalogue, u.genre)).collect();
    liste.sort_unstable_by_key(|(_, u, _)| u.numero);
    let mut tuees = std::collections::BTreeSet::new();
    for x in explosions {
        let Some(b) = catalogue.bombe(x.bombe) else { continue };
        for (e, u, m) in &liste {
            let d = x.pos.distance(m.pos);
            // Dans le rayon létal, la mort ; au-delà, jusqu'au rayon de souffle, une blessure
            // (grave près du centre, légère au bord), de moins en moins probable (A-18).
            let x_ = beta1_common::rng::uniform(beta1_common::rng::hash3(x.id, u64::from(u.numero), 11));
            if d <= b.rayon_letal {
                if tuees.insert(u.numero) {
                    planifications.oublier(u.numero);
                    commands.entity(*e).despawn();
                    tombes.write(crate::corps::Tombe { pos: m.pos, nombre: 1 });
                    pertes.write(crate::sante::UnitePerdue {
                        numero: u.numero,
                        formation: u.formation,
                        rang: u.rang,
                        pos: m.pos,
                    });
                    info!("unité {} tuée par le souffle d'une explosion à {d:.0} m", u.numero);
                }
            } else if d <= b.rayon_souffle && !tuees.contains(&u.numero) {
                let f = (b.rayon_souffle - d) / (b.rayon_souffle - b.rayon_letal).max(1e-3);
                if x_ < f {
                    blesses.write(crate::sante::Blesse { unite: u.numero, grave: x_ < f * f });
                    info!("unité {} blessée par le souffle d'une explosion à {d:.0} m", u.numero);
                }
            }
        }
    }
}

/// Les unités mordues dont le délai est passé deviennent zombies, par numéro croissant.
fn zombifier(
    tick: Res<Tick>,
    planifications: Res<Planifications>,
    unites: Query<(Entity, &Unite, &Mobile, &Mordue)>,
    mut zombifications: MessageWriter<crate::zombies::chasse::Zombification>,
    mut pertes: MessageWriter<crate::sante::UnitePerdue>,
    mut commands: Commands,
) {
    let mut perdues: Vec<_> = unites.iter().filter(|(_, _, _, m)| m.au <= tick.0).collect();
    perdues.sort_unstable_by_key(|(_, u, _, _)| u.numero);
    for (e, u, m, mordue) in perdues {
        zombifications.write(crate::zombies::chasse::Zombification { pos: m.pos, genre: mordue.genre });
        pertes.write(crate::sante::UnitePerdue { numero: u.numero, formation: u.formation, rang: u.rang, pos: m.pos });
        planifications.oublier(u.numero);
        commands.entity(e).despawn();
        info!("unité {} perdue : zombie au tick {}", u.numero, tick.0);
    }
}

/// Un groupe pour le réflexe d'abri : ses membres (rang, numéro, position), tous sans
/// ordre et dehors, au combat.
type GroupeAbri = (Vec<(u16, u32, Pos)>, bool, bool);

/// Ce que le réflexe d'abri lit d'une unité.
type EtatAbri = (
    &'static Unite,
    &'static Mobile,
    &'static Ordre,
    Option<&'static combat::Feu>,
    Option<&'static Mordue>,
    Has<Dedans>,
);

/// **Réflexe d'abri** (D-02), une fois par seconde : un groupe à pied qui tient sa position
/// (sans ordre), au combat (un membre a tiré ou a été mordu depuis moins de
/// [`COMBAT_RECENT`]) et menacé (au moins autant de zombies qui chargent à moins de
/// [`RAYON_MENACE`] de son chef que de membres) se met à l'abri, comme sur un ordre : il
/// embarque dans le véhicule ami le plus proche qui a assez de places libres, ou, sinon,
/// entre dans le bâtiment le plus proche qui peut tous les loger et où aucun zombie n'est
/// entré, à moins de [`RAYON_ABRI`]. Tout nouvel ordre l'annule.
#[allow(clippy::too_many_arguments)]
fn abriter(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (actives, terrains, zombies, zombies_dedans): (
        Res<TilesActives>,
        Query<&TileActive>,
        Query<&crate::zombies::Zombies>,
        Res<crate::zombies::batiments::ZombiesDedans>,
    ),
    unites: Query<EtatAbri>,
    vehicules: Query<(&Unite, &Mobile, &crate::vehicules::Passagers)>,
    occupants: Query<&Dedans>,
    mut ordres: MessageWriter<crate::commandement::OrdreRecu>,
) {
    if !tick.0.is_multiple_of(PERIODE_ABRI) {
        return;
    }
    let t = tick.0;
    // Groupes à pied : (rang, numéro, position) ; le groupe est écarté si un membre a un
    // ordre ou est déjà entré.
    let mut groupes: std::collections::BTreeMap<u32, GroupeAbri> = std::collections::BTreeMap::new();
    for (u, m, o, feu, mordue, dedans) in &unites {
        if est_vehicule(&catalogue, u.genre) {
            continue;
        }
        let g = groupes.entry(u.formation).or_insert_with(|| (Vec::new(), true, false));
        g.0.push((u.rang, u.numero, m.pos));
        g.1 &= *o == Ordre::Tenir && !dedans;
        g.2 |= feu.is_some_and(|f| f.total() > 0 && f.dernier() + COMBAT_RECENT > t)
            || mordue.is_some_and(|x| x.depuis + COMBAT_RECENT > t);
    }
    let mut occupes: std::collections::BTreeMap<(TileId, u64), u32> = std::collections::BTreeMap::new();
    for d in &occupants {
        *occupes.entry((d.tile, d.batiment)).or_default() += 1;
    }
    for (membres, libres, au_combat) in groupes.into_values() {
        if !libres || !au_combat {
            continue;
        }
        let n = membres.len() as u32;
        let Some(&(_, _, chef)) = membres.iter().min_by_key(|(r, numero, _)| (*r, *numero)) else { continue };
        let tiles: Vec<TileId> = (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| TileId { ix: chef.tile.ix + dx, iy: chef.tile.iy + dy }))
            .collect();
        let menace = tiles
            .iter()
            .filter_map(|x| actives.0.get(x).and_then(|&e| zombies.get(e).ok()).map(|z| (*x, z)))
            .flat_map(|(x, z)| {
                z.liste.iter().filter(move |z| {
                    z.etat != crate::zombies::Etat::Errance
                        && Pos { tile: x, local: z.local }.distance(chef) < RAYON_MENACE
                })
            })
            .count() as u32;
        if menace < n {
            continue;
        }
        let vehicule = vehicules
            .iter()
            .filter(|(v, m, p)| {
                let places = catalogue.unite(v.genre).and_then(|t| t.vehicule.as_ref()).map_or(0, |x| x.places);
                u32::from(places).saturating_sub(p.liste.len() as u32) >= n && m.pos.distance(chef) < RAYON_ABRI
            })
            .map(|(v, m, _)| (m.pos.distance(chef), v.numero))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let consigne = match vehicule {
            Some((_, numero)) => Consigne::Embarquer { vehicule: numero },
            None => {
                let batiment = tiles
                    .iter()
                    .filter_map(|x| actives.0.get(x).and_then(|&e| terrains.get(e).ok()).map(|a| (*x, a)))
                    .flat_map(|(x, a)| a.terrain.batiments.iter().map(move |b| (x, *b)))
                    .filter(|(x, b)| {
                        let deja = occupes.get(&(*x, b.id)).copied().unwrap_or(0);
                        b.capacite.saturating_sub(deja) >= n && zombies_dedans.nombre(*x, b.id) == 0
                    })
                    .map(|(x, b)| (Pos { tile: x, local: b.porte }.distance(chef), x, b.id))
                    .filter(|(d, ..)| *d < RAYON_ABRI)
                    .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
                let Some((_, tile, batiment)) = batiment else { continue };
                Consigne::Entrer { tile, batiment }
            }
        };
        let mut numeros: Vec<u32> = membres.iter().map(|x| x.1).collect();
        numeros.sort_unstable();
        // Un réflexe : ordre propre au groupe, que son chef ne remplace pas (D-01).
        let cible = crate::commandement::Cible::Unites(numeros);
        ordres.write(crate::commandement::OrdreRecu { origine: 0, cible, consigne });
    }
}

/// Marge ajoutée au rayon de la zone d'une pose, au-delà de son élément le plus éloigné du centre (m).
const MARGE_ZONE: f32 = 10.0;
/// Écart entre l'emprise d'un chantier et la place où s'y range une unité qui s'en écarte (m),
/// en plus de sa demi-longueur.
const ECART_DEGAGER: f32 = 1.5;

/// Zone d'un ordre `Construire` (ligne, plan) : le centre de ses éléments, et un rayon qui les
/// couvre tous, [`RAYON_ZONE`] au moins ; `None` sans élément.
pub fn zone_de_pose(elements: &[beta1_common::protocol::ElementPose]) -> Option<(Pos, f32)> {
    let p0 = elements.first()?.pos;
    let n = elements.len() as f32;
    let s = elements.iter().fold([0.0f32; 2], |s, e| {
        let v = p0.vector_to(e.pos);
        [s[0] + v[0] / n, s[1] + v[1] / n]
    });
    let centre = p0.offset(s).normalized();
    let loin = elements.iter().map(|e| centre.distance(e.pos)).fold(0.0f32, f32::max);
    Some((centre, (loin + MARGE_ZONE).max(RAYON_ZONE)))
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
    mut unites: Query<(&Unite, &Mobile, &mut Ordre), Without<Dedans>>,
) {
    let mut liste: Vec<crate::constructions::Degager> = lus.read().copied().collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|d| d.chantier);
    let emprises: Vec<Emprise> = constructions
        .iter()
        .filter_map(|c| {
            catalogue
                .construction(c.genre)
                .filter(|t| !crate::constructions::par_dessus(t))
                .map(|t| Emprise::de(t, c.pos, c.cap))
        })
        .collect();
    let praticable = |p: Pos| {
        let p = p.normalized();
        actives.0.get(&p.tile).and_then(|&e| terrains.get(e).ok()).is_none_or(|t| {
            case(p.local).and_then(|k| t.terrain.passage.get(k)).is_some_and(|x| x & P_PIETON != 0 && x & P_EAU == 0)
        })
    };
    for d in liste {
        let voisines: Vec<&Emprise> = emprises.iter().filter(|e| e.centre.distance(d.emprise.centre) < 80.0).collect();
        for (u, m, mut o) in &mut unites {
            let gabarit = Gabarit::de(&catalogue, u.genre);
            if !crate::constructions::gene(&d.emprise, m.pos, m.cap, gabarit) {
                continue;
            }
            let reste = match *o {
                Ordre::Tenir => true,
                Ordre::Rejoindre { but } => crate::constructions::gene(&d.emprise, but, m.cap, gabarit),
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
                .filter(|p| !voisines.iter().any(|e| e.contient(*p, demi)) && praticable(*p))
                .min_by(|a, b| m.pos.distance(*a).total_cmp(&m.pos.distance(*b)))
                .unwrap_or_else(|| d.emprise.place(m.pos, 2.0 * ecart));
            info!("unité {} : s'écarte du chantier {}", u.numero, d.chantier);
            *o = Ordre::Rejoindre { but: place };
        }
    }
}

/// Applique les ordres reçus, dans l'ordre de réception ; numéros inconnus ignorés,
/// unités à bord aussi. Plusieurs unités à pied envoyées au même point s'y placent
/// en formation, par numéro croissant : en carré, le premier au centre du premier
/// rang (vers le nord). Plusieurs véhicules y vont en colonne, la tête au point
/// visé ([`colonne`]) ; l'infanterie qui les accompagne se forme alors au sud, à
/// l'écart de la colonne. Pour embarquer, en cercle autour de l'aéronef posé ou
/// du véhicule ; un véhicule n'embarque pas. Une unité qui reçoit un ordre quitte
/// sa colonne.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn appliquer_ordres(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    depots: Query<&crate::logistique::Depot>,
    mut lus: MessageReader<OrdreJoueur>,
    mut unites: Query<(Entity, &Unite, &mut Ordre, Option<&Dedans>, &Mobile)>,
    (actives, terrains): (Res<TilesActives>, Query<&TileActive>),
    aeronefs: Query<(&Aeronef, &Vol)>,
    vehicules: Query<(&Unite, &Mobile), With<crate::vehicules::Passagers>>,
    mut colonnes: ResMut<ProchaineColonne>,
    mut commands: Commands,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut index: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    let mut liste: Vec<(Entity, &Unite, Mut<Ordre>, Option<&Dedans>, &Mobile)> = unites.iter_mut().collect();
    for (k, (_, u, ..)) in liste.iter().enumerate() {
        index.insert(u.numero, k);
    }
    // Groupe de chaque unité au sol (ordre Ravitailler).
    let groupes: std::collections::BTreeMap<u32, u32> =
        liste.iter().map(|(_, u, ..)| (u.numero, u.formation)).collect();
    for o in ordres {
        let mut connues: Vec<usize> = o.unites.iter().filter_map(|n| index.get(n).copied()).collect();
        if matches!(o.consigne, Consigne::Embarquer { .. }) {
            connues.retain(|&k| !est_vehicule(&catalogue, liste[k].1.genre));
        }
        let n = connues.len();
        let (a_pied, roulants): (Vec<usize>, Vec<usize>) =
            connues.iter().partition(|&&k| !est_vehicule(&catalogue, liste[k].1.genre));
        // Colonne : plusieurs véhicules envoyés au même point.
        let colonne = (matches!(o.consigne, Consigne::Rejoindre { .. }) && roulants.len() > 1).then(|| {
            colonnes.0 += 1;
            colonnes.0
        });
        let colonnes_carre = (a_pied.len() as f32).sqrt().ceil().max(1.0) as usize;
        let ecart_formation = a_pied.iter().map(|&k| ecart(&catalogue, liste[k].1.genre)).fold(0.0f32, f32::max);
        // Avec des véhicules, l'infanterie se forme derrière (au sud) : hors de leur file d'arrivée.
        let recul = roulants
            .iter()
            .filter_map(|&k| Gabarit::de(&catalogue, liste[k].1.genre))
            .map(|g| g.longueur / 2.0 + colonne::INTERVALLE)
            .fold(0.0f32, f32::max);
        let mut rang_a_pied = 0;
        for (rang, k) in connues.into_iter().enumerate() {
            let vehicule = est_vehicule(&catalogue, liste[k].1.genre);
            let nouveau = match o.consigne {
                Consigne::Tenir => Ordre::Tenir,
                Consigne::Rejoindre { but } if vehicule => Ordre::Rejoindre { but },
                Consigne::Rejoindre { but } => {
                    let (c, l) = (rang_a_pied % colonnes_carre, rang_a_pied / colonnes_carre);
                    rang_a_pied += 1;
                    let dx = (c as f32 - (colonnes_carre - 1) as f32 / 2.0) * ecart_formation;
                    Ordre::Rejoindre { but: but.offset([dx, -(l as f32) * ecart_formation - recul]) }
                }
                Consigne::Embarquer { vehicule } => {
                    let pose = aeronefs
                        .iter()
                        .find(|(a, v)| a.numero == vehicule && v.phase == beta1_common::protocol::PhaseVol::Pose)
                        .map(|(_, v)| (v.pos, RAYON_EMBARQUEMENT));
                    let terrestre =
                        || vehicules.iter().find(|(u, _)| u.numero == vehicule).map(|(_, m)| (m.pos, RAYON_VEHICULE));
                    let Some((centre, rayon)) = pose.or_else(terrestre) else { continue };
                    let angle = std::f32::consts::TAU * rang as f32 / n as f32;
                    let but = centre.offset([rayon * angle.cos(), rayon * angle.sin()]);
                    Ordre::Embarquer { vehicule, but }
                }
                Consigne::Construire { ref elements, .. } => {
                    let sait = elements.iter().any(|e| {
                        catalogue
                            .construction(IdConstruction(e.construction))
                            .is_some_and(|t| t.batisseurs.contains(&liste[k].1.genre))
                    });
                    let Some((zone, rayon)) = zone_de_pose(elements).filter(|_| sait) else { continue };
                    Ordre::Batir { zone, rayon, chantier: None, but: None }
                }
                Consigne::Batir { zone } => {
                    if !catalogue.constructions().iter().any(|t| t.batisseurs.contains(&liste[k].1.genre)) {
                        continue;
                    }
                    Ordre::Batir { zone, rayon: RAYON_ZONE, chantier: None, but: None }
                }
                Consigne::Approvisionner { zone } => {
                    let logistique = catalogue
                        .unite(liste[k].1.genre)
                        .and_then(|t| t.vehicule.as_ref())
                        .is_some_and(|v| v.fret.is_some());
                    if !logistique {
                        continue;
                    }
                    Ordre::Approvisionner { zone, depot: None, etape: EtapeAppro::Bilan, but: None, depuis: tick.0 }
                }
                Consigne::Decontaminer { zone } => {
                    if vehicule {
                        continue;
                    }
                    Ordre::Decontaminer { zone, but: None }
                }
                Consigne::Incinerer { site } => {
                    // Les personnes sanitaires, et les véhicules qui ont un plateau ; les autres l'ignorent.
                    let t = catalogue.unite(liste[k].1.genre);
                    let peut = if vehicule {
                        t.and_then(|t| t.vehicule.as_ref()).and_then(|v| v.fret).is_some_and(|f| f.volume > 0.0)
                    } else {
                        t.is_some_and(|t| t.sanitaire)
                    };
                    if !peut {
                        continue;
                    }
                    match *liste[k].2 {
                        // Déjà affectée à ce site : elle continue ce qu'elle faisait.
                        Ordre::Incinerer { site: s, .. } if s == site => continue,
                        _ => Ordre::Incinerer {
                            site,
                            etape: if vehicule { EtapeIncineration::Collecte } else { EtapeIncineration::Cherche },
                            but: None,
                            depuis: tick.0,
                        },
                    }
                }
                Consigne::Ravitailler { unite, depot } => {
                    let logistique = catalogue
                        .unite(liste[k].1.genre)
                        .and_then(|t| t.vehicule.as_ref())
                        .is_some_and(|v| v.fret.is_some());
                    let groupe = groupes.get(&unite).copied();
                    let a = depots.iter().find(|d| d.numero == depot && d.navire.is_none()).map(|d| d.pos);
                    let (true, Some(groupe), Some(_)) = (logistique, groupe, a) else { continue };
                    Ordre::Ravitailler { groupe, depot, etape: EtapeRavitaillement::Suivre, but: None, depuis: tick.0 }
                }
                Consigne::Charger { depot, ressource, quantite, vers, navette } => {
                    let logistique = catalogue
                        .unite(liste[k].1.genre)
                        .and_then(|t| t.vehicule.as_ref())
                        .is_some_and(|v| v.fret.is_some());
                    let a = depots.iter().find(|d| d.numero == depot && d.navire.is_none()).map(|d| d.pos);
                    let ressource = IdRessource(ressource);
                    let (true, Some(a), Some(_)) = (logistique, a, catalogue.ressource(ressource)) else { continue };
                    Ordre::Charger {
                        depot,
                        ressource,
                        quantite,
                        vers,
                        etape: Etape::VersA,
                        but: Some(a),
                        depuis: tick.0,
                        navette,
                    }
                }
                Consigne::Entrer { tile, batiment } => {
                    let porte = actives
                        .0
                        .get(&tile)
                        .and_then(|&x| terrains.get(x).ok())
                        .and_then(|t| t.terrain.batiment(batiment).map(|b| b.porte));
                    let (false, Some(porte)) = (vehicule, porte) else { continue };
                    Ordre::Entrer { tile, batiment, but: Pos { tile, local: porte } }
                }
                Consigne::MissionDeFeu { centre, rayon, coups } => {
                    // Artillerie, et le centre à sa portée ; les autres l'ignorent.
                    let Some((_, arme)) = combat::arme_indirecte(&catalogue, liste[k].1.genre) else { continue };
                    let Some(t) = arme.indirect else { continue };
                    let d = liste[k].4.pos.distance(centre);
                    if !(t.portee_min..=t.portee_max).contains(&d) {
                        continue;
                    }
                    Ordre::MissionDeFeu { centre, rayon: f32::from(rayon), coups, depuis: tick.0 }
                }
                Consigne::Debarquer
                | Consigne::Patrouiller(_)
                | Consigne::Frapper { .. }
                | Consigne::Larguer { .. }
                | Consigne::Detacher
                | Consigne::Rattacher { .. }
                | Consigne::NavetteLargage { .. }
                | Consigne::Transborder { .. } => continue,
            };
            let (e, _, ordre, dedans, _) = &mut liste[k];
            // Entrée : elle sort pour tout autre ordre que tenir ou rester dans ce bâtiment.
            if let Some(d) = dedans {
                let reste = match nouveau {
                    Ordre::Tenir => true,
                    Ordre::Entrer { tile, batiment, .. } => (tile, batiment) == (d.tile, d.batiment),
                    _ => false,
                };
                if !reste {
                    commands.entity(*e).remove::<Dedans>();
                }
            }
            let nouveau = match (nouveau, dedans) {
                // Tenir, dedans : y rester.
                (Ordre::Tenir, Some(d)) => match **ordre {
                    Ordre::Entrer { tile, batiment, but } if (tile, batiment) == (d.tile, d.batiment) => {
                        Ordre::Entrer { tile, batiment, but }
                    }
                    _ => Ordre::Tenir,
                },
                (n, _) => n,
            };
            match colonne.filter(|_| vehicule) {
                Some(numero) => commands.entity(*e).insert(Colonne { numero, rang: colonne::NON_RANGE }),
                None => commands.entity(*e).remove::<Colonne>(),
            };
            if **ordre != nouveau {
                **ordre = nouveau;
            }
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
);

/// Boucle de réconciliation : de l'ordre (état désiré) et du trajet à l'intention de ce tick.
/// Arrivée à sa place près d'un aéronef, l'unité demande à monter à bord.
fn reconcilier(
    catalogue: Res<Catalogue>,
    mut unites: Query<EtatReconcilie>,
    mut embarquements: MessageWriter<DemandeEmbarquement>,
) {
    let mut demandes = Vec::new();
    for (u, m, ordre, mut trajet, mut intention, carburant, sante, dedans) in &mut unites {
        let Some(t) = catalogue.unite(u.genre) else { continue };
        // Entrée dans un bâtiment : elle ne bouge plus (B-02).
        if dedans {
            if intention.vitesse != [0.0; 2] {
                intention.vitesse = [0.0; 2];
            }
            continue;
        }
        let debandade = sante.is_some_and(|s| s.debandade.is_some());
        if let Ordre::Embarquer { vehicule, but } = *ordre
            && m.pos.distance(but) < PRES_DE_LA_PLACE
            && !debandade
        {
            demandes.push(DemandeEmbarquement { unite: u.numero, vehicule, pos: m.pos });
        }
        // Blessé, malade : plus lent ; en débandade, il court vers sa fuite (A-18).
        let facteur = sante.map_or(1.0, |s| s.vitesse);
        let vitesse = match crate::sante::but_voulu(ordre, sante) {
            None => [0.0; 2],
            // Véhicule à sec ou au plein : il attend, l'ordre reste.
            Some(_) if carburant.is_some_and(|c| c.immobile()) => [0.0; 2],
            // Trajet pas encore calculé, ou sans chemin : on attend sur place.
            Some(but) if trajet.pour != Some(but) || trajet.echec => [0.0; 2],
            Some(_) => {
                // Pas franchis.
                while trajet.pas.len() > 1 && trajet.pas.front().is_some_and(|p| m.pos.distance(p.pos) < PASSAGE) {
                    trajet.franchir();
                }
                match (trajet.pas.front().copied(), trajet.arrivee) {
                    (Some(p), _) => {
                        if trajet.pas.len() == 1 && m.pos.distance(p.pos) < ARRIVEE {
                            trajet.franchir();
                        }
                        // Le pas porte la vitesse permise : hors route, celle de l'unité ; sur la route,
                        // celle de sa classe d'itinéraire, bornée par la sienne.
                        vers(m.pos, p.pos, if debandade { p.vitesse.max(t.vitesse_course) } else { p.vitesse })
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
        let vitesse = [vitesse[0] * facteur, vitesse[1] * facteur];
        if intention.vitesse != vitesse {
            intention.vitesse = vitesse;
        }
    }
    demandes.sort_unstable_by_key(|d| d.unite);
    embarquements.write_batch(demandes);
}

/// Ce que [`suivre_logistique`] lit des unités au sol : identité, position, munitions, carburant.
type EtatMembre =
    (&'static Unite, &'static Mobile, Option<&'static combat::Feu>, Option<&'static crate::vehicules::Carburant>);

/// Fait avancer les ordres logistiques (D-03).
///
/// `Charger` : arrivé au dépôt A, le véhicule charge ; chargé, il part vers B ; arrivé, il
/// décharge ; déchargé, il tient, ou, en navette, repart vers A. Vers une unité, son but la
/// suit, une fois par seconde. Un dépôt ou une unité disparus, un trajet sans chemin : l'ordre
/// s'arrête là, il tient.
///
/// `Ravitailler` : il suit le chef du groupe à [`ESCORTE`] ; quand un membre à l'arrêt manque de
/// munitions ou de carburant qu'il porte, il s'en approche à [`ARRIVEE_UNITE`] (dépôt mobile) ;
/// quand il n'a plus de quoi servir un besoin, ou plus rien pour le groupe, il retourne au dépôt
/// charger de quoi refaire la dotation complète du groupe, puis revient.
#[allow(clippy::too_many_arguments)]
fn suivre_logistique(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut finies: MessageReader<crate::logistique::EtapeFinie>,
    depots: Query<&crate::logistique::Depot>,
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
    let depot = |n: u32| depots.iter().find(|d| d.numero == n).map(|d| (d.pos, d.rayon));
    let unite = |n: u32| membres.iter().find(|(u, ..)| u.numero == n).map(|(_, m, ..)| m.pos);
    // Le trajet vers `but` est fini (ou n'a pas de chemin).
    let fini = |t: &Trajet, but: Pos| t.pour == Some(but) && (t.echec || t.pas.is_empty());
    // Arrivé à un dépôt : dans son rayon, près du centre ou au bout du trajet.
    let au_depot = |n: u32, m: &Mobile, t: &Trajet, but: Pos| {
        depot(n).is_some_and(|(pos, rayon)| {
            let d = m.pos.distance(pos);
            d <= rayon && (d <= ARRIVEE_DEPOT || fini(t, but))
        })
    };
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
            Ordre::Approvisionner { zone, depot: d, etape, but, depuis } => {
                let avec = |depot, etape, but, depuis| Ordre::Approvisionner { zone, depot, etape, but, depuis };
                let fin = finies.contains(&(u.numero, depuis));
                match etape {
                    // Une fois par seconde : ce qu'il porte d'utile va à la zone ; sinon, au dépôt
                    // le plus proche qui a ce qui manque ; rien ne manque, l'ordre est rempli.
                    EtapeAppro::Bilan if seconde => {
                        let besoins =
                            crate::logistique::besoins_zone(&catalogue, chantiers.iter(), depots.iter(), zone);
                        let cargo = cargaisons.iter().find(|(x, _)| x.numero == u.numero).map(|(_, c)| c);
                        let porte = |r| cargo.map_or(0.0, |c| c.quantite(r));
                        if besoins.keys().any(|&r| porte(r) > crate::logistique::VIDE) {
                            avec(None, EtapeAppro::VersZone, Some(zone), tick.0)
                        } else if besoins.is_empty() {
                            info!("véhicule {} : plus aucun chantier de la zone n'attend de matériaux", u.numero);
                            Ordre::Tenir
                        } else {
                            match crate::logistique::depot_pour(&besoins, depots.iter(), zone) {
                                Some(n) => avec(Some(n), EtapeAppro::VersDepot, depot(n).map(|x| x.0), tick.0),
                                // Rien nulle part : il attend sur place qu'un dépôt en ait.
                                None => continue,
                            }
                        }
                    }
                    EtapeAppro::VersDepot => match (d, but) {
                        (Some(_), Some(b)) if trajet.pour == Some(b) && trajet.echec => Ordre::Tenir,
                        (Some(n), Some(b)) if au_depot(n, m, trajet, b) => {
                            avec(Some(n), EtapeAppro::Chargement, None, tick.0)
                        }
                        (Some(n), Some(_)) if depot(n).is_some() => continue,
                        _ => avec(None, EtapeAppro::Bilan, None, depuis),
                    },
                    EtapeAppro::Chargement if fin => avec(None, EtapeAppro::Bilan, None, depuis),
                    EtapeAppro::VersZone => match but {
                        Some(b) if trajet.pour == Some(b) && trajet.echec => {
                            if m.pos.distance(zone) <= RAYON_ZONE {
                                avec(None, EtapeAppro::Dechargement, None, tick.0)
                            } else {
                                Ordre::Tenir
                            }
                        }
                        Some(b) if m.pos.distance(zone) <= ARRIVEE_DEPOT || fini(trajet, b) => {
                            avec(None, EtapeAppro::Dechargement, None, tick.0)
                        }
                        Some(_) => continue,
                        None => avec(None, EtapeAppro::VersZone, Some(zone), depuis),
                    },
                    EtapeAppro::Dechargement if fin => avec(None, EtapeAppro::Bilan, None, depuis),
                    _ => continue,
                }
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
                        let porte = |r| cargo.map_or(0.0, |c| c.quantite(r));
                        // Besoins des membres à l'arrêt : ressources qui leur manquent.
                        let mut besoins = std::collections::BTreeSet::new();
                        for (x, mx, feu, carburant) in &groupe_ {
                            if mx.vitesse[0].hypot(mx.vitesse[1]) >= 0.2 {
                                continue;
                            }
                            let Some(t) = catalogue.unite(x.genre) else { continue };
                            if let Some(f) = feu {
                                for (d, e) in t.armes.iter().zip(&f.armes) {
                                    let Some(arme) = catalogue.arme(d.arme) else { continue };
                                    for ((mu, &dot), &n) in arme.munitions.iter().zip(&d.coups).zip(&e.munitions) {
                                        if n < dot {
                                            besoins.insert(mu.ressource);
                                        }
                                    }
                                }
                            }
                            if let (Some(c), Some(v)) = (carburant, t.vehicule.as_ref())
                                && c.litres < v.reservoir
                            {
                                besoins.insert(v.carburant);
                            }
                        }
                        let dotation =
                            crate::logistique::dotation_du_groupe(&catalogue, groupe_.iter().map(|x| x.0), u.numero);
                        let vide = dotation.keys().all(|&r| porte(r) <= 0.0);
                        let sert = besoins.iter().any(|&r| porte(r) > 0.0);
                        if vide || (!besoins.is_empty() && !sert) {
                            info!("véhicule {} : retour au dépôt {a} pour le groupe {groupe}", u.numero);
                            avec(EtapeRavitaillement::VersDepot, Some(pos_depot), tick.0)
                        } else {
                            let cible = if sert { ARRIVEE_UNITE } else { ESCORTE };
                            let d = m.pos.distance(chef);
                            let nouveau_but = if d <= cible {
                                None
                            } else if d > cible + SUIVRE_UNITE || but.is_some() {
                                // En route : le but suit le chef, une fois par seconde.
                                match but {
                                    Some(b) if !(seconde && chef.distance(b) > SUIVRE_UNITE) => Some(b),
                                    _ => Some(chef),
                                }
                            } else {
                                None
                            };
                            avec(EtapeRavitaillement::Suivre, nouveau_but, depuis)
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
                info!("véhicule {} : ordre logistique terminé", u.numero);
            }
            **ordre = nouveau;
        }
    }
}

/// Quand des cases se ferment (construction bâtie), les unités proches refont leur trajet.
fn replanifier(mut lus: MessageReader<Bloquer>, mut unites: Query<(&Mobile, &mut Trajet)>) {
    let tiles: std::collections::BTreeSet<TileId> = lus.read().map(|b| b.tile).collect();
    if tiles.is_empty() {
        return;
    }
    for (m, mut trajet) in &mut unites {
        let proche = tiles.iter().any(|&t| m.pos.distance(Pos { tile: t, local: [0.0; 2] }) < RAYON_REPLANIFIER);
        if proche && trajet.pour.is_some() {
            trajet.pour = None;
        }
    }
}

/// Les bâtisseurs choisissent leur chantier : ceux dont le chantier vient d'être bâti (ou n'est
/// plus ouvert) tout de suite, ceux qui n'en ont pas une fois par seconde. Par numéro, parmi les
/// chantiers ouverts de la zone : d'abord un chantier commencé sous son minimum, puis un sous le
/// double de son minimum, puis un vide, le plus proche à chaque fois.
fn choisir_chantiers(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    chantiers: Query<&Construction>,
    mut unites: Query<(&Unite, &Mobile, &mut Ordre)>,
) {
    let mut toutes: Vec<&Construction> = chantiers.iter().collect();
    toutes.sort_unstable_by_key(|c| c.numero);
    let ouverts: Vec<(&Construction, Emprise)> = toutes
        .iter()
        .filter(|c| !c.batie() && dessous_bati(c, &toutes))
        .filter_map(|c| catalogue.construction(c.genre).map(|t| (*c, Emprise::de(t, c.pos, c.cap))))
        .collect();
    let ouvert = |n: u32| ouverts.binary_search_by_key(&n, |(c, _)| c.numero).ok();
    // Emprises de toutes les constructions : une place de travail n'est dans aucune autre.
    let emprises: Vec<(u32, Emprise)> = toutes
        .iter()
        .filter_map(|c| catalogue.construction(c.genre).map(|t| (c.numero, Emprise::de(t, c.pos, c.cap))))
        .collect();
    let mut affectes: std::collections::BTreeMap<u32, u16> = std::collections::BTreeMap::new();
    let mut a_choisir = Vec::new();
    let cherche = tick.0.is_multiple_of(PERIODE_CHANTIER);
    for (u, m, o) in &unites {
        let Ordre::Batir { chantier, .. } = *o else { continue };
        match chantier.and_then(ouvert) {
            Some(_) => *affectes.entry(chantier.unwrap_or_default()).or_insert(0) += 1,
            None if chantier.is_some() || cherche => a_choisir.push((u.numero, u.genre, m.pos)),
            None => {}
        }
    }
    if a_choisir.is_empty() {
        return;
    }
    a_choisir.sort_unstable_by_key(|x| x.0);
    let mut choix: std::collections::BTreeMap<u32, Option<(u32, Pos)>> = std::collections::BTreeMap::new();
    for (numero, genre, pos) in a_choisir {
        let zone = unites.iter().find(|(u, ..)| u.numero == numero).and_then(|(_, _, o)| match *o {
            Ordre::Batir { zone, rayon, .. } => Some((zone, rayon)),
            _ => None,
        });
        let Some((zone, rayon)) = zone else { continue };
        let meilleur = ouverts
            .iter()
            .filter(|(c, _)| {
                c.pos.distance(zone) <= rayon
                    && catalogue.construction(c.genre).is_some_and(|t| t.batisseurs.contains(&genre))
            })
            .map(|(c, e)| {
                let min = catalogue.construction(c.genre).map_or(1, |t| t.batisseurs_min);
                // D'abord un chantier commencé sous son minimum (il attend), puis un sous le double
                // (il ira plus vite), puis un chantier vide ; au-delà du double, un bâtisseur
                // n'ajoute rien. Pas de bâtisseur seul sur un chantier quand un autre en manque.
                let n = affectes.get(&c.numero).copied().unwrap_or(0);
                let complet = match n {
                    n if n > 0 && n < min => 0u8,
                    n if n > 0 && n < min.saturating_mul(2) => 1,
                    0 => 2,
                    _ => 3,
                };
                (complet, e.distance(pos), c.numero, *e)
            })
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let retenu = meilleur.map(|(_, _, n, e)| {
            *affectes.entry(n).or_insert(0) += 1;
            let voisines: Vec<&Emprise> = emprises
                .iter()
                .filter(|(m, o)| *m != n && o.centre.distance(e.centre) < 40.0)
                .map(|(_, o)| o)
                .collect();
            let libre = |p: &Pos| !voisines.iter().any(|o| o.contient(*p, MARGE_PLACE));
            let place = Some(e.place(pos, ECART_PLACE))
                .filter(libre)
                .or_else(|| {
                    e.places(ECART_PLACE)
                        .into_iter()
                        .filter(libre)
                        .min_by(|a, b| pos.distance(*a).total_cmp(&pos.distance(*b)))
                })
                .unwrap_or_else(|| e.place(pos, ECART_PLACE));
            (n, place)
        });
        choix.insert(numero, retenu);
    }
    for (u, _, mut o) in &mut unites {
        let Some(retenu) = choix.get(&u.numero) else { continue };
        let Ordre::Batir { zone, rayon, .. } = *o else { continue };
        let nouveau = Ordre::Batir { zone, rayon, chantier: retenu.map(|r| r.0), but: retenu.map(|r| r.1) };
        if *o != nouveau {
            *o = nouveau;
        }
    }
}

/// Période où une unité qui décontamine choisit sa case (ticks) : 1 s.
const PERIODE_CORPS: u64 = 20;

/// Les unités qui décontaminent choisissent, une fois par seconde, la case de 10 m de la zone
/// qui a des corps la plus proche d'elles (sauf la case du tas, au centre) ; sans corps, elles
/// attendent sur place qu'il en tombe.
fn choisir_corps(tick: Res<Tick>, corps: Res<crate::corps::Corps>, mut unites: Query<(&Unite, &Mobile, &mut Ordre)>) {
    if !tick.0.is_multiple_of(PERIODE_CORPS) {
        return;
    }
    use beta1_common::protocol::{CASE_CORPS, CASES_CORPS};
    for (_, m, mut o) in &mut unites {
        let Ordre::Decontaminer { zone, but } = *o else { continue };
        if but.is_some_and(|b| corps.en(b) > 0) {
            continue;
        }
        let tas = crate::corps::case(zone.local).map(|k| (zone.tile, k));
        let mut meilleur: Option<(f32, Pos)> = None;
        for di in -1..=1 {
            for dj in -1..=1 {
                let t = TileId { ix: zone.tile.ix + di, iy: zone.tile.iy + dj };
                let Some(c) = corps.tiles.get(&t) else { continue };
                for &k in c.cases.keys() {
                    if tas == Some((t, k)) {
                        continue;
                    }
                    let (i, j) = (usize::from(k) % CASES_CORPS, usize::from(k) / CASES_CORPS);
                    let centre = Pos {
                        tile: t,
                        local: [(i as f32 + 0.5) * CASE_CORPS - 500.0, (j as f32 + 0.5) * CASE_CORPS - 500.0],
                    };
                    if centre.distance(zone) > RAYON_ZONE {
                        continue;
                    }
                    let d = centre.distance(m.pos);
                    if meilleur.is_none_or(|(x, _)| d < x) {
                        meilleur = Some((d, centre));
                    }
                }
            }
        }
        let nouveau = Ordre::Decontaminer { zone, but: meilleur.map(|(_, p)| p) };
        if *o != nouveau {
            *o = nouveau;
        }
    }
}

/// Les morts de blessures ou de maladie (A-17, A-18) : retirés, leur corps reste ; ils ne se
/// relèvent pas.
fn deceder(
    planifications: Res<Planifications>,
    mut lus: MessageReader<crate::sante::Deces>,
    unites: Query<(Entity, &Unite, Option<&Mobile>)>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
    mut pertes: MessageWriter<crate::sante::UnitePerdue>,
    mut commands: Commands,
) {
    let morts: std::collections::BTreeSet<u32> = lus.read().map(|d| d.unite).collect();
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
        let Some(t) = catalogue.unite(r.genre) else { continue };
        if t.armes.is_empty() {
            commands.entity(e).remove::<Feu>();
        } else {
            commands.entity(e).insert(Feu::new(t.armes.iter().map(|_| [0; MAX_MUNITIONS]), m.map_or(0.0, |m| m.cap)));
        }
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
        commands.entity(e).remove::<Mobile>().insert((
            ABord { vehicule: x.vehicule },
            Ordre::Tenir,
            Trajet::default(),
            Intention::default(),
        ));
    }
}

/// Les unités arrivées devant la porte du bâtiment de leur ordre `Entrer` y entrent, par
/// numéro croissant, tant qu'il reste de la place ; les autres attendent devant (B-02).
/// Entrée, une unité se tient devant la porte.
#[allow(clippy::type_complexity)]
fn entrer(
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

/// Les unités débarquées retrouvent le sol, à leur place, et tiennent.
fn descendre(mut lus: MessageReader<Debarque>, unites: Query<(Entity, &Unite), With<ABord>>, mut commands: Commands) {
    let debarques: Vec<Debarque> = lus.read().copied().collect();
    if debarques.is_empty() {
        return;
    }
    let index = par_numero(unites.iter());
    for x in debarques {
        let Some(&e) = index.get(&x.unite) else { continue };
        commands.entity(e).remove::<ABord>().insert(Mobile { pos: x.pos, cap: 0.0, vitesse: [0.0; 2] });
    }
}

/// Les unités perdues avec leur aéronef disparaissent (sans corps ni zombie).
fn perdre(mut lus: MessageReader<Perdue>, unites: Query<(Entity, &Unite), With<ABord>>, mut commands: Commands) {
    let perdues: Vec<Perdue> = lus.read().copied().collect();
    if perdues.is_empty() {
        return;
    }
    let index = par_numero(unites.iter());
    for x in perdues {
        if let Some(&e) = index.get(&x.unite) {
            commands.entity(e).despawn();
            info!("unité {} perdue avec son aéronef", x.unite);
        }
    }
}

/// Une fois par seconde, les tiles autour des unités au sol (elle et ses 8 voisines) sont demandées ;
/// autour d'une unité qui a des drones de reconnaissance (télépilote), toutes celles que touche
/// le disque de leur rayon, comme si un soldat y était : ses drones y repèrent les zombies.
/// Une tile déjà active est demandée aussi : la demande renouvelle son bail (A-01).
fn activer_autour(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: Query<(&Unite, &Mobile)>,
    mut activer: MessageWriter<ActiverTile>,
) {
    if !tick.0.is_multiple_of(PERIODE_DEMANDE) {
        return;
    }
    let mut voulues = std::collections::BTreeSet::new();
    for (u, m) in &unites {
        let drones = catalogue.unite(u.genre).map_or(0.0, |t| t.reconnaissance);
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

/// Déplacement : l'intention appliquée pendant un tick.
fn avancer(mut unites: Query<(&Intention, &mut Mobile)>) {
    for (i, mut m) in &mut unites {
        let v = i.vitesse;
        if v == [0.0; 2] && m.vitesse == [0.0; 2] {
            continue;
        }
        if v != [0.0; 2] {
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

crate::sauvegarde::format::sauver_struct!(Unite { numero, genre, formation, rang });
crate::sauvegarde::format::sauver_struct!(Mobile { pos, cap, vitesse });
crate::sauvegarde::format::sauver_struct!(Intention { vitesse });
crate::sauvegarde::format::sauver_struct!(Mordue { depuis, au, genre });
crate::sauvegarde::format::sauver_struct!(ABord { vehicule });
crate::sauvegarde::format::sauver_struct!(Dedans { tile, batiment });

impl crate::sauvegarde::format::Sauver for Ordre {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match self {
            Ordre::Tenir => w.u8(0),
            Ordre::Rejoindre { but } => {
                w.u8(1);
                but.ecrire(w);
            }
            Ordre::Embarquer { vehicule, but } => {
                w.u8(2);
                vehicule.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Batir { zone, rayon, chantier, but } => {
                w.u8(3);
                zone.ecrire(w);
                rayon.ecrire(w);
                chantier.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Approvisionner { zone, depot, etape, but, depuis } => {
                w.u8(10);
                zone.ecrire(w);
                depot.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Entrer { tile, batiment, but } => {
                w.u8(7);
                tile.ecrire(w);
                batiment.ecrire(w);
                but.ecrire(w);
            }
            Ordre::MissionDeFeu { centre, rayon, coups, depuis } => {
                w.u8(8);
                centre.ecrire(w);
                rayon.ecrire(w);
                coups.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Decontaminer { zone, but } => {
                w.u8(6);
                zone.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Ravitailler { groupe, depot, etape, but, depuis } => {
                w.u8(5);
                groupe.ecrire(w);
                depot.ecrire(w);
                w.u8(*etape as u8);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Incinerer { site, etape, but, depuis } => {
                w.u8(9);
                site.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Charger { depot, ressource, quantite, vers, etape, but, depuis, navette } => {
                w.u8(4);
                navette.ecrire(w);
                depot.ecrire(w);
                ressource.ecrire(w);
                quantite.ecrire(w);
                vers.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        use crate::sauvegarde::format::Sauver;
        Ok(match r.u8()? {
            0 => Ordre::Tenir,
            1 => Ordre::Rejoindre { but: Sauver::lire(r)? },
            2 => Ordre::Embarquer { vehicule: Sauver::lire(r)?, but: Sauver::lire(r)? },
            3 => Ordre::Batir {
                zone: Sauver::lire(r)?,
                rayon: Sauver::lire(r)?,
                chantier: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
            },
            10 => Ordre::Approvisionner {
                zone: Sauver::lire(r)?,
                depot: Sauver::lire(r)?,
                etape: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            6 => Ordre::Decontaminer { zone: Sauver::lire(r)?, but: Sauver::lire(r)? },
            9 => Ordre::Incinerer {
                site: Sauver::lire(r)?,
                etape: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            7 => Ordre::Entrer { tile: Sauver::lire(r)?, batiment: Sauver::lire(r)?, but: Sauver::lire(r)? },
            8 => Ordre::MissionDeFeu {
                centre: Sauver::lire(r)?,
                rayon: Sauver::lire(r)?,
                coups: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            5 => {
                let (groupe, depot) = (Sauver::lire(r)?, Sauver::lire(r)?);
                let etape = match r.u8()? {
                    0 => EtapeRavitaillement::Suivre,
                    1 => EtapeRavitaillement::VersDepot,
                    2 => EtapeRavitaillement::Chargement,
                    _ => return Err(beta1_common::codec::Invalid),
                };
                Ordre::Ravitailler { groupe, depot, etape, but: Sauver::lire(r)?, depuis: Sauver::lire(r)? }
            }
            4 => {
                let navette = Sauver::lire(r)?;
                let (depot, ressource, quantite) = (Sauver::lire(r)?, Sauver::lire(r)?, Sauver::lire(r)?);
                let (vers, etape) = (Sauver::lire(r)?, Sauver::lire(r)?);
                Ordre::Charger {
                    depot,
                    ressource,
                    quantite,
                    vers,
                    etape,
                    but: Sauver::lire(r)?,
                    depuis: Sauver::lire(r)?,
                    navette,
                }
            }
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let p = places_a_pied(&Terrain::mer(t), Pos { tile: t, local: [0.0; 2] }, 3);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2].local, [0.0, -4.0]);
    }
}
