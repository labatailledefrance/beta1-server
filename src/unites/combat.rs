//! Tir des unités (A-04, D-02, P-25, P-26).
//!
//! L'unité choisit seule sa cible, sans micro-management : parmi les six
//! zombies les plus proches à portée (un zombie qui erre seulement de près,
//! pour ne pas réveiller la horde), le premier que ni le relief ni le bâti ne
//! cachent ; s'ils le sont tous, parmi quelques autres pris plus loin. Elle
//! tire en rafales, avec pauses, chargeur et rechargement de son arme ; au
//! premier contact après un silence, un temps de réaction. Chaque coup abat
//! le zombie (la tête touchée) avec une probabilité qui baisse avec la distance, moindre en
//! mouvement, et que multiplie la précision du tireur (A-04) : pas de balistique balle par
//! balle, pas d'arme de secours. Le hasard est un hachage de (graine, unité, arme, tick, coup) : le
//! résultat ne dépend ni des threads ni de l'ordre d'itération.
//!
//! Un coup qui abat écrit [`Abattu`] ; le plugin des zombies retire le zombie
//! (il est seul à écrire leurs listes).
//!
//! **Coups en vol** : un coup de tir direct vole à la vitesse de sa munition (`vitesse` au
//! catalogue) et produit son effet à son arrivée, à un tick fixé au départ ([`CoupsEnVol`],
//! [`arriver`]), comme une tâche de fond rendue à tick fixé (A-12). Le hasard (touché ou non,
//! point d'impact d'un obus, zombies tués par l'éclatement) se tire au départ du coup, avec
//! les mêmes tirages ; l'obus tue les zombies qui sont dans son rayon à l'arrivée. Une balle qui
//! touche condamne sa cible : plus personne ne la vise pendant son vol. Les clients voient
//! partir le coup ([`TirEffectue`]) et dessinent le projectile à sa vitesse.
//!
//! **Armes de bord** : une unité a jusqu'à quatre armes, chacune avec son état
//! ([`EtatArme`]) et ses munitions, qui tirent chacune pour leur compte. Une arme
//! en tourelle (canon, coaxiale) ne tire que dans l'axe de la tourelle, à
//! [`TOLERANCE_TOURELLE`] près ; la tourelle tourne vers la cible de la première
//! arme en tourelle qui en cherche une, à la vitesse du véhicule, comme une boucle
//! d'asservissement. Un tourelleau ou une arme individuelle tire tout autour.
//!
//! **Obus explosifs** (`rayon_effet` > 0) : l'obus éclate au point d'impact (sur la
//! cible s'il touche, à côté sinon) et tue chaque zombie du rayon avec une
//! probabilité qui baisse de 1 au centre à 0 au bord. Sécurité de tir : pas de
//! cible à moins de deux rayons d'un fantassin ami, ni d'un rayon et demi du tireur.
//!
//! **Tir sur un groupe** (`groupe_min` > 1 : lance-roquettes, missile antichar) : l'arme ne
//! tire que sur une cible qui a au moins ce nombre de zombies dans le rayon d'effet de sa
//! munition ; un zombie seul ne vaut pas une roquette.
//!
//! **Munitions incendiaires** (lance-flammes, grenade incendiaire) : au lieu d'abattre, le coup
//! enflamme le zombie touché, ou ceux du rayon d'effet ([`Enflamme`] : le plugin des zombies le
//! met en feu ; il avance encore, propage l'incendie, puis meurt), et allume la végétation au
//! point d'impact ([`crate::incendies::Allumage`]) et les bâtiments que ses flammes atteignent
//! ([`Flammes`]). Elle ne vise pas un zombie déjà en feu.
//!
//! **Tir indirect** (artillerie, mission de feu, D-02) : une arme à tir indirect ne
//! cherche pas de cible ; sur ordre ([`super::Ordre::MissionDeFeu`]), l'unité se met en
//! batterie là où elle est, puis tire à sa cadence ses coups dans le disque désigné, au
//! hasard. Chaque obus part comme une bombe ([`crate::frappes::Largage`], balistique) : son
//! tick et son point d'impact sont fixés au départ du coup. Le départ fait son bruit, à la
//! pièce ; l'impact le sien, comme une explosion.
//!
//! **Armes de bord d'un aéronef** (mitrailleuses de sabord du NH90) : elles tirent comme
//! celles d'une unité, en vol comme posé, sans ordre. Chacune a son secteur, fixe par rapport
//! au nez : un hélicoptère en patrouille tire du bord qu'il présente. En vol, la distance
//! compte la hauteur, il tire par-dessus les toits plus bas que son regard, et l'arme tire aussi de loin sur les zombies qui
//! errent : le rotor les a déjà réveillés.
//!
//! **Armes de bord d'un navire** ([`crate::navires::bord`]) : de même, par secteur et sans ordre, par-dessus ce qui monte
//! moins haut que leurs affûts ; en marche, ses moteurs aussi ont réveillé la côte.
//!
//! **Arme servie à deux** ([`super::binomes`]) : sans second à côté de lui, son tireur recharge plus lentement ou tire
//! moins juste ; le pourvoyeur ne tire pas avec les bandes qu'il porte pour un autre. À l'intérieur d'un bâtiment, tous
//! s'entraident.
//!
//! **En haut d'une tour de guet** ([`super::postes`]), une unité tire comme au sol, mais par-dessus tout
//! ce qui monte moins haut que son regard.
//!
//! **Consigne de tir** ([`super::consignes_tir`]) : elle borne les portées, sur ceux qui chargent et sur ceux qui errent ;
//! au contact, on tire toujours. Ni une mission de feu ni le combat à l'intérieur d'un bâtiment n'en dépendent.
//!
//! **La nuit** (A-11), qui n'a pas d'optique, ou plus de piles, tire de moins loin, sauf sur ce qu'éclaire un projecteur
//! ([`crate::lumieres`]).
//!
//! **Réapprovisionnement** (D-05) : une fois par seconde, une unité armée à l'arrêt
//! demande aux dépôts les munitions qui manquent à chaque arme pour refaire sa
//! dotation, au plus [`REAPPRO`] de la dotation par seconde ; un dépôt à portée, ou
//! un véhicule logistique à l'arrêt près d'elle, la sert ([`crate::logistique`]).

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use bevy::ecs::batching::BatchingStrategy;
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::utils::Parallel;

use beta1_common::catalogue::{ArmeDeBord, Dotation, IdRessource, VueDeNuit};
use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::{ConsigneTir, Obus, PhaseVol};
use beta1_common::rng::{hash3, uniform};
use beta1_common::vue::Conditions;

use super::{ABord, Intention, Mobile, Unite};
use crate::aeronefs::{Aeronef, Vol};
use crate::app::{DT, ScenarioEnCours, Tick, a_son_tour};
use crate::catalogue::{Catalogue, IdArme, MAX_MUNITIONS_ARME, MunitionArme, TypeArme};
use crate::horaire;
use crate::incendies::fumee::Voiles;
use crate::incendies::{self, Allumage, Flammes};
use crate::logistique::{Demande, Demandeur};
use crate::lumieres::{Lumieres, eclairees};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navires::{Nage, Navire};
use crate::paquets::{en_parallele, parcourir};
use crate::routes::grille::Grille;
use crate::tiles::{TileActive, TilesActives};
use crate::zombies::{Etat, Zombie, Zombies};

/// Zombies candidats au plus, les plus proches, pour la ligne de vue.
const CANDIDATS: usize = 6;
/// Autres candidats, pris dans toute la portée quand rien ne se voit des plus proches : derrière une crête, ils sont
/// souvent tous cachés, et d'autres se voient plus loin.
const AILLEURS: usize = 12;
/// Armes prêtes en deçà desquelles un seul thread cherche leurs cibles.
const SEUIL_RECHERCHES: usize = 32;
/// Coups au plus par tick et par arme.
const COUPS_PAR_TICK: u32 = 4; // analyse: autorise duree-en-ticks : un nombre de coups, pas une durée
/// Silence après lequel le contact suivant demande un temps de réaction (ticks).
const SILENCE: u64 = crate::app::secondes(4);
/// Pas d'échantillonnage de la ligne de vue (m).
const PAS_VUE: f32 = 1.5;
/// Écart d'angle (rad) en deçà duquel une arme en tourelle est pointée : 3°.
pub const TOLERANCE_TOURELLE: f32 = 0.052;
/// Sécurité de tir d'un obus : distance aux fantassins amis, en rayons d'effet.
const SECURITE_AMIS: f32 = 2.0;
/// Sécurité de tir d'un obus : distance au tireur, en rayons d'effet.
const SECURITE_TIREUR: f32 = 1.5;
/// Part de la dotation refaite au plus par seconde au réapprovisionnement : 10 s pour une dotation.
pub const REAPPRO: f32 = 0.1;
/// Période du réapprovisionnement (ticks) : 1 s.
const PERIODE_REAPPRO: u64 = crate::app::secondes(1);
/// Sous cette vitesse lissée, une unité est à l'arrêt (m/s).
pub(super) const ARRET: f32 = 0.2;
/// Coups au plus par seconde et par occupant, au combat à l'intérieur d'un bâtiment.
const COUPS_DEDANS: u32 = 5;
/// Distance de tir à l'intérieur d'un bâtiment (m) : à bout portant.
const DISTANCE_DEDANS: f32 = 3.0;

/// État du tir d'une unité armée : une entrée par arme de son type, dans l'ordre du
/// catalogue, et le cap de sa tourelle (rad, repère de la carte) si elle en a une.
///
/// Marqué changé (détection de changement de Bevy) quand un coup part, qu'une munition, le
/// dernier contact ou la tourelle changent, pas quand seule la recherche de cible avance
/// ([`Feu::recherche_seule`]) : la vue réseau par différences ne revoit que les premiers.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Feu {
    /// Armes.
    pub armes: Vec<EtatArme>,
    /// Cap de la tourelle (rad).
    pub tourelle: f32,
}

/// Munitions en 1/255 de la dotation, telles que le client les voit : zéro veut dire vide.
pub fn part(munitions: u64, dotation: u32) -> u8 {
    (munitions as f32 / dotation.max(1) as f32 * 255.0).ceil().clamp(0.0, 255.0) as u8
}

impl Feu {
    /// Armes approvisionnées de leurs dotations ; tourelle dans l'axe `cap`.
    pub fn new(dotations: impl IntoIterator<Item = [u32; MAX_MUNITIONS_ARME]>, cap: f32) -> Feu {
        Feu { armes: dotations.into_iter().map(EtatArme::new).collect(), tourelle: cap }
    }
    /// Coups tirés depuis le déploiement, toutes armes.
    pub fn total(&self) -> u64 {
        self.armes.iter().map(|a| a.total).sum()
    }
    /// Munitions portées, toutes armes.
    pub fn munitions(&self) -> u64 {
        self.armes.iter().map(|a| u64::from(a.restant())).sum()
    }
    /// Munitions de ces armes de bord, en 1/255 de leurs dotations, telles que le client les voit ; `None` sans arme.
    pub fn jauge(&self, armes: &[ArmeDeBord]) -> Option<u8> {
        let dotation: u32 = armes.iter().map(|x| x.dotation.total()).sum();
        (dotation > 0).then(|| part(self.munitions(), dotation))
    }
    /// Tick du dernier coup ou contact, toutes armes.
    pub fn dernier(&self) -> u64 {
        self.armes.iter().map(|a| a.dernier).max().unwrap_or(0)
    }
    /// `autre` ne diffère que par la recherche de cible en cours de chaque arme (minuterie,
    /// rafale, cible), qui avance à chaque tick d'une unité qui cherche sans rien trouver.
    pub fn recherche_seule(&self, autre: &Feu) -> bool {
        let tir = |a: &EtatArme| (a.munitions, a.tires, a.dernier, a.total);
        self.tourelle == autre.tourelle
            && self.armes.len() == autre.armes.len()
            && self.armes.iter().zip(&autre.armes).all(|(a, b)| tir(a) == tir(b))
    }
}

