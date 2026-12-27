//! Navires (UNITS.md, naval), version minimale : navigation, échouage, débarquement.
//!
//! Le joueur ne pilote pas : il donne un ordre, le navire le poursuit (D-02).
//! `Rejoindre` : il suit la **route** que lui donne [`crate::navigation`] (tout droit si la voie
//! est libre, sinon en contournant terres et hauts-fonds), vire à son taux de virage et coupe
//! ses virages au plus court de son cercle de giration. Par sécurité, il s'arrête là où la mer,
//! devant son étrave, devient moins profonde que son tirant d'eau. Une **embarcation**
//! (engin de débarquement) qui s'arrête ainsi est **échouée** : elle a touché la
//! grève, elle peut débarquer. `Patrouiller` : il parcourt le circuit sans fin,
//! là où la mer le porte. `Tenir` : il stoppe.
//!
//! La profondeur vient du relief de la tile et de la marée (G-02) : une case de
//! mer sans relief est au large, profonde ; une case de mer ou d'estran couvert
//! a pour profondeur la hauteur d'eau moins son altitude. Une tile pas encore
//! active arrête le navire, le temps qu'elle le devienne (il la demande).
//!
//! Un navire est un **contenant**, comme un aéronef ([`crate::aeronefs`]) : les
//! unités à bord n'ont pas de position ([`ABord`], écrit par le plugin des
//! unités) ; les embarcations à bord d'un navire à radier n'ont pas de [`Nage`]
//! ([`Embarquee`]). `Debarquer` : un navire à radier met ses embarcations à
//! l'eau derrière lui ; une embarcation échouée débarque ses unités devant son
//! étrave, sur les seules cases découvertes ([`Debarque`]) ; il n'y en a pas
//! assez à portée, les autres restent à bord.
//!
//! `Transborder` : une embarcation fait la **navette** entre un navire et la grève
//! ([`crate::navettes`] décide de l'étape et de ce qu'elle porte ; ici, elle navigue). `Rembarquer` : la même, dans l'autre
//! sens ([`crate::navettes::retour`]).
//!
//! Un navire envoyé sur un autre territoire passe par la haute mer ([`traversee`]). Il porte les stocks d'un port à
//! un autre ([`fret`], [`crate::fret`]). La mer peut être trop forte pour débarquer ([`houle`]). Il brûle du carburant, et
//! refait ses pleins au port, ou à la mer auprès d'un ravitailleur ([`soutes`]). Son canon appuie les troupes à terre
//! ([`canon`]), ses armes de bord tirent seules ([`bord`]). Le souffle d'une explosion l'avarie, puis le met hors de combat
//! ([`avaries`]). Arrêté à un port tenu, des unités y montent à son bord et en descendent ([`crate::quais`]).
//!
//! En marche, ses moteurs s'entendent : les zombies vont vers le bruit. Encore
//! simplifié : ni missiles, ni torpilles, ni zombies à l'abordage d'une embarcation échouée.

pub mod avaries;
pub mod bord;
pub mod canon;
pub mod fret;
pub mod houle;
mod neufs;
pub mod soutes;
pub mod traversee;

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{IdNavire, IdRessource, NavireInitial, TypeNavire};
use beta1_common::geo::{Pos, TileId, cap_radians};
use beta1_common::protocol::{
    Consigne, EtapeConvoi, EtapeNavette, NavetteVue, NavireVue, Obus, Patrouille, SensNavette, cap_octet,
};
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::passage::altitude_case;

use crate::aeronefs::{BruitRotor, Debarque};
use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::commandement::Organigramme;
use crate::commandement::constitues::Appartenance;
use crate::commandement::parcours::{Marche, Releve};
use crate::etat::Inscrire;
use crate::logistique::{Depots, DepotsPrets};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navettes::{reprise, retour};
use crate::navigation::RouteMer;
use crate::navigation::carte::{Nature, eau_de_fleuve};
use crate::navigation::postes::{ECART_REJOINDRE, postes};
use crate::quais::{Annonces, Arret, Arrimage, Debarquements, MiseATerre, Passages, Quais, TousATerre};
use crate::rembarquement::AppelsDesEngins;
use crate::tiles::greve::Greve;
use crate::tiles::terrain::{Terrain, case};
use crate::tiles::{ActiverTile, Donnees, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives, hauteur_maree};
use crate::unites::combat::Feu;
use crate::unites::{
    ABord, Deploiement, Mobile, OrdreJoueur, ProchaineUnite, ReceptionOrdres, Reflexes, Trajet, Unite,
};

use avaries::Coque;
use canon::{Canon, Mission};
use fret::LiaisonFret;
use soutes::Soutes;
use traversee::Traversee;

/// Profondeur d'une case de mer sans relief (cm) : le large.
pub const PROFOND: i32 = 100_000;
/// Distance sous laquelle le point est atteint (m).
const ARRIVEE: f32 = 5.0;
/// Il ralentit à l'approche : sa vitesse est au plus la distance au point divisée par cela (s).
const FREINAGE: f32 = 20.0;
/// Sur le circuit à moins de cela du point courant (m), il avance sur le circuit.
const SUR_LE_CIRCUIT: f32 = 60.0;
/// À moins de cela de la grève visée (m), une navette avance droit devant jusqu'à s'échouer.
pub const PRES_DE_LA_GREVE: f32 = 100.0;
/// Vitesse d'une navette qui cherche à s'échouer (m/s).
const VITESSE_ECHOUAGE: f32 = 3.0;
/// Écart latéral entre deux embarcations mises à l'eau (m).
const ECART_MISE_A_L_EAU: f32 = 25.0;
/// Embarcations mises à l'eau à cette distance derrière la poupe (m).
const DERRIERE: f32 = 20.0;
/// Écart entre deux navires au mouillage, en longueurs du plus long : la place d'éviter.
pub const ECART_MOUILLAGE: f32 = 3.0;
/// Distance au plus où un navire commence à virer vers le point suivant de sa route (m).
const VIRAGE_MAX: f32 = 600.0;
/// En file, un navire garde cette distance à celui qui le précède, en longueurs moyennes des
/// deux ; plus près, il ralentit à [`RALENTIR`] de sa vitesse.
const EN_FILE: f32 = 1.8;
/// Part de sa vitesse que garde un navire qui en suit un autre de trop près : il avance encore,
/// deux navires ne se bloquent jamais l'un l'autre.
const RALENTIR: f32 = 0.3;
/// Distance devant l'étrave où un navire demande déjà la tile côtière (m) : elle est en service
/// quand il y arrive.
const VEILLE: f32 = 400.0;
/// Période du bruit des moteurs (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);

/// Identité d'un navire ; changements rares.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Navire {
    /// Numéro (même suite que les unités et les aéronefs).
    pub numero: u32,
    /// Type.
    pub genre: IdNavire,
    /// Rang dans les navires du scénario (son nom y est).
    pub rang: u16,
}

/// Stocks à bord d'un navire (ses cales), ou d'une embarcation qui les débarque.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Cale {
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
}

impl Cale {
    /// Masse (kg).
    pub fn masse(&self, catalogue: &Catalogue) -> f32 {
        crate::fret::masse(catalogue, &self.stocks)
    }

    /// Masse (t), arrondie au-dessus.
    fn tonnes(&self, catalogue: &Catalogue) -> u32 {
        (self.masse(catalogue) / 1000.0).ceil() as u32
    }

