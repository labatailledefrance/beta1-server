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
//! ([`crate::navettes`] décide de l'étape et de ce qu'elle porte ; ici, elle navigue).
//!
//! Un navire envoyé sur un autre territoire passe par la haute mer ([`traversee`]). Il porte les stocks d'un port à
//! un autre ([`fret`]). Il brûle du carburant, et refait ses pleins au port, ou à la mer auprès d'un ravitailleur
//! ([`soutes`]) ; son canon appuie les troupes à terre ([`canon`]). Arrêté à un port tenu, des unités y montent à
//! son bord et en descendent ([`quais`]).
//!
//! En marche, ses moteurs s'entendent : les zombies vont vers le bruit. Encore
//! simplifié : ni missiles, ni torpilles, ni rembarquement depuis la grève, ni zombies à l'abordage d'une
//! embarcation échouée.

pub mod canon;
pub mod fret;
pub mod quais;
pub mod soutes;
pub mod traversee;

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{IdNavire, IdRessource, NavireInitial, TypeNavire};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, EtapeNavette, NavetteVue, NavireVue, Patrouille, cap_octet};
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::passage::altitude_case;
use beta1_common::tile::sections::GRID;

use crate::aeronefs::{BruitRotor, Debarque, SoutesAeronefs};
use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::commandement::parcours::{Marche, Releve};
use crate::etat::Inscrire;
use crate::logistique::{self, VIDE, retirer};
use crate::meteo::Horloge;
use crate::navigation::RouteMer;
use crate::navigation::postes::{ECART_REJOINDRE, postes};
use crate::tiles::terrain::{CASE, Terrain, a_pied, case};
use crate::tiles::{ActiverTile, Donnees, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives, hauteur_maree};
use crate::unites::{ABord, Deploiement, Mobile, OrdreJoueur, ProchaineUnite, ReceptionOrdres, Trajet, Unite};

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
/// Débarquement : places cherchées à cette distance devant l'étrave (m).
const DEVANT: f32 = 15.0;
/// Une place de débarquement plus loin que cela de l'étrave est refusée (m).
const PORTEE_DEBARQUEMENT: f32 = 80.0;
/// Écart d'un véhicule débarqué à ses voisins (m).
const ECART_VEHICULE: f32 = 6.0;
/// Écart entre deux fantassins débarqués (m) : une case chacun.
const ECART_FANTASSIN: f32 = 2.0;
/// Stocks débarqués : place cherchée sur la terre ferme à cette distance au plus de l'étrave
/// (m), au-dessus des plus hautes mers.
const PORTEE_STOCKS: f32 = 300.0;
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

/// Masse (kg) de ces lots.
fn masse(catalogue: &Catalogue, lots: &[(IdRessource, f32)]) -> f32 {
    lots.iter().map(|&(r, q)| catalogue.ressource(r).map_or(0.0, |t| t.masse * q)).sum()
}

/// Ramène ces lots à `au_plus` kg : la même part de chaque ressource, en quantités entières, au moins une. Un navire
/// trop petit pour ce qu'il y a emporte un peu de tout.
fn reduire(catalogue: &Catalogue, lots: &mut Vec<(IdRessource, f32)>, au_plus: f32) {
    let total = masse(catalogue, lots);
    if total > au_plus {
        let part = (au_plus / total).max(0.0);
        lots.iter_mut().for_each(|(_, q)| *q = (*q * part).ceil().min(*q));
    }
    lots.retain(|(_, q)| *q > VIDE);
}

impl Cale {
    /// Masse (kg).
    pub fn masse(&self, catalogue: &Catalogue) -> f32 {
        masse(catalogue, &self.stocks)
    }

    /// Masse (t), arrondie au-dessus.
    fn tonnes(&self, catalogue: &Catalogue) -> u32 {
        (self.masse(catalogue) / 1000.0).ceil() as u32
    }

    /// Prend au plus `charge` kg, la même part de chaque ressource (au moins une unité) : le
    /// premier voyage porte déjà un peu de tout.
    pub fn prendre(&mut self, catalogue: &Catalogue, charge: f32) -> Vec<(IdRessource, f32)> {
        let mut pris = self.stocks.clone();
        reduire(catalogue, &mut pris, charge);
        for &(r, q) in &pris {
            retirer(&mut self.stocks, r, q);
        }
        pris
    }
}