/// État du tir d'une arme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EtatArme {
    /// Secondes avant le prochain coup possible (≤ 0 : prêt).
    pub attente: f32,
    /// Coups restants de la rafale en cours.
    pub rafale: u16,
    /// Coups tirés depuis le dernier rechargement.
    pub tires: u16,
    /// Munitions portées, par munition de l'arme (dans son ordre).
    pub munitions: [u32; MAX_MUNITIONS_ARME],
    /// Cible de la rafale en cours : (tile, identifiant du zombie).
    pub cible: Option<(TileId, u32)>,
    /// Tick du dernier coup, ou du dernier contact.
    pub dernier: u64,
    /// Coups tirés depuis le déploiement.
    pub total: u64,
}

impl EtatArme {
    /// Arme approvisionnée de `munitions` coups, par munition.
    pub fn new(munitions: [u32; MAX_MUNITIONS_ARME]) -> EtatArme {
        EtatArme { attente: 0.0, rafale: 0, tires: 0, munitions, cible: None, dernier: 0, total: 0 }
    }
    /// Coups portés, toutes munitions.
    pub fn restant(&self) -> u32 {
        self.munitions.iter().sum()
    }
    /// Son attente au tick suivant : le temps hors combat ne s'accumule pas.
    fn suite(&self) -> f32 {
        (self.attente - DT).max(-DT)
    }
    /// Munition qu'elle tire : la première de l'ordre de préférence qu'elle a.
    pub fn chargee(&self) -> Option<usize> {
        self.munitions.iter().position(|&m| m > 0)
    }
}

/// Un coup a abattu un zombie (phase Combat).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abattu {
    /// Tile du zombie.
    pub tile: TileId,
    /// Identifiant du zombie.
    pub zombie: u32,
    /// Numéro du tireur (son expérience, A-18).
    pub tireur: u32,
}

/// Un coup incendiaire a enflammé un zombie (phase Combat) : le plugin des zombies le met en feu.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enflamme {
    /// Tile du zombie.
    pub tile: TileId,
    /// Identifiant du zombie.
    pub zombie: u32,
    /// Numéro du tireur.
    pub tireur: u32,
}

/// Un coup tiré (phase Combat) : pour les clients, et le bruit qui attire les zombies.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct TirEffectue {
    /// Tireur.
    pub de: Pos,
    /// Portée du bruit (m).
    pub bruit: f32,
    /// Point visé (point d'impact d'un obus).
    pub vers: Pos,
    /// Le coup touche sa cible : une balle l'abattra à son arrivée, un obus éclatera dessus.
    pub abat: bool,
    /// Arme.
    pub arme: IdArme,
    /// Munition tirée (indice dans les munitions de l'arme).
    pub munition: u8,
    /// Hauteur du tireur au-dessus du sol (m) : un aéronef en vol, une tour de guet ; 0 au sol.
    pub hauteur: f32,
}

/// Tirs des unités : le plugin des zombies retire les abattus après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tirs;

/// Un coup de tir direct en vol, de son départ à son arrivée.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoupEnVol {
    /// Tick de son arrivée.
    pub arrivee: u64,
    /// Tick de son départ (ses tirages).
    pub depart: u64,
    /// Numéro du tireur (son expérience, A-18).
    pub tireur: u32,
    /// Tirages propres à l'arme du tireur : (unité, arme) mêlés.
    pub tirages: u32,
    /// Coups de l'arme au départ, celui-ci compris (ses tirages).
    pub rang: u64,
    /// Zombie visé : (tile, identifiant).
    pub cible: (TileId, u32),
    /// Point d'impact : la cible, ou à côté si l'obus la manque.
    pub impact: Pos,
    /// Il touche sa cible.
    pub touche: bool,
    /// Rayon d'effet (m) : 0 pour une balle.
    pub rayon: f32,
    /// Munition incendiaire.
    pub incendiaire: bool,
}

/// Coups de tir direct en vol, dans l'ordre de leur départ.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct CoupsEnVol(pub Vec<CoupEnVol>);

impl CoupsEnVol {
    /// Zombies qu'une balle en vol, incendiaire ou non, va toucher.
    fn condamnes(&self, incendiaire: bool) -> impl Iterator<Item = (TileId, u32)> {
        let balles = self.0.iter().filter(move |c| c.touche && c.rayon <= 0.0 && c.incendiaire == incendiaire);
        balles.map(|c| c.cible)
    }
}

/// Zombies condamnés : ceux qu'une balle en vol va toucher, puis ceux des coups de ce tick. On ne les vise plus.
struct Condamnes {
    abattus: std::collections::HashSet<(TileId, u32)>,
    /// Enflammés : une munition incendiaire ne les vise plus.
    enflammes: Vec<(TileId, u32)>,
}

impl Condamnes {
    fn en_vol(coups: &CoupsEnVol) -> Condamnes {
        Condamnes { abattus: coups.condamnes(false).collect(), enflammes: coups.condamnes(true).collect() }
    }

    /// Une balle, incendiaire ou non, va toucher ce zombie.
    fn condamner(&mut self, zombie: (TileId, u32), incendiaire: bool) {
        if incendiaire {
            self.enflammes.push(zombie);
        } else {
            self.abattus.insert(zombie);
        }
    }

    /// Ce zombie n'est plus à viser avec une munition incendiaire ou non.
    fn contient(&self, zombie: (TileId, u32), incendiaire: bool) -> bool {
        self.abattus.contains(&zombie) || (incendiaire && self.enflammes.contains(&zombie))
    }
}

/// Un obus de tir direct a éclaté (phase Combat) : ses éclats blessent les fantassins proches.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Impact {
    /// Point d'impact.
    pub pos: Pos,
    /// Rayon d'effet (m).
    pub rayon: f32,
}

/// Ticks de vol d'un coup de `distance` m à `vitesse` m/s ; 0 sans vitesse.
pub fn ticks_de_vol(distance: f32, vitesse: f32) -> u64 {
    if vitesse > 0.0 { (distance / vitesse / DT).round().max(0.0) as u64 } else { 0 }
}

/// Aléa uniforme dans [a, b[ pour l'unité `numero`, au tick `t`, tirage `sel`.
fn entre(graine: u64, numero: u32, t: u64, sel: u64, [a, b]: [f32; 2]) -> f32 {
    a + (b - a) * uniform(hash3(graine ^ sel.rotate_left(40), u64::from(numero), t))
}

/// Écart d'angle de `a` à `b`, dans ]-π, π].
fn ecart_angle(a: f32, b: f32) -> f32 {
    let d = (b - a).rem_euclid(std::f32::consts::TAU);
    if d > std::f32::consts::PI { d - std::f32::consts::TAU } else { d }
}

/// Cap de `de` vers `vers` (rad).
fn cap_vers(de: Pos, vers: Pos) -> f32 {
    let v = de.vector_to(vers);
    v[1].atan2(v[0])
}

/// Un zombie trouvé par [`IndexZombies::autour`].
#[derive(Debug, Clone, Copy)]
struct Proche {
    /// Distance (m).
    d: f32,
    tile: TileId,
    id: u32,
    pos: Pos,
    /// Il erre.
    errance: bool,
    /// Il est en feu.
    en_feu: bool,
}

/// Côté d'une case de l'index des zombies (m).
const CASE_INDEX: f32 = 50.0;
/// Cases de l'index par côté de tile.
const CASES_INDEX: usize = (1000.0 / CASE_INDEX) as usize;

/// Ce qu'une recherche lit d'un zombie.
#[derive(Debug, Clone, Copy, Default)]
struct Indexe {
    local: [f32; 2],
    id: u32,
    errance: bool,
    en_feu: bool,
}

/// Zombies d'une tile. Ceux qui errent sont à part : presque tous, et on ne les vise que de près.
struct Cases {
    errants: Rangees,
    autres: Rangees,
}

impl Cases {
    fn new(liste: &[Zombie]) -> Cases {
        let ranger = |errance: bool| {
            Rangees::new(liste.iter().filter(|z| (z.etat == Etat::Errance) == errance).collect::<Vec<_>>().as_slice())
        };
        Cases { errants: ranger(true), autres: ranger(false) }
    }
}

/// Des zombies d'une tile, rangés par case de l'index (j × 20 + i) : ceux de la case `c` vont de `debuts[c]` à
/// `debuts[c + 1]`. Vide : sans case.
#[derive(Default)]
struct Rangees {
    debuts: Vec<u32>,
    zombies: Vec<Indexe>,
}

impl Rangees {
    /// Tri par comptage : on compte les zombies de chaque case, puis chacun va à sa place, dans l'ordre de la tile.
    fn new(liste: &[&Zombie]) -> Rangees {
        if liste.is_empty() {
            return Rangees::default();
        }
        let c = |v: f32| (((v + 500.0) / CASE_INDEX) as usize).min(CASES_INDEX - 1);
        let cases: Vec<usize> = liste.iter().map(|z| c(z.local[1]) * CASES_INDEX + c(z.local[0])).collect();
        let mut debuts = vec![0; CASES_INDEX * CASES_INDEX + 1];
        for &c in &cases {
            debuts[c + 1] += 1;
        }
        let mut total = 0;
        for d in &mut debuts {
            total += *d;
            *d = total;
        }
        let mut places = debuts.clone();
        let mut zombies = vec![Indexe::default(); liste.len()];
        for (z, &c) in liste.iter().zip(&cases) {
            let errance = z.etat == Etat::Errance;
            zombies[places[c] as usize] = Indexe { local: z.local, id: z.id, errance, en_feu: z.brule > 0 };
            places[c] += 1;
        }
        Rangees { debuts, zombies }
    }

    /// Ceux des cases que touche le carré de côté 2 `rayon` autour de `c` (repère de la tile, m).
    fn dans(&self, c: [f32; 2], rayon: f32) -> impl Iterator<Item = &Indexe> {
        let borne = |v: f32| (((v + 500.0) / CASE_INDEX).floor() as i32).clamp(0, CASES_INDEX as i32 - 1) as usize;
        let dehors = rayon <= 0.0 || self.zombies.is_empty() || !touche(c, rayon);
        let rangees = if dehors { 0..0 } else { borne(c[1] - rayon)..borne(c[1] + rayon) + 1 };
        let (i0, i1) = (borne(c[0] - rayon), borne(c[0] + rayon));
        // Les cases d'une rangée se suivent.
        rangees.flat_map(move |j| {
            let debut = |i: usize| self.debuts[j * CASES_INDEX + i] as usize;
            &self.zombies[debut(i0)..debut(i1 + 1)]
        })
    }
}