    /// Prend au plus `charge` kg, la même part de chaque ressource (au moins une unité) : le
    /// premier voyage porte déjà un peu de tout.
    pub fn prendre(&mut self, catalogue: &Catalogue, charge: f32) -> Vec<(IdRessource, f32)> {
        crate::fret::prendre(catalogue, &mut self.stocks, charge)
    }
}

/// Navette d'une embarcation : le navire qu'elle vide, ou qu'elle remplit, la grève, et où elle en est.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Navette {
    /// Numéro du navire.
    pub navire: u32,
    /// Rembarquement : elle prend à terre et porte au navire.
    pub retour: bool,
    /// Dépôt à terre dont elle rapporte les stocks, au lieu d'unités.
    pub depot: Option<u32>,
    /// Point de débarquement.
    pub plage: Pos,
    /// Étape.
    pub etape: EtapeNavette,
    /// Tick où l'étape a commencé.
    pub depuis: u64,
}

impl Navette {
    /// Celle que demande cette consigne, au départ : vers son navire. `None` : ce n'en est pas une, ou son dépôt n'est pas
    /// à terre.
    fn demandee(consigne: &Consigne, depots: &Depots, tick: u64) -> Option<Navette> {
        let (navire, retour, depot, plage) = match *consigne {
            Consigne::Transborder { navire, plage } => (navire, false, None, plage),
            Consigne::Rembarquer { navire, plage } => (navire, true, None, plage),
            Consigne::Reprendre { navire, depot } => {
                let d = depots.ouverts().find(|d| d.numero == depot && d.navire.is_none())?;
                (navire, true, Some(depot), d.pos)
            }
            _ => return None,
        };
        Some(Navette { navire, retour, depot, plage, etape: EtapeNavette::VersNavire, depuis: tick })
    }

    /// Elle prend des unités à terre, pas des stocks.
    pub fn rembarque(&self) -> bool {
        self.retour && self.depot.is_none()
    }

    /// Ce qu'elle fait, tel que le client le voit.
    fn sens(&self) -> SensNavette {
        match (self.retour, self.depot) {
            (false, _) => SensNavette::Debarque,
            (true, None) => SensNavette::Rembarque,
            (true, Some(_)) => SensNavette::Reprend,
        }
    }
}

/// Navire à flot ou échoué : position et marche, mises à jour ensemble.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Nage {
    /// Milieu du navire, à la flottaison.
    pub pos: Pos,
    /// Cap, en radians depuis l'est.
    pub cap: f32,
    /// Vitesse le long du cap (m/s).
    pub vitesse: f32,
    /// Étrave contre le fond ou la grève.
    pub echoue: bool,
    /// Circuit suivi et point courant (paramètre sans borne, comme un aéronef).
    pub circuit: Option<(Patrouille, f32)>,
    /// Point courant sur le circuit.
    pub avance: f32,
}

impl Nage {
    /// À l'arrêt en `pos`, à flot.
    fn a_l_arret(pos: Pos, cap: f32) -> Nage {
        Nage { pos, cap, vitesse: 0.0, echoue: false, circuit: None, avance: 0.0 }
    }
}

/// Embarcation à bord d'un navire à radier (son numéro) : elle n'a pas de [`Nage`].
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Embarquee(pub u32);

/// Ordre en cours d'un navire.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub enum OrdreNavire {
    /// Stopper.
    #[default]
    Tenir,
    /// Aller au point.
    Rejoindre {
        /// Point à rejoindre.
        but: Pos,
    },
    /// Parcourir le circuit sans fin, depuis ce point d'entrée.
    Patrouiller {
        /// Circuit.
        circuit: Patrouille,
        /// Point d'entrée (paramètre) : plusieurs navires s'y espacent.
        depart: f32,
    },
    /// Mettre ses embarcations à l'eau, ou débarquer ses unités s'il est échoué.
    Debarquer,
    /// Mettre à terre, dans le port où il est, tous ceux qu'il porte ([`crate::quais`]).
    MettreATerre {
        /// Tick de l'ordre.
        depuis: u64,
    },
    /// Navette de débarquement (une embarcation seulement).
    Navette(Navette),
    /// Stopper, et tirer une mission de feu au canon.
    Feu(Mission),
}

/// Une unité passe d'un navire à une embarcation bord à bord (phase Logistique) : le plugin
/// des unités l'applique.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transborde {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Numéro de l'embarcation.
    pub navire: u32,
}

/// Un navire est appelé quelque part par un autre domaine (phase Logistique) : il fait route au tick
/// suivant, comme sur un ordre, qui l'emporte s'il en reçoit un.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Appareiller {
    /// Numéro du navire.
    pub navire: u32,
    /// Où il va.
    pub but: Pos,
}

crate::etat::format::sauver_struct!(Navire { numero, genre, rang });
crate::etat::format::sauver_struct!(Cale { stocks });
crate::etat::format::sauver_struct!(Appareiller { navire, but });
crate::etat::format::sauver_struct!(Navette { navire, retour, depot, plage, etape, depuis });
crate::etat::format::sauver_struct!(Nage { pos, cap, vitesse, echoue, circuit, avance });
crate::etat::format::sauver_newtype!(Embarquee, NaviresEnAttente, NumerosNavires);

impl crate::etat::Identite for Navire {
    fn numero(&self) -> u32 {
        self.numero
    }
}