/// Navette d'une embarcation : le navire qu'elle vide, la grève, et où elle en est.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Navette {
    /// Numéro du navire à vider.
    pub navire: u32,
    /// Point de débarquement.
    pub plage: Pos,
    /// Étape.
    pub etape: EtapeNavette,
    /// Tick où l'étape a commencé.
    pub depuis: u64,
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
    /// Mettre à terre, dans le port où il est, tous ceux qu'il porte ([`quais`]).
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

/// Une unité vient d'être mise à terre par un navire (phase Logistique) : le commandement lui
/// donne la consigne de sa formation.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiseATerre {
    /// Numéro de l'unité.
    pub unite: u32,
}

crate::etat::format::sauver_struct!(Navire { numero, genre, rang });
crate::etat::format::sauver_struct!(Cale { stocks });
crate::etat::format::sauver_struct!(Appareiller { navire, but });
crate::etat::format::sauver_struct!(Navette { navire, plage, etape, depuis });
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

/// Débarquement et navettes (phase Logistique) : qui lit ce qu'ils mettent à terre se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Debarquements;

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
            .inscrire_composant::<Navire, RouteMer>("navires.route")
            .inscrire_ressource::<NaviresEnAttente>("navires.attente")
            .inscrire_ressource::<NumerosNavires>("navires.numeros")
            .inscrire_messages::<Appareiller>("navires.a_appareiller");
        app.insert_resource(NaviresEnAttente(navires))
            .insert_resource(numeros)
            .add_message::<Transborde>()
            .add_message::<MiseATerre>()
            .add_systems(
                FixedUpdate,
                (appareiller, appliquer_ordres).chain().in_set(Phase::Entrees).after(ReceptionOrdres),
            )
            .add_systems(FixedUpdate, relever_marches.in_set(Releve).after(crate::unites::relever_marches))
            .add_systems(
                FixedUpdate,
                deployer
                    .in_set(Phase::Tiles)
                    .after(MiseEnService)
                    .after(crate::constructions::DeploiementConstructions)
                    .in_set(DeploiementNavires)
                    .before(Deploiement),
            )
            .add_systems(FixedUpdate, naviguer.in_set(Phase::Mouvement).in_set(Navigation).after(crate::aeronefs::Vols))
            .add_systems(
                FixedUpdate,
                (
                    quais::accoster,
                    quais::embarquer,
                    quais::mettre_a_terre,
                    quais::rapatrier,
                    debarquer,
                    crate::navettes::navetter,
                    fret::conduire,
                )
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(Debarquements)
                    .before(SoutesAeronefs)
                    .before(logistique::Service),
            );
        traversee::brancher(app);
        fret::brancher(app);
        soutes::brancher(app);
        canon::brancher(app);
        quais::brancher(app);
    }
}

/// Tiles où le scénario met des navires à flot : à activer dès le départ.
pub fn tiles_des_navires(navires: &[NavireInitial]) -> Vec<TileId> {
    navires.iter().filter(|n| n.porteur.is_none()).map(|n| n.position.tile).collect()
}

/// Cap du scénario (1/256 de tour depuis l'est, sens direct : [`beta1_common::catalogue::cap_scenario`]) en
/// radians.
fn cap_radians(cap: u8) -> f32 {
    f32::from(cap) / 256.0 * std::f32::consts::TAU
}

