//! Aéronefs (UNITS.md, aérien ; SYSTEMES, véhicules) : vol, poser, carburant, transport.
//!
//! Le joueur ne pilote pas : il donne un ordre, l'aéronef le poursuit (D-02),
//! comme une unité. `Rejoindre` : il monte à sa hauteur de croisière en prenant
//! de la vitesse, vole vers le point, perd de la hauteur en approchant, y
//! cherche une case où se poser (ni eau ni bâti, assez large pour le rotor,
//! loin des autres aéronefs) et descend s'y poser ; l'ordre est alors rempli :
//! il tient. `Tenir` en vol : vol stationnaire. `Debarquer`, posé : ses
//! passagers descendent à côté de lui.
//!
//! Les décisions disent la vitesse qu'il veut ; il la prend avec son inertie
//! ([`inertie`]). Ceux qui vont au même endroit volent en formation ([`escadrille`]).
//!
//! Un aéronef est un **contenant** (SYSTEMES, véhicules) : une unité qui monte
//! à bord quitte le sol (le plugin des unités lui retire sa position), et
//! l'aéronef la compte dans sa [`Soute`] ; au débarquement, elle redescend sur
//! une case praticable à côté de lui. Les deux plugins s'échangent des
//! messages ([`DemandeEmbarquement`], [`Embarque`], [`Debarque`], [`ParLeToit`], [`Perdue`]),
//! chacun n'écrit que ses composants. La suite des numéros est commune aux
//! unités et aux aéronefs : un ordre les désigne de la même façon.
//!
//! **Carburant** : consommé en vol ; posé à portée d'un dépôt qui en a, il fait
//! le plein ([`crate::logistique`]). Réservoir vide en vol : **panne sèche**,
//! il descend se poser où il est (autorotation) et reste au sol, vide ; en
//! mer, il est perdu avec ses passagers. Une explosion ou le feu l'avarie, ou le détruit ([`avaries`]) : il en reste une
//! épave ([`epaves`]). À sa réserve, ou à court de munitions, une patrouille
//! ou une frappe s'arrête et il se replie ([`repli`]) ; en vol stationnaire ou entre deux points de
//! passage ([`passages`]), à sa réserve aussi, s'il y a un dépôt où aller.
//!
//! Il n'active une tile qu'à son point de poser (SYSTEMES, simulation par
//! tiles) : les tiles autour du point sont demandées dès qu'il y va. En vol,
//! le rotor s'entend : les zombies vont vers le bruit (ZOMBIES.md).
//!
//! Ce qui précède vaut pour les hélicoptères et les drones à voilure tournante.
//! Les **avions** (voilure fixe : piste, roulage, virages, axe de frappe) ont
//! leurs propres décisions et leur propre vol ([`avion`]) ; le reste (soute,
//! plein, bombes) est commun. Un aéronef qui emporte des bombes ([`Emport`]) les
//! reprend au dépôt, posé, comme son carburant.

//!
//! Un hélicoptère se pose aussi sur le **pont d'envol** d'un navire ([`pont`]) : il l'y suit,
//! et la soute d'aviation du navire lui sert de dépôt ; ses passagers y passent à bord. Un
//! aéronef **armé** (mitrailleuses de sabord) tire seul, comme une unité
//! ([`crate::unites::Feu`], écrit par le combat) : en vol stationnaire ou en patrouille, il
//! active les tiles qu'il survole, pour y trouver des cibles. Celui qui porte des roquettes ou des
//! missiles les tire sur ordre, le long d'un axe ([`passe`]). Sans place où se poser, ou au-dessus d'un bâtiment, il fait
//! monter et descendre au **treuil** ; il emporte un véhicule léger sous **élingue** ([`treuil`]). Celui qui a des places
//! vide un porte-hélicoptères de ses formations à pied, ou l'en remplit, par rotations ([`heliportage`]).
//!
//! Un **avion de transport** prend des véhicules en soute ([`soute`]), porte du fret (mission,
//! [`navette`]) et le largue, ou fait sauter ses passagers ([`saut`]) ; un ravitailleur donne du
//! carburant en vol ([`ravitaillement`]).

mod avaries;
pub mod avion;
mod axe;
mod ecopage;
mod embarque;
pub mod entretien;
pub mod epaves;
pub mod escadrille;
mod fret;
pub mod heliportage;
pub mod inertie;
pub mod navette;
mod neufs;
pub mod passages;
pub mod passe;
pub mod pistes;
pub mod plafond;
pub mod pont;
pub mod ravitaillement;
mod repli;
pub mod saut;
pub mod service;
pub mod soute;
mod tour;
pub mod treuil;
pub mod zones;

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId, cap_radians};
use beta1_common::protocol::{Consigne, Largage, Patrouille, PhaseVol, RefusVol};

use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::{AeronefInitial, Catalogue, Gabarit, IdAeronef, TypeAeronef, TypeBombe};
use crate::commandement::constitues::Appartenance;
use crate::constructions::{Construction, ConstructionsEnAttente};
use crate::etat::Inscrire;
use crate::logistique::{Cargaison, Demande, Demandeur, Depots, Livraison, Rendu, Repris, Service, VIDE};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navires::{Nage, Navire};
use crate::rembarquement::AppelsDesEngins;
use crate::tiles::terrain::{P_EAU, Terrain, case};
use crate::tiles::{ActiverTile, MiseEnService, TileActive, TilesActives, autour};
use crate::unites::{Deploiement, Feu, OrdreJoueur, ProchaineUnite, ReceptionOrdres, Reflexes};
pub use avaries::{Cellule, Touches};
use avion::Avion;
use entretien::Potentiel;
use epaves::Epaves;
use escadrille::Escadrilles;
pub use fret::{Mission, MissionFret, Prise};
use heliportage::Heliportage;
use inertie::{Elan, gagner, passer, rejoindre, vers_la_hauteur};
use navette::NavetteLargage;
use passages::Passages;
use passe::Passe;
use pont::{Appontage, Spots, SurLePont, SurPont, ponts};
use ravitaillement::EnRavitaillement;
use saut::Sauteurs;
pub use soute::Soute;
pub use treuil::ParLeToit;
use treuil::Treuillage;
use zones::case_libre;

/// Période de l'activation des tiles par la reconnaissance d'un drone (ticks) : 1 s.
const RECONNAISSANCE: u64 = crate::app::secondes(1);
/// Posé à moins de cela du point demandé, il ne redécolle pas (m).
const DEJA_LA: f32 = 30.0;
/// Distance horizontale sous laquelle le point est atteint (m).
const ARRIVEE: f32 = 0.5;
/// Au-delà de cette distance de l'aéronef, une unité ne peut pas monter à bord (m).
pub const PORTEE_EMBARQUEMENT: f32 = 15.0;
/// Période du bruit du rotor et des demandes de plein (ticks) : 1 s.
pub(crate) const PERIODE: u64 = crate::app::secondes(1);
/// Vitesse de descente en panne sèche, en multiple de la vitesse verticale (autorotation) ; près du sol, il l'amortit :
/// vitesse où il touche (m/s), et ce que chaque mètre de hauteur y ajoute.
const AUTOROTATION: f32 = 1.5;
const ARRONDI: (f32, f32) = (2.5, 0.5);
/// Réserve de carburant (part du réservoir) : sous elle, une patrouille s'arrête, un avion rentre et un
/// hélicoptère va se poser au dépôt le plus proche qui a son carburant.
const RESERVE: f32 = 0.25;
/// À moins de cela d'un point de passage, un hélicoptère l'a survolé (m).
const SUR_LE_CIRCUIT: f32 = 30.0;
/// À moins de cela du point courant d'un circuit de patrouille, un hélicoptère suit le circuit (m) ; plus loin, il le rejoint.
const PRES_DU_CIRCUIT: f32 = 90.0;
/// Part de son allure, et de ce qu'il peut virer, qu'il met à une patrouille.
const EN_PATROUILLE: (f32, f32) = (0.92, 0.6);
/// Un hélicoptère monte droit jusqu'à cette hauteur (m) avant de prendre de la vitesse, qu'il a toute à cette part de sa
/// hauteur de croisière plus haut.
pub(crate) const DEGAGEMENT: f32 = 25.0;
const TRANSITION: f32 = 0.4;
/// Approche d'un hélicoptère : hauteur au-dessus du point où il se pose (m), et pente depuis cette distance (m).
const APPROCHE: f32 = 25.0;
const PENTE: (f32, f32) = (0.15, 40.0);
/// À moins de cela sous la hauteur qu'il veut, un hélicoptère l'a prise ; plus bas que cela, il remonte (m).
const A_SA_HAUTEUR: f32 = 2.0;
const REMONTE: f32 = 15.0;
/// À cette distance du point demandé, il choisit la case où se poser (m).
const CHOIX: f32 = 300.0;
/// Descente vers le sol : la vitesse où il le touche (m/s), et ce que chaque mètre de hauteur y ajoute.
const TOUCHER: (f32, f32) = (1.2, 0.35);
/// Vitesse où il corrige sa position en descendant, à terre et sur un pont (m/s).
const CORRECTION: (f32, f32) = (2.0, 6.0);
/// Part de son allure que donne sa catapulte à un drone.
const CATAPULTE: f32 = 0.7;