impl crate::etat::format::Sauver for OrdreNavire {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match self {
            OrdreNavire::Tenir => w.u8(0),
            OrdreNavire::Rejoindre { but } => {
                w.u8(1);
                but.ecrire(w);
            }
            OrdreNavire::Patrouiller { circuit, depart } => {
                w.u8(2);
                circuit.ecrire(w);
                depart.ecrire(w);
            }
            OrdreNavire::Debarquer => w.u8(3),
            OrdreNavire::Navette(n) => {
                w.u8(4);
                n.ecrire(w);
            }
            OrdreNavire::Feu(m) => {
                w.u8(5);
                m.ecrire(w);
            }
            OrdreNavire::MettreATerre { depuis } => {
                w.u8(6);
                depuis.ecrire(w);
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        use crate::etat::format::Sauver;
        Ok(match r.u8()? {
            0 => OrdreNavire::Tenir,
            1 => OrdreNavire::Rejoindre { but: Sauver::lire(r)? },
            2 => OrdreNavire::Patrouiller { circuit: Sauver::lire(r)?, depart: Sauver::lire(r)? },
            3 => OrdreNavire::Debarquer,
            4 => OrdreNavire::Navette(Sauver::lire(r)?),
            5 => OrdreNavire::Feu(Sauver::lire(r)?),
            6 => OrdreNavire::MettreATerre { depuis: Sauver::lire(r)? },
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

/// Navires du scénario pas encore mis à flot : (rang dans le scénario, navire).
#[derive(Resource, Debug, Clone, Default)]
pub struct NaviresEnAttente(pub Vec<(u16, NavireInitial)>);

/// Numéro de chaque navire du scénario, par rang, une fois déployé : les groupes à bord
/// les attendent.
#[derive(Resource, Debug, Clone, Default)]
pub struct NumerosNavires(pub Vec<Option<u32>>);

/// Déploiement des navires du scénario, avant celui des groupes qu'ils portent.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeploiementNavires;

/// Mouvement des navires (phase Mouvement) : ce qu'ils portent sur leur pont les suit après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Navigation;

/// Plugin des navires.
pub struct NaviresPlugin;

impl Plugin for NaviresPlugin {
    fn build(&self, app: &mut App) {
        let navires: Vec<(u16, NavireInitial)> = app
            .world()
            .resource::<ScenarioEnCours>()
            .0
            .as_ref()
            .map(|s| s.navires.iter().cloned().enumerate().map(|(k, n)| (k as u16, n)).collect())
            .unwrap_or_default();
        let numeros = NumerosNavires(vec![None; navires.len()]);
        app.inscrire_entites::<Navire>("navires")
            .inscrire_composant::<Navire, Nage>("navires.nage")
            .inscrire_composant::<Navire, Embarquee>("navires.embarquee")
            .inscrire_composant::<Navire, OrdreNavire>("navires.ordre")
            .inscrire_composant::<Navire, Cale>("navires.cale")
            .inscrire_composant::<Navire, Feu>("navires.feu")
            .inscrire_composant::<Navire, RouteMer>("navires.route")
            .inscrire_ressource::<NaviresEnAttente>("navires.attente")
            .inscrire_ressource::<NumerosNavires>("navires.numeros")
            .inscrire_ressource::<retour::Combles>("navettes.combles")
            .inscrire_messages::<Appareiller>("navires.a_appareiller");
        app.insert_resource(NaviresEnAttente(navires))
            .insert_resource(numeros)
            .init_resource::<retour::Combles>()
            .add_message::<Transborde>()
            .add_systems(
                FixedUpdate,
                (appareiller, appliquer_ordres).chain().in_set(Phase::Entrees).after(ReceptionOrdres),
            )
            .add_systems(FixedUpdate, relever_marches.in_set(Releve).after(crate::unites::relever_marches))
            .add_systems(
                FixedUpdate,
                (neufs::lancer, deployer)
                    .chain()
                    .in_set(Phase::Tiles)
                    .after(MiseEnService)
                    .after(crate::constructions::DeploiementConstructions)
                    .in_set(DeploiementNavires)
                    .before(Deploiement),
            )
            .add_systems(FixedUpdate, naviguer.in_set(Phase::Mouvement).in_set(Navigation).after(crate::aeronefs::Vols))
            .add_systems(FixedUpdate, (retour::annoncer, annoncer).chain().in_set(Annonces))
            .add_systems(
                FixedUpdate,
                retour::mener
                    .in_set(Phase::Entrees)
                    .in_set(AppelsDesEngins)
                    .after(Reflexes)
                    .before(ReceptionOrdres)
                    .before(crate::meteo::Ingestion),
            )
            .add_systems(
                FixedUpdate,
                (tous_a_terre, debarquer, crate::navettes::navetter, fret::conduire)
                    .chain()
                    .in_set(Debarquements)
                    .after(Passages),
            );
        app.add_systems(
            FixedUpdate,
            reprise::puiser
                .in_set(Phase::Logistique)
                .after(Debarquements)
                .after(DepotsPrets)
                .after(crate::production::DemandesDesSites)
                .before(fret::charger),
        );
        traversee::brancher(app);
        fret::brancher(app);
        soutes::brancher(app);
        canon::brancher(app);
        bord::brancher(app);
        avaries::brancher(app);
    }
}

/// Tiles où le scénario met des navires à flot : à activer dès le départ.
pub fn tiles_des_navires(navires: &[NavireInitial]) -> Vec<TileId> {
    navires.iter().filter(|n| n.porteur.is_none()).map(|n| n.position.tile).collect()
}

/// Profondeur d'eau (cm) au point `local` de la tile sous la hauteur d'eau `hauteur` (cm,
/// système du relief) ; `None` à terre. Hors des données : le large. `fleuve` : ce que garde celui de la tile, s'il
/// est ouvert aux navires (G-01) ; le relief n'en a que la surface.
pub fn profondeur(terrain: &Terrain, local: [f32; 2], hauteur: i32, fleuve: Option<i32>) -> Option<i32> {
    if !terrain.dans_les_donnees {
        return Some(PROFOND);
    }
    let k = case(local)?;
    if terrain.occupation.get(k).is_some_and(|o| o & OCC_SEA != 0) {
        let altitude = terrain.relief.as_ref().and_then(|r| altitude_case(r, k));
        return Some(altitude.map_or(PROFOND, |a| hauteur - a));
    }
    if fleuve.is_some() && terrain.occupation.get(k).is_some_and(|&o| eau_de_fleuve(o)) {
        return fleuve;
    }
    // Estran couvert : sous l'eau et relié à la mer.
    terrain.altitude_estran(k).filter(|&a| a < hauteur).map(|a| hauteur - a)
}

/// Met à flot les navires du scénario, par rang ; une embarcation à bord prend
/// [`Embarquee`] à la place de [`Nage`]. Ils n'attendent aucune tile : celles où ils sont
/// à flot sont actives dès le départ ([`tiles_des_navires`]).
fn deployer(
    catalogue: Res<Catalogue>,
    mut attente: ResMut<NaviresEnAttente>,
    mut numeros: ResMut<NumerosNavires>,
    mut prochain: ResMut<ProchaineUnite>,
    carte: Res<crate::navigation::Carte>,
    mut commands: Commands,
) {
    if attente.0.is_empty() {
        return;
    }
    for (rang, n) in std::mem::take(&mut attente.0) {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let numero = prochain.0;
        prochain.0 += 1;
        if let Some(x) = numeros.0.get_mut(usize::from(rang)) {
            *x = Some(numero);
        }
        let porteur = n.porteur.and_then(|p| numeros.0.get(usize::from(p)).copied().flatten());
        let cale = Cale { stocks: n.stocks.clone() };
        let navire = Navire { numero, genre: n.genre, rang };
        let repos = (OrdreNavire::Tenir, RouteMer::default(), Traversee::default(), LiaisonFret::default());
        let garni = (Soutes::pleines(t), Canon::default(), Coque::default());
        let mut e = commands.spawn((navire, cale, repos, garni));
        if let Some(armes) = bord::armement(t, cap_radians(n.cap)) {
            e.insert(armes);
        }
        Appartenance::poser(&mut e, n.groupe);
        match porteur {
            Some(p) => {
                e.insert(Embarquee(p));
                info!(numero, "navire ({}) à bord du navire {p}", t.id);
            }
            None => {
                // Un scénario mal écrit se voit au démarrage, pas au premier ordre.
                if !carte.0.sur(n.position, crate::navigation::Gabarit::de(t)) {
                    warn!(numero, "navire ({}) : posé hors d'une eau sûre à toute heure de la marée", t.id);
                }
                e.insert(Nage::a_l_arret(n.position, cap_radians(n.cap)));
                info!(numero, "navire ({}) à flot en ({}, {})", t.id, n.position.tile.ix, n.position.tile.iy);
            }
        }
    }
}

/// Places de navires envoyés ensemble au point `but`. Des **engins de débarquement** seuls s'y
/// rangent côte à côte, en travers de leur route : ils s'échouent de front. Des **navires** y
/// mouillent en rangs, à [`ECART_MOUILLAGE`] longueurs les uns des autres, dans l'ordre où ils
/// sont venus (les plus avancés devant, de gauche à droite) : leurs routes ne se croisent pas ;
/// chacun prend le mouillage sûr le plus proche de sa place.
fn places_de_la_flotte(
    carte: &crate::navigation::CarteMarine,
    navires: &[(Option<Pos>, &TypeNavire)],
    but: Pos,
) -> Vec<Pos> {
    let a_flot: Vec<Pos> =
        navires.iter().filter_map(|(p, _)| *p).filter(|p| p.tile.zone() == but.tile.zone()).collect();
    let centre = a_flot.first().map(|&p0| {
        let k = a_flot.len() as f32;
        p0.offset(a_flot.iter().fold([0.0f32; 2], |s, &p| {
            let v = p0.vector_to(p);
            [s[0] + v[0] / k, s[1] + v[1] / k]
        }))
    });
    // Devant : du centre de la flotte au but ; à gauche, un quart de tour.
    let devant = centre.map(|c| c.vector_to(but)).filter(|v| v[0].hypot(v[1]) > 1.0).map_or([0.0, 1.0], |v| {
        let d = v[0].hypot(v[1]);
        [v[0] / d, v[1] / d]
    });
    let n = navires.len();
    let place = |avant: f32, gauche: f32| {
        but.offset([devant[0] * avant - devant[1] * gauche, devant[1] * avant + devant[0] * gauche])
    };
    if navires.iter().all(|(_, t)| t.embarcation) {
        return (0..n).map(|k| place(0.0, -(k as f32 - (n - 1) as f32 / 2.0) * ECART_REJOINDRE)).collect();
    }
    let ecart = navires.iter().map(|(_, t)| t.longueur).fold(0.0f32, f32::max) * ECART_MOUILLAGE;
    let par_rang = (n as f32).sqrt().ceil() as usize;
    // Rangs : des plus avancés aux derniers, puis de gauche à droite dans chaque rang.
    let repere = |k: usize| {
        let v = centre.zip(navires[k].0).map_or([0.0; 2], |(c, p)| c.vector_to(p));
        (v[0] * devant[0] + v[1] * devant[1], v[1] * devant[0] - v[0] * devant[1])
    };
    let mut ordre: Vec<usize> = (0..n).collect();
    ordre.sort_by(|&a, &b| repere(b).0.total_cmp(&repere(a).0).then(a.cmp(&b)));
    let mut places = vec![but; n];
    let mut prises: Vec<Pos> = Vec::with_capacity(n);
    let rangs = n.div_ceil(par_rang);
    for (r, rang) in ordre.chunks_mut(par_rang).enumerate() {
        rang.sort_by(|&a, &b| repere(b).1.total_cmp(&repere(a).1).then(a.cmp(&b)));
        let l = rang.len() as f32;
        for (c, &mut k) in rang.iter_mut().enumerate() {
            let avant = ((rangs - 1) as f32 / 2.0 - r as f32) * ecart;
            let voulue = place(avant, ((l - 1.0) / 2.0 - c as f32) * ecart);
            let g = crate::navigation::Gabarit::de(navires[k].1);
            let libre = f64::from(ecart) * 0.8;
            let p = crate::navigation::route::mouillage(carte, g, voulue, &prises, libre).unwrap_or(voulue);
            prises.push(p);
            places[k] = p;
        }
    }
    places
}

/// Met en route les navires appelés au tick précédent.
fn appareiller(mut lus: MessageReader<Appareiller>, mut navires: Query<(&Navire, &Coque, &mut OrdreNavire)>) {
    for a in lus.read() {
        for (.., mut ordre) in navires.iter_mut().filter(|(n, c, _)| n.numero == a.navire && !c.hors_de_combat()) {
            ordre.set_if_neq(OrdreNavire::Rejoindre { but: a.but });
        }
    }
}

/// Ce qu'on lit d'un navire pour lui donner un ordre.
type Commandable =
    (&'static Navire, &'static mut OrdreNavire, Option<&'static Nage>, Option<&'static Embarquee>, &'static Coque);

/// Applique les ordres reçus aux navires, dans l'ordre de réception ; le reste est aux unités.
/// Plusieurs navires envoyés au même point s'y rangent ([`places_de_la_flotte`]) ; un seul y va
/// tel quel, sa route l'arrêtant au plus près.
fn appliquer_ordres(
    (tick, catalogue, carte): (Res<Tick>, Res<Catalogue>, Res<crate::navigation::Carte>),
    (quais, a_bord, depots): (Res<Quais>, Query<&ABord>, Depots),
    mut lus: MessageReader<OrdreJoueur>,
    mut navires: Query<Commandable>,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (n, ..))| (n.numero, k)).collect();
    for o in ordres {
        let concernes = o.unites.iter().filter_map(|n| index.get(n).copied());
        let concernes: Vec<usize> = concernes.filter(|&k| liste[k].4.permet(liste[k].0.numero, &o.consigne)).collect();
        let n = concernes.len().max(1) as f32;
        let places = match o.consigne {
            Consigne::Rejoindre { but } if concernes.len() > 1 => {
                let flotte: Vec<(Option<Pos>, &TypeNavire)> = concernes
                    .iter()
                    .filter_map(|&k| Some((liste[k].2.map(|x| x.pos), catalogue.navire(liste[k].0.genre)?)))
                    .collect();
                if flotte.len() == concernes.len() { places_de_la_flotte(&carte.0, &flotte, but) } else { Vec::new() }
            }
            _ => Vec::new(),
        };
        for (rang, k) in concernes.into_iter().enumerate() {
            let nouveau = match o.consigne {
                Consigne::Tenir => OrdreNavire::Tenir,
                Consigne::Rejoindre { but } => OrdreNavire::Rejoindre { but: places.get(rang).copied().unwrap_or(but) },
                Consigne::Patrouiller(circuit) => OrdreNavire::Patrouiller { circuit, depart: rang as f32 / n },
                Consigne::Debarquer => {
                    let (n, _, nage, ..) = &liste[k];
                    let au_port = quais.a_quai.contains_key(&n.numero) && nage.is_some_and(|x| !x.echoue);
                    // À quai, tous descendent dans le port ; ses engins restent au radier s'il porte quelqu'un.
                    match au_port && a_bord.iter().any(|b| b.vehicule == n.numero) {
                        true => OrdreNavire::MettreATerre { depuis: tick.0 },
                        false => OrdreNavire::Debarquer,
                    }
                }
                // Leurs canons n'ont pas d'obus éclairants.
                Consigne::MissionDeFeu { obus: Obus::Eclairant, .. } => continue,
                Consigne::MissionDeFeu { centre, rayon, coups, obus: Obus::Explosif } => {
                    let m = Mission { centre, rayon: f32::from(rayon), coups, depuis: tick.0 };
                    let (n, _, nage, ..) = &liste[k];
                    let Some(ordre) = nage.and_then(|x| canon::mission(&catalogue, n.genre, x.pos, m)) else {
                        continue;
                    };
                    ordre
                }
                Consigne::Transborder { .. } | Consigne::Rembarquer { .. } | Consigne::Reprendre { .. } => {
                    let Some(vers) = Navette::demandee(&o.consigne, &depots, tick.0) else { continue };
                    let charge = |n: u32| a_bord.iter().any(|b| b.vehicule == n);
                    let Some(ordre) = navette(&catalogue, &mut liste, k, vers, charge) else { continue };
                    ordre
                }
                _ => continue,
            };
            let ordre = &mut liste[k].1;
            if **ordre != nouveau {
                **ordre = nouveau;
            }
        }
    }
}

/// Un navire qui reçoit un ordre.
type Commande<'a> = (&'a Navire, Mut<'a, OrdreNavire>, Option<&'a Nage>, Option<&'a Embarquee>, &'a Coque);

/// L'ordre que prend le navire de rang `k` quand on lui demande la navette `vers` : les embarcations seules, vers un autre
/// navire qu'elles-mêmes. Le navire à vider, ou à remplir, met à l'eau les engins qu'il porte, et chacun a cette navette.
fn navette(
    catalogue: &Catalogue,
    liste: &mut [Commande],
    k: usize,
    vers: Navette,
    charge: impl Fn(u32) -> bool,
) -> Option<OrdreNavire> {
    let n = liste[k].0;
    // Un rembarquement commence à la grève, sauf pour qui a déjà du monde à bord.
    let depart = |n: u32| match vers.retour && !charge(n) {
        true => OrdreNavire::Navette(Navette { etape: EtapeNavette::VersPlage, ..vers }),
        false => OrdreNavire::Navette(vers),
    };
    let embarcation = catalogue.navire(n.genre).is_some_and(|t| t.embarcation);
    // Un navire sans cales ne reprend pas de stocks.
    let cales = |x: &Commande| catalogue.navire(x.0.genre).is_some_and(|t| t.charge > 0.0);
    if !liste.iter().any(|x| x.0.numero == vers.navire && (vers.depot.is_none() || cales(x))) {
        return None;
    }
    if n.numero == vers.navire {
        if embarcation {
            return None;
        }
        let mut au_radier = false;
        for (x, ordre, ..) in liste.iter_mut().filter(|x| x.3.is_some_and(|e| e.0 == vers.navire)) {
            **ordre = depart(x.numero);
            au_radier = true;
        }
        return au_radier.then_some(OrdreNavire::Debarquer);
    }
    if !embarcation {
        return None;
    }
    Some(match *liste[k].1 {
        // Le même navire, une autre grève : elle continue ce qu'elle faisait.
        OrdreNavire::Navette(x) if (x.navire, x.retour, x.depot) == (vers.navire, vers.retour, vers.depot) => {
            OrdreNavire::Navette(Navette { plage: vers.plage, ..x })
        }
        _ => depart(n.numero),
    })
}

/// Écart d'angle de `cap` à `voulu`, dans [-π, π).
fn ecart_angle(voulu: f32, cap: f32) -> f32 {
    (voulu - cap + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Allure (m/s) d'un navire vers un point à `distance` m, à `ecart` de son cap : il vire d'abord s'il en est
/// à 60° ou plus, et freine s'il s'y `arrete`. Jamais plus vite que sur l'arc de cercle qui y mène : sa
/// giration ne suivrait plus, et il tournerait longtemps autour.
fn allure(max: f32, virage: f32, (distance, ecart): (f32, f32), arrete: bool) -> f32 {
    if ecart.abs() >= std::f32::consts::FRAC_PI_3 {
        return 0.0;
    }
    let v = if arrete { max.min(distance / FREINAGE) } else { max };
    v.min(virage * distance / (2.0 * ecart.sin().abs()))
}

/// Le prochain point de la route d'un navire, en lâchant ceux qu'il a atteints : il vire vers le
/// suivant assez tôt pour s'inscrire dans son cercle de giration. `None` : pas de route (en
/// calcul, ou aucune).
fn prochain_point(nage: &Nage, t: &TypeNavire, trajet: &mut Trajet) -> Option<Pos> {
    while let (Some(a), Some(b)) = (trajet.pas.front().map(|p| p.pos), trajet.pas.get(1).map(|p| p.pos)) {
        let (v, w) = (nage.pos.vector_to(a), a.vector_to(b));
        let angle = ecart_angle(w[1].atan2(w[0]), v[1].atan2(v[0])).abs();
        let avance = (t.vitesse / t.virage * (angle / 2.0).tan()).clamp(t.longueur / 2.0, VIRAGE_MAX);
        // Atteint, ou déjà dépassé dans le sens de la route.
        if v[0].hypot(v[1]) > avance {
            break;
        }
        trajet.franchir();
    }
    trajet.pas.front().map(|p| p.pos)
}

/// Un navire en marche, vu par ceux qui le suivent.
#[derive(Debug, Clone, Copy)]
struct Precedent {
    numero: u32,
    pos: Pos,
    dir: [f32; 2],
    longueur: f32,
}

/// Le navire `moi` suit-il de trop près un autre qui va dans son sens ? Celui qui est devant ne
/// s'en soucie pas ; deux navires qui se croisent non plus.
fn suit_de_trop_pres(moi: &Precedent, autres: &[Precedent]) -> bool {
    autres.iter().any(|x| {
        let v = moi.pos.vector_to(x.pos);
        let d = v[0].hypot(v[1]);
        let devant = v[0] * moi.dir[0] + v[1] * moi.dir[1];
        let meme_sens = x.dir[0] * moi.dir[0] + x.dir[1] * moi.dir[1] > 0.5;
        // À la même hauteur, le plus petit numéro passe devant.
        let precede = devant > d * 0.4 || devant.abs() <= d * 0.4 && d < moi.longueur && x.numero < moi.numero;
        x.numero != moi.numero && meme_sens && precede && d < (moi.longueur + x.longueur) / 2.0 * EN_FILE
    })
}

/// Le point que vise un navire ce tick ; `None` : il stoppe, ou attend sa route. `trajet` n'est marqué
/// changé que s'il est suivi : le réseau renvoie une route dès qu'elle change.
fn point_voulu(
    ordre: &OrdreNavire,
    nage: &mut Nage,
    t: &TypeNavire,
    trajet: &mut Mut<RouteMer>,
    poste: Option<&crate::navigation::Poste>,
) -> Option<Pos> {
    match *ordre {
        OrdreNavire::Tenir | OrdreNavire::Debarquer | OrdreNavire::MettreATerre { .. } | OrdreNavire::Feu(_) => None,
        OrdreNavire::Rejoindre { .. } => prochain_point(nage, t, &mut trajet.0),
        OrdreNavire::Patrouiller { circuit, depart } => {
            if nage.circuit != Some((circuit, depart)) {
                nage.circuit = Some((circuit, depart));
                nage.avance = depart;
            }
            if nage.pos.distance(circuit.point(nage.avance)) < SUR_LE_CIRCUIT {
                nage.avance += t.vitesse * DT / circuit.longueur();
            }
            // De loin, par la route jusqu'au circuit ; puis le circuit lui-même.
            let p = circuit.point(nage.avance);
            if nage.pos.distance(p) > crate::navigation::PRES_DU_CIRCUIT {
                prochain_point(nage, t, &mut trajet.0)
            } else {
                Some(p)
            }
        }
        OrdreNavire::Navette(x) => poste.and_then(|p| match x.etape {
            // Le dernier point est le poste lui-même, qui bouge avec le navire.
            EtapeNavette::VersNavire | EtapeNavette::AuNavire => {
                let q = prochain_point(nage, t, &mut trajet.0)?;
                Some(if trajet.pas.len() == 1 { p.bord } else { q })
            }
            EtapeNavette::VersPlage => {
                let q = prochain_point(nage, t, &mut trajet.0)?;
                Some(if trajet.pas.len() == 1 { p.greve } else { q })
            }
            // Droit devant, jusqu'au fond : la grève avance et recule avec la marée.
            EtapeNavette::ATerre => Some(nage.pos.offset([nage.cap.cos() * 1000.0, nage.cap.sin() * 1000.0])),
        }),
    }
}

/// Allure de chaque groupe naval qui fait route (D-01) : celle du plus lent de ceux qui suivent son ordre, pour arriver
/// ensemble. En haute mer, chacun va à la sienne.
fn allures<'a>(
    catalogue: &Catalogue,
    organigramme: &Organigramme,
    navires: impl Iterator<Item = (&'a Navire, &'a OrdreNavire, Option<&'a Appartenance>, &'a Coque)>,
) -> BTreeMap<u32, f32> {
    let mut v: BTreeMap<u32, f32> = BTreeMap::new();
    for (n, o, a, coque) in navires {
        let naval = |a: &&Appartenance| organigramme.suit(n.numero) && organigramme.navale(a.formation);
        if let (OrdreNavire::Rejoindre { .. }, Some(a)) = (o, a.filter(naval))
            && let Some(t) = catalogue.navire(n.genre)
        {
            let vitesse = coque.vitesse(t);
            v.entry(a.formation).and_modify(|x| *x = x.min(vitesse)).or_insert(vitesse);
        }
    }
    v
}

/// Un navire à flot, ce qui le fait avancer, et son groupe naval.
type EnRoute = (
    &'static Navire,
    &'static mut Nage,
    &'static mut OrdreNavire,
    &'static mut RouteMer,
    &'static mut Soutes,
    Option<&'static Appartenance>,
    &'static Coque,
);

/// Mouvement des navires à flot, par numéro : cap sur le prochain point de la route, virage
/// borné, arrêt devant la mer trop peu profonde (échouage d'une embarcation), bruit des moteurs.
#[allow(clippy::too_many_arguments)]
fn naviguer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    donnees: Res<Donnees>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    carte: Res<crate::navigation::Carte>,
    organigramme: Res<Organigramme>,
    mut navires: Query<EnRoute>,
    mut activer: MessageWriter<ActiverTile>,
    mut bruit: MessageWriter<BruitRotor>,
) {
    let postes = postes(&catalogue, navires.iter().map(|(n, x, o, ..)| (n, x, o)));
    let allures = allures(&catalogue, &organigramme, navires.iter().map(|(n, _, o, _, _, a, c)| (n, o, a, c)));
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    // Navires en marche au début du tick (les engins de débarquement se faufilent).
    let en_marche: Vec<Precedent> = liste
        .iter()
        .filter(|(_, x, ..)| x.vitesse > 0.0)
        .filter_map(|(n, x, ..)| {
            let t = catalogue.navire(n.genre).filter(|t| !t.embarcation)?;
            let dir = [x.cap.cos(), x.cap.sin()];
            Some(Precedent { numero: n.numero, pos: x.pos, dir, longueur: t.longueur })
        })
        .collect();
    let publication = donnees.0.as_deref();
    // Hauteur d'eau par tile, calculée une fois par tick.
    let mut hauteurs: BTreeMap<TileId, i32> = BTreeMap::new();
    let mut demandees: Vec<TileId> = Vec::new();
    // Tiles lues ce tick : redemandées chaque seconde, leur bail court tant qu'il y navigue (A-01).
    let mut lues: BTreeSet<TileId> = BTreeSet::new();
    let renouveler = tick.0.is_multiple_of(PERIODE_DEMANDE);
    for (n, nage, ordre, trajet, soutes, groupe, coque) in &mut liste {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let tirant = (t.tirant_eau * 100.0).round() as i32;
        let mut eau = |p: Pos| -> Option<i32> {
            let p = p.normalized();
            // Au large, rien à lire : les tiles de pleine mer n'ont pas besoin d'être actives.
            if carte.0.nature(p.tile) == Nature::Large {
                return Some(PROFOND);
            }
            if renouveler {
                lues.insert(p.tile);
            }
            let Some(terrain) = actives.0.get(&p.tile).and_then(|&e| tiles.get(e).ok()) else {
                if !demandees.contains(&p.tile) {
                    demandees.push(p.tile);
                }
                return None;
            };
            let h = *hauteurs
                .entry(p.tile)
                .or_insert_with(|| hauteur_maree(publication, &horloge, tick.0, p.tile).unwrap_or(0));
            profondeur(&terrain.terrain, p.local, h, carte.0.fleuve(p.tile))
        };
        let cible = point_voulu(ordre, nage, t, trajet, postes.get(&n.numero));
        let vitesse = coque.vitesse(t);
        let vitesse_max = match **ordre {
            OrdreNavire::Navette(Navette { etape: EtapeNavette::ATerre, .. }) => vitesse.min(VITESSE_ECHOUAGE),
            OrdreNavire::Rejoindre { .. } if organigramme.suit(n.numero) => {
                groupe.and_then(|a| allures.get(&a.formation)).map_or(vitesse, |x| x.min(vitesse))
            }
            _ => vitesse,
        };
        if !matches!(**ordre, OrdreNavire::Patrouiller { .. }) && nage.circuit.is_some() {
            nage.circuit = None;
        }
        // À sec, il s'arrête et garde son ordre.
        let moteurs = t.propulsion.as_ref();
        let Some(cible) = cible.filter(|_| vitesse > 0.0 && !soutes.a_sec(moteurs)) else {
            nage.vitesse = 0.0;
            continue;
        };
        let v = nage.pos.vector_to(cible);
        let distance = (v[0] * v[0] + v[1] * v[1]).sqrt();
        // Sur un point intermédiaire, il ne s'arrête pas : seul le dernier est une arrivée.
        let dernier = trajet.pas.len() <= 1 || !matches!(**ordre, OrdreNavire::Rejoindre { .. });
        if distance < ARRIVEE && dernier {
            nage.vitesse = 0.0;
            if matches!(**ordre, OrdreNavire::Rejoindre { .. }) {
                **ordre = OrdreNavire::Tenir;
            }
            // Bord à bord : elle s'aligne sur le navire.
            if let (OrdreNavire::Navette(_), Some(p)) = (&**ordre, postes.get(&n.numero)) {
                let pas = t.virage * DT;
                let cap = nage.cap + ecart_angle(p.cap, nage.cap).clamp(-pas, pas);
                nage.cap = cap.rem_euclid(std::f32::consts::TAU);
            }
            continue;
        }
        // Virage borné vers le point.
        let voulu = v[1].atan2(v[0]);
        let ecart = ecart_angle(voulu, nage.cap);
        let pas = t.virage * DT;
        nage.cap = (nage.cap + ecart.clamp(-pas, pas)).rem_euclid(std::f32::consts::TAU);
        let vitesse = allure(vitesse_max, t.virage, (distance, ecart), trajet.pas.len() <= 1);
        let dir = [nage.cap.cos(), nage.cap.sin()];
        let moi = Precedent { numero: n.numero, pos: nage.pos, dir, longueur: t.longueur };
        let vitesse = if !t.embarcation && suit_de_trop_pres(&moi, &en_marche) { vitesse * RALENTIR } else { vitesse };
        let avance = vitesse * DT;
        let etrave = nage.pos.offset([dir[0] * (t.longueur / 2.0 + avance), dir[1] * (t.longueur / 2.0 + avance)]);
        // Veille devant l'étrave : la tile côtière suivante, demandée avant d'y être.
        if vitesse > 0.0 && tick.0.is_multiple_of(PERIODE) {
            eau(etrave.offset([dir[0] * VEILLE, dir[1] * VEILLE]));
        }
        let porte = eau(etrave).is_some_and(|d| d >= tirant);
        if porte {
            nage.pos = nage.pos.offset([dir[0] * avance, dir[1] * avance]);
            nage.vitesse = vitesse;
            nage.echoue = false;
            soutes.bruler(moteurs, f64::from(avance));
        } else {
            nage.vitesse = 0.0;
            // Une embarcation contre la grève (eau trop basse ou terre, pas une tile en attente) est échouée.
            let connue = actives.0.contains_key(&etrave.normalized().tile);
            nage.echoue = t.embarcation && connue && vitesse > 0.0;
            if nage.echoue && matches!(**ordre, OrdreNavire::Rejoindre { .. }) {
                **ordre = OrdreNavire::Tenir;
            }
        }
        if nage.vitesse > 0.0 && tick.0.is_multiple_of(PERIODE) && t.portee_bruit > 0.0 {
            bruit.write(BruitRotor { de: nage.pos, portee: t.portee_bruit });
        }
    }
    lues.extend(demandees);
    activer.write_batch(lues.into_iter().map(ActiverTile));
}

/// Étrave d'un navire.
pub fn etrave(nage: &Nage, t: &TypeNavire) -> Pos {
    nage.pos.offset([nage.cap.cos() * t.longueur / 2.0, nage.cap.sin() * t.longueur / 2.0])
}

/// Annonce aux quais les navires à l'arrêt où l'on peut monter ([`crate::quais`]).
pub fn annoncer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    navires: Query<(&Navire, &Nage, &OrdreNavire)>,
    mut arrets: MessageWriter<Arret>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    arrets.write_batch(navires.iter().filter_map(|(n, nage, ordre)| {
        let t = catalogue.navire(n.genre)?;
        let debarque = matches!(ordre, OrdreNavire::MettreATerre { .. });
        let arrete = nage.vitesse == 0.0 && (debarque || *ordre == OrdreNavire::Tenir);
        let places = (t.passagers, t.vehicules);
        (arrete && places != (0, 0)).then_some(Arret {
            contenant: n.numero,
            pos: nage.pos,
            ou: Arrimage::AuPort,
            navire: Some(n.genre),
            places,
            debarque,
        })
    }));
}

/// Un navire qui a mis tout son monde à terre dans le port tient.
fn tous_a_terre(mut finis: MessageReader<TousATerre>, mut navires: Query<(&Navire, &mut OrdreNavire)>) {
    for f in finis.read() {
        for (_, mut ordre) in navires.iter_mut().filter(|(n, _)| n.numero == f.contenant) {
            if matches!(*ordre, OrdreNavire::MettreATerre { .. }) {
                *ordre = OrdreNavire::Tenir;
            }
        }
    }
}

/// `Debarquer` : un navire à radier met ses embarcations à l'eau derrière sa poupe, en
/// travers de son cap ; une embarcation échouée débarque ses unités devant son étrave, sur
/// les cases découvertes à portée ([`Greve`]). L'ordre fait, il tient ; tant que la mer est trop forte, il le garde.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn debarquer(
    (catalogue, tick, horloge, meteo): (Res<Catalogue>, Res<Tick>, Res<Horloge>, Res<Meteo>),
    actives: Res<TilesActives>,
    tiles: Query<&'static TileActive>,
    mut navires: Query<(&Navire, Option<&Nage>, &mut OrdreNavire), Without<Embarquee>>,
    embarquees: Query<(Entity, &Navire, &Embarquee)>,
    a_bord: Query<(&Unite, &ABord)>,
    au_sol: Query<(&Unite, &Mobile)>,
    (mut sortie, mut a_terre): (MessageWriter<Debarque>, MessageWriter<MiseATerre>),
    mut commands: Commands,
) {
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let retenu = |n: &Navire, nage: Option<&Nage>, o: &OrdreNavire| {
        catalogue.navire(n.genre).zip(nage).is_some_and(|(t, x)| houle::retient(&ciel, t, x, o))
    };
    let mut liste: Vec<_> =
        navires.iter_mut().filter(|(n, x, o)| **o == OrdreNavire::Debarquer && !retenu(n, *x, o)).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let vehicule = |u: &Unite| catalogue.est_vehicule(u.genre);
    let greve = Greve { actives: &actives, tiles: &tiles };
    let mut pris: Option<Vec<(Pos, bool)>> = None;
    for (n, nage, mut ordre) in liste {
        *ordre = OrdreNavire::Tenir;
        let (Some(t), Some(nage)) = (catalogue.navire(n.genre), nage) else { continue };
        let dir = [nage.cap.cos(), nage.cap.sin()];
        // Embarcations à bord, par numéro : mises à l'eau côte à côte derrière la poupe.
        let mut sur_radier: Vec<_> = embarquees.iter().filter(|(_, _, e)| e.0 == n.numero).collect();
        sur_radier.sort_unstable_by_key(|(_, x, _)| x.numero);
        let k = sur_radier.len() as f32;
        for (rang, (e, x, _)) in sur_radier.into_iter().enumerate() {
            let lateral = (rang as f32 - (k - 1.0) / 2.0) * ECART_MISE_A_L_EAU;
            let recul = t.longueur / 2.0 + DERRIERE;
            let pos = nage.pos.offset([-dir[0] * recul - dir[1] * lateral, -dir[1] * recul + dir[0] * lateral]);
            commands.entity(e).remove::<Embarquee>().insert(Nage::a_l_arret(pos, nage.cap));
            info!(numero = x.numero, "navire mis à l'eau par le navire {}", n.numero);
        }
        // Unités à bord : débarquées devant l'étrave d'une embarcation échouée seulement.
        if !(t.embarcation && nage.echoue) {
            continue;
        }
        let unites: Vec<(u32, bool)> =
            a_bord.iter().filter(|(_, b)| b.vehicule == n.numero).map(|(u, _)| (u.numero, vehicule(u))).collect();
        if unites.is_empty() {
            continue;
        }
        let pris = pris.get_or_insert_with(|| au_sol.iter().map(|(u, m)| (m.pos, vehicule(u))).collect());
        let places = greve.places(etrave(nage, t), nage.cap, &unites, pris);
        for &(unite, pos) in &places {
            sortie.write(Debarque { unite, pos });
            a_terre.write(MiseATerre { unite });
        }
        info!(numero = n.numero, "navire : {} unités débarquées sur {}", places.len(), unites.len());
    }
}

/// Ce qu'un navire a à bord, tel que les clients le voient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Embarques {
    /// Unités.
    pub unites: usize,
    /// Embarcations.
    pub embarcations: usize,
    /// Colons.
    pub colons: u32,
    /// Où en est son convoi de colons, s'il en a un.
    pub convoi: Option<EtapeConvoi>,
}