/// Profondeur d'eau (cm) au point `local` de la tile sous la hauteur d'eau `hauteur` (cm,
/// système du relief) ; `None` à terre. Hors des données : le large.
pub fn profondeur(terrain: &Terrain, local: [f32; 2], hauteur: i32) -> Option<i32> {
    if !terrain.dans_les_donnees {
        return Some(PROFOND);
    }
    let k = case(local)?;
    if terrain.occupation.get(k).is_some_and(|o| o & OCC_SEA != 0) {
        let altitude = terrain.relief.as_ref().and_then(|r| altitude_case(r, k));
        return Some(altitude.map_or(PROFOND, |a| hauteur - a));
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
        let mut e = commands.spawn((navire, cale, repos, Soutes::pleines(t), Canon::default()));
        match porteur {
            Some(p) => {
                e.insert(Embarquee(p));
                info!("navire {numero} ({}) à bord du navire {p}", t.id);
            }
            None => {
                // Un scénario mal écrit se voit au démarrage, pas au premier ordre.
                if !carte.0.sur(n.position, crate::navigation::Gabarit::de(t)) {
                    warn!("navire {numero} ({}) : posé hors d'une eau sûre à toute heure de la marée", t.id);
                }
                e.insert(Nage::a_l_arret(n.position, cap_radians(n.cap)));
                info!("navire {numero} ({}) à flot en ({}, {})", t.id, n.position.tile.ix, n.position.tile.iy);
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
fn appareiller(mut lus: MessageReader<Appareiller>, mut navires: Query<(&Navire, &mut OrdreNavire)>) {
    for a in lus.read() {
        for (_, mut ordre) in navires.iter_mut().filter(|(n, _)| n.numero == a.navire) {
            ordre.set_if_neq(OrdreNavire::Rejoindre { but: a.but });
        }
    }
}

/// Applique les ordres reçus aux navires, dans l'ordre de réception ; le reste est aux unités.
/// Plusieurs navires envoyés au même point s'y rangent ([`places_de_la_flotte`]) ; un seul y va
/// tel quel, sa route l'arrêtant au plus près.
fn appliquer_ordres(
    (tick, catalogue, carte): (Res<Tick>, Res<Catalogue>, Res<crate::navigation::Carte>),
    (quais, a_bord): (Res<quais::Quais>, Query<&ABord>),
    mut lus: MessageReader<OrdreJoueur>,
    mut navires: Query<(&Navire, &mut OrdreNavire, Option<&Nage>, Option<&Embarquee>)>,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (n, ..))| (n.numero, k)).collect();
    for o in ordres {
        let concernes: Vec<usize> = o.unites.iter().filter_map(|n| index.get(n).copied()).collect();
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
                    let (n, _, nage, _) = &liste[k];
                    let au_port = quais.navires.contains_key(&n.numero) && nage.is_some_and(|x| !x.echoue);
                    // À quai, tous descendent dans le port ; ses engins restent au radier s'il porte quelqu'un.
                    match au_port && a_bord.iter().any(|b| b.vehicule == n.numero) {
                        true => OrdreNavire::MettreATerre { depuis: tick.0 },
                        false => OrdreNavire::Debarquer,
                    }
                }
                Consigne::MissionDeFeu { centre, rayon, coups } => {
                    let m = Mission { centre, rayon: f32::from(rayon), coups, depuis: tick.0 };
                    let (n, _, nage, _) = &liste[k];
                    let Some(ordre) = nage.and_then(|x| canon::mission(&catalogue, n.genre, x.pos, m)) else {
                        continue;
                    };
                    ordre
                }
                // Une navette : les embarcations seules, vers un autre navire qu'elles-mêmes.
                Consigne::Transborder { navire, plage } => {
                    let n = liste[k].0;
                    let embarcation = catalogue.navire(n.genre).is_some_and(|t| t.embarcation);
                    // Le navire à vider lui-même : il met ses engins à l'eau, chacun a sa navette.
                    if !embarcation && n.numero == navire {
                        let vers = Navette { navire, plage, etape: EtapeNavette::VersNavire, depuis: tick.0 };
                        let mut au_radier = false;
                        for (_, ordre, _, _) in liste.iter_mut().filter(|x| x.3.is_some_and(|e| e.0 == navire)) {
                            **ordre = OrdreNavire::Navette(vers);
                            au_radier = true;
                        }
                        if au_radier {
                            *liste[k].1 = OrdreNavire::Debarquer;
                        }
                        continue;
                    }
                    if !embarcation || n.numero == navire || !index.contains_key(&navire) {
                        continue;
                    }
                    match *liste[k].1 {
                        // Le même navire, une autre grève : elle continue ce qu'elle faisait.
                        OrdreNavire::Navette(x) if x.navire == navire => OrdreNavire::Navette(Navette { plage, ..x }),
                        _ => OrdreNavire::Navette(Navette {
                            navire,
                            plage,
                            etape: EtapeNavette::VersNavire,
                            depuis: tick.0,
                        }),
                    }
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
            EtapeNavette::VersNavire | EtapeNavette::Chargement => {
                let q = prochain_point(nage, t, &mut trajet.0)?;
                Some(if trajet.pas.len() == 1 { p.bord } else { q })
            }
            EtapeNavette::VersPlage => {
                let q = prochain_point(nage, t, &mut trajet.0)?;
                Some(if trajet.pas.len() == 1 { p.greve } else { q })
            }
            // Droit devant, jusqu'au fond : la grève avance et recule avec la marée.
            EtapeNavette::Dechargement => Some(nage.pos.offset([nage.cap.cos() * 1000.0, nage.cap.sin() * 1000.0])),
        }),
    }
}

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
    mut navires: Query<(&Navire, &mut Nage, &mut OrdreNavire, &mut RouteMer, &mut Soutes)>,
    mut activer: MessageWriter<ActiverTile>,
    mut bruit: MessageWriter<BruitRotor>,
) {
    let postes = postes(&catalogue, navires.iter().map(|(n, x, o, ..)| (n, x, o)));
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
    for (n, nage, ordre, trajet, soutes) in &mut liste {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let tirant = (t.tirant_eau * 100.0).round() as i32;
        let mut eau = |p: Pos| -> Option<i32> {
            let p = p.normalized();
            // Au large, rien à lire : les tiles de pleine mer n'ont pas besoin d'être actives.
            if carte.0.nature(p.tile) == crate::navigation::carte::Nature::Large {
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
            profondeur(&terrain.terrain, p.local, h)
        };
        let cible = point_voulu(ordre, nage, t, trajet, postes.get(&n.numero));
        let vitesse_max = match **ordre {
            OrdreNavire::Navette(Navette { etape: EtapeNavette::Dechargement, .. }) => t.vitesse.min(VITESSE_ECHOUAGE),
            _ => t.vitesse,
        };
        if !matches!(**ordre, OrdreNavire::Patrouiller { .. }) && nage.circuit.is_some() {
            nage.circuit = None;
        }
        // À sec, il s'arrête et garde son ordre.
        let moteurs = t.propulsion.as_ref();
        let Some(cible) = cible.filter(|_| !soutes.a_sec(moteurs)) else {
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

/// Places de mise à terre devant l'étrave d'une embarcation échouée : les cases praticables à
/// pied et **découvertes** les plus proches, à moins de [`PORTEE_DEBARQUEMENT`], libres de ce
/// qui y est déjà ; les véhicules d'abord, à leur écart. Faute de place, une unité n'en a pas :
/// elle reste à bord.
pub struct Greve<'a, 'w, 's> {
    /// Tiles actives.
    pub actives: &'a TilesActives,
    /// Leur contenu.
    pub tiles: &'a Query<'w, 's, &'static TileActive>,
}

impl Greve<'_, '_, '_> {
    /// Passage de la case où est `p` (`None` : hors des tiles actives), et sa case.
    fn case_de(&self, p: Pos) -> Option<(&Terrain, usize)> {
        let t = &self.tiles.get(*self.actives.0.get(&p.tile)?).ok()?.terrain;
        Some((t, case(p.local)?))
    }

    /// Cases à moins de `portee` de l'étrave qu'on peut fouler, la plus proche d'abord.
    fn decouvertes(&self, etrave: Pos, cap: f32, portee: f32) -> impl Iterator<Item = (Pos, &Terrain, usize)> {
        let devant = etrave.offset([cap.cos() * DEVANT, cap.sin() * DEVANT]).normalized();
        // Centre de la case de `devant` : toutes les places sont des centres de case.
        let centre = |x: f32| ((x + 500.0) / CASE).floor() * CASE - 500.0 + CASE / 2.0;
        let o = Pos { tile: devant.tile, local: [centre(devant.local[0]), centre(devant.local[1])] };
        let rayon = ((portee + DEVANT) / CASE) as i32;
        beta1_common::formation::cases(cap_octet(cap), rayon).into_iter().filter_map(move |(i, j)| {
            let p = o.offset([i as f32 * CASE, j as f32 * CASE]).normalized();
            if p.distance(etrave) > portee {
                return None;
            }
            let (t, k) = self.case_de(p)?;
            a_pied(t.passage(k % GRID, k / GRID)).then_some((p, t, k))
        })
    }

    /// Place de chaque unité `unites` (numéro, véhicule), rangées par numéro en sortie ;
    /// `pris` : ce qui est déjà au sol autour (position, véhicule).
    pub fn places(&self, etrave: Pos, cap: f32, unites: &[(u32, bool)], pris: &[(Pos, bool)]) -> Vec<(u32, Pos)> {
        let ecart = |a: bool, b: bool| if a || b { ECART_VEHICULE } else { ECART_FANTASSIN };
        let cases: Vec<Pos> = self.decouvertes(etrave, cap, PORTEE_DEBARQUEMENT).map(|(p, ..)| p).collect();
        let mut occupees: Vec<(Pos, bool)> =
            pris.iter().copied().filter(|(p, _)| p.distance(etrave) <= PORTEE_DEBARQUEMENT + ECART_VEHICULE).collect();
        let mut places = Vec::with_capacity(unites.len());
        for vehicule in [true, false] {
            let mut libres = cases.iter();
            for &(n, _) in unites.iter().filter(|u| u.1 == vehicule) {
                let libre = |p: &&Pos| occupees.iter().all(|&(q, v)| p.distance(q) >= ecart(vehicule, v) - 0.01);
                let Some(&p) = libres.by_ref().find(libre) else { break };
                occupees.push((p, vehicule));
                places.push((n, p));
            }
        }
        places.sort_unstable_by_key(|x| x.0);
        places
    }

    /// Où poser des stocks débarqués : la terre ferme la plus proche, hors de l'estran (la marée
    /// n'y vient pas), à moins de [`PORTEE_STOCKS`] ; à défaut, la case découverte la plus proche.
    pub fn place_stocks(&self, etrave: Pos, cap: f32) -> Option<Pos> {
        let mut estran_proche = None;
        for (p, t, k) in self.decouvertes(etrave, cap, PORTEE_STOCKS) {
            if t.altitude_estran(k).is_none() {
                return Some(p);
            }
            estran_proche.get_or_insert(p);
        }
        estran_proche
    }
}

/// Étrave d'un navire.
pub fn etrave(nage: &Nage, t: &TypeNavire) -> Pos {
    nage.pos.offset([nage.cap.cos() * t.longueur / 2.0, nage.cap.sin() * t.longueur / 2.0])
}

/// `Debarquer` : un navire à radier met ses embarcations à l'eau derrière sa poupe, en
/// travers de son cap ; une embarcation échouée débarque ses unités devant son étrave, sur
/// les cases découvertes à portée ([`Greve`]). L'ordre fait, il tient.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn debarquer(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&'static TileActive>,
    mut navires: Query<(&Navire, Option<&Nage>, &mut OrdreNavire), Without<Embarquee>>,
    embarquees: Query<(Entity, &Navire, &Embarquee)>,
    a_bord: Query<(&Unite, &ABord)>,
    au_sol: Query<(&Unite, &Mobile)>,
    (mut sortie, mut a_terre): (MessageWriter<Debarque>, MessageWriter<MiseATerre>),
    mut commands: Commands,
) {
    let mut liste: Vec<_> = navires.iter_mut().filter(|(_, _, o)| **o == OrdreNavire::Debarquer).collect();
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
            info!("navire {} mis à l'eau par le navire {}", x.numero, n.numero);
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
        info!("navire {} : {} unités débarquées sur {}", n.numero, places.len(), unites.len());
    }
}