/// Identité d'un aéronef ; changements rares.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aeronef {
    /// Numéro, dans la même suite que les unités.
    pub numero: u32,
    /// Type (catalogue).
    pub genre: IdAeronef,
}

/// Vol : position, hauteur, mouvement et phase, mis à jour ensemble.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Vol {
    /// Position au sol, sous l'aéronef.
    pub pos: Pos,
    /// Hauteur au-dessus du sol (m).
    pub hauteur: f32,
    /// Cap (radians, 0 vers l'est).
    pub cap: f32,
    /// Vitesse horizontale voulue à ce tick (m/s).
    pub vitesse: [f32; 2],
    /// Vitesse verticale voulue à ce tick (m/s).
    pub vz: f32,
    /// Cap voulu à ce tick par un hélicoptère qui ne le règle pas sur sa marche (radians).
    pub nez: Option<f32>,
    /// Son mouvement ([`inertie`]).
    pub elan: Elan,
    /// Phase.
    pub phase: PhaseVol,
    /// Case où se poser, une fois choisie, et le point demandé pour lequel elle l'a été.
    pub poser: Option<(Pos, Pos)>,
    /// Point courant sur le circuit de patrouille (paramètre de 0 à 1, sans borne : il
    /// compte les tours) ; sans objet hors patrouille.
    pub avance: f32,
    /// Circuit et point de départ pour lesquels `avance` vaut : un nouvel ordre de
    /// patrouille y fait entrer l'aéronef à son point de départ.
    pub circuit: Option<(Patrouille, f32)>,
}

impl Vol {
    /// Posé là, à cette hauteur (celle d'un pont, ou 0).
    fn pose(pos: Pos, hauteur: f32, cap: f32) -> Vol {
        let (vitesse, vz, nez, elan, phase) = ([0.0; 2], 0.0, None, Elan::default(), PhaseVol::Pose);
        Vol { pos, hauteur, cap, vitesse, vz, nez, elan, phase, poser: None, avance: 0.0, circuit: None }
    }

    /// Il vole : ni posé, ni au roulage, ni en panne.
    pub fn en_l_air(&self) -> bool {
        matches!(self.phase, PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente | PhaseVol::Treuil)
    }
}

/// Carburant à bord (L).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Reservoir(pub f32);

/// Armement à bord : `nombre` bombes de son chargement `chargement` (`TypeAeronef::chargements`) ;
/// `voulu` : celui que le joueur a choisi (ordre `Armer`), pris posé, à portée d'un dépôt.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Emport {
    /// Bombes, ou largages d'eau, à bord.
    pub nombre: u16,
    /// Eau versée qui ne fait pas encore un largage (L).
    pub reste: f32,
    /// Chargement porté.
    pub chargement: u8,
    /// Chargement choisi.
    pub voulu: u8,
}

impl Emport {
    /// Un aéronef du type `t`, armé de ce chargement.
    fn plein(t: &TypeAeronef, chargement: u8) -> Emport {
        let nombre = t.emport(chargement).map_or(0, |(_, n)| n);
        Emport { nombre, reste: 0.0, chargement, voulu: chargement }
    }

    /// Il prend des passagers et du fret ([`TypeAeronef::transporte`]) : pas quand il va prendre un autre chargement.
    pub fn transporte(&self, t: &TypeAeronef) -> bool {
        t.transporte(self.chargement) && t.transporte(self.voulu)
    }

    /// Le joueur choisit le chargement `voulu`, pris posé ([`changer_chargement`]). La soute d'un aéronef chargé (`plein`),
    /// ou qui va l'être, reste au transport.
    fn choisir(&mut self, t: &TypeAeronef, voulu: u8, plein: bool) {
        let existe = usize::from(voulu) < t.chargements.len();
        if existe && (!plein || t.transporte(voulu)) {
            self.voulu = voulu;
        }
    }

    /// Reçoit `q` unités de sa munition, à `unite` par largage et `max` largages au plus.
    fn recevoir(&mut self, q: f32, unite: f32, max: u16) {
        let total = self.reste + q;
        let k = (total / unite + 1e-3).floor();
        self.nombre = (u32::from(self.nombre) + k as u32).min(u32::from(max)) as u16;
        self.reste = if self.nombre == max { 0.0 } else { (total - k * unite).max(0.0) };
    }
    /// Tout ce qu'il a, en unités de sa munition.
    fn quantite(&self, unite: f32) -> f32 {
        f32::from(self.nombre) * unite + self.reste
    }
    /// Rend `q` unités de sa munition.
    fn rendre(&mut self, q: f32, unite: f32) {
        let total = (self.quantite(unite) - q).max(0.0);
        self.nombre = (total / unite + 1e-3).floor() as u16;
        self.reste = (total - f32::from(self.nombre) * unite).max(0.0);
    }
}

/// La bombe du chargement d'un aéronef.
fn bombe_de<'a>(catalogue: &'a Catalogue, a: &Aeronef, emport: &Emport) -> Option<&'a TypeBombe> {
    catalogue.bombe(catalogue.aeronef(a.genre)?.emport(emport.chargement)?.0)
}

/// État désiré de l'aéronef (D-02).
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub enum OrdreVol {
    /// Rester posé, ou en vol stationnaire.
    #[default]
    Tenir,
    /// Aller se poser au plus près de ce point.
    Poser {
        /// Point demandé.
        but: Pos,
    },
    /// Posé : faire descendre les passagers.
    Debarquer,
    /// Aller se poser sur le pont d'envol de ce navire (hélicoptères, [`pont`]).
    Apponter {
        /// Numéro du navire.
        navire: u32,
    },
    /// Se tenir au treuil au-dessus de ce point, ou de ce bâtiment ([`treuil`]).
    Treuiller {
        /// Point demandé ; pour un bâtiment, l'aplomb de sa porte, connu quand sa tile est active.
        but: Pos,
        /// Bâtiment de la tile du point.
        toit: Option<u64>,
    },
    /// Survoler ce point, étape d'un parcours ([`passages`]).
    Passer {
        /// Le point.
        but: Pos,
        /// Le parcours est une boucle : c'est une patrouille.
        boucle: bool,
    },
    /// Patrouiller ce circuit, à partir de ce point (paramètre) : plusieurs aéronefs
    /// d'un même ordre s'y espacent.
    Patrouiller {
        /// Circuit.
        circuit: Patrouille,
        /// Point d'entrée sur le circuit.
        depart: f32,
    },
    /// Larguer toutes ses bombes le long de l'axe de `de` à `a`, puis rentrer (avions).
    Frapper {
        /// Premier point visé.
        de: Pos,
        /// Dernier point visé.
        a: Pos,
    },
    /// Larguer toute sa cargaison en plateformes sous voile, ou ses passagers en parachute, le long de
    /// l'axe de `de` à `a`, puis rentrer (avions qui en sont capables, [`crate::largages`]).
    Larguer {
        /// Début de l'axe.
        de: Pos,
        /// Fin de l'axe.
        a: Pos,
        /// Sa cargaison, ou ses passagers ([`saut`]).
        quoi: Largage,
    },
}

impl OrdreVol {
    /// Il patrouille : sur un circuit, ou en boucle sur ses points de passage.
    pub fn patrouille(&self) -> bool {
        matches!(self, OrdreVol::Patrouiller { .. } | OrdreVol::Passer { boucle: true, .. })
    }
}

/// Une unité au sol, arrivée près d'un aéronef, demande à monter à bord (phase Decision).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct DemandeEmbarquement {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Numéro de l'aéronef.
    pub vehicule: u32,
    /// Position de l'unité.
    pub pos: Pos,
}

/// Une unité est montée à bord (phase Logistique) : elle quitte le sol.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Embarque {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Numéro de l'aéronef.
    pub vehicule: u32,
}

/// Une unité descend d'un aéronef, à cette place (phase Logistique).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Debarque {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Sa place au sol.
    pub pos: Pos,
}

/// Une unité est perdue avec son aéronef (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Perdue {
    /// Numéro de l'unité.
    pub unite: u32,
}

/// Bruit du rotor d'un aéronef en vol, une fois par seconde (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct BruitRotor {
    /// Où, au sol.
    pub de: Pos,
    /// Portée (m).
    pub portee: f32,
}

/// Un aéronef n'exécute pas son ordre (phase Decision) : dit au joueur qui l'a donné.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolRefuse {
    /// Son numéro.
    pub numero: u32,
    /// Pourquoi.
    pub refus: RefusVol,
}

/// Décisions de vol (phase Decision).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pilotage;

/// Vol des aéronefs et largages (phase Mouvement).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Vols;

/// Embarquement, débarquement et demandes de plein des aéronefs (phase Logistique,
/// avant le service des dépôts) : les véhicules terrestres passent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SoutesAeronefs;

/// Aéronefs du scénario pas encore posés : (aéronef).
#[derive(Resource, Debug, Clone, Default)]
pub struct AeronefsEnAttente(pub Vec<AeronefInitial>);

/// Plugin des aéronefs.
pub struct AeronefsPlugin;