/// Le carré de côté 2 `rayon` autour de `c` touche la tile dans le repère de laquelle il est (m).
fn touche(c: [f32; 2], rayon: f32) -> bool {
    c[0].abs() <= 500.0 + rayon && c[1].abs() <= 500.0 + rayon
}

/// Zombies des tiles actives rangés par cases de 50 m, construit tile par tile
/// à la première recherche qui la touche, pour ce tick : une recherche ne lit
/// que les cases à portée, au lieu de tous les zombies des tiles voisines
/// (comme un index de base de données plutôt qu'un parcours de table). Plusieurs threads y cherchent à la fois : le
/// premier qui a besoin d'une tile la range, les autres l'attendent.
#[derive(Default)]
struct IndexZombies {
    tiles: Mutex<HashMap<TileId, ARanger>>,
    /// Tiles où il y a des zombies, à tant de tiles au plus de celle d'où l'on cherche. Toute une garnison cherche depuis
    /// les mêmes, souvent pour rien.
    peuplees: Mutex<HashMap<(TileId, i32), Peuplees>>,
}

/// Les zombies d'une tile, rangés à la première recherche qui la touche.
type ARanger = Arc<OnceLock<Cases>>;

/// Des tiles où il y a des zombies, partagées entre les recherches.
type Peuplees = Arc<Vec<(TileId, Entity, ARanger)>>;

impl IndexZombies {
    /// Zombies à moins de `rayon` de `p`, et de `errants` s'ils errent.
    fn autour(
        &self,
        p: Pos,
        (rayon, errants): (f32, f32),
        actives: &TilesActives,
        zombies: &Query<&Zombies>,
    ) -> Vec<Proche> {
        let n = (rayon / 1000.0).ceil() as i32 + 1;
        let mut peuplees = self.peuplees.lock().unwrap_or_else(PoisonError::into_inner);
        let voisines = peuplees.entry((p.tile, n)).or_insert_with(|| {
            let carre = (-n..=n).flat_map(|dx| (-n..=n).map(move |dy| (dx, dy)));
            let tiles = carre.map(|(dx, dy)| TileId { ix: p.tile.ix + dx, iy: p.tile.iy + dy });
            let peuplee = |e: Entity| zombies.get(e).is_ok_and(|z| !z.liste.is_empty());
            let peuplees = tiles.filter_map(|t| Some((t, *actives.0.get(&t)?))).filter(|x| peuplee(x.1));
            let mut a_ranger = self.tiles.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::new(peuplees.map(|(t, e)| (t, e, a_ranger.entry(t).or_default().clone())).collect())
        });
        let voisines = voisines.clone();
        drop(peuplees);
        let mut v = Vec::new();
        for &(tile, e, ref cases) in voisines.iter() {
            // Le point, dans le repère de la tile.
            let c = Pos { tile, local: [0.0; 2] }.vector_to(p);
            if !touche(c, rayon.max(errants)) {
                continue;
            }
            let Ok(z) = zombies.get(e) else { continue };
            let cases = cases.get_or_init(|| {
                let _m = crate::mesure!("index:cases");
                Cases::new(&z.liste)
            });
            for (rangees, r) in [(&cases.autres, rayon), (&cases.errants, errants)] {
                v.extend(rangees.dans(c, r).filter_map(|z| {
                    let pos = Pos { tile, local: z.local };
                    let d = p.distance(pos);
                    (d < r).then_some(Proche { d, tile, id: z.id, pos, errance: z.errance, en_feu: z.en_feu })
                }));
            }
        }
        v
    }
}

/// Côté d'une case de l'index des fantassins amis (m) ; il divise la tile.
const CASE_AMIS: f32 = 50.0;

/// Fantassins amis rangés par cases de [`CASE_AMIS`], pour ce tick : la sécurité de tir d'un
/// obus ne regarde que ceux des cases autour du point visé, au lieu de tous les fantassins
/// pour chaque zombie candidat : c'était l'essentiel du coût des tirs, face à une foule.
struct Amis(HashMap<(i64, i64), Vec<Pos>>);

impl Amis {
    fn new(amis: impl IntoIterator<Item = Pos>) -> Amis {
        let mut cases: HashMap<(i64, i64), Vec<Pos>> = HashMap::default();
        for a in amis {
            cases.entry(Amis::case(a)).or_default().push(a);
        }
        Amis(cases)
    }

    /// Case d'une position, dans la grille de toute la zone (les tiles la pavent : une
    /// position au bord d'une tile tombe dans la même case qu'au bord de sa voisine).
    fn case(p: Pos) -> (i64, i64) {
        let x = Amis::coordonnees(p);
        ((x[0] / f64::from(CASE_AMIS)).floor() as i64, (x[1] / f64::from(CASE_AMIS)).floor() as i64)
    }

    /// Coordonnées dans la zone (m), depuis le coin de la tile (0, 0).
    fn coordonnees(p: Pos) -> [f64; 2] {
        let c = |i: i32, l: f32| f64::from(i) * f64::from(TILE_SIZE) + f64::from(l) + f64::from(TILE_SIZE / 2.0);
        [c(p.tile.ix, p.local[0]), c(p.tile.iy, p.local[1])]
    }

    /// Aucun fantassin ami à moins de `d` m de `q` : seules les cases que touche le carré
    /// de côté 2 `d` autour de `q`.
    fn loin_de(&self, q: Pos, d: f32) -> bool {
        let x = Amis::coordonnees(q);
        let plage = |v: f64| {
            let (a, b) = (v - f64::from(d), v + f64::from(d));
            (a / f64::from(CASE_AMIS)).floor() as i64..=(b / f64::from(CASE_AMIS)).floor() as i64
        };
        plage(x[0])
            .all(|i| plage(x[1]).all(|j| self.0.get(&(i, j)).is_none_or(|v| v.iter().all(|a| a.distance(q) >= d))))
    }
}

/// Aucun fantassin ami ([`Amis::loin_de`]) n'est à moins de tant de mètres d'un point (pas les véhicules, que les éclats
/// ne percent pas).
type LoinDesAmis<'a> = dyn Fn(Pos, f32) -> bool + Sync + 'a;

/// Un obus peut-il viser `q` sans danger pour les fantassins amis ni le tireur en `p` ?
fn sans_danger(r: f32, p: Pos, q: Pos, loin_des_amis: &LoinDesAmis<'_>) -> bool {
    r <= 0.0 || (p.distance(q) >= SECURITE_TIREUR * r && loin_des_amis(q, SECURITE_AMIS * r))
}

/// Un zombie à viser : sa tile, son identifiant, où il est, à quelle distance.
type Cible = (TileId, u32, Pos, f32);

/// Ce que partagent toutes les recherches de cible d'un tick.
struct Champ<'a, 'w, 's, 'z> {
    actives: &'a TilesActives,
    zombies: &'a Query<'w, 's, &'z Zombies>,
    index: IndexZombies,
    grille: Grille,
    loin_des_amis: &'a LoinDesAmis<'a>,
    voiles: &'a Voiles,
    lumieres: &'a Lumieres,
    consignes: &'a super::ConsignesTir,
    /// Selon la tile d'où l'on tire ([`conditions_de_tir`]).
    conditions: HashMap<TileId, Conditions>,
}

impl<'w, 's, 'z> Champ<'_, 'w, 's, 'z> {
    /// Ce que voit le `tireur`, son arme dans ce `secteur` et chargée de cette `munition`.
    fn monde<'b>(
        &'b self,
        tireur: &Tireur,
        (secteur, munition): (Option<(f32, f32)>, &MunitionArme),
        condamnes: &'b Condamnes,
    ) -> Monde<'b, 'w, 's, 'z> {
        let conditions = self.conditions.get(&tireur.pos.tile).copied().unwrap_or(Conditions::PLEIN_JOUR);
        Monde {
            actives: self.actives,
            zombies: self.zombies,
            grille: &self.grille,
            condamnes,
            loin_des_amis: self.loin_des_amis,
            rayon: munition.rayon_effet,
            incendiaire: munition.incendiaire,
            hauteur: tireur.hauteur,
            discret: tireur.discret,
            consigne: self.consignes.de(tireur.numero),
            secteur,
            vue: (self.voiles.conditions(conditions, tireur.pos), tireur.vue_de_nuit, self.lumieres),
        }
    }

    /// La cible de chacune des armes prêtes du `tireur`, avant tout tir de ce tick.
    fn reperer(&self, catalogue: &Catalogue, tireur: &Tireur, condamnes: &Condamnes) -> Vec<Option<Reperage>> {
        let reperer = |&(k, dot, secteur): &ArmeTenue| {
            let (arme, e) = (directe(catalogue, dot)?, tireur.feu.armes.get(k)?);
            let munition = arme.munitions.get(e.chargee().filter(|_| e.suite() <= 0.0)?)?;
            let monde = self.monde(tireur, (secteur, munition), condamnes);
            Some(viser(tireur.pos, e, arme, &monde, &self.index))
        };
        tireur.armes.iter().map(reperer).collect()
    }
}

/// Ce qu'une arme a trouvé à viser.
type Reperage = Option<Cible>;