/// Type des lectures d'un navire pour l'état envoyé au client.
pub type VueNavire = (&'static Navire, &'static Nage, &'static OrdreNavire, &'static Cale);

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
    (n, nage, o, cale): (&Navire, &Nage, &OrdreNavire, &Cale),
    a_bord: (usize, usize, u32),
) -> NavireVue {
    NavireVue {
        colons: a_bord.2,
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
        unites: a_bord.0.min(usize::from(u16::MAX)) as u16,
        embarcations: a_bord.1.min(255) as u8,
        tonnes: cale.tonnes(catalogue),
        rang: n.rang,
        navette: match *o {
            OrdreNavire::Navette(x) => Some(NavetteVue { navire: x.navire, etape: x.etape }),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(profondeur(&large, [0.0, 0.0], 0), Some(PROFOND));
        // Une tile des données : la case 0 (coin sud-ouest) est de la mer sans relief, la
        // case 1 de l'estran à -1 m, la case 2 de la terre.
        let mut terre = Terrain::mer(t);
        terre.dans_les_donnees = true;
        terre.occupation = vec![0; 250_000];
        terre.occupation[0] = OCC_SEA;
        terre.estran = Arc::new(vec![CaseEstran { case: 1, altitude: -100, decouverte: 0 }]);
        let local = |k: usize| [-499.0 + 2.0 * k as f32, -499.0];
        assert_eq!(profondeur(&terre, local(0), 0), Some(PROFOND));
        // Sans relief, l'altitude de l'estran est inconnue : à terre.
        assert_eq!(profondeur(&terre, local(1), 200), None);
        assert_eq!(profondeur(&terre, local(2), 200), None);
    }
}