impl Plugin for AeronefsPlugin {
    fn build(&self, app: &mut App) {
        let attente =
            app.world().resource::<ScenarioEnCours>().0.as_ref().map(|s| s.aeronefs.clone()).unwrap_or_default();
        app.inscrire_entites::<Aeronef>("aeronefs")
            .inscrire_composant::<Aeronef, Vol>("aeronefs.vol")
            .inscrire_composant::<Aeronef, Reservoir>("aeronefs.reservoir")
            .inscrire_composant::<Aeronef, Potentiel>("aeronefs.potentiel")
            .inscrire_composant::<Aeronef, Cellule>("aeronefs.cellule")
            .inscrire_composant::<Aeronef, Soute>("aeronefs.soute")
            .inscrire_composant::<Aeronef, OrdreVol>("aeronefs.ordre")
            .inscrire_composant::<Aeronef, Emport>("aeronefs.emport")
            .inscrire_composant::<Aeronef, avion::Avion>("aeronefs.avion")
            .inscrire_composant::<Aeronef, MissionFret>("aeronefs.mission")
            .inscrire_composant::<Aeronef, Cargaison>("aeronefs.cargaison")
            .inscrire_composant::<Aeronef, pont::SurPont>("aeronefs.pont")
            .inscrire_composant::<Aeronef, navette::NavetteLargage>("aeronefs.navette")
            .inscrire_composant::<Aeronef, Passe>("aeronefs.passe")
            .inscrire_composant::<Aeronef, Treuillage>("aeronefs.treuil")
            .inscrire_composant::<Aeronef, Heliportage>("aeronefs.heliportage")
            .inscrire_composant::<Aeronef, Passages>("aeronefs.passages")
            .inscrire_composant::<Aeronef, Feu>("aeronefs.feu")
            .inscrire_ressource::<AeronefsEnAttente>("aeronefs.attente")
            .inscrire_ressource::<EnRavitaillement>("aeronefs.ravitaillement")
            .inscrire_ressource::<Escadrilles>("aeronefs.escadrilles")
            .inscrire_ressource::<Epaves>("aeronefs.epaves");
        app.insert_resource(AeronefsEnAttente(attente))
            .init_resource::<ecopage::Recherches>()
            .init_resource::<EnRavitaillement>()
            .init_resource::<Escadrilles>()
            .init_resource::<Epaves>()
            .init_resource::<Sauteurs>()
            .add_message::<DemandeEmbarquement>()
            .add_message::<Embarque>()
            .add_message::<Debarque>()
            .add_message::<ParLeToit>()
            .add_message::<Perdue>()
            .add_message::<epaves::Ecrase>()
            .add_message::<BruitRotor>()
            .add_message::<VolRefuse>()
            .init_resource::<service::VuePistes>()
            .add_systems(
                FixedUpdate,
                (appliquer_ordres, autoriser_frappes)
                    .chain()
                    .in_set(Phase::Entrees)
                    .after(ReceptionOrdres)
                    .after(crate::dissuasion::Tirs),
            )
            .add_systems(
                FixedUpdate,
                heliportage::appeler
                    .in_set(Phase::Entrees)
                    .after(Reflexes)
                    .after(AppelsDesEngins)
                    .before(ReceptionOrdres),
            )
            .add_systems(
                FixedUpdate,
                (deployer, neufs::livrer)
                    .chain()
                    .in_set(Phase::Tiles)
                    .after(MiseEnService)
                    .after(Deploiement)
                    .before(crate::unites::numeros::Numerotation)
                    .after(crate::navires::DeploiementNavires),
            )
            .add_systems(
                FixedUpdate,
                (
                    avaries::abattre,
                    entretien::retenir,
                    fret::avancer,
                    navette::enchainer,
                    heliportage::enchainer,
                    passages::enchainer,
                    decider,
                    pistes::suivre,
                    tour::controler,
                    ecopage::chercher,
                    saut::relever,
                    avion::decider,
                    escadrille::voler_ensemble,
                    ravitaillement::rejoindre,
                    reconnaitre,
                )
                    .chain()
                    .in_set(Phase::Decision)
                    .in_set(Pilotage),
            )
            .add_systems(
                FixedUpdate,
                (voler, passe::tirer, avion::voler, ravitaillement::remplir, entretien::user)
                    .chain()
                    .in_set(Phase::Mouvement)
                    .in_set(Vols),
            )
            .add_systems(FixedUpdate, pont::suivre.in_set(Phase::Mouvement).after(crate::navires::Navigation))
            .add_systems(
                FixedUpdate,
                (epaves::recueillir, epaves::degager).chain().in_set(Phase::Mouvement).after(Vols).after(pont::suivre),
            )
            .add_systems(FixedUpdate, avaries::souffler.in_set(crate::explosions::Effets))
            .add_systems(FixedUpdate, avaries::bruler.in_set(Phase::Combat).after(crate::incendies::Propagation))
            .add_systems(
                FixedUpdate,
                (
                    soute::rayer_disparus,
                    soute::embarquer,
                    soute::debarquer,
                    soute::debarquer_un,
                    treuil::descendre_seuls,
                    treuil::descendre,
                    heliportage::charger,
                    demander_plein,
                    changer_chargement,
                    demander_bombes,
                    avaries::demander_pieces,
                    entretien::demander_pieces,
                )
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(SoutesAeronefs)
                    .before(Service),
            )
            .add_systems(
                FixedUpdate,
                (recevoir_plein, avaries::reparer, entretien::entretenir).in_set(Phase::Logistique).after(Service),
            )
            .add_systems(
                FixedUpdate,
                service::relever.in_set(Phase::Sortie).run_if(|tick: Res<Tick>| tick.0.is_multiple_of(PERIODE)),
            );
    }
}

/// Tiles où le scénario pose des aéronefs : à activer dès le départ.
pub fn tiles_des_aeronefs(aeronefs: &[AeronefInitial]) -> Vec<TileId> {
    // Sur un pont : en mer, rien à activer.
    aeronefs.iter().filter(|a| a.pont.is_none()).map(|a| a.position.tile).collect()
}

/// Tiles qu'un aéronef demande chaque seconde ([`crate::tiles::PERIODE_DEMANDE`], A-01) :
/// autour de lui quand il est au sol ou y descend, autour du point où il va se poser, et le
/// long de l'axe d'une frappe ou d'un largage ; jamais celles qu'il survole, sauf s'il est armé
/// et y reste (vol stationnaire, patrouille). `pont` : sur un navire, il n'en demande pas.
pub(crate) fn tiles_demandees(v: &Vol, o: &OrdreVol, pont: bool, arme: bool, voulues: &mut BTreeSet<TileId>) {
    let au_sol = !matches!(v.phase, PhaseVol::Montee | PhaseVol::Croisiere);
    let chasse = arme && (*o == OrdreVol::Tenir || o.patrouille());
    if au_sol && !pont || chasse && v.phase == PhaseVol::Croisiere {
        voulues.extend(autour(v.pos.tile));
    }
    match *o {
        OrdreVol::Poser { but } | OrdreVol::Treuiller { but, .. } => voulues.extend(autour(but.tile)),
        OrdreVol::Frapper { de, a } | OrdreVol::Larguer { de, a, .. } => {
            let d = de.vector_to(a);
            let n = (de.distance(a) / 500.0).ceil().max(1.0) as u32;
            for k in 0..=n {
                let f = k as f32 / n as f32;
                voulues.extend(autour(de.offset([d[0] * f, d[1] * f]).normalized().tile));
            }
        }
        OrdreVol::Tenir
        | OrdreVol::Debarquer
        | OrdreVol::Apponter { .. }
        | OrdreVol::Passer { .. }
        | OrdreVol::Patrouiller { .. } => {}
    }
}

/// Un aéronef du type `t`, posé comme le dit `vol`, sans ordre, le réservoir plein à `carburant` près ; armé de ce
/// `chargement` et les coups de ses armes de bord au complet, ou sans munitions. Le combat sert ses armes de bord.
fn mettre_en_service<'c>(
    commands: &'c mut Commands,
    t: &TypeAeronef,
    (numero, genre): (u32, IdAeronef),
    vol: Vol,
    carburant: f32,
    chargement: Option<u8>,
) -> EntityCommands<'c> {
    let mut e = commands.spawn((
        Aeronef { numero, genre },
        vol,
        Reservoir(t.reservoir * carburant),
        Soute::default(),
        Treuillage::default(),
        chargement.map_or_else(Emport::default, |c| Emport::plein(t, c)),
        OrdreVol::Tenir,
        MissionFret::default(),
        SurPont::default(),
        (NavetteLargage::default(), Heliportage::default(), Passages::default()),
        (Passe::default(), Potentiel::default(), Cellule::default()),
    ));
    if !t.armes.is_empty() {
        let coups = t.armes.iter().map(|x| chargement.map_or_else(Default::default, |_| x.dotation.coups));
        e.insert(Feu::new(coups, vol.cap));
    }
    e
}