/// Ce que lit la recherche de cible d'une arme.
struct Monde<'a, 'w, 's, 'z> {
    actives: &'a TilesActives,
    zombies: &'a Query<'w, 's, &'z Zombies>,
    grille: &'a Grille,
    condamnes: &'a Condamnes,
    loin_des_amis: &'a LoinDesAmis<'a>,
    /// Rayon d'effet de la munition chargée (m).
    rayon: f32,
    /// La munition chargée est incendiaire : elle ne vise ni un zombie en feu ni un enflammé de ce tick.
    incendiaire: bool,
    /// Hauteur du tireur au-dessus du sol (m).
    hauteur: f32,
    /// Il ne tire que de près sur un zombie qui erre : son bruit attirerait les autres.
    discret: bool,
    /// Ce qu'on lui permet de viser.
    consigne: ConsigneTir,
    /// Secteur de l'arme : milieu (rad, repère de la carte) et demi-ouverture ; `None` : partout.
    secteur: Option<(f32, f32)>,
    /// Conditions de vue là où il est, fumée comprise, sa vue de nuit s'il n'a pas d'optique, et ce qui est éclairé (A-11).
    vue: (Conditions, Option<VueDeNuit>, &'a Lumieres),
}

impl Monde<'_, '_, '_, '_> {
    /// Distance du tireur à un point du sol à `d` m de lui à l'horizontale.
    fn distance(&self, d: f32) -> f32 {
        if self.hauteur > 0.0 { d.hypot(self.hauteur) } else { d }
    }
    /// Portée d'une arme qui porte à `portee` m : pas plus loin que ne voit le tireur (A-11), dans le noir, puis sur ce
    /// qui est éclairé.
    fn portees(&self, portee: f32) -> [f32; 2] {
        [self.vue.0, eclairees(self.vue.0)].map(|c| c.distance(portee, self.vue.1))
    }
    /// Une cible en `q`, à `d` m, est à portée.
    fn a_portee(&self, q: Pos, d: f32, [noir, eclaire]: [f32; 2]) -> bool {
        d < noir || (d < eclaire && self.vue.2.eclaire(q))
    }
    /// Il le voit : ni le relief ni le bâti ne le cachent, là où passe son regard.
    fn voit(&self, p: Pos, q: Pos) -> bool {
        self.grille.vue((p, self.hauteur), q, PAS_VUE)
    }
    /// Dans le secteur de l'arme.
    fn dans_le_secteur(&self, p: Pos, q: Pos) -> bool {
        self.secteur.is_none_or(|(axe, demi)| ecart_angle(axe, cap_vers(p, q)).abs() <= demi)
    }
}

/// Cible du prochain coup d'une unité en `p` : celle de la rafale en cours de l'arme `e` si elle est encore bonne, ou une
/// autre.
fn viser(p: Pos, e: &EtatArme, arme: &TypeArme, m: &Monde, index: &IndexZombies) -> Option<Cible> {
    let gardee = e.cible.filter(|&c| e.rafale > 0 && !m.condamnes.contient(c, false));
    gardee.and_then(|c| suivre(p, c, arme, m)).or_else(|| chercher(p, arme, m, index))
}

/// Cible pour une unité en `p`.
fn chercher(p: Pos, arme: &TypeArme, m: &Monde, index: &IndexZombies) -> Option<Cible> {
    let _m = crate::mesure!("chercher");
    // En vol, ou en marche s'il est un navire, il n'a plus personne à ne pas réveiller.
    let errants = if m.discret { arme.portee_errants } else { arme.portee };
    let [portees, portees_errants] = m.consigne.portees([arme.portee, errants]).map(|x| m.portees(x));
    let proches = {
        let _a = crate::mesure!("chercher:autour");
        // Sans lumière, rien ne se voit de plus loin que dans le noir.
        let k = usize::from(!m.vue.2.est_vide());
        index.autour(p, (portees[k], portees_errants[k].min(portees[k])), m.actives, m.zombies)
    };
    let _f = crate::mesure!("chercher:filtre");
    // Contrôles bon marché d'abord (portée, secteur, déjà en feu) ; les autres (abattus et
    // enflammés de ce tick, sécurité des amis) sur les plus proches seulement, dans l'ordre,
    // jusqu'à [`CANDIDATS`] valides : les mêmes candidats qu'en contrôlant tout le monde.
    let mut tous: Vec<(f32, TileId, u32, Pos)> = proches
        .into_iter()
        .map(|z| Proche { d: m.distance(z.d), ..z })
        .filter(|z| {
            let lim = if z.errance { portees_errants } else { portees };
            m.a_portee(z.pos, z.d, lim) && m.dans_le_secteur(p, z.pos) && !(m.incendiaire && z.en_feu)
        })
        .map(|z| (z.d, z.tile, z.id, z.pos))
        .collect();
    let valide = |&(_, t, id, q): &(f32, TileId, u32, Pos)| {
        !m.condamnes.contient((t, id), m.incendiaire) && sans_danger(m.rayon, p, q, m.loin_des_amis)
    };
    let cand = plus_proches(&mut tous, CANDIDATS, valide);
    // Moins de candidats que demandé : il n'y en a pas d'autres.
    let reste = if cand.len() == CANDIDATS { AILLEURS } else { 0 };
    drop(_f);
    let _v = crate::mesure!("chercher:vue");
    // Tir sur un groupe : assez de zombies dans le rayon d'effet autour de la cible.
    let groupe = arme.groupe_min > 1 && m.rayon > 0.0;
    for (d, t, id, q) in cand.into_iter().chain(std::iter::once_with(|| ailleurs(&tous, reste, valide)).flatten()) {
        if !m.voit(p, q) {
            continue;
        }
        if groupe {
            let n = index
                .autour(q, (m.rayon, m.rayon), m.actives, m.zombies)
                .iter()
                .filter(|z| !m.condamnes.contient((z.tile, z.id), false))
                .count();
            if n < usize::from(arme.groupe_min) {
                continue;
            }
        }
        return Some((t, id, q, d));
    }
    None
}

/// Les `n` premiers éléments valides de `v` dans l'ordre (distance, identifiant), triés.
/// Tri partiel par paquets de plus en plus grands : on ne trie et ne contrôle que la tête.
fn plus_proches(
    v: &mut [(f32, TileId, u32, Pos)],
    n: usize,
    valide: impl Fn(&(f32, TileId, u32, Pos)) -> bool,
) -> Vec<(f32, TileId, u32, Pos)> {
    let ordre = |a: &(f32, TileId, u32, Pos), b: &(f32, TileId, u32, Pos)| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2));
    let mut retenus = Vec::with_capacity(n);
    let (mut debut, mut paquet) = (0, 4 * n);
    while debut < v.len() && retenus.len() < n {
        let reste = &mut v[debut..];
        let k = paquet.min(reste.len());
        if k < reste.len() {
            reste.select_nth_unstable_by(k - 1, ordre);
        }
        reste[..k].sort_unstable_by(ordre);
        retenus.extend(reste[..k].iter().filter(|c| valide(c)).take(n - retenus.len()).copied());
        debut += k;
        paquet *= 4;
    }
    retenus
}

/// Au plus `n` éléments valides de `v`, pris à intervalle régulier, du plus proche au plus lointain. Il suit l'ordre des
/// tiles et de leurs cases, sauf les plus proches : ils sont dispersés dans toute la portée.
fn ailleurs(
    v: &[(f32, TileId, u32, Pos)],
    n: usize,
    valide: impl Fn(&(f32, TileId, u32, Pos)) -> bool,
) -> Vec<(f32, TileId, u32, Pos)> {
    if n == 0 {
        return Vec::new();
    }
    let pas = v.len().div_ceil(n).max(1);
    let mut pris: Vec<_> = v.iter().skip(pas / 2).step_by(pas).filter(|c| valide(c)).copied().collect();
    pris.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
    pris
}

/// Position de la cible de la rafale en cours, si elle est encore là, à portée et visible.
fn suivre(p: Pos, cible: (TileId, u32), arme: &TypeArme, m: &Monde) -> Option<Cible> {
    let _m = crate::mesure!("suivre");
    let (t, id) = cible;
    let z = m.actives.0.get(&t).and_then(|&e| m.zombies.get(e).ok())?;
    let zombie = z.liste.iter().find(|z| z.id == id)?;
    let q = Pos { tile: t, local: zombie.local };
    let [charge, erre] = m.consigne.portees([arme.portee; 2]);
    let d = m.distance(p.distance(q));
    let bonne = m.a_portee(q, d, m.portees(if zombie.etat == Etat::Errance { erre } else { charge }))
        && m.dans_le_secteur(p, q)
        && m.voit(p, q)
        && sans_danger(m.rayon, p, q, m.loin_des_amis);
    bonne.then_some((t, id, q, d))
}

/// Une arme de ce qui tire : rang dans son [`Feu`], dotation, et secteur (milieu dans le repère de la carte,
/// demi-ouverture ; `None` : tout autour).
type ArmeTenue = (usize, crate::catalogue::Dotation, Option<(f32, f32)>);

/// Ce qui tire : une unité, un aéronef ou un navire armé.
struct Tireur<'a> {
    numero: u32,
    pos: Pos,
    /// Hauteur au-dessus du sol ou de l'eau (m).
    hauteur: f32,
    /// Il ménage le bruit ([`Monde::discret`]) : tous, sauf un aéronef en vol et un navire en marche.
    discret: bool,
    en_mouvement: bool,
    /// Multiplie sa chance de toucher.
    precision: f32,
    /// Ses armes servies à deux le sont ([`super::binomes`]) ; un équipage sert les siennes.
    secondee: bool,
    vitesse_tourelle: f32,
    /// Vue la nuit ; `None` : il a une optique de nuit.
    vue_de_nuit: Option<VueDeNuit>,
    armes: Vec<ArmeTenue>,
    feu: Mut<'a, Feu>,
    /// Ce que ses armes prêtes ont trouvé ([`Champ::reperer`]), dans leur ordre.
    reperes: Vec<Option<Reperage>>,
}

impl Tireur<'_> {
    /// Combien de ses armes peuvent tirer à ce tick.
    fn pretes(&self) -> usize {
        self.feu.armes.iter().filter(|e| e.suite() <= 0.0 && e.chargee().is_some()).count()
    }
}

/// Conditions de vue de chaque tile d'où l'on tire, sans la fumée.
fn conditions_de_tir(liste: &[Tireur], ciel: &Ciel) -> HashMap<TileId, Conditions> {
    let mut conditions = HashMap::default();
    for x in liste {
        conditions.entry(x.pos.tile).or_insert_with(|| ciel.conditions(x.pos.tile));
    }
    conditions
}

/// Cette munition ne touche que sa cible : une balle.
fn balle(x: &MunitionArme) -> bool {
    x.rayon_effet <= 0.0 && !x.incendiaire && x.extinction.is_none()
}

/// Les passagers qui tirent sans descendre (SYSTEMES.md) : par les trappes ou de la benne de leur véhicule, autant que son
/// type le permet, par numéro croissant. Seulement des balles : pas de roquette ni de flamme à bord.
fn passagers_qui_tirent<'a>(
    catalogue: &Catalogue,
    avaries: &crate::vehicules::Avaries,
    toutes: &AuSol,
    passagers: &'a mut Query<Passager, SansPlace>,
) -> Vec<Tireur<'a>> {
    // Par véhicule d'où l'on tire : où il est, s'il roule, et combien y tirent encore.
    let tirables = parcourir(toutes, |(u, m)| {
        let n = catalogue.unite(u.genre)?.vehicule.as_ref()?.tireurs;
        (n > 0 && !avaries.detruit(u.numero)).then_some((u.numero, (m.pos, !crate::vehicules::a_l_arret(m), n)))
    });
    let mut bords: std::collections::BTreeMap<u32, (Pos, bool, u16)> = tirables.into_iter().collect();
    if bords.is_empty() {
        return Vec::new();
    }
    // Des dizaines de milliers d'hommes sont à bord de la flotte : chaque thread en relit une part.
    let mut releves = Parallel::<Vec<PassagerArme<'a>>>::default();
    let lots = BatchingStrategy::new().min_batch_size(LOT_TIREURS);
    passagers.par_iter_mut().batching_strategy(lots).for_each_init(
        || releves.borrow_local_mut(),
        |releves, x| {
            if bords.contains_key(&x.1.vehicule) {
                releves.push(x);
            }
        },
    );
    let mut liste: Vec<PassagerArme> = Vec::new();
    releves.drain_into(&mut liste);
    liste.sort_unstable_by_key(|x| x.0.numero);
    let tireur = |(u, b, mut feu, sante): PassagerArme<'a>| {
        let (pos, en_mouvement, reste) = bords.get_mut(&b.vehicule)?;
        let ty = catalogue.unite(u.genre)?;
        let a_balles = |d: &crate::catalogue::Dotation| {
            catalogue.arme(d.arme).is_some_and(|a| a.indirect.is_none() && a.munitions.iter().all(balle))
        };
        let armes: Vec<_> = ty
            .armes
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.a_passer && a_balles(d))
            .map(|(k, d)| (k, *d, None))
            .collect();
        let charge = armes.iter().any(|&(k, ..)| feu.armes.get(k).is_some_and(|e| e.chargee().is_some()));
        if !charge || *reste == 0 || !sante.is_none_or(|s| s.peut_tirer()) {
            return None;
        }
        *reste -= 1;
        if patienter(catalogue, armes.iter().copied(), &mut feu) {
            return None;
        }
        Some(Tireur {
            numero: u.numero,
            pos: *pos,
            hauteur: 0.0,
            discret: true,
            en_mouvement: *en_mouvement,
            precision: sante.map_or(1.0, |s| s.precision),
            secondee: false,
            vitesse_tourelle: 0.0,
            vue_de_nuit: ty.nuit(piles(sante)),
            armes,
            feu,
            reperes: Vec::new(),
        })
    };
    liste.into_iter().filter_map(tireur).collect()
}