/// Type des lectures d'un navire pour l'état envoyé au client.
pub type VueNavire = (&'static Navire, &'static Nage, &'static OrdreNavire, &'static Cale, &'static Coque);

/// Où va un navire dont la route par les tiles se montre au client ([`Trajet`]) : la porte où il prendra le large,
/// s'il traverse la haute mer.
pub fn but_de_route(o: &OrdreNavire, traversee: &Traversee, trajet: &Trajet) -> Option<Pos> {
    if traversee.au_large() {
        return None;
    }
    match *o {
        OrdreNavire::Rejoindre { but } => Some(traversee.porte.unwrap_or(but)),
        OrdreNavire::Navette(_) | OrdreNavire::Patrouiller { .. } => trajet.pour,
        OrdreNavire::Tenir | OrdreNavire::Debarquer | OrdreNavire::MettreATerre { .. } | OrdreNavire::Feu(_) => None,
    }
}

/// Il n'y a pas de route jusqu'au point où il est envoyé : il n'ira pas.
fn sans_route(o: &OrdreNavire, traversee: &Traversee, trajet: &Trajet) -> bool {
    trajet.echec && trajet.pour.is_some() && trajet.pour == but_de_route(o, traversee, trajet)
}

/// Dit au chef qui suit un parcours où en sont les navires envoyés à un point (D-02) : arrivé, un
/// navire stoppe ([`OrdreNavire::Tenir`]).
fn relever_marches(navires: Query<(&Navire, &OrdreNavire, &Traversee, &RouteMer)>, mut marches: MessageWriter<Marche>) {
    marches.write_batch(navires.iter().filter_map(|(n, o, traversee, route)| {
        let arrivee = match *o {
            OrdreNavire::Tenir => true,
            OrdreNavire::Rejoindre { .. } => sans_route(o, traversee, &route.0),
            _ => return None,
        };
        Some(Marche { numero: n.numero, arrivee })
    }));
}

/// Un navire tel que le client le voit ; `a_bord` : (unités, embarcations, colons) à son bord.
pub fn navire_vu(
    catalogue: &Catalogue,
    (n, nage, o, cale, coque): (&Navire, &Nage, &OrdreNavire, &Cale, &Coque),
    a_bord: Embarques,
) -> NavireVue {
    NavireVue {
        colons: a_bord.colons,
        convoi: a_bord.convoi,
        perte: coque.0.perte(),
        numero: n.numero,
        genre: n.genre.0,
        pos: nage.pos,
        cap: cap_octet(nage.cap),
        echoue: nage.echoue,
        but: match *o {
            OrdreNavire::Rejoindre { but } => Some(but),
            OrdreNavire::Navette(x) if x.etape >= EtapeNavette::VersPlage => Some(x.plage),
            _ => None,
        },
        patrouille: match *o {
            OrdreNavire::Patrouiller { circuit, .. } => Some(circuit),
            _ => None,
        },
        unites: a_bord.unites.min(usize::from(u16::MAX)) as u16,
        embarcations: a_bord.embarcations.min(255) as u8,
        tonnes: cale.tonnes(catalogue),
        rang: n.rang,
        navette: match *o {
            OrdreNavire::Navette(x) => Some(NavetteVue { navire: x.navire, etape: x.etape, sens: x.sens() }),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::tile::codes::OCC_WATER;

    use super::*;
    use crate::tiles::terrain::CaseEstran;
    use std::sync::Arc;

    #[test]
    fn chacun_a_sa_place_dans_la_file() {
        let o = Pos::new(100, 6800, 0.0, 0.0);
        let n = |numero, x, y, cap: f32| Precedent {
            numero,
            pos: o.offset([x, y]),
            dir: [cap.cos(), cap.sin()],
            longueur: 185.0,
        };
        // Deux navires vers l'est : celui de derrière ralentit, pas celui de devant.
        let file = [n(1, 0.0, 0.0, 0.0), n(2, 250.0, 20.0, 0.0)];
        assert!(suit_de_trop_pres(&file[0], &file) && !suit_de_trop_pres(&file[1], &file));
        // Assez loin, en sens contraire ou en route parallèle : chacun sa vitesse.
        assert!(!suit_de_trop_pres(&n(1, 0.0, 0.0, 0.0), &[n(2, 400.0, 0.0, 0.0)]));
        assert!(!suit_de_trop_pres(&n(1, 0.0, 0.0, 0.0), &[n(2, 250.0, 0.0, std::f32::consts::PI)]));
        assert!(!suit_de_trop_pres(&n(1, 0.0, 0.0, 0.0), &[n(2, 0.0, 300.0, 0.0)]));
        // Bord à bord : un seul cède.
        let bord = [n(1, 0.0, 0.0, 0.0), n(2, 0.0, 60.0, 0.0)];
        assert!(!suit_de_trop_pres(&bord[0], &bord) && suit_de_trop_pres(&bord[1], &bord));
    }

    #[test]
    fn cap_du_scenario() {
        use beta1_common::catalogue::cap_scenario;
        use std::f32::consts::{FRAC_PI_2, PI};
        for (degres, voulu) in [(0.0, FRAC_PI_2), (90.0, 0.0), (270.0, PI)] {
            assert!((cap_radians(cap_scenario(degres)) - voulu).abs() < 1e-3, "{degres}°");
        }
    }

    /// Un ferry (0,8° par seconde) rejoint un point tout proche, quel que soit son cap de départ : le temps
    /// de virer, puis celui d'y aller, sans tourner autour.
    #[test]
    fn un_point_proche_se_rejoint_sans_tourner_autour() {
        let (virage, max) = (0.8f32.to_radians(), 12.2);
        for but in [100.0f32, 725.0] {
            for depart in [0.0f32, 30.0, 60.0, 90.0, 180.0] {
                let (mut p, mut cap, mut t) = ([0.0f32; 2], depart.to_radians(), 0.0f32);
                loop {
                    let v = [but - p[0], -p[1]];
                    let distance = v[0].hypot(v[1]);
                    if distance < ARRIVEE {
                        break;
                    }
                    let ecart = ecart_angle(v[1].atan2(v[0]), cap);
                    cap += ecart.clamp(-virage * DT, virage * DT);
                    let avance = allure(max, virage, (distance, ecart), true) * DT;
                    p = [p[0] + cap.cos() * avance, p[1] + cap.sin() * avance];
                    t += DT;
                    assert!(t < 400.0, "à {but} m, cap {depart}° : encore à {distance} m");
                }
            }
        }
    }

    #[test]
    fn profondeur_du_large_de_la_mer_et_de_l_estran() {
        let t = TileId { ix: 141, iy: 6829 };
        let large = Terrain::mer(t);
        assert_eq!(profondeur(&large, [0.0, 0.0], 0, None), Some(PROFOND));
        // Une tile des données : la case 0 (coin sud-ouest) est de la mer sans relief, la
        // case 1 de l'estran à -1 m, la case 2 de la terre.
        let mut terre = Terrain::mer(t);
        terre.dans_les_donnees = true;
        terre.occupation = vec![0; 250_000];
        terre.occupation[0] = OCC_SEA;
        terre.estran = Arc::new(vec![CaseEstran { case: 1, altitude: -100, decouverte: 0 }]);
        let local = |k: usize| [-499.0 + 2.0 * k as f32, -499.0];
        assert_eq!(profondeur(&terre, local(0), 0, None), Some(PROFOND));
        // Sans relief, l'altitude de l'estran est inconnue : à terre.
        assert_eq!(profondeur(&terre, local(1), 200, None), None);
        assert_eq!(profondeur(&terre, local(2), 200, None), None);
        // Dans un fleuve ouvert aux navires, l'eau des terres a sa profondeur, à toute heure.
        terre.occupation[3] = OCC_WATER;
        let fleuve = |k, eau| profondeur(&terre, local(k), -400, eau);
        assert_eq!([fleuve(3, Some(900)), fleuve(3, None), fleuve(2, Some(900))], [Some(900), None, None]);
    }
}