/// Pose les aéronefs du scénario dont la tile vient d'entrer en service, dans l'ordre du
/// scénario. Un avion prend l'emplacement libre le plus proche de sa position, à moins de
/// la portée de l'emplacement, avec son cap ([`beta1_common::piste::affecter`], comme
/// l'éditeur) ; il attend que les emplacements du scénario à sa portée soient posés, et
/// les avions suivants l'attendent. Sans emplacement libre, le serveur s'arrête avec un
/// message qui le désigne : le scénario est refusé (bases aériennes).
#[allow(clippy::too_many_arguments)]
fn deployer(
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    catalogue: Res<Catalogue>,
    deja: Query<(&Vol, Option<&Avion>)>,
    constructions: Query<&Construction>,
    constructions_en_attente: Res<ConstructionsEnAttente>,
    donnees: Res<crate::tiles::Donnees>,
    (navires, numeros, sur_ponts): (
        Query<(&Navire, &crate::navires::Nage)>,
        Res<crate::navires::NumerosNavires>,
        Query<&SurPont>,
    ),
    mut attente: ResMut<AeronefsEnAttente>,
    mut prochain: ResMut<ProchaineUnite>,
    mut commands: Commands,
    mut sortie: MessageWriter<AppExit>,
) {
    if attente.0.is_empty() {
        return;
    }
    let ponts = pont::ponts(&catalogue, navires.iter());
    let mut spots_pris: BTreeSet<pont::Appontage> = sur_ponts.iter().filter_map(|p| p.0).collect();
    let mut prises: Vec<Pos> = deja.iter().map(|(v, _)| v.pos).collect();
    let mut pris: BTreeSet<u32> = deja.iter().filter_map(|(_, a)| a.and_then(|a| a.emplacement)).collect();
    let emplacements = avion::emplacements(constructions.iter(), &catalogue);
    let mut un_avion_attend = false;
    let mut restants = Vec::new();
    for a in std::mem::take(&mut attente.0) {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let avion = t.voilure_fixe.is_some();
        // Sur le pont d'un navire : quand le navire est à flot, au premier spot libre.
        if let Some(rang) = a.pont {
            let numero_navire = numeros.0.get(usize::from(rang)).copied().flatten();
            let Some((n, p)) = numero_navire.and_then(|n| Some((n, ponts.get(&n)?))) else {
                restants.push(a);
                continue;
            };
            let Some(place) = p.libre(n, &spots_pris) else {
                error!("scénario : aéronef {} refusé : plus de spot libre sur le pont du navire {n}", t.id);
                sortie.write(AppExit::error());
                return;
            };
            spots_pris.insert(place);
            let pos = p.spots[usize::from(place.spot)];
            let numero = prochain.0;
            prochain.0 += 1;
            let vol = Vol::pose(pos, p.hauteur, p.cap);
            let mut e = mettre_en_service(&mut commands, t, (numero, a.genre), vol, a.carburant, Some(a.chargement));
            e.insert(SurPont(Some(place)));
            Appartenance::poser(&mut e, a.groupe);
            if avion {
                e.insert(Avion { porte_avions: Some(n), ..Avion::hors_piste(pos) });
            }
            info!(numero, "aéronef ({}) posé sur le pont du navire {n}", t.id);
            continue;
        }
        // Ses emplacements pas encore posés : il attend, et les avions suivants avec lui.
        let emplacement_attendu = constructions_en_attente.0.iter().any(|(_, c)| {
            catalogue
                .construction(c.genre)
                .and_then(|x| x.emplacement)
                .is_some_and(|e| c.position.distance(a.position) <= e.portee)
        });
        let Some(tile) = actives.0.get(&a.position.tile).and_then(|&e| tiles.get(e).ok()) else {
            un_avion_attend |= avion;
            restants.push(a);
            continue;
        };
        if avion && (un_avion_attend || emplacement_attendu) {
            un_avion_attend = true;
            restants.push(a);
            continue;
        }
        // Un avion sur l'emplacement libre le plus proche ; un hélicoptère, sur une case libre.
        let (pos, cap, sur) = if avion {
            let libres: Vec<&avion::Emplacement> = emplacements.iter().filter(|e| !pris.contains(&e.numero)).collect();
            let portees: Vec<(Pos, f32, Gabarit)> = libres
                .iter()
                .map(|e| {
                    let portee = catalogue.construction(e.genre).and_then(|x| x.emplacement).map_or(0.0, |x| x.portee);
                    (e.pos, portee, e.gabarit)
                })
                .collect();
            let gabarit = t.voilure_fixe.as_ref().map_or(Gabarit::GrosPorteur, |f| f.gabarit);
            match beta1_common::piste::affecter(&[(a.position, gabarit)], &portees)[0] {
                Some(k) => {
                    let e = libres[k];
                    pris.insert(e.numero);
                    (e.pos, cap_radians(e.cap), Some(*e))
                }
                // Sans publication (essais), ni piste ni emplacement : il reste où il est.
                None if donnees.0.is_none() => (a.position, cap_radians(a.cap), None),
                None => {
                    let l = crate::catalogue::lieu_de(a.position);
                    error!(
                        "scénario : aéronef {} en {} x {:.1} y {:.1} refusé : aucun emplacement d'avion libre à portée et à son gabarit",
                        t.id,
                        beta1_common::geo::ZONES.get(usize::from(l.0)).copied().unwrap_or("?"),
                        l.1,
                        l.2
                    );
                    sortie.write(AppExit::error());
                    return;
                }
            }
        } else {
            // Cap du scénario, en radians depuis l'est.
            (case_libre(&tile.terrain, a.position, &prises, &[]).unwrap_or(a.position), cap_radians(a.cap), None)
        };
        prises.push(pos);
        let numero = prochain.0;
        prochain.0 += 1;
        let vol = Vol::pose(pos, 0.0, cap);
        let mut e = mettre_en_service(&mut commands, t, (numero, a.genre), vol, a.carburant, Some(a.chargement));
        Appartenance::poser(&mut e, a.groupe);
        // Fret au départ, dans la limite de son fret ; les autres sont équipés par la logistique.
        if let Some(f) = t.fret {
            let mut c = crate::logistique::Cargaison::default();
            for &(r, q) in &a.cargaison {
                let q = q.min(c.place(&catalogue, &f, r));
                c.ajouter(&catalogue, &f, r, q);
            }
            e.insert(c);
        }
        if avion {
            e.insert(sur.map_or_else(|| Avion::hors_piste(pos), |x| Avion::sur(x.numero, pos, x.piste)));
        }
        info!(numero, "aéronef ({}) posé en ({}, {})", t.id, pos.tile.ix, pos.tile.iy);
    }
    attente.0 = restants;
}

/// L'aéronef emporte une arme nucléaire.
fn porte_du_nucleaire(catalogue: &Catalogue, a: &Aeronef, emport: &Emport) -> bool {
    bombe_de(catalogue, a, emport).is_some_and(|b| b.nucleaire.is_some())
}

/// Le navire de numéro `n` a un pont d'envol pour cet aéronef : tout pont pour un hélicoptère, celui d'un
/// porte-avions pour un avion embarqué.
fn pont_accueille(catalogue: &Catalogue, navires: &Query<&Navire>, genre: IdAeronef, n: u32) -> bool {
    let Some(aeronef) = catalogue.aeronef(genre) else { return false };
    let navire = navires.iter().find(|x| x.numero == n).and_then(|x| catalogue.navire(x.genre));
    let pont = navire.and_then(|t| t.pont.as_ref());
    pont.is_some_and(|p| aeronef.voilure_fixe.as_ref().is_none_or(|f| f.embarque && p.avions))
}