/// Piles de l'optique de nuit d'un tireur (A-11).
fn piles(sante: Option<&crate::sante::Sante>) -> f32 {
    sante.map_or(0.0, |s| s.provisions.piles)
}

/// Un passager, d'un véhicule ou d'autre chose.
type Passager = (&'static Unite, &'static ABord, &'static mut Feu, Option<&'static crate::sante::Sante>);
/// Le même, tel que la requête le rend.
type PassagerArme<'a> = (&'a Unite, &'a ABord, Mut<'a, Feu>, Option<&'a crate::sante::Sante>);
/// Il n'est ni au sol ni un aéronef.
type SansPlace = (Without<Mobile>, Without<Aeronef>);

/// Une unité armée au sol, ou postée en haut d'une tour.
type ArmeeAuSol = (
    &'static Unite,
    &'static Mobile,
    &'static Intention,
    &'static mut Feu,
    Option<&'static crate::sante::Sante>,
    Option<&'static super::Postee>,
);

/// Un navire armé à flot.
type NavireArme = (&'static Navire, &'static Nage, &'static mut Feu);
/// Il n'est ni une unité ni un aéronef.
type NiUniteNiAeronef = (Without<Unite>, Without<Aeronef>);

/// Unités au sol relues au moins par tâche ([`tireurs`]).
const LOT_TIREURS: usize = 1_000;

/// Unités au sol, aéronefs et navires armés, dans un ordre quelconque. Inapte ou en débandade, il ne tire
/// pas (A-18) ; sinon, sa précision (expérience, chef, blessure, maladie) multiplie sa chance de
/// toucher ; une épave ne tire plus (G-05), un véhicule sans conducteur non plus. Qui n'a aucune arme prête n'en est
/// pas ([`patienter`]).
#[allow(clippy::type_complexity)]
fn tireurs<'a>(
    catalogue: &Catalogue,
    (avaries, sans_conducteur, binomes): (&crate::vehicules::Avaries, &super::SansConducteur, &super::Binomes),
    unites: &'a mut Query<ArmeeAuSol, Without<Aeronef>>,
    aeronefs: &'a mut Query<(&Aeronef, &Vol, &mut Feu), Without<Unite>>,
    navires: &'a mut Query<NavireArme, NiUniteNiAeronef>,
) -> Vec<Tireur<'a>> {
    let muet = |n: u32| avaries.detruit(n) || sans_conducteur.0.contains(&n);
    // Toute l'armée à relire, pour les quelques-uns qui tirent : chaque thread en relève une part, dans un ordre
    // quelconque ([`Armes::tireurs`] les range).
    let mut releves = Parallel::<Vec<Tireur<'a>>>::default();
    let lots = BatchingStrategy::new().min_batch_size(LOT_TIREURS);
    unites.par_iter_mut().batching_strategy(lots).for_each_init(
        || releves.borrow_local_mut(),
        |releves, (u, m, intention, mut feu, sante, postee)| {
            if sante.is_some_and(|s| !s.peut_tirer()) || muet(u.numero) {
                return;
            }
            let Some(ty) = catalogue.unite(u.genre) else { return };
            let armes = ty.armes.iter().enumerate().filter(|(_, d)| !d.a_passer).map(|(k, d)| (k, *d, None));
            if patienter(catalogue, armes.clone(), &mut feu) {
                return;
            }
            releves.push(Tireur {
                numero: u.numero,
                pos: m.pos,
                hauteur: postee.map_or(0.0, |p| p.hauteur),
                discret: true,
                en_mouvement: intention.vitesse != [0.0; 2],
                precision: sante.map_or(1.0, |s| s.precision),
                secondee: ty.vehicule.is_some() || binomes.0.contains_key(&u.numero),
                vitesse_tourelle: ty.vehicule.as_ref().map_or(0.0, |v| v.vitesse_tourelle),
                vue_de_nuit: ty.nuit(piles(sante)),
                armes: armes.collect(),
                feu,
                reperes: Vec::new(),
            });
        },
    );
    let mut liste: Vec<Tireur> = Vec::new();
    releves.drain_into(&mut liste);
    liste.extend(aeronefs.iter_mut().filter_map(|(a, v, mut feu)| {
        let ty = catalogue.aeronef(a.genre)?;
        let armes = en_secteur(&ty.armes, v.cap);
        if patienter(catalogue, armes.iter().copied(), &mut feu) {
            return None;
        }
        Some(Tireur {
            numero: a.numero,
            pos: v.pos,
            hauteur: v.hauteur,
            discret: v.hauteur <= 0.0,
            en_mouvement: v.vitesse != [0.0; 2],
            precision: 1.0,
            secondee: true,
            vitesse_tourelle: 0.0,
            vue_de_nuit: ty.vue_de_nuit,
            armes,
            feu,
            reperes: Vec::new(),
        })
    }));
    liste.extend(navires.iter_mut().filter_map(|(n, x, mut feu)| {
        let ty = catalogue.navire(n.genre)?;
        let armes = en_secteur(&ty.armes, x.cap);
        if patienter(catalogue, armes.iter().copied(), &mut feu) {
            return None;
        }
        let en_marche = x.vitesse > 0.0;
        Some(Tireur {
            numero: n.numero,
            pos: x.pos,
            hauteur: ty.hauteur_tir,
            discret: !en_marche,
            en_mouvement: en_marche,
            precision: 1.0,
            secondee: true,
            vitesse_tourelle: 0.0,
            vue_de_nuit: None,
            armes,
            feu,
            reperes: Vec::new(),
        })
    }));
    liste
}

/// Tout ce qui porte une arme : unités au sol et leurs passagers, aéronefs, navires.
#[derive(SystemParam)]
pub struct Armes<'w, 's> {
    avaries: Res<'w, crate::vehicules::Avaries>,
    sans_conducteur: Res<'w, super::SansConducteur>,
    binomes: Res<'w, super::Binomes>,
    unites: Query<'w, 's, ArmeeAuSol, Without<Aeronef>>,
    aeronefs: Query<'w, 's, (&'static Aeronef, &'static Vol, &'static mut Feu), Without<Unite>>,
    navires: Query<'w, 's, NavireArme, NiUniteNiAeronef>,
    toutes: AuSol<'w, 's>,
    passagers: Query<'w, 's, Passager, SansPlace>,
}

/// Toutes les unités au sol, armées ou non.
type AuSol<'w, 's> = Query<'w, 's, (&'static Unite, &'static Mobile)>;

impl<'w, 's> Armes<'w, 's> {
    /// Ceux qui ont une arme prête, par numéro croissant, et toutes les unités au sol.
    fn tireurs<'a>(&'a mut self, catalogue: &'a Catalogue) -> (Vec<Tireur<'a>>, &'a AuSol<'w, 's>) {
        let (unites, aeronefs, navires) = (&mut self.unites, &mut self.aeronefs, &mut self.navires);
        let mut liste =
            tireurs(catalogue, (&self.avaries, &self.sans_conducteur, &self.binomes), unites, aeronefs, navires);
        liste.extend(passagers_qui_tirent(catalogue, &self.avaries, &self.toutes, &mut self.passagers));
        liste.sort_unstable_by_key(|t| t.numero);
        (liste, &self.toutes)
    }
}

/// Armes de bord, chacune dans son secteur, à bord de ce qui a le cap `cap`.
fn en_secteur(armes: &[ArmeDeBord], cap: f32) -> Vec<ArmeTenue> {
    (0..).zip(armes).map(|(k, x)| (k, x.dotation, Some((cap + x.axe, x.ouverture)))).collect()
}

/// Arme de `dot`, si son servant choisit ses cibles : ni une pièce d'artillerie, qui ne tire que sur ordre
/// ([`tirer_indirect`]), ni une lance, qui vise le feu ([`super::lances`]).
fn directe(catalogue: &Catalogue, dot: crate::catalogue::Dotation) -> Option<&TypeArme> {
    catalogue.arme(dot.arme).filter(|arme| arme.indirect.is_none() && !arme.lance())
}

/// Aucune de ses armes n'est prête à ce tick : seule leur minuterie avance, sur place et sans marque de changement
/// ([`ecrire`]). C'est le cas de presque tous les tireurs, à presque tous les ticks.
fn patienter(catalogue: &Catalogue, armes: impl Iterator<Item = ArmeTenue> + Clone, feu: &mut Mut<Feu>) -> bool {
    let servies = || armes.clone().filter(|(_, dot, _)| directe(catalogue, *dot).is_some()).map(|(k, ..)| k);
    let prete = |e: &EtatArme| e.suite() <= 0.0 && e.chargee().is_some();
    if servies().any(|k| feu.armes.get(k).is_some_and(prete)) {
        return false;
    }
    let etats = &mut feu.bypass_change_detection().armes;
    for k in servies() {
        if let Some(e) = etats.get_mut(k) {
            e.attente = e.suite();
        }
    }
    true
}

/// Écrit le feu `f` d'un tireur, s'il a changé : sans marque de changement quand seule sa
/// recherche de cible a avancé ([`Feu::recherche_seule`]), ce qu'elle fait à chaque tick d'une
/// unité qui cherche sans trouver.
fn ecrire(mut feu: Mut<Feu>, f: Feu) {
    if *feu == f {
        return;
    }
    if feu.recherche_seule(&f) {
        *feu.bypass_change_detection() = f;
    } else {
        *feu = f;
    }
}

/// Cap d'une tourelle au tick suivant : elle tourne de `tourelle` vers `voulu`, à `vitesse` (rad/s ; 0 : elle est fixe).
fn tourner(tourelle: f32, voulu: f32, vitesse: f32) -> f32 {
    if vitesse <= 0.0 {
        return tourelle;
    }
    let pas = vitesse * DT;
    (tourelle + ecart_angle(tourelle, voulu).clamp(-pas, pas)).rem_euclid(std::f32::consts::TAU)
}

/// Coups de la prochaine rafale de l'arme, d'après un tirage `x` de [0, 1[.
fn rafale(arme: &TypeArme, x: f32) -> u16 {
    let [a, b] = arme.rafale;
    a + ((x * f32::from(b - a + 1)) as u16).min(b - a)
}

/// Compte un coup de l'arme `e`, avec sa munition `mi`, et l'attente avant le suivant : elle recharge (en `rechargement`
/// secondes, à peu près), continue sa rafale, ou marque une pause. `alea` : un tirage de ce coup, d'après son sel et ses bornes.
fn compter(
    e: &mut EtatArme,
    mi: usize,
    (arme, rechargement): (&TypeArme, f32),
    t: u64,
    alea: impl Fn(u64, [f32; 2]) -> f32,
) {
    e.munitions[mi] -= 1;
    e.tires += 1;
    e.total += 1;
    e.rafale -= 1;
    e.dernier = t.max(1);
    e.attente += if e.tires >= arme.chargeur {
        e.tires = 0;
        e.rafale = 0;
        rechargement * alea(5, [0.85, 1.25])
    } else if e.rafale > 0 {
        arme.intervalle
    } else {
        alea(6, arme.pause)
    };
}

/// Où tombe un obus de `rayon` m d'effet qui manque `q`.
fn a_cote(q: Pos, rayon: f32, alea: impl Fn(u64, [f32; 2]) -> f32) -> Pos {
    let (a, r) = (alea(7, [0.0, std::f32::consts::TAU]), alea(8, [1.0, 2.0 * rayon + 5.0]));
    q.offset([r * a.cos(), r * a.sin()])
}

/// Une arme d'un tireur, à un tick.
struct EnMain<'a> {
    arme: &'a TypeArme,
    /// Numéro du tireur, où il est, et à quelle hauteur (m).
    tireur: u32,
    pos: Pos,
    hauteur: f32,
    /// Allonge ses rechargements : une arme servie à deux qui n'a qu'un servant.
    lenteur: f32,
    graine: u64,
    /// Tirages propres à l'arme : (unité, arme) mêlés.
    tirages: u32,
    t: u64,
}

impl EnMain<'_> {
    /// Tirage `sel` de l'arme à ce tick.
    fn alea(&self, sel: u64, bornes: [f32; 2]) -> f32 {
        entre(self.graine, self.tirages, self.t, sel, bornes)
    }

    /// Cible du prochain coup : celle de son `repere`, sauf si quelqu'un l'a condamnée depuis, ou une autre. Rien à
    /// portée : nouvelle recherche dans un instant, propre à chacun.
    fn viser(&self, e: &mut EtatArme, m: &Monde, index: &IndexZombies, repere: Option<Reperage>) -> Option<Cible> {
        let libre = |c: &Cible| !m.condamnes.contient((c.0, c.1), m.incendiaire);
        let vise = match repere {
            Some(c) if c.as_ref().is_none_or(libre) => c,
            _ => viser(self.pos, e, self.arme, m, index),
        };
        if vise.is_none() {
            (e.rafale, e.cible) = (0, None);
            e.attente = self.alea(1, [0.2, 0.7]);
        }
        vise
    }

    /// Prend ce zombie pour cible ; `false` au premier contact après un silence : il lui faut le temps de réagir.
    fn engager(&self, e: &mut EtatArme, zombie: (TileId, u32)) -> bool {
        e.cible = Some(zombie);
        if e.dernier == 0 || self.t - e.dernier > SILENCE {
            e.dernier = self.t.max(1);
            e.attente = self.alea(2, self.arme.reaction);
            return false;
        }
        if e.rafale == 0 {
            e.rafale = rafale(self.arme, self.alea(3 ^ e.total << 8, [0.0, 1.0]));
        }
        true
    }

    /// Le coup part vers ce zombie, en `q`, avec la munition `mi` et cette `chance` de le toucher ; il arrive à la vitesse
    /// de sa munition. Un obus qui manque tombe à côté.
    fn partir(
        &self,
        e: &mut EtatArme,
        (mi, munition): (usize, &MunitionArme),
        (zombie, q): ((TileId, u32), Pos),
        chance: f32,
    ) -> CoupEnVol {
        let touche = self.alea(4 ^ e.total << 8, [0.0, 1.0]) < chance.min(1.0);
        let rang = e.total + 1;
        let alea = |sel: u64, bornes| self.alea(sel ^ rang << 8, bornes);
        compter(e, mi, (self.arme, self.arme.rechargement * self.lenteur), self.t, alea);
        let rayon = munition.rayon_effet;
        let impact = if rayon > 0.0 && !touche { a_cote(q, rayon, alea) } else { q };
        CoupEnVol {
            arrivee: self.t + ticks_de_vol(self.pos.distance(impact).hypot(self.hauteur), munition.vitesse),
            depart: self.t,
            tireur: self.tireur,
            tirages: self.tirages,
            rang,
            cible: zombie,
            impact,
            touche,
            rayon,
            incendiaire: munition.incendiaire,
        }
    }
}

/// Tirs de ce tick, unités, passagers, aéronefs et navires armés par numéro croissant, armes dans l'ordre du
/// catalogue.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn tirer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (scenario, horloge, meteo): (Res<ScenarioEnCours>, Res<Horloge>, Res<Meteo>),
    (lumieres, voiles, consignes): (Res<Lumieres>, Res<Voiles>, Res<super::ConsignesTir>),
    actives: Res<TilesActives>,
    terrains: Query<&TileActive>,
    zombies: Query<&Zombies>,
    mut armes_a_feu: Armes,
    mut en_vol: ResMut<CoupsEnVol>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let preparation = crate::mesure!("tirer:preparation");
    let (mut liste, au_sol) = armes_a_feu.tireurs(&catalogue);
    if liste.is_empty() {
        return;
    }
    // Rangés au premier obus qui a besoin de savoir où ils sont : les balles s'en passent.
    let amis = OnceLock::new();
    let ranger = || Amis::new(au_sol.iter().filter(|(u, _)| !catalogue.est_vehicule(u.genre)).map(|(_, m)| m.pos));
    let loin_des_amis = |q: Pos, d: f32| amis.get_or_init(ranger).loin_de(q, d);
    let ciel = Ciel::new(t, &horloge, &meteo);
    let champ = Champ {
        actives: &actives,
        zombies: &zombies,
        index: IndexZombies::default(),
        grille: Grille::active(&actives, |x| terrains.get(x).ok().map(|x| x.terrain.clone())),
        loin_des_amis: &loin_des_amis,
        voiles: &voiles,
        lumieres: &lumieres,
        consignes: &consignes,
        conditions: conditions_de_tir(&liste, &ciel),
    };
    let mut condamnes = Condamnes::en_vol(&en_vol);
    drop(preparation);
    // Tous cherchent à la fois, puis tirent chacun son tour : qui s'est fait prendre sa cible en cherche une autre.
    let reperages = crate::mesure!("tirer:reperages");
    let reperer = |x: &mut Tireur| x.reperes = champ.reperer(&catalogue, x, &condamnes);
    en_parallele(&mut liste, SEUIL_RECHERCHES, Tireur::pretes, reperer);
    drop(reperages);
    for mut tireur in liste {
        let (numero, pos) = (tireur.numero, tireur.pos);
        let (armes, reperes) = (std::mem::take(&mut tireur.armes), std::mem::take(&mut tireur.reperes));
        let mut f = tireur.feu.clone();
        // Cap voulu pour la tourelle, donné par la première arme en tourelle qui cherche.
        let mut voulu: Option<f32> = None;
        for (&(k, dot, secteur), mut repere) in armes.iter().zip(reperes) {
            let (Some(arme), Some(e)) = (directe(&catalogue, dot), f.armes.get_mut(k)) else { continue };
            let (lenteur, justesse) = arme.facteurs(tireur.secondee);
            e.attente = e.suite();
            let tirages = numero ^ (k as u32) << 24;
            let en_main = EnMain { arme, tireur: numero, pos, hauteur: tireur.hauteur, lenteur, graine, tirages, t };
            let mut coups = 0;
            while let Some(mi) = e.chargee().filter(|_| e.attente <= 0.0 && coups < COUPS_PAR_TICK) {
                coups += 1;
                let Some(munition) = arme.munitions.get(mi).copied() else { break };
                let monde = champ.monde(&tireur, (secteur, &munition), &condamnes);
                let vise = en_main.viser(e, &monde, &champ.index, repere.take());
                let Some((tile, id, q, d)) = vise else { break };
                let cap = cap_vers(pos, q);
                if arme.tourelle && voulu.is_none() {
                    voulu = Some(cap);
                }
                if !en_main.engager(e, (tile, id)) {
                    break;
                }
                // En tourelle : pas avant d'être pointée (la tourelle tourne en fin de tick).
                if arme.tourelle && ecart_angle(f.tourelle, cap).abs() > TOLERANCE_TOURELLE {
                    break;
                }
                let chance = arme.probabilite(mi, d, tireur.en_mouvement) * tireur.precision * justesse;
                let coup = en_main.partir(e, (mi, &munition), ((tile, id), q), chance);
                en_vol.0.push(coup);
                tirs.write(TirEffectue {
                    de: pos,
                    bruit: arme.portee_bruit,
                    vers: coup.impact,
                    abat: coup.touche && !coup.incendiaire,
                    arme: dot.arme,
                    munition: mi as u8,
                    hauteur: tireur.hauteur,
                });
                // Une balle qui touche condamne sa cible : la rafale passe à une autre.
                if coup.touche && coup.rayon <= 0.0 {
                    condamnes.condamner((tile, id), coup.incendiaire);
                    (e.cible, e.rafale) = (None, 0);
                }
            }
        }
        if let Some(c) = voulu {
            f.tourelle = tourner(f.tourelle, c, tireur.vitesse_tourelle);
        }
        ecrire(tireur.feu, f);
    }
}

/// Coups qui arrivent à ce tick, dans l'ordre de leur départ : une balle abat sa cible si elle
/// est encore là ; un obus éclate au point d'impact, sur les zombies de son rayon à cet instant ;
/// un coup incendiaire enflamme au lieu d'abattre, et allume la végétation et les bâtiments où il tombe.
#[allow(clippy::too_many_arguments)]
pub fn arriver(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    actives: Res<TilesActives>,
    zombies: Query<&Zombies>,
    mut coups: ResMut<CoupsEnVol>,
    mut abattus_ecrits: MessageWriter<Abattu>,
    mut impacts: MessageWriter<Impact>,
    (mut enflammes_ecrits, mut allumages): (MessageWriter<Enflamme>, MessageWriter<Allumage>),
    mut flammes: MessageWriter<Flammes>,
) {
    let t = tick.0;
    if coups.0.iter().all(|c| c.arrivee > t) {
        return;
    }
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let (arrives, restent): (Vec<CoupEnVol>, Vec<CoupEnVol>) =
        std::mem::take(&mut coups.0).into_iter().partition(|c| c.arrivee <= t);
    coups.0 = restent;
    let index = IndexZombies::default();
    let mut abattus: std::collections::HashSet<(TileId, u32)> = Default::default();
    let present = |(tile, id): (TileId, u32)| {
        actives.0.get(&tile).and_then(|&e| zombies.get(e).ok()).is_some_and(|z| z.liste.iter().any(|x| x.id == id))
    };
    for c in arrives {
        let tues: Vec<(TileId, u32)> = if c.rayon > 0.0 {
            impacts.write(Impact { pos: c.impact, rayon: c.rayon });
            let mut pris = index.autour(c.impact, (c.rayon, c.rayon), &actives, &zombies);
            pris.sort_by(|a, b| a.d.total_cmp(&b.d).then(a.id.cmp(&b.id)));
            pris.into_iter()
                .filter(|z| {
                    !abattus.contains(&(z.tile, z.id))
                        && entre(graine, c.tirages ^ z.id, c.depart, 9 ^ c.rang << 8, [0.0, 1.0]) < 1.0 - z.d / c.rayon
                })
                .map(|z| (z.tile, z.id))
                .collect()
        } else if c.touche && !abattus.contains(&c.cible) && present(c.cible) {
            vec![c.cible]
        } else {
            Vec::new()
        };
        if c.incendiaire {
            for (tz, iz) in tues {
                enflammes_ecrits.write(Enflamme { tile: tz, zombie: iz, tireur: c.tireur });
            }
            allumages.write_batch(incendies::disque(c.impact, c.rayon).map(|pos| Allumage { pos }));
            flammes.write(Flammes { pos: c.impact, rayon: c.rayon });
        } else {
            for (tz, iz) in tues {
                abattus.insert((tz, iz));
                abattus_ecrits.write(Abattu { tile: tz, zombie: iz, tireur: c.tireur });
            }
        }
    }
}