/// Applique les ordres reçus aux aéronefs, dans l'ordre de réception ; le reste est aux unités.
#[allow(clippy::type_complexity)]
fn appliquer_ordres(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    depots: Depots,
    navires: Query<&Navire>,
    mut aeronefs: Query<(
        &Aeronef,
        &Vol,
        &mut OrdreVol,
        &mut MissionFret,
        &mut NavetteLargage,
        Option<&Cargaison>,
        &mut Emport,
        (&Soute, &mut Treuillage, &mut Heliportage, &mut Passages, Option<&Appartenance>),
    )>,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (a, ..))| (a.numero, k)).collect();
    for o in ordres {
        // Aéronefs de l'ordre, par numéro : leur rang les espace sur un circuit, sauf ceux d'une patrouille.
        let concernes: Vec<usize> = o.unites.iter().filter_map(|n| index.get(n).copied()).collect();
        let (rangs, n) =
            escadrille::rangs(concernes.iter().map(|&k| (liste[k].7.4.map(|x| x.formation), liste[k].0.genre)));
        for (rang, k) in rangs.into_iter().zip(concernes) {
            let (a, vol, ordre, mission, navette, cargaison, emport, (soute, travail, heliportage, passages, _)) =
                &mut liste[k];
            // Armement : le chargement choisi, pris posé (le reste de l'ordre en cours demeure).
            if let Consigne::Armer { chargement } = o.consigne {
                let fret = cargaison.is_some_and(|c| c.stock.lots.iter().any(|(_, q)| *q > VIDE));
                if let Some(t) = catalogue.aeronef(a.genre).filter(|_| emport.voulu != chargement) {
                    emport.choisir(t, chargement, soute.nombre() > 0 || fret || mission.0.is_some());
                }
                continue;
            }
            let bombardier = catalogue.aeronef(a.genre).is_some_and(|t| t.emport(emport.chargement).is_some());
            // Une arme nucléaire ne part que sur un vote acquis ([`autoriser_frappes`]).
            let nucleaire = porte_du_nucleaire(&catalogue, a, emport);
            // Largage : un avion qui en est capable, du fret ou de ses passagers.
            let largue = |quoi| catalogue.aeronef(a.genre).is_some_and(|t| axe::largue(t, quoi));
            // Fret (avion de transport) : une mission, ou une navette, qui avancent ensuite par étapes.
            if let Consigne::Charger { .. } | Consigne::Decharger { .. } | Consigne::NavetteLargage { .. } = o.consigne
            {
                let porteur = fret::Porteur { a, vol, soute, emport, cargaison: *cargaison, rang: rang as u16 };
                if let Some(d) = fret::depart(&catalogue, &depots, &porteur, &o.consigne, tick.0) {
                    (mission.0, navette.0, heliportage.0, passages.0) = (d.mission, d.navette, None, None);
                    **ordre = d.ordre;
                }
                continue;
            }
            let suspendu = catalogue.aeronef(a.genre).is_some_and(|t| treuil::charge(t, soute).is_some());
            let a_un_pont = |n: u32| !suspendu && pont_accueille(&catalogue, &navires, a.genre, n);
            let treuille = || !suspendu && catalogue.aeronef(a.genre).is_some_and(|t| t.treuil.is_some());
            // Héliportage : il vide le navire, ou le remplit, par étapes ([`heliportage::enchainer`]).
            if let Consigne::Transborder { navire, plage } | Consigne::Rembarquer { navire, plage } = o.consigne {
                let retour = matches!(o.consigne, Consigne::Rembarquer { .. });
                let t = catalogue.aeronef(a.genre).filter(|_| a_un_pont(navire));
                if let Some((r, d)) = t.and_then(|t| heliportage::depart(t, soute, (navire, plage), retour)) {
                    (mission.0, navette.0, heliportage.0, passages.0, **ordre) = (None, None, Some(r), None, d);
                }
                continue;
            }
            // Points de passage : il les suit seul ([`passages::enchainer`]).
            if let Consigne::Parcourir(p) = &o.consigne {
                let (etapes, d) = passages::depart(p, (rang, n));
                (mission.0, navette.0, heliportage.0, passages.0, **ordre) = (None, None, None, Some(etapes), d);
                continue;
            }
            let nouveau = match o.consigne {
                // Au treuil, il y reste.
                Consigne::Tenir if vol.phase == PhaseVol::Treuil => {
                    heliportage.0 = None;
                    continue;
                }
                Consigne::Tenir => OrdreVol::Tenir,
                Consigne::Rejoindre { but } => OrdreVol::Poser { but },
                Consigne::Debarquer if vol.phase == PhaseVol::Pose => OrdreVol::Debarquer,
                Consigne::Debarquer if treuil::debarquer(ordre, soute, travail) => continue,
                // Au-dessus d'un bâtiment : son point sera celui de la porte, une fois la tile active.
                Consigne::Entrer { tile, batiment } if treuille() => {
                    OrdreVol::Treuiller { but: Pos { tile, local: [0.0; 2] }, toit: Some(batiment) }
                }
                // Un hélicoptère, ou un avion embarqué, sur un navire dont le pont l'accueille.
                Consigne::Embarquer { vehicule } if a_un_pont(vehicule) => OrdreVol::Apponter { navire: vehicule },
                Consigne::Patrouiller(circuit) => OrdreVol::Patrouiller { circuit, depart: rang as f32 / n as f32 },
                Consigne::Frapper { de, a } if bombardier && !nucleaire => OrdreVol::Frapper { de, a },
                Consigne::Larguer { de, a, quoi } if largue(quoi) => OrdreVol::Larguer { de, a, quoi },
                Consigne::Debarquer
                | Consigne::Embarquer { .. }
                | Consigne::Charger { .. }
                | Consigne::Decharger { .. }
                | Consigne::Fret(_)
                | Consigne::Ravitailler { .. }
                | Consigne::Frapper { .. }
                | Consigne::Construire { .. }
                | Consigne::Demonter { .. }
                | Consigne::Batir { .. }
                | Consigne::Approvisionner { .. }
                | Consigne::Decontaminer { .. }
                | Consigne::TraiterCorps { .. }
                | Consigne::MissionDeFeu { .. }
                | Consigne::Larguer { .. }
                | Consigne::Entrer { .. }
                | Consigne::Poster { .. }
                | Consigne::Detacher
                | Consigne::Former { .. }
                | Consigne::Monter
                | Consigne::Tirer(_)
                | Consigne::Grouper(_)
                | Consigne::Rattacher { .. }
                | Consigne::NavetteLargage { .. }
                | Consigne::Transborder { .. }
                | Consigne::Rembarquer { .. }
                | Consigne::Reprendre { .. }
                | Consigne::Emballer { .. }
                | Consigne::Deballer { .. }
                | Consigne::Transvaser { .. }
                | Consigne::Depanner { .. }
                | Consigne::Eteindre { .. }
                | Consigne::Installer { .. }
                | Consigne::ChercherColons { .. }
                | Consigne::Securiser { .. }
                | Consigne::Mobiliser { .. }
                | Consigne::Instruire { .. }
                | Consigne::Produire { .. }
                | Consigne::Deteler
                | Consigne::RemettreEnRoute { .. }
                | Consigne::Parcourir(_)
                | Consigne::Armer { .. } => continue,
            };
            mission.set_if_neq(MissionFret(None));
            navette.set_if_neq(NavetteLargage(None));
            heliportage.set_if_neq(Heliportage(None));
            passages.set_if_neq(Passages(None));
            ordre.set_if_neq(nouveau);
        }
    }
}

/// Frappes nucléaires acquises par un vote ([`crate::dissuasion`]) : l'avion frappe le point,
/// s'il porte encore son arme ; c'est le dernier ordre, comme celui d'un joueur.
fn autoriser_frappes(
    mut lues: MessageReader<crate::dissuasion::FrappeAutorisee>,
    mut aeronefs: Query<(&Aeronef, &mut OrdreVol, &mut MissionFret, &mut NavetteLargage)>,
) {
    for f in lues.read() {
        let Some((a, mut o, mut m, mut n)) = aeronefs.iter_mut().find(|(a, ..)| a.numero == f.avion) else { continue };
        info!(numero = a.numero, "avion : frappe nucléaire acquise");
        m.0 = None;
        n.0 = None;
        *o = OrdreVol::Frapper { de: f.cible, a: f.cible };
    }
}

/// Vitesse horizontale pour aller de `de` à `a`, sans le dépasser en un tick.
pub(crate) fn vers(de: Pos, a: Pos, vitesse: f32) -> [f32; 2] {
    let v = de.vector_to(a);
    let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if d < 1e-3 {
        return [0.0; 2];
    }
    let s = vitesse.min(d / DT) / d;
    [v[0] * s, v[1] * s]
}

/// Vitesse d'un hélicoptère qui suit un circuit depuis son point d'entrée, à l'allure `allure` au plus, moindre dans un
/// cercle serré : un point avance sur le circuit devant lui, et l'attend s'il est loin.
fn sur_circuit(v: &mut Vol, (circuit, depart): (Patrouille, f32), allure: f32) -> [f32; 2] {
    if v.circuit != Some((circuit, depart)) {
        v.circuit = Some((circuit, depart));
        v.avance = depart;
    }
    let virage = (EN_PATROUILLE.1 * inertie::VIRAGE * f32::from(circuit.rayon)).sqrt();
    let tenue = (allure * EN_PATROUILLE.0).min(virage);
    let part = |m: f32| m / circuit.longueur();
    let point = circuit.point(v.avance);
    let e = v.pos.vector_to(point);
    let d = e[0].hypot(e[1]);
    let voulue = if d > PRES_DU_CIRCUIT {
        passer(v, point, allure, tenue)
    } else {
        // Le long du circuit, là où il sera le temps de réagir, en revenant sur le point.
        let ici = v.avance + part(tenue * inertie::REACTION);
        let sens = axe::unitaire(circuit.point(ici).vector_to(circuit.point(ici + part(5.0))));
        [0, 1].map(|k| sens[k] * tenue + (0.5 * e[k]).clamp(-20.0, 20.0))
    };
    v.avance += part(tenue * DT) * ((PRES_DU_CIRCUIT - d) / 50.0).clamp(0.0, 1.0);
    voulue
}

/// Point où mène l'ordre `o`, hors d'un pont ; `None` : nulle part.
fn mene_a(v: &Vol, o: &OrdreVol) -> Option<Pos> {
    match *o {
        OrdreVol::Poser { but } | OrdreVol::Treuiller { but, .. } | OrdreVol::Passer { but, .. } => Some(but),
        OrdreVol::Frapper { de, .. } => Some(de),
        OrdreVol::Patrouiller { circuit, depart } => {
            let avance = if v.circuit == Some((circuit, depart)) { v.avance } else { depart };
            Some(circuit.point(avance))
        }
        OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Apponter { .. } | OrdreVol::Larguer { .. } => None,
    }
}

/// Hauteur où un hélicoptère du type `t` veut voler : sa croisière, de moins en moins haut en approchant du point où il se
/// pose.
fn hauteur_voulue(t: &TypeAeronef, v: &Vol, o: &OrdreVol, appontage: Option<SurLePont>) -> f32 {
    let (but, sol) = match (*o, appontage) {
        (OrdreVol::Poser { but } | OrdreVol::Treuiller { but, toit: None }, _) => (but, 0.0),
        (OrdreVol::Apponter { .. }, Some(p)) if p.a_sa_place => (p.pos, p.hauteur),
        _ => return t.hauteur_croisiere,
    };
    let loin = (v.pos.distance(but) - PENTE.1).max(0.0);
    (sol + APPROCHE + PENTE.0 * loin).min(t.hauteur_croisiere)
}

/// Un hélicoptère qui suit cet ordre se déplace ; sinon, il reste sur place.
fn va_quelque_part(o: &OrdreVol) -> bool {
    !matches!(o, OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Larguer { .. })
}

/// Reconnaissance (drones) : en vol, une fois par seconde, il demande les tiles autour de son point d'observation, comme
/// les drones du télépilote ; actives ou non (bail renouvelé). Au-dessus de nuages qui lui cachent le sol, il ne voit
/// rien (A-11).
fn reconnaitre(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (horloge, meteo): (Res<Horloge>, Res<Meteo>),
    aeronefs: Query<(&Aeronef, &Vol)>,
    mut activer: MessageWriter<ActiverTile>,
) {
    if !tick.0.is_multiple_of(RECONNAISSANCE) {
        return;
    }
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let vues = aeronefs.iter().filter(|(_, v)| v.en_l_air()).filter_map(|(a, v)| {
        let t = catalogue.aeronef(a.genre)?;
        let voit = t.reconnaissance > 0.0 && !ciel.meteo(v.pos).sol_cache(t.plafond);
        voit.then(|| crate::unites::tiles_autour(v.pos, t.reconnaissance))
    });
    let voulues: BTreeSet<TileId> = vues.flatten().collect();
    activer.write_batch(voulues.into_iter().map(ActiverTile));
}

/// Un hélicoptère posé du type `t` décolle s'il a de quoi suivre son ordre, sinon l'ordre est sans objet et il tient ; si
/// les nuages lui cachent ce qu'il doit frapper (`attend`), il le garde. `a_bord` : son carburant et ses munitions de
/// frappe ; `place` : son spot, sur un pont. Rend pourquoi il ne part pas, s'il faut le dire.
fn au_repos(
    t: &TypeAeronef,
    (v, o): (&mut Vol, &mut OrdreVol),
    a_bord: (f32, u16),
    place: Option<Appontage>,
    attend: bool,
) -> Option<RefusVol> {
    let (reservoir, munitions) = a_bord;
    let (partirait, reserve) = match *o {
        OrdreVol::Frapper { .. } if attend => return None,
        OrdreVol::Frapper { .. } => (munitions > 0, RESERVE),
        OrdreVol::Patrouiller { .. } | OrdreVol::Passer { .. } => (true, RESERVE),
        OrdreVol::Poser { but } => (v.pos.distance(but) > DEJA_LA, 0.0),
        OrdreVol::Treuiller { .. } => (true, 0.0),
        OrdreVol::Apponter { navire } => (place.is_none_or(|p| p.navire != navire), 0.0),
        OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Larguer { .. } => return None,
    };
    let a_sec = reservoir <= t.reservoir * reserve;
    if partirait && !a_sec {
        v.phase = PhaseVol::Montee;
        v.poser = None;
        // Lancé par catapulte vers où il va.
        if let Some(but) = mene_a(v, o).filter(|_| t.catapulte) {
            v.elan.vitesse = vers(v.pos, but, t.vitesse * CATAPULTE);
            v.cap = v.elan.vitesse[1].atan2(v.elan.vitesse[0]);
        }
        None
    } else {
        *o = OrdreVol::Tenir;
        partirait.then_some(RefusVol::Carburant)
    }
}

/// Il monte à la hauteur `haute`, droit d'abord, puis en prenant de la vitesse vers `but` (qui avance à la vitesse donnée
/// avec lui), à la vitesse `allure` au plus.
fn monter(t: &TypeAeronef, v: &mut Vol, but: Option<(Pos, [f32; 2])>, allure: f32, haute: f32) {
    v.vz = vers_la_hauteur(t, v, haute);
    let degage = (v.hauteur - DEGAGEMENT) / (TRANSITION * t.hauteur_croisiere);
    let part = if t.catapulte { 1.0 } else { degage.clamp(0.0, 1.0) };
    if let Some(but) = but {
        v.vitesse = rejoindre(v, but, allure).map(|w| w * part);
    }
    if v.hauteur >= haute - A_SA_HAUTEUR {
        v.phase = PhaseVol::Croisiere;
    }
}

/// Vitesse verticale d'un hélicoptère qui descend se poser, à `hauteur` m au-dessus du sol ou du pont.
fn descente(t: &TypeAeronef, hauteur: f32) -> f32 {
    -(TOUCHER.0 + TOUCHER.1 * hauteur.max(0.0)).min(t.vitesse_verticale)
}

/// En croisière vers le point `but` où il va se poser, à la vitesse `allure` : en approche, il choisit la case où se
/// poser, à l'écart des places `prises`, puis y va et y descend. Il dépose d'abord sa charge suspendue, et se pose à l'écart d'elle ;
/// sans place où se poser, il passe au treuil ([`treuil`]). `terrain` : celui de la tile du point, si elle est active ;
/// `aux_avions` : ce qu'il leur laisse autour d'un point ([`zones::aux_avions`]). Rend pourquoi il y renonce.
fn aller_se_poser(
    (a, t): (&Aeronef, &TypeAeronef),
    (v, o): (&mut Vol, &mut OrdreVol),
    (but, allure): (Pos, f32),
    (terrain, aux_avions): (Option<&Terrain>, impl Fn(Pos) -> Vec<Emprise>),
    (prises, (soute, travail)): (&mut Vec<Pos>, (&Soute, &Treuillage)),
) -> Option<RefusVol> {
    // Case déjà choisie pour ce point, sinon le point lui-même.
    v.poser = v.poser.filter(|(_, b)| *b == but);
    let suspendue = treuil::charge(t, soute).is_some();
    if v.poser.is_none()
        && !suspendue
        && let Some(terrain) = terrain.filter(|_| v.pos.distance(but) <= CHOIX)
    {
        let occupees: Vec<Pos> = prises.iter().copied().chain(travail.depose).collect();
        match case_libre(terrain, but, &occupees, &aux_avions(but)) {
            Some(c) => {
                v.poser = Some((c, but));
                prises.push(c);
            }
            None => {
                info!(numero = a.numero, "aéronef : aucune case où se poser");
                *o = treuil::a_defaut(t, but, terrain);
                return (*o == OrdreVol::Tenir).then_some(RefusVol::Place);
            }
        }
    }
    let cible = v.poser.map_or(but, |(c, _)| c);
    if v.pos.distance(cible) > ARRIVEE {
        v.vitesse = gagner(v, cible, allure);
    } else if v.poser.is_some() {
        v.phase = PhaseVol::Descente;
        v.vz = descente(t, v.hauteur);
    } else if suspendue {
        treuil::prendre_place(t, v);
    }
    // Sinon, au-dessus du point, il attend la tile en vol stationnaire.
    None
}

/// En croisière : il suit son circuit, va au point où il passe, ou rejoint le pont où il se pose, où il descend une fois
/// au-dessus de son spot (`appontage` : [`pont::Spots::but`]). Qui frappe, se pose à terre ou va au treuil a sa règle.
fn croiser(t: &TypeAeronef, (v, o): (&mut Vol, &OrdreVol), allure: f32, appontage: Option<SurLePont>) {
    if let OrdreVol::Patrouiller { circuit, depart } = *o {
        v.vitesse = sur_circuit(v, (circuit, depart), allure);
    }
    if let OrdreVol::Passer { but, .. } = *o {
        v.vitesse = passer(v, but, allure, allure);
    }
    if let Some(p) = appontage {
        suivre_le_pont(v, &p, t.vitesse);
        if p.a_sa_place && v.pos.distance(p.pos) <= pont::ARRIVEE_PONT {
            v.phase = PhaseVol::Descente;
            v.vz = descente(t, v.hauteur - p.hauteur);
        }
    }
}

/// Il gagne le point `p`, à `allure` m/s de plus que le navire au plus, et avance avec lui.
fn suivre_le_pont(v: &mut Vol, p: &SurLePont, allure: f32) {
    v.vitesse = rejoindre(v, (p.pos, p.vitesse), allure);
}

/// En descente : vers la case choisie, ou vers son spot, qu'il suit avec le navire (`appontage`) ; un autre but le fait
/// remonter, l'ordre de tenir l'arrête en vol stationnaire, là où il est.
fn descendre(t: &TypeAeronef, (v, o): (&mut Vol, &OrdreVol), appontage: Option<SurLePont>) {
    let case = v.poser.filter(|(_, b)| *o == OrdreVol::Poser { but: *b }).map(|(c, _)| c);
    if let Some(c) = case {
        v.vz = descente(t, v.hauteur);
        v.vitesse = gagner(v, c, CORRECTION.0);
        return;
    }
    if let Some(p) = appontage.filter(|p| p.a_sa_place) {
        v.vz = descente(t, v.hauteur - p.hauteur);
        suivre_le_pont(v, &p, CORRECTION.1);
        v.nez = Some(p.cap);
        return;
    }
    match *o {
        OrdreVol::Patrouiller { .. }
        | OrdreVol::Passer { .. }
        | OrdreVol::Poser { .. }
        | OrdreVol::Apponter { .. }
        | OrdreVol::Treuiller { .. } => {
            v.phase = PhaseVol::Montee;
            v.poser = None;
            v.vz = t.vitesse_verticale;
        }
        OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Frapper { .. } | OrdreVol::Larguer { .. } => {
            v.phase = PhaseVol::Croisiere;
            v.poser = None;
        }
    }
}