crate::etat::format::sauver_struct!(Feu { armes, tourelle });
crate::etat::format::sauver_struct!(CoupEnVol {
    arrivee,
    depart,
    tireur,
    tirages,
    rang,
    cible,
    impact,
    touche,
    rayon,
    incendiaire
});
crate::etat::format::sauver_struct!(EtatArme { attente, rafale, tires, munitions, cible, dernier, total });

/// Une fois par seconde, les unités armées à l'arrêt demandent les munitions qui manquent à leurs armes.
pub fn demander_munitions(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: Query<(&Unite, &Mobile, &Feu)>,
    aeronefs: Query<(&Aeronef, &Vol, &Feu)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !a_son_tour(tick.0, PERIODE_REAPPRO, horaire::MUNITIONS) {
        return;
    }
    // La plupart ne manquent de rien : seules celles qui demandent se rangent.
    let mut manques = Vec::new();
    for (u, m, f) in unites.iter().filter(|(_, m, _)| m.vitesse[0].hypot(m.vitesse[1]) < ARRET) {
        let Some(t) = catalogue.unite(u.genre) else { continue };
        ce_qui_manque(&catalogue, (u.numero, m.pos), t.armes.iter(), f, &mut manques);
    }
    for (a, v, f) in aeronefs.iter().filter(|(_, v, _)| v.phase == PhaseVol::Pose) {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        ce_qui_manque(&catalogue, (a.numero, v.pos), t.armes.iter().map(|x| &x.dotation), f, &mut manques);
    }
    // Ce tri garde l'ordre des armes de chacune.
    manques.sort_by_key(|d: &Demande| d.demandeur);
    demandes.write_batch(manques);
}

/// Ajoute à `manques` ce que l'unité ou l'aéronef `numero`, en `pos`, demande pour ses armes `f`, de dotations `armes`.
fn ce_qui_manque<'a>(
    catalogue: &Catalogue,
    (numero, pos): (u32, Pos),
    armes: impl Iterator<Item = &'a Dotation>,
    f: &Feu,
    manques: &mut Vec<Demande>,
) {
    for (d, e) in armes.zip(&f.armes) {
        let Some(a) = catalogue.arme(d.arme) else { continue };
        for ((x, &dotation), &porte) in a.munitions.iter().zip(&d.coups).zip(&e.munitions) {
            if porte >= dotation {
                continue;
            }
            let manque = (dotation - porte).min((dotation as f32 * REAPPRO).ceil().max(1.0) as u32);
            manques.push(Demande {
                demandeur: Demandeur::Unite(numero),
                portee: 0.0,
                pos,
                ressource: x.ressource,
                secours: None,
                quantite: manque as f32,
            });
        }
    }
}

/// Munitions remises aux armes de bord d'un navire, déjà prises où elles étaient ([`crate::navires::soutes`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Rearmement {
    /// Le navire.
    pub numero: u32,
    /// La munition.
    pub ressource: IdRessource,
    /// Coups, un nombre entier.
    pub coups: f32,
}

/// Des armes, et ce qui les porte : l'un des trois.
type ArmesDe = (Option<&'static Unite>, Option<&'static Aeronef>, Option<&'static Navire>, &'static mut Feu);

/// Range dans les armes les munitions livrées, dans l'ordre des armes, jusqu'à leur dotation
/// (en coups entiers : les demandes le sont).
pub fn recevoir_munitions(
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<crate::logistique::Livraison>,
    mut remises: MessageReader<Rearmement>,
    mut armes: Query<ArmesDe>,
) {
    let mut recues = crate::logistique::livrees(livraisons.read());
    for x in remises.read() {
        *recues.entry((x.numero, x.ressource)).or_default() += x.coups;
    }
    if recues.is_empty() {
        return;
    }
    // Presque tous n'ont rien reçu : on ne lit pas leurs dotations.
    let servis: HashSet<u32> = recues.keys().map(|k| k.0).collect();
    let de_bord = |armes: Option<&[ArmeDeBord]>| armes.unwrap_or_default().iter().map(|x| x.dotation).collect();
    for (u, a, n, mut f) in &mut armes {
        let numero = u.map(|u| u.numero).or(a.map(|a| a.numero)).or(n.map(|n| n.numero));
        if !numero.is_some_and(|n| servis.contains(&n)) {
            continue;
        }
        let (numero, dotations): (u32, Vec<_>) = match (u, a, n) {
            (Some(u), ..) => (u.numero, catalogue.unite(u.genre).map(|t| t.armes.clone()).unwrap_or_default()),
            (_, Some(a), _) => (a.numero, de_bord(catalogue.aeronef(a.genre).map(|t| t.armes.as_slice()))),
            (.., Some(n)) => (n.numero, de_bord(catalogue.navire(n.genre).map(|t| t.armes.as_slice()))),
            _ => continue,
        };
        for (k, d) in dotations.iter().enumerate() {
            let Some(a) = catalogue.arme(d.arme) else { continue };
            for (j, x) in a.munitions.iter().enumerate() {
                let Some(q) = recues.get_mut(&(numero, x.ressource)) else { continue };
                let Some(e) = f.armes.get(k) else { continue };
                let pris = (q.floor() as u32).min(d.coups[j].saturating_sub(e.munitions[j]));
                if pris > 0 {
                    f.armes[k].munitions[j] += pris;
                    *q -= pris as f32;
                }
            }
        }
    }
}

/// Combat à l'intérieur des bâtiments (B-02), auto-résolu une fois par seconde, avant les
/// morsures : chaque occupant apte, par numéro croissant, tire avec sa première arme sans
/// éclatement ni feu qui a des munitions, au plus une seconde de tir ([`COUPS_DEDANS`] coups),
/// chaque coup abattant un zombie entré avec la probabilité de l'arme à bout portant. Les
/// munitions sont les siennes ; sans munitions, il ne se bat plus. Ses tirs font le même
/// bruit qu'au dehors, devant la porte.
#[allow(clippy::type_complexity)]
pub fn tirer_dedans(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    dedans: Res<crate::zombies::batiments::ZombiesDedans>,
    mut unites: Query<(&Unite, &Mobile, &super::Dedans, &mut Feu, Option<&crate::sante::Sante>)>,
    mut abattus: MessageWriter<crate::zombies::batiments::AbattuDedans>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    if !tick.0.is_multiple_of(crate::zombies::batiments::PERIODE) || dedans.0.is_empty() {
        return;
    }
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut restants: std::collections::BTreeMap<(TileId, u64), u32> =
        dedans.0.iter().map(|(k, v)| (*k, v.len() as u32)).collect();
    let mut liste: Vec<_> = unites.iter_mut().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    for (u, m, d, mut feu, sante) in liste {
        let Some(reste) = restants.get_mut(&(d.tile, d.batiment)).filter(|r| **r > 0) else { continue };
        if sante.is_some_and(|s| !s.peut_tirer()) {
            continue;
        }
        let precision = sante.map_or(1.0, |s| s.precision);
        let Some(ty) = catalogue.unite(u.genre) else { continue };
        for (k, dot) in ty.armes.iter().enumerate() {
            let Some(arme) = catalogue.arme(dot.arme).filter(|_| !dot.a_passer) else { continue };
            let Some(mi) = feu.armes.get(k).and_then(EtatArme::chargee) else { continue };
            if arme.indirect.is_some() || !arme.munitions.get(mi).is_some_and(balle) {
                continue;
            }
            let n = u.numero ^ (k as u32) << 24;
            let coups = ((1.0 / arme.intervalle.max(0.05)) as u32).clamp(1, COUPS_DEDANS);
            let p = (arme.probabilite(mi, DISTANCE_DEDANS, false) * precision).min(1.0);
            let e = &mut feu.armes[k];
            let mut abat = false;
            for c in 0..coups {
                if *reste == 0 || e.munitions[mi] == 0 {
                    break;
                }
                e.munitions[mi] -= 1;
                e.total += 1;
                // Le chargeur se vide dedans comme dehors ; la cadence compte déjà le temps d'en changer.
                e.tires = if e.tires + 1 >= arme.chargeur { 0 } else { e.tires + 1 };
                e.dernier = t.max(1);
                if entre(graine, n, t, 10 ^ u64::from(c) << 8 ^ e.total << 16, [0.0, 1.0]) < p {
                    *reste -= 1;
                    abat = true;
                    abattus.write(crate::zombies::batiments::AbattuDedans {
                        tile: d.tile,
                        batiment: d.batiment,
                        tireur: u.numero,
                    });
                }
            }
            tirs.write(TirEffectue {
                de: m.pos,
                bruit: arme.portee_bruit,
                vers: m.pos,
                abat,
                arme: dot.arme,
                munition: mi as u8,
                hauteur: 0.0,
            });
            break;
        }
    }
}

/// Point d'impact visé du coup `coup` d'une mission de feu : au hasard, uniforme dans le
/// disque de centre `centre` et de rayon `rayon`, tiré de (graine, unité, coup).
pub fn point_vise(graine: u64, numero: u32, coup: u64, centre: Pos, rayon: f32) -> Pos {
    let h = hash3(graine, u64::from(numero), coup ^ 0x0b05);
    let angle = uniform(h) * std::f32::consts::TAU;
    let r = rayon * uniform(hash3(h, 1, 0)).sqrt();
    centre.offset([r * angle.cos(), r * angle.sin()])
}

/// Un coup de tir indirect qui part : d'une pièce d'artillerie, ou du canon d'un navire.
pub struct CoupIndirect<'a> {
    /// Numéro du tireur.
    pub tireur: u32,
    /// Où il est.
    pub de: Pos,
    /// Son arme.
    pub arme: (IdArme, &'a TypeArme),
    /// Munition tirée (indice dans celles de l'arme).
    pub munition: usize,
    /// Coups tirés par cette arme, avec celui-ci.
    pub total: u64,
}