/// La `place` sur un pont que garde l'hélicoptère `numero` : la sienne s'il y est posé ou s'il y va ; en vol vers autre
/// chose, il la rend. Vers un navire disparu, ou qui n'est plus à flot, son ordre est sans objet.
fn garder_sa_place(
    spots: &mut Spots,
    numero: u32,
    (v, o): (&Vol, &mut OrdreVol),
    place: Option<Appontage>,
) -> Option<Appontage> {
    let gardee = place.filter(|p| v.phase == PhaseVol::Pose || *o == OrdreVol::Apponter { navire: p.navire });
    if gardee != place {
        spots.rendre(place);
    }
    if let OrdreVol::Apponter { navire } = *o
        && !spots.ponts.contains_key(&navire)
    {
        info!(numero, "aéronef : plus de pont où se poser");
        *o = OrdreVol::Tenir;
        return None;
    }
    gardee
}

/// En croisière, celui qui va quelque part rejoint la hauteur `haute` : loin dessous, il monte d'abord.
fn prendre_sa_hauteur(t: &TypeAeronef, v: &mut Vol, o: &OrdreVol, haute: f32) {
    if v.phase != PhaseVol::Croisiere || !va_quelque_part(o) {
        return;
    }
    if v.hauteur < haute - REMONTE {
        v.phase = PhaseVol::Montee;
    } else {
        v.vz = vers_la_hauteur(t, v, haute);
    }
}

/// Boucle de réconciliation du vol : de l'ordre et de la phase à la vitesse voulue.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn decider(
    tick: Res<crate::app::Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut aeronefs: Query<
        (
            &Aeronef,
            &mut Vol,
            &Reservoir,
            &mut OrdreVol,
            &mut SurPont,
            (Option<&Feu>, &Emport, &mut Passe, (&Soute, &Treuillage)),
        ),
        Without<Avion>,
    >,
    depots: Depots,
    (horloge, meteo): (Res<Horloge>, Res<Meteo>),
    (navires, constructions): (Query<(&Navire, &Nage)>, Query<&Construction>),
    escadrilles: Res<Escadrilles>,
    (mut activer, mut refuses): (MessageWriter<ActiverTile>, MessageWriter<VolRefuse>),
) {
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let ponts = ponts(&catalogue, navires.iter());
    let mut depots = repli::Depots(depots.ouverts().collect());
    depots.0.sort_unstable_by_key(|d| d.numero);
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    liste.retain_mut(|(_, v, _, o, p, _)| !pont::retenir(v, o, p, &ponts));
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    // Places prises : les posés, et les cases où d'autres descendent.
    let mut prises: Vec<Pos> = liste
        .iter()
        .filter_map(|(_, v, ..)| if v.phase == PhaseVol::Pose { Some(v.pos) } else { v.poser.map(|(c, _)| c) })
        .collect();
    let mut stationnaires = treuil::en_station(liste.iter().map(|x| &*x.1));
    // Spots pris : ceux où un hélicoptère est posé, ou va se poser.
    let mut spots = Spots::new(ponts, liste.iter().filter_map(|(.., p, _)| p.0));
    let terrain = |t: TileId| actives.0.get(&t).and_then(|&e| tiles.get(e).ok()).map(|x| x.terrain.clone());
    if tick.0.is_multiple_of(crate::tiles::PERIODE_DEMANDE) {
        let arme = |a: &Aeronef| catalogue.aeronef(a.genre).is_some_and(|t| !t.armes.is_empty());
        let mut voulues = BTreeSet::new();
        liste.iter().for_each(|x| tiles_demandees(&x.1, &x.3, x.4.0.is_some(), arme(x.0), &mut voulues));
        activer.write_batch(voulues.into_iter().map(ActiverTile));
    }
    for (a, vol, reservoir, ordre, sur_pont, (feu, emport, passe, au_treuil)) in &mut liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let au_treuil = *au_treuil;
        let (suspendu, allure) = (treuil::charge(t, au_treuil.0).is_some(), treuil::allure(t, au_treuil.0));
        let (mut v, mut o) = (**vol, **ordre);
        (v.vitesse, v.vz, v.nez) = ([0.0; 2], 0.0, None);
        let mut place = garder_sa_place(&mut spots, a.numero, (&v, &mut o), sur_pont.0);
        if reservoir.0 <= 0.0 && v.en_l_air() {
            info!(numero = a.numero, "aéronef : panne sèche");
            v.phase = PhaseVol::Panne;
            v.poser = None;
            spots.rendre(place.take());
            activer.write_batch(autour(v.pos.tile).map(ActiverTile));
        }
        // À court de carburant ou de munitions : il se replie, sans ordre du joueur.
        let attend_un_spot = matches!(o, OrdreVol::Apponter { .. }) && place.is_none();
        if v.phase != PhaseVol::Pose
            && let Some(m) = repli::manque(&catalogue, t, (&o, v.pos, attend_un_spot), (reservoir.0, *feu, emport))
            && let Some(x) = depots.ordre(a.numero, v.pos, &m, |n| !suspendu && spots.a_de_la_place(n))
        {
            o = x;
        }
        let attend = plafond::attend(&ciel, &catalogue, (a, t), &o, emport);
        if attend || !matches!(o, OrdreVol::Frapper { .. }) {
            passe.set_if_neq(Passe(None));
        }
        // Un spot du pont où il va : réservé dès qu'il y en a un de libre et que la mer le permet, ou à la réserve.
        if let OrdreVol::Apponter { navire } = o
            && place.is_none()
            && !matches!(v.phase, PhaseVol::Pose | PhaseVol::Panne)
        {
            place = spots.reserver(navire, &ciel, reservoir.0 <= t.reservoir * RESERVE);
        }
        // Où il va sur ce pont : son spot, ou l'attente à côté du navire.
        let appontage = match o {
            OrdreVol::Apponter { navire } => spots.but(navire, place, v.phase != PhaseVol::Pose),
            _ => None,
        };
        treuil::viser_la_porte(&mut o, terrain);
        // Le point demandé : ses tiles, dès qu'il y va.
        if let OrdreVol::Poser { but } | OrdreVol::Treuiller { but, .. } = o
            && !actives.0.contains_key(&but.tile)
        {
            activer.write_batch(autour(but.tile).map(ActiverTile));
        }
        // Sa hauteur : pas plus que celle de l'appareil qu'il suit.
        let suivi = escadrilles.hauteur(a.numero).unwrap_or(f32::INFINITY);
        let haute = hauteur_voulue(t, &v, &o, appontage).min(suivi);
        prendre_sa_hauteur(t, &mut v, &o, haute);
        let mut refus = None;
        match v.phase {
            PhaseVol::Pose => {
                refus = au_repos(t, (&mut v, &mut o), (reservoir.0, emport.nombre), place, attend);
                // Il quitte le pont où il était.
                if v.phase == PhaseVol::Montee {
                    spots.rendre(place.take());
                }
            }
            PhaseVol::Montee => {
                let sol = mene_a(&v, &o).filter(|_| !attend).map(|p| (p, [0.0; 2]));
                monter(t, &mut v, sol.or(appontage.map(|p| (p.pos, p.vitesse))), allure, haute);
            }
            PhaseVol::Croisiere => {
                croiser(t, (&mut v, &o), allure, appontage);
                if let OrdreVol::Frapper { de, a: fin } = o
                    && !attend
                    && let Some(b) = bombe_de(&catalogue, a, emport)
                {
                    let cible = passe.viser([de, fin], (emport.nombre, b.portee_largage), v.pos);
                    v.vitesse = passer(&v, cible, allure, allure / 2.0);
                }
                if let OrdreVol::Poser { but } = o {
                    let (terrain, places) = (terrain(but.tile), (&mut prises, au_treuil));
                    let sol = |t| actives.0.get(&t).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain);
                    let aux_avions = |p| zones::aux_avions(&catalogue, &constructions, p, sol);
                    let ou = (terrain.as_deref(), aux_avions);
                    refus = aller_se_poser((a, t), (&mut v, &mut o), (but, allure), ou, places);
                }
                // Aussi celui qui n'a pas trouvé où se poser.
                if let OrdreVol::Treuiller { but, .. } = o {
                    let lue = terrain(but.tile).is_some();
                    treuil::aller(t, &mut v, (but, lue), allure, &mut stationnaires);
                }
            }
            PhaseVol::Treuil => {
                let toit = treuil::hauteur_du_toit(&o, terrain);
                treuil::stationner(t, &mut v, &o, suspendu, toit);
            }
            PhaseVol::Descente => descendre(t, (&mut v, &o), appontage),
            PhaseVol::Panne => v.vz = -(ARRONDI.0 + ARRONDI.1 * v.hauteur).min(t.vitesse_verticale * AUTOROTATION),
            // Un hélicoptère ne roule pas.
            PhaseVol::Roulage | PhaseVol::Taxi => v.phase = PhaseVol::Pose,
        }
        refuses.write_batch(refus.map(|refus| VolRefuse { numero: a.numero, refus }));
        vol.set_if_neq(v);
        ordre.set_if_neq(o);
        sur_pont.set_if_neq(SurPont(place));
    }
}

/// Le vol appliqué pendant un tick : déplacement, carburant, bruit et poser.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn voler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut aeronefs: Query<
        (Entity, &Aeronef, &mut Vol, &mut Reservoir, &mut OrdreVol, &Soute, (&SurPont, &Cellule)),
        Without<Avion>,
    >,
    navires: Query<&Navire>,
    mut bruits: MessageWriter<BruitRotor>,
    (mut perdues, mut ecrases): (MessageWriter<Perdue>, MessageWriter<epaves::Ecrase>),
    mut commands: Commands,
) {
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    liste.sort_unstable_by_key(|(_, a, ..)| a.numero);
    // Hauteur du pont où il descend, au-dessus de la mer.
    let pont = |p: &SurPont| -> Option<f32> {
        let n = navires.iter().find(|n| p.0.is_some_and(|x| x.navire == n.numero))?;
        Some(catalogue.navire(n.genre)?.pont.as_ref()?.hauteur)
    };
    for (e, a, vol, reservoir, ordre, soute, (sur_pont, cellule)) in &mut liste {
        if vol.phase == PhaseVol::Pose {
            continue;
        }
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let v: &mut Vol = vol;
        inertie::helicoptere(v, t);
        if v.phase != PhaseVol::Panne {
            reservoir.0 = (reservoir.0 - t.consommation * DT).max(0.0);
        }
        if tick.0.is_multiple_of(PERIODE) && t.portee_bruit > 0.0 {
            bruits.write(BruitRotor { de: v.pos, portee: t.portee_bruit });
        }
        match v.phase {
            // Sur un pont : [`pont::suivre`] le cale sur son spot dès ce tick.
            PhaseVol::Descente if pont(sur_pont).is_some_and(|h| v.hauteur <= h) => {
                v.phase = PhaseVol::Pose;
                **ordre = OrdreVol::Tenir;
                info!(numero = a.numero, "aéronef posé sur le navire {}", sur_pont.0.map_or(0, |p| p.navire));
            }
            PhaseVol::Descente if v.hauteur <= 0.0 => {
                if let Some((c, _)) = v.poser {
                    v.pos = c;
                }
                v.phase = PhaseVol::Pose;
                v.poser = None;
                **ordre = OrdreVol::Tenir;
                info!(numero = a.numero, "aéronef posé en ({}, {})", v.pos.tile.ix, v.pos.tile.iy);
            }
            PhaseVol::Panne if v.hauteur <= 0.0 => {
                let terrain = actives.0.get(&v.pos.tile).and_then(|&x| tiles.get(x).ok()).map(|x| x.terrain.clone());
                let dans_l_eau = match (terrain, case(v.pos.local)) {
                    (Some(terr), Some(k)) => terr.passage[k] & P_EAU != 0,
                    // Tile pas encore lue : il touche le sol quand elle l'est.
                    (None, _) => {
                        v.hauteur = 0.0;
                        continue;
                    }
                    (Some(_), None) => true,
                };
                if dans_l_eau || cellule.0.perdu() {
                    info!(numero = a.numero, "aéronef écrasé ou perdu en mer, {} à bord", soute.nombre());
                    perdues.write_batch(soute.tous().map(|unite| Perdue { unite }));
                    ecrases.write(epaves::Ecrase { numero: a.numero, genre: a.genre, pos: v.pos, cap: v.cap });
                    commands.entity(*e).despawn();
                } else {
                    info!(numero = a.numero, "aéronef posé en panne sèche");
                    v.phase = PhaseVol::Pose;
                    **ordre = OrdreVol::Tenir;
                }
            }
            _ => {}
        }
        if v.phase == PhaseVol::Pose {
            v.elan = Elan::default();
        }
    }
}

/// Une fois par seconde, les aéronefs posés pas pleins demandent leur carburant aux dépôts.
fn demander_plein(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    aeronefs: Query<(&Aeronef, &Vol, &Reservoir)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter().filter(|(_, v, _)| v.phase == PhaseVol::Pose).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, r) in liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let manque = (t.reservoir - r.0).min(t.debit_plein * PERIODE as f32 * DT);
        if manque > 0.0 {
            demandes.write(Demande {
                demandeur: Demandeur::Unite(a.numero),
                portee: 0.0,
                pos: v.pos,
                ressource: t.carburant,
                secours: t.secours,
                quantite: manque,
            });
        }
    }
}

/// Une fois par seconde, les aéronefs posés à qui il manque des bombes les demandent aux dépôts.
fn demander_bombes(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    aeronefs: Query<(&Aeronef, &Vol, &Emport)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter().filter(|(_, v, _)| v.phase == PhaseVol::Pose).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, e) in liste {
        // Pas pendant un changement de chargement : les bombes de l'autre partent d'abord.
        if e.voulu != e.chargement {
            continue;
        }
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let Some((b, n)) = t.emport(e.chargement) else { continue };
        let Some(tb) = catalogue.bombe(b) else { continue };
        // Une bombe à la fois : le temps de l'armement ; l'eau, au débit de son plein.
        let quantite = match tb.eau {
            Some(eau) => (eau.litres - e.reste).min(t.debit_plein * PERIODE as f32 * DT),
            None => 1.0,
        };
        if e.nombre < n {
            demandes.write(Demande {
                demandeur: Demandeur::Unite(a.numero),
                portee: 0.0,
                pos: v.pos,
                ressource: tb.munition,
                secours: None,
                quantite,
            });
        }
    }
}

/// Changement de chargement (ordre `Armer`), une fois par seconde, posé : sans bombe à bord, il
/// prend le chargement choisi ; sinon il rend les siennes au dépôt à portée ([`Rendu`]), qui les
/// reprend s'il y en a un ([`recevoir_plein`]). L'eau se vide sur place.
fn changer_chargement(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Emport)>,
    mut rendus: MessageWriter<Rendu>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> =
        aeronefs.iter_mut().filter(|(_, v, e)| v.phase == PhaseVol::Pose && e.voulu != e.chargement).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, e) in &mut liste {
        if e.nombre == 0 && e.reste <= 0.0 {
            e.chargement = e.voulu;
            info!(numero = a.numero, "aéronef : chargement {} choisi", e.voulu);
            continue;
        }
        let Some((b, _)) = catalogue.aeronef(a.genre).and_then(|t| t.emport(e.chargement)) else {
            (e.nombre, e.reste) = (0, 0.0);
            continue;
        };
        let Some(tb) = catalogue.bombe(b) else { continue };
        if tb.eau.is_some_and(|x| !x.extinction.retardant) {
            (e.nombre, e.reste) = (0, 0.0);
            continue;
        }
        let quantite = e.quantite(tb.quantite());
        rendus.write(Rendu { demandeur: a.numero, pos: v.pos, ressource: tb.munition, quantite });
    }
}

/// Verse au réservoir et en soute ce que les dépôts ont livré ; ôte ce qu'ils ont repris.
fn recevoir_plein(
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<Livraison>,
    mut repris: MessageReader<Repris>,
    mut aeronefs: Query<(&Aeronef, &mut Reservoir, &mut Emport)>,
) {
    let recues = crate::logistique::livrees(livraisons.read());
    let reprises: BTreeMap<u32, (IdRessource, f32)> =
        repris.read().map(|r| (r.demandeur, (r.ressource, r.quantite))).collect();
    if recues.is_empty() && reprises.is_empty() {
        return;
    }
    for (a, mut r, mut e) in &mut aeronefs {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        for x in std::iter::once(t.carburant).chain(t.secours) {
            if let Some(q) = recues.get(&(a.numero, x)) {
                r.0 = (r.0 + q).min(t.reservoir);
            }
        }
        let Some((tb, n)) = t.emport(e.chargement).and_then(|(b, n)| Some((catalogue.bombe(b)?, n))) else { continue };
        if let Some(q) = recues.get(&(a.numero, tb.munition)) {
            e.recevoir(*q, tb.quantite(), n);
        }
        if let Some((_, q)) = reprises.get(&a.numero).filter(|(r, _)| *r == tb.munition) {
            e.rendre(*q, tb.quantite());
        }
    }
}

crate::etat::format::sauver_struct!(Aeronef { numero, genre });
crate::etat::format::sauver_struct!(Vol { pos, hauteur, cap, vitesse, vz, nez, elan, phase, poser, avance, circuit });
crate::etat::format::sauver_newtype!(Reservoir, AeronefsEnAttente);

impl crate::etat::Identite for Aeronef {
    fn numero(&self) -> u32 {
        self.numero
    }
}

crate::etat::format::sauver_struct!(Emport { nombre, reste, chargement, voulu });

crate::etat::format::sauver_enum!(OrdreVol {
    Tenir,
    Poser { but },
    Debarquer,
    Apponter { navire },
    Treuiller { but, toit },
    Passer { but, boucle },
    Patrouiller { circuit, depart },
    Frapper { de, a },
    Larguer { de, a, quoi },
});