impl CoupIndirect<'_> {
    /// L'obus part vers `vise` : il vole, éclate et s'entend comme une bombe ([`crate::frappes`]).
    pub fn partir(
        &self,
        vise: Pos,
        largages: &mut MessageWriter<crate::frappes::Largage>,
        tirs: &mut MessageWriter<TirEffectue>,
    ) {
        let Some(bombe) = self.arme.1.munitions.get(self.munition).and_then(|x| x.obus) else { return };
        largages.write(crate::frappes::Largage {
            aeronef: self.tireur,
            bombe,
            de: self.de,
            hauteur: 0.0,
            vise,
            rang: (self.total & 0xFFFF) as u16,
            balistique: true,
        });
        // Départ du coup : bruit à la pièce ; le tir vu va de la pièce vers sa cible, à 100 m.
        let v = self.de.vector_to(vise);
        let d = v[0].hypot(v[1]).max(1.0);
        tirs.write(TirEffectue {
            de: self.de,
            bruit: self.arme.1.portee_bruit,
            vers: self.de.offset([v[0] / d * 100.0, v[1] / d * 100.0]),
            abat: false,
            arme: self.arme.0,
            munition: self.munition as u8,
            hauteur: 0.0,
        });
    }

    /// Temps (s) avant le coup suivant : la cadence de l'arme, ou sa recharge au bout du chargeur.
    pub fn delai(&self, graine: u64, sel: u32, t: u64) -> f32 {
        let arme = self.arme.1;
        if self.total.is_multiple_of(u64::from(arme.chargeur)) {
            arme.rechargement * entre(graine, sel, t, 5 ^ self.total << 8, [0.85, 1.25])
        } else {
            arme.intervalle
        }
    }
}

/// L'arme à tir indirect d'un type d'unité, sa première : (rang dans ses armes, arme).
pub fn arme_indirecte(catalogue: &Catalogue, genre: crate::catalogue::IdUnite) -> Option<(usize, &TypeArme)> {
    let ty = catalogue.unite(genre)?;
    ty.armes
        .iter()
        .enumerate()
        .find_map(|(k, d)| catalogue.arme(d.arme).filter(|a| a.indirect.is_some()).map(|a| (k, a)))
}

/// Une unité du type `genre`, en `de`, peut tirer une mission de feu sur `centre` : elle a une arme à
/// tir indirect qui tire ce genre d'`obus`, et le point est entre ses portées.
pub fn a_portee_de_mission(
    catalogue: &Catalogue,
    genre: crate::catalogue::IdUnite,
    (de, centre): (Pos, Pos),
    obus: Obus,
) -> bool {
    arme_indirecte(catalogue, genre).is_some_and(|(_, a)| {
        porte_jusqu_a(a, de, centre) && a.munitions.iter().any(|m| est_un_obus(catalogue, m, obus))
    })
}

/// Cette munition est un obus de ce genre : il explose, ou il éclaire (A-11).
fn est_un_obus(catalogue: &Catalogue, m: &MunitionArme, genre: Obus) -> bool {
    m.obus.and_then(|b| catalogue.bombe(b)).is_some_and(|b| match genre {
        Obus::Explosif => !b.inerte(),
        Obus::Eclairant => b.fusee.is_some(),
    })
}

/// Cette arme tire en indirect, et `centre` est entre ses portées depuis `de`.
pub fn porte_jusqu_a(arme: &TypeArme, de: Pos, centre: Pos) -> bool {
    arme.indirect.is_some_and(|t| (t.portee_min..=t.portee_max).contains(&de.distance(centre)))
}

/// Missions de feu (artillerie) : unités par numéro croissant. Mise en batterie depuis
/// l'ordre, puis un coup à chaque fois que l'arme est prête, jusqu'au compte ; sans
/// munitions ou le compte fait, l'unité tient.
#[allow(clippy::type_complexity)]
pub fn tirer_indirect(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    mut unites: Query<(&Unite, &Mobile, &mut super::Ordre, &mut Feu, Option<&crate::sante::Sante>)>,
    mut largages: MessageWriter<crate::frappes::Largage>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut liste: Vec<_> =
        unites.iter_mut().filter(|(_, _, o, ..)| matches!(**o, super::Ordre::MissionDeFeu { .. })).collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    for (u, m, mut ordre, mut feu, sante) in liste {
        let super::Ordre::MissionDeFeu { centre, rayon, coups, depuis, obus } = *ordre else { continue };
        let Some((k, arme)) = arme_indirecte(&catalogue, u.genre) else { continue };
        let Some(indirect) = arme.indirect else { continue };
        let Some(dot) = catalogue.unite(u.genre).and_then(|ty| ty.armes.get(k)) else { continue };
        if sante.is_some_and(|s| !s.peut_tirer()) {
            continue;
        }
        let Some(e) = feu.armes.get(k).copied() else { continue };
        // Plus rien à tirer de ce genre : la mission s'arrête, il tient.
        let chargees = arme.munitions.iter().zip(e.munitions).map(|(m, n)| n > 0 && est_un_obus(&catalogue, m, obus));
        let Some(mi) = chargees.into_iter().position(|x| x && coups > 0) else {
            *ordre = super::Ordre::Tenir;
            continue;
        };
        // En batterie : à l'arrêt, la mise en batterie faite.
        let en_batterie = t.saturating_sub(depuis) as f32 * DT >= indirect.mise_en_batterie;
        let arret = m.vitesse[0].hypot(m.vitesse[1]) < ARRET;
        let attente = (e.attente - DT).max(-DT);
        if !en_batterie || !arret || attente > 0.0 {
            if feu.armes[k].attente != attente {
                feu.armes[k].attente = attente;
            }
            continue;
        }
        let vise = point_vise(graine, u.numero, e.total, centre, rayon);
        let e = &mut feu.armes[k];
        e.munitions[mi] -= 1;
        e.total += 1;
        e.dernier = t.max(1);
        let coup = CoupIndirect { tireur: u.numero, de: m.pos, arme: (dot.arme, arme), munition: mi, total: e.total };
        e.attente = attente + coup.delai(graine, u.numero ^ (k as u32) << 24, t);
        coup.partir(vise, &mut largages, &mut tirs);
        let reste = coups - 1;
        *ordre = if reste == 0 {
            super::Ordre::Tenir
        } else {
            super::Ordre::MissionDeFeu { centre, rayon, coups: reste, depuis, obus }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l_index_rend_tous_ceux_du_rayon_les_errants_a_part() {
        let tirage = |id: u32, k: u64| uniform(hash3(7, u64::from(id), k)) * 1000.0 - 500.0;
        let genre = crate::catalogue::IdZombie(0);
        let mut liste: Vec<Zombie> =
            (0..3000).map(|id| Zombie::new(id, genre, [tirage(id, 0), tirage(id, 1)], 0.0)).collect();
        // Aux quatre coins, à l'arrondi près : la dernière case les prend.
        liste.extend([[-500.0, -500.0], [500.0, 500.0]].map(|local| Zombie::new(9_999, genre, local, 0.0)));
        for z in liste.iter_mut().filter(|z| z.id.is_multiple_of(3)) {
            z.etat = Etat::Chasse;
        }
        let cases = Cases::new(&liste);
        // Au milieu, à cheval sur un coin, depuis une voisine, hors de portée, plus large que la tile, et nul.
        let recherches =
            [([0.0, 0.0], 120.0), ([-480.0, 510.0], 90.0), ([700.0, 20.0], 260.0), ([-2_000.0, 0.0], 300.0)];
        for (c, rayon) in recherches.into_iter().chain([([12.0, -33.0], 2_000.0), ([0.0, 0.0], 0.0)]) {
            let pres = |l: [f32; 2]| (l[0] - c[0]).hypot(l[1] - c[1]) < rayon;
            for (rangees, errance) in [(&cases.errants, true), (&cases.autres, false)] {
                let attendus = liste.iter().filter(|z| (z.etat == Etat::Errance) == errance && pres(z.local));
                let mut attendus: Vec<u32> = attendus.map(|z| z.id).collect();
                let mut trouves: Vec<u32> = rangees.dans(c, rayon).filter(|z| pres(z.local)).map(|z| z.id).collect();
                attendus.sort_unstable();
                trouves.sort_unstable();
                assert_eq!(trouves, attendus, "à {rayon} m de {c:?}, errants : {errance}");
            }
        }
        assert_eq!([&cases.errants, &cases.autres].map(|r| r.dans([0.0; 2], 1_000.0).count()), [2_000, 1_002]);
    }

    #[test]
    fn les_plus_proches_valides_comme_en_controlant_tout() {
        let t = TileId { ix: 140, iy: 6828 };
        for graine in 0..200u64 {
            let n = (hash3(graine, 1, 0) % 3000) as usize;
            let v: Vec<(f32, TileId, u32, Pos)> = (0..n)
                .map(|k| {
                    // Des distances en double : l'identifiant départage.
                    let d = (hash3(graine, k as u64, 2) % 500) as f32;
                    (d, t, k as u32, Pos { tile: t, local: [d, 0.0] })
                })
                .collect();
            let tous_les = 1 + graine % 7;
            let valide = |c: &(f32, TileId, u32, Pos)| u64::from(c.2) % tous_les == 0;
            let mut attendu: Vec<_> = v.iter().copied().filter(valide).collect();
            attendu.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
            attendu.truncate(CANDIDATS);
            let mut w = v.clone();
            assert_eq!(plus_proches(&mut w, CANDIDATS, valide), attendu, "graine {graine}");
        }
    }

    #[test]
    fn la_securite_des_amis_voit_par_dessus_les_bords_de_tile() {
        let t = |ix, x: f32, y: f32| Pos { tile: TileId { ix, iy: 6828 }, local: [x, y] };
        // Un fantassin au bord est de sa tile ; points visés de l'autre côté du bord.
        let amis = Amis::new([t(140, 499.0, 0.0), t(150, 0.0, 0.0)]);
        assert!(!amis.loin_de(t(141, -495.0, 0.0), 20.0), "à 6 m, de l'autre côté");
        assert!(amis.loin_de(t(141, -470.0, 0.0), 20.0), "à 31 m");
        assert!(!amis.loin_de(t(140, 485.0, 10.0), 20.0), "à 17 m, dans sa tile");
        // Tous les amis comptent, comme une recherche dans la liste entière.
        for k in 0..400 {
            let q = t(139 + k % 3, (k as f32 * 7.3) % 1000.0 - 500.0, (k as f32 * 3.1) % 60.0 - 30.0);
            let tous = [t(140, 499.0, 0.0), t(150, 0.0, 0.0)].iter().all(|a| a.distance(q) >= 25.0);
            assert_eq!(amis.loin_de(q, 25.0), tous, "{q:?}");
        }
    }

    #[test]
    fn points_vises_dans_le_disque() {
        let c = Pos { tile: TileId { ix: 140, iy: 6828 }, local: [0.0, 0.0] };
        let mut loin = 0;
        for coup in 0..2000 {
            let p = point_vise(7, 12, coup, c, 300.0);
            let d = p.distance(c);
            assert!(d <= 300.01, "{d}");
            if d > 150.0 {
                loin += 1;
            }
        }
        // Uniforme dans le disque : les trois quarts hors du demi-rayon.
        assert!((1350..1650).contains(&loin), "{loin}");
        assert_eq!(point_vise(7, 12, 5, c, 300.0), point_vise(7, 12, 5, c, 300.0));
        assert_ne!(point_vise(7, 12, 5, c, 300.0), point_vise(7, 13, 5, c, 300.0));
    }

    #[test]
    fn ecart_d_angle_le_plus_court() {
        assert!((ecart_angle(0.1, 6.2) - (6.2 - 0.1 - std::f32::consts::TAU)).abs() < 1e-5);
        assert!((ecart_angle(6.2, 0.1) - (0.1 + std::f32::consts::TAU - 6.2)).abs() < 1e-5);
        assert!((ecart_angle(1.0, 2.0) - 1.0).abs() < 1e-6);
    }
}
