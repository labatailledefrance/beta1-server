//! Santé, moral et usure des personnes (A-16, A-17, A-18 ; SYSTEMES, soldats, corps et maladies).
//!
//! Chaque fantassin porte un [`Sante`] : jauges de **fatigue**, de **moral**, de **faim**, de
//! **soif**, d'**usure psychologique** et d'**expérience**, blessure, maladie, débandade. Les
//! véhicules n'en ont pas : leur équipage n'est pas simulé.
//!
//! **Une fois par seconde** ([`PERIODE`]), pas à chaque tick : les jauges changent lentement,
//! et cela divise leur coût par 20 (P-00). Chaque personne a son tick dans la seconde, tiré de
//! son numéro ([`creneau`]) : la charge se répartit sur les 20 ticks au lieu de tomber sur un
//! seul, comme des tâches planifiées étalées plutôt que toutes lancées à la même minute. Un
//! registre ([`Registre`]) trouve les personnes d'un créneau sans parcourir toutes les autres. Les
//! **événements ponctuels** (un ami tué près de soi, le chef de groupe perdu, un zombie
//! abattu, un éclat d'obus ami, une blessure par le souffle) sont mis en file à chaque tick
//! ([`FileSante`]) et chaque personne lit, à sa mise à jour, ceux arrivés depuis la
//! précédente ; leurs effets s'additionnent dans un ordre fixe : l'ordre d'arrivée au cours
//! d'une seconde ne change pas le résultat. Comme un journal d'événements que chaque abonné
//! relit depuis son dernier passage, plutôt qu'une alerte traitée à chaud.
//!
//! - **Besoins** : faim et soif montent (sauf à bord d'un navire, qui nourrit ses passagers) ;
//!   au-delà du seuil, la personne mange ou boit ce que porte son inventaire, et sa jauge
//!   retombe à zéro. Par temps froid, elle demande des vêtements chauds, une couverture et de
//!   quoi chauffer son abri ; par forte chaleur, elle boit et se fatigue davantage ([`abris`]).
//! - **Inventaire** (D-05) : des rations, de l'eau et des soins ([`Sante::provisions`]), en plus
//!   des munitions de ses armes ([`Feu`]). Elle en refait le plein seule, sans ordre, au dépôt à
//!   portée (ou à un véhicule logistique arrêté près d'elle, [`crate::logistique`]) : toutes les
//!   [`PERIODE_PLEIN`], ou tout de suite s'il lui manque de quoi manger, boire ou se soigner.
//! - **Fatigue** : la marche, la course, le travail et le combat la font monter, le repos
//!   la fait baisser. Elle augmente le risque d'accident et de maladie.
//! - **Moral** : le combat, les besoins pressants, les pertes et les corps le font baisser ;
//!   le repos et un chef de groupe vivant à portée le remontent. Sous un seuil, la personne
//!   se **débande** : elle n'obéit plus, ne tire plus, et fuit à l'opposé du zombie le plus
//!   proche ([`crate::unites::but_voulu`]) jusqu'à retrouver un moral suffisant. Les traits de son régiment
//!   ([`beta1_common::catalogue::Regiment`]) réduisent ses pertes de moral et son seuil.
//! - **Usure** : le combat, les pertes et les corps la font monter ; elle ne baisse qu'au
//!   repos en **tile sûre** ([`Presence::sure`]). Au-delà d'un seuil, la personne devient **blessé
//!   psychique** : inapte, il ne guérit qu'en tile sûre, puis revient juste sous le seuil.
//! - **Blessures** : jamais des zombies, qui contaminent : éclats d'obus amis, souffle, feu et
//!   effondrements ([`crate::unites::flammes`]), accidents de chantier et de véhicule. Légère : la personne est diminuée jusqu'à être soignée
//!   (matériel médical, puis un temps de guérison). Grave : inapte, portée par ses camarades,
//!   elle **meurt** si elle n'est pas opérée à temps dans un **hôpital** : un hôpital de
//!   campagne bâti (construction) ou un hôpital fixe (lieu « hopitaux ») en service ([`Courant`]), qui n'a de lits que
//!   pour ses soignants présents.
//!   Une opération prend un lit, des médicaments et du matériel médical (au dépôt à portée
//!   de l'hôpital), puis la convalescence ; un **amputé** est réaffecté à un poste de son
//!   métier ([`beta1_common::catalogue::TypeUnite::reaffectation`]), sinon il devient
//!   **blessé de guerre** : inapte pour toujours, il consomme toujours vivres et eau.
//! - **Maladie** (A-17) : une **carte de risque sanitaire** par tile active, en cases de
//!   100 m, recalculée chaque minute ([`CarteSanitaire`]) : corps au sol et en tas, plus un
//!   risque de fond, avec un léger flou. Le froid se calcule pour chaque personne (météo
//!   réelle, abri, vêtements chauds, couverture). Chance de tomber malade = risque × froid ×
//!   faim et fatigue. Un malade est diminué ; soigné (médicaments), il guérit ; sinon il a
//!   une chance de mourir. Pas de contagion. Ramasser des corps ajoute du risque, sauf aux
//!   équipes sanitaires.
//! - **Expérience** : gagnée au combat (temps de combat, zombies abattus) et au travail
//!   (chantiers, corps) ; elle améliore la précision, la résistance à l'usure et le
//!   rendement au travail. Un amputé la perd.
//!
//! Sans objet `sante` dans le catalogue, rien de cela n'est simulé (mods d'essai).
//!
//! Un mort de ses blessures ou de maladie ne se relève pas : le plugin des unités le retire
//! ([`Deces`]) et laisse son corps. Les effets se lisent dans [`Sante`] : [`Sante::precision`]
//! (tir), [`Sante::vitesse`] (déplacement), [`Sante::peut_tirer`], [`Sante::peut_travailler`].
//!
//! Le hasard est un hachage de (graine, unité, tick, tirage) : le résultat ne dépend ni des
//! threads ni de l'ordre d'itération.

pub mod abris;
mod cuisine;
pub mod piles;
mod soins;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::prelude::*;

use beta1_common::catalogue::{IdRegiment, IdRessource, IdUnite, Provisions, ReglesSante, Repas, TypeUnite};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    CASE_CORPS, CASES_CORPS, PROVISIONS_VUES, S_BLESSE, S_BLESSE_GUERRE, S_DEBANDADE, S_GRAVE, S_INAPTE, S_MALADE,
    S_OPERE, S_PSYCHIQUE, SanteVue,
};
use beta1_common::rng::{hash3, uniform};

use crate::aeronefs::Aeronef;
use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::corps::Corps;
use crate::energie::Courant;
use crate::etat::Inscrire;
use crate::logistique::{Demande, Demandeur, Depot, Livraison, Service};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::ressenti::{COUVERTURE, HEURE, VETEMENTS, chauffe_jusqua, froid_brut};
use crate::tiles::TilesActives;
use crate::trains::{Roulage, Train};
use crate::unites::{ABord, Dedans, EtapeCorps, Feu, Mobile, Ordre, Unite};
use crate::zombies::presence::Presence;
use piles::{A_CHANGER, Optiques, Prises};
use soins::{Bord, Endroit, Operation, Patient, hopitaux, operations, soigner};

/// Période de la mise à jour des jauges (ticks) : 1 s.
pub const PERIODE: u64 = crate::app::secondes(1);

/// Numéros consécutifs mis à jour au même tick : les membres d'un groupe, créés ensemble, se
/// suivent en mémoire et ont le plus souvent leur chef dans le même créneau.
const BLOC: u32 = 32; // analyse: autorise duree-en-ticks : un nombre de numéros d'unités, pas une durée

/// Tick de la période où la personne `numero` est mise à jour (`tick % PERIODE`) : par blocs de
/// numéros consécutifs ([`BLOC`]) répartis sur la seconde, pour que toute la charge ne tombe
/// pas sur un tick.
pub fn creneau(numero: u32) -> u64 {
    u64::from(numero / BLOC) % PERIODE
}
/// Période où une personne complète son inventaire au dépôt (ticks) : 10 s, un multiple de
/// [`PERIODE`].
const PERIODE_PLEIN: u64 = crate::app::secondes(10);
/// Période de la carte de risque sanitaire (ticks) : 1 min de jeu.
pub const PERIODE_CARTE: u64 = crate::app::secondes(60);
/// Tick de la carte dans sa période : à l'écart des autres tâches à la minute.
const PHASE_CARTE: u64 = crate::app::secondes(30);
/// Une arme qui a tiré (ou vu un zombie) depuis moins que cela : la personne est au combat (ticks).
const COMBAT: u64 = crate::app::secondes(10);
/// Sous cette vitesse lissée, une personne est à l'arrêt (m/s).
const ARRET: f32 = 0.2;
/// Distance de sa place de travail sous laquelle une personne travaille (m).
pub const AU_TRAVAIL: f32 = 3.0;
/// Côté d'une case de la carte de risque (m).
pub const CASE_RISQUE: f32 = 100.0;
/// Cases de la carte de risque par côté de tile.
pub const CASES_RISQUE: usize = 10;
/// Rayon où une personne en débandade cherche ce qui la menace (m).
const RAYON_MENACE: f32 = 150.0;
/// Bit des hôpitaux fixes dans le numéro d'hôpital (les autres : constructions).
const HOPITAL_FIXE: u32 = 1 << 31;

/// Blessure d'une personne (A-18).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blessure {
    /// Indemne.
    #[default]
    Aucune,
    /// Blessure légère : diminuée ; soignée (matériel médical), elle guérit au tick `gueri_au`
    /// (0 : pas encore soignée).
    Legere {
        /// Tick de la guérison, 0 tant qu'elle n'est pas soignée.
        gueri_au: u64,
    },
    /// Blessure grave : inapte ; elle meurt au tick `meurt_au` si elle n'est pas opérée.
    Grave {
        /// Tick de la mort sans opération.
        meurt_au: u64,
    },
    /// En cours d'opération dans l'hôpital `hopital` jusqu'au tick `fin`.
    Operee {
        /// Hôpital : numéro de la construction, ou rang du lieu | [`HOPITAL_FIXE`].
        hopital: u32,
        /// Fin de l'opération.
        fin: u64,
    },
    /// Opérée, inapte jusqu'au tick `fin` ; amputée, elle ne revient pas au combat.
    Convalescence {
        /// Fin de la convalescence.
        fin: u64,
        /// Amputée.
        amputee: bool,
    },
}

/// État de santé d'une personne : jauges, blessure, maladie, et leurs effets.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Sante {
    /// Fatigue, dans [0, 1].
    pub fatigue: f32,
    /// Moral, dans [0, 1].
    pub moral: f32,
    /// Faim, dans [0, 1].
    pub faim: f32,
    /// Soif, dans [0, 1].
    pub soif: f32,
    /// Usure psychologique, dans [0, 1].
    pub usure: f32,
    /// Expérience, dans [0, 1].
    pub experience: f32,
    /// Blessure.
    pub blessure: Blessure,
    /// Blessé psychique : secondes d'inaptitude qui restent à passer en tile sûre (0 : non).
    pub psychique: f32,
    /// Malade : `Some(0)` sans soin, `Some(t)` soigné, guéri au tick `t`.
    pub malade: Option<u64>,
    /// En débandade : le point où elle fuit.
    pub debandade: Option<Pos>,
    /// Blessé de guerre : amputé sans poste à l'arrière, inapte pour toujours.
    pub blesse_guerre: bool,
    /// Équipement contre le froid : [`VETEMENTS`], [`COUVERTURE`].
    pub equipement: u8,
    /// Tick jusqu'où le bois qu'elle a reçu chauffe son abri.
    pub chauffe: u64,
    /// Vivres, eau, soins et piles de son inventaire (D-05).
    pub provisions: Provisions,
    /// Sang reçu pour son opération (poches).
    pub sang: f32,
    /// Régiment, dont les traits s'appliquent.
    pub regiment: Option<IdRegiment>,
    /// Facteur de précision du tir (expérience, chef, blessure, maladie), recalculé chaque seconde.
    pub precision: f32,
    /// Facteur de vitesse (blessure, maladie), recalculé chaque seconde.
    pub vitesse: f32,
}

impl Sante {
    /// Personne fraîche au départ : reposée, nourrie, moral entier, sans expérience ni
    /// provisions.
    pub fn neuve(regiment: Option<IdRegiment>) -> Sante {
        Sante {
            fatigue: 0.0,
            moral: 1.0,
            faim: 0.0,
            soif: 0.0,
            usure: 0.0,
            experience: 0.0,
            blessure: Blessure::Aucune,
            psychique: 0.0,
            malade: None,
            debandade: None,
            blesse_guerre: false,
            equipement: 0,
            chauffe: 0,
            provisions: Provisions::default(),
            sang: 0.0,
            regiment,
            precision: 1.0,
            vitesse: 1.0,
        }
    }

    /// Inapte : blessé grave, opéré ou convalescent, blessé psychique, blessé de guerre.
    pub fn inapte(&self) -> bool {
        self.blesse_guerre
            || self.psychique > 0.0
            || matches!(
                self.blessure,
                Blessure::Grave { .. } | Blessure::Operee { .. } | Blessure::Convalescence { .. }
            )
    }

    /// Elle tire : apte, et pas en débandade.
    pub fn peut_tirer(&self) -> bool {
        !self.inapte() && self.debandade.is_none()
    }

    /// Elle travaille (chantier, corps) : apte, et pas en débandade.
    pub fn peut_travailler(&self) -> bool {
        self.peut_tirer()
    }

    /// Drapeaux de santé vus par le client (`S_*`).
    pub fn drapeaux(&self) -> u8 {
        let mut etat = 0;
        match self.blessure {
            Blessure::Aucune => {}
            Blessure::Legere { .. } => etat |= S_BLESSE,
            Blessure::Grave { .. } => etat |= S_GRAVE,
            Blessure::Operee { .. } => etat |= S_OPERE,
            Blessure::Convalescence { .. } => {}
        }
        if self.psychique > 0.0 {
            etat |= S_PSYCHIQUE;
        }
        if self.malade.is_some() {
            etat |= S_MALADE;
        }
        if self.debandade.is_some() {
            etat |= S_DEBANDADE;
        }
        if self.inapte() {
            etat |= S_INAPTE;
        }
        if self.blesse_guerre {
            etat |= S_BLESSE_GUERRE;
        }
        etat
    }

    /// État vu par le client ; `plein` : ses provisions au complet ([`plein`]).
    pub fn vue(&self, plein: &Provisions) -> SanteVue {
        let o = |x: f32| (x * 255.0).round().clamp(0.0, 255.0) as u8;
        SanteVue {
            fatigue: o(self.fatigue),
            moral: o(self.moral),
            faim: o(self.faim),
            soif: o(self.soif),
            usure: o(self.usure),
            experience: o(self.experience),
            etat: self.drapeaux(),
            provisions: self.provisions_vues(plein),
        }
    }

    /// Ce qui reste de chaque provision, en 1/255 du `plein` ; 255 s'il n'en emporte pas.
    fn provisions_vues(&self, plein: &Provisions) -> [u8; PROVISIONS_VUES] {
        let (p, q) = (&self.provisions, plein);
        let toutes = [
            (p.rations, q.rations),
            (p.eau, q.eau),
            (p.medicaments, q.medicaments),
            (p.materiel, q.materiel),
            (p.piles, q.piles),
        ];
        toutes.map(
            |(reste, plein)| {
                if plein > 0.0 { (reste / plein * 255.0).round().clamp(0.0, 255.0) as u8 } else { u8::MAX }
            },
        )
    }
}

/// Provisions qu'un type d'unité emporte au complet (D-05) ; aucune sans inventaire.
pub fn plein(ty: Option<&TypeUnite>) -> Provisions {
    ty.and_then(|t| t.inventaire).map(|i| i.provisions).unwrap_or_default()
}

/// Prend `q` d'une provision `reste` si elle y est, aux arrondis près : ce qu'on portait et ce que
/// donne un dépôt s'additionnent.
fn employer(reste: &mut f32, q: f32) -> bool {
    let assez = suffit(*reste, q);
    if assez {
        *reste = (*reste - q).max(0.0);
    }
    assez
}

/// Une provision `reste` suffit-elle pour en prendre `q`, aux arrondis près ?
fn suffit(reste: f32, q: f32) -> bool {
    reste >= q * 0.999
}

/// Une unité est morte, ou devenue zombie (phase Combat ou Nettoyage) : ses voisins la pleurent.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct UnitePerdue {
    /// Numéro.
    pub numero: u32,
    /// Sa formation (D-01).
    pub formation: u32,
    /// Rang dans sa formation (le plus petit des vivants commande).
    pub rang: u16,
    /// Où.
    pub pos: Pos,
}

/// Une personne blessée par un autre plugin (le souffle d'une explosion).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blesse {
    /// Numéro.
    pub unite: u32,
    /// Blessure grave.
    pub grave: bool,
}

/// Une personne meurt de ses blessures ou de maladie : le plugin des unités la retire.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deces {
    /// Numéro.
    pub unite: u32,
}

/// Un amputé prend un poste à l'arrière : le plugin des unités change son type.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reaffectation {
    /// Numéro.
    pub unite: u32,
    /// Nouveau type.
    pub genre: IdUnite,
}

/// Événements ponctuels en attente. Chaque personne lit, à sa mise à jour, ceux arrivés depuis
/// la précédente : les pertes et les éclats sont datés, et oubliés une période après leur
/// arrivée, quand tous les créneaux les ont lus ; les zombies abattus et les blessures sont à
/// une personne, et partent à son créneau.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct FileSante {
    /// Unités perdues : (tick, perte).
    pub pertes: Vec<(u64, UnitePerdue)>,
    /// Zombies abattus, par tireur.
    pub abattus: BTreeMap<u32, u32>,
    /// Blessures venues d'ailleurs : (unité, grave).
    pub blesses: Vec<(u32, bool)>,
    /// Éclats d'obus amis.
    pub eclats: Vec<Eclats>,
    /// Civils morts : (tick, combien et où).
    pub deuils: Vec<(u64, CivilsPerdus)>,
}

impl FileSante {
    /// Retire de la file ce qui n'est qu'aux personnes du créneau `creneau_du_tick` : leurs
    /// zombies abattus et leurs blessures (aussi ceux d'une unité sans santé, que personne ne
    /// lirait).
    fn prendre(&mut self, creneau_du_tick: u64) -> (BTreeMap<u32, u32>, Vec<(u32, bool)>) {
        let abattus = self.abattus.extract_if(.., |n, _| creneau(*n) == creneau_du_tick).collect();
        let blesses = self.blesses.extract_if(.., |(n, _)| creneau(*n) == creneau_du_tick).collect();
        (abattus, blesses)
    }

    /// Oublie les pertes et les éclats que tous les créneaux ont lus : arrivés une période ou
    /// plus avant le tick `t`.
    fn oublier(&mut self, t: u64) {
        self.pertes.retain(|(c, _)| c + PERIODE > t);
        self.eclats.retain(|e| e.tick + PERIODE > t);
        self.deuils.retain(|(c, _)| c + PERIODE > t);
    }
}

/// Des civils meurent, ou sont mordus (phases Combat et Logistique) : le moral des soldats qui sont là
/// en souffre (A-18, `civils.md`).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct CivilsPerdus {
    /// Où.
    pub pos: Pos,
    /// Combien.
    pub nombre: u16,
}

/// Éclats d'un obus ami qui a éclaté : ils blessent les fantassins proches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eclats {
    /// Tick de l'impact.
    pub tick: u64,
    /// Point d'impact.
    pub pos: Pos,
    /// Rayon d'effet (m).
    pub rayon: f32,
    /// Tirage propre à cet impact.
    pub tirage: u64,
}

/// Carte de risque sanitaire (A-17) : par tile active, une valeur par case de 100 m
/// (indice `j * 10 + i`), recalculée chaque minute.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct CarteSanitaire {
    /// Par tile.
    pub tiles: BTreeMap<TileId, Vec<f32>>,
}

impl CarteSanitaire {
    /// Risque local en `p` (sans le fond) ; 0 hors des tiles de la carte.
    pub fn en(&self, p: Pos) -> f32 {
        let Some(c) = case_risque(p.local) else { return 0.0 };
        self.tiles.get(&p.tile).and_then(|v| v.get(c)).copied().unwrap_or(0.0)
    }
}

/// Indice de la case de 100 m d'une position locale.
fn case_risque(local: [f32; 2]) -> Option<usize> {
    let (i, j) = ((local[0] + 500.0) / CASE_RISQUE, (local[1] + 500.0) / CASE_RISQUE);
    let g = CASES_RISQUE as f32;
    ((0.0..g).contains(&i) && (0.0..g).contains(&j)).then(|| j as usize * CASES_RISQUE + i as usize)
}

/// Registre des personnes (celles qui ont une [`Sante`]), tenu à jour à chaque tick
/// ([`inscrire`]) : un index secondaire, comme dans une base de données, pour trouver sans tout
/// parcourir les personnes d'un créneau, les membres d'une formation et les infirmiers. Tiré
/// de l'état, jamais sauvé : la reprise le reconstruit. Une entité inscrite peut avoir disparu
/// depuis (elle sort du registre au tick suivant) : qui le lit vérifie qu'elle existe.
#[derive(Resource, Debug, Default)]
pub struct Registre {
    /// Personnes de chaque créneau, par numéro croissant : lues d'affilée à chaque tick,
    /// rarement changées.
    creneaux: [Vec<(u32, Entity)>; PERIODE as usize],
    /// Membres de chaque formation : (rang, numéro, entité), triés (lu, jamais parcouru dans
    /// son ensemble : une table de hachage suffit).
    formations: HashMap<u32, Vec<(u16, u32, Entity)>>,
    /// Infirmiers, par numéro.
    infirmiers: BTreeMap<u32, Entity>,
    /// Inscription de chaque entité : (numéro, formation, rang).
    entites: HashMap<Entity, (u32, u32, u16)>,
}

impl Registre {
    /// Inscrit (ou réinscrit) la personne `e`.
    fn inscrire(&mut self, e: Entity, u: &Unite, infirmier: bool) {
        self.retirer(e);
        let c = &mut self.creneaux[creneau(u.numero) as usize];
        match c.binary_search_by_key(&u.numero, |x| x.0) {
            Ok(k) => c[k].1 = e,
            Err(k) => c.insert(k, (u.numero, e)),
        }
        let membres = self.formations.entry(u.formation).or_default();
        let k = membres.partition_point(|&(rang, numero, _)| (rang, numero) < (u.rang, u.numero));
        membres.insert(k, (u.rang, u.numero, e));
        if infirmier {
            self.infirmiers.insert(u.numero, e);
        }
        self.entites.insert(e, (u.numero, u.formation, u.rang));
    }

    /// Retire la personne `e`.
    fn retirer(&mut self, e: Entity) {
        let Some((numero, formation, rang)) = self.entites.remove(&e) else { return };
        let c = &mut self.creneaux[creneau(numero) as usize];
        if let Ok(k) = c.binary_search_by_key(&numero, |x| x.0) {
            c.remove(k);
        }
        if let Some(m) = self.formations.get_mut(&formation) {
            m.retain(|x| (x.0, x.1) != (rang, numero));
            if m.is_empty() {
                self.formations.remove(&formation);
            }
        }
        self.infirmiers.remove(&numero);
    }

    /// Personnes du créneau `c`, par numéro.
    fn du_creneau(&self, c: u64) -> &[(u32, Entity)] {
        &self.creneaux[(c % PERIODE) as usize]
    }

    /// Membres de la formation `f` : (rang, numéro, entité), par rang.
    fn membres(&self, f: u32) -> impl Iterator<Item = (u16, u32, Entity)> + '_ {
        self.formations.get(&f).into_iter().flatten().copied()
    }
}

/// Opérations des patients du créneau de ce tick, par leur numéro.
#[derive(Resource, Debug, Clone, Default)]
pub struct Affectations(pub BTreeMap<u32, Operation>);

/// Mise à jour des jauges : qui lit l'état de santé à jour se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MiseAJour;

/// Demandes des personnes aux dépôts (phase Logistique, avant [`Service`]) : les dernières du tick, sauf
/// celles des colons.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Demandes;

/// Collecte des événements : après les pertes de ce tick.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Collecte;

/// Plugin de la santé.
pub struct SantePlugin;

impl Plugin for SantePlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_composant::<Unite, Sante>("sante")
            .inscrire_ressource::<FileSante>("sante.file")
            .inscrire_ressource::<CarteSanitaire>("sante.carte")
            .inscrire_ressource::<abris::Loges>("sante.loges");
        app.init_resource::<FileSante>()
            .init_resource::<CarteSanitaire>()
            .init_resource::<abris::Loges>()
            .init_resource::<Affectations>()
            .init_resource::<Registre>()
            .add_message::<UnitePerdue>()
            .add_message::<CivilsPerdus>()
            .add_message::<Blesse>()
            .add_message::<Deces>()
            .add_message::<Reaffectation>()
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(crate::unites::Deploiement))
            .add_systems(FixedUpdate, cartographier.in_set(Phase::Perception))
            .add_systems(FixedUpdate, abris::loger.in_set(Phase::Perception))
            .add_systems(FixedUpdate, inscrire.in_set(Phase::Logistique).before(demander))
            .add_systems(
                FixedUpdate,
                demander
                    .in_set(Phase::Logistique)
                    .in_set(Demandes)
                    .after(crate::vehicules::PleinsVehicules)
                    .after(crate::unites::combat::demander_munitions)
                    .after(crate::constructions::DemandesChantiers)
                    .after(crate::energie::DemandesDesLieux)
                    .before(Service),
            )
            .add_systems(
                FixedUpdate,
                mettre_a_jour
                    .in_set(Phase::Logistique)
                    .after(Service)
                    .after(crate::constructions::Travaux)
                    .after(crate::unites::combat::recevoir_munitions)
                    .after(crate::energie::MiseEnMarche)
                    .in_set(MiseAJour),
            )
            .add_systems(
                FixedUpdate,
                collecter
                    .in_set(Phase::Nettoyage)
                    .in_set(Collecte)
                    .after(crate::unites::Pertes)
                    .after(crate::unites::Deceder),
            );
    }
}

/// Une santé neuve aux fantassins qui viennent d'être déployés (pas aux véhicules).
fn equiper(
    catalogue: Res<Catalogue>,
    organigramme: Res<crate::commandement::Organigramme>,
    nouveaux: Query<(Entity, &Unite), Without<Sante>>,
    mut commands: Commands,
) {
    for (e, u) in &nouveaux {
        if let Some(t) = catalogue.unite(u.genre).filter(|t| t.vehicule.is_none()) {
            let regiment = organigramme.regiment(u.formation);
            let mut s = Sante::neuve(regiment);
            // Expérience au départ : celle des forces spéciales.
            s.experience = t.experience;
            s.provisions = plein(Some(t));
            commands.entity(e).insert(s);
        }
    }
}

/// Personnes nouvelles, ou dont la formation, le rang ou le type ont changé.
type Changees = (With<Sante>, Or<(Added<Sante>, Changed<Unite>)>);

/// Tient le registre à jour (phase Logistique) : personnes nouvelles ou changées (formation,
/// rang, type), retirées. Les formations changent en phase Entrées, les personnes arrivent en
/// phase Tiles : le registre les voit au tick même.
fn inscrire(
    catalogue: Res<Catalogue>,
    changees: Query<(Entity, &Unite), Changees>,
    mut retirees: RemovedComponents<Sante>,
    mut registre: ResMut<Registre>,
) {
    for e in retirees.read() {
        registre.retirer(e);
    }
    for (e, u) in &changees {
        registre.inscrire(e, u, catalogue.unite(u.genre).is_some_and(|t| t.infirmier));
    }
}

/// Met en file les événements de ce tick : pertes, civils morts, zombies abattus, blessures, éclats.
fn collecter(
    (mut pertes, mut deuils): (MessageReader<UnitePerdue>, MessageReader<CivilsPerdus>),
    mut abattus: MessageReader<crate::unites::Abattu>,
    mut blesses: MessageReader<Blesse>,
    mut impacts: MessageReader<crate::unites::combat::Impact>,
    tick: Res<Tick>,
    mut file: ResMut<FileSante>,
) {
    let f = &mut *file;
    for p in pertes.read() {
        f.pertes.push((tick.0, *p));
    }
    f.deuils.extend(deuils.read().map(|d| (tick.0, *d)));
    for a in abattus.read() {
        *f.abattus.entry(a.tireur).or_insert(0) += 1;
    }
    for b in blesses.read() {
        f.blesses.push((b.unite, b.grave));
    }
    // Obus de tir direct qui éclatent : à leur arrivée, pas à leur départ.
    for (k, i) in impacts.read().enumerate() {
        f.eclats.push(Eclats { tick: tick.0, pos: i.pos, rayon: i.rayon, tirage: hash3(tick.0, k as u64, 0x45_434c) });
    }
}

/// Recalcule la carte de risque sanitaire, une fois par minute : corps au sol et en tas
/// (dépôts) dans chaque case de 100 m des tiles actives, puis un léger flou.
fn cartographier(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    corps: Res<Corps>,
    depots: Query<&Depot>,
    mut carte: ResMut<CarteSanitaire>,
) {
    if tick.0 % PERIODE_CARTE != PHASE_CARTE {
        return;
    }
    let Some(r) = catalogue.sante().copied() else { return };
    let mut tiles: BTreeMap<TileId, Vec<f32>> = BTreeMap::new();
    let n = CASES_RISQUE * CASES_RISQUE;
    let rapport = (CASE_RISQUE / CASE_CORPS) as usize;
    for &t in actives.0.keys() {
        let mut v = vec![0.0f32; n];
        if let Some(c) = corps.tiles.get(&t) {
            for (&k, &nombre) in &c.cases {
                let (i, j) = (usize::from(k) % CASES_CORPS, usize::from(k) / CASES_CORPS);
                v[(j / rapport) * CASES_RISQUE + i / rapport] += f32::from(nombre);
            }
        }
        tiles.insert(t, v);
    }
    let mut liste: Vec<&Depot> = depots.iter().collect();
    liste.sort_unstable_by_key(|d| d.numero);
    for d in liste {
        let q = d.quantite(r.corps);
        if q > 0.0
            && let (Some(v), Some(c)) = (tiles.get_mut(&d.pos.tile), case_risque(d.pos.local))
        {
            v[c] += q;
        }
    }
    let f = r.flou;
    for v in tiles.values_mut() {
        let brut: Vec<f32> = v.iter().map(|x| x * r.risque_corps).collect();
        for j in 0..CASES_RISQUE {
            for i in 0..CASES_RISQUE {
                let k = j * CASES_RISQUE + i;
                let mut x = brut[k] * (1.0 - 4.0 * f);
                for (di, dj) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let (a, b) = (i as i32 + di, j as i32 + dj);
                    if (0..CASES_RISQUE as i32).contains(&a) && (0..CASES_RISQUE as i32).contains(&b) {
                        x += f * brut[b as usize * CASES_RISQUE + a as usize];
                    }
                }
                v[k] = x.max(0.0);
            }
        }
    }
    if carte.tiles != tiles {
        carte.tiles = tiles;
    }
}

/// Ce que les personnes du créneau de ce tick demandent aux dépôts : de quoi compléter leur
/// inventaire ([`manque`]), équipement contre le froid ; et celles d'entre elles choisies pour
/// une opération ([`operations`]).
#[allow(clippy::too_many_arguments)]
fn demander(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (meteo, horloge): (Res<Meteo>, Res<Horloge>),
    courant: Courant,
    constructions: Query<&Construction>,
    (registre, loges): (Res<Registre>, Res<abris::Loges>),
    personnes: Query<(&Unite, &Mobile, &Sante, Has<Dedans>)>,
    a_bord: Bord,
    mut affectations: ResMut<Affectations>,
    mut demandes: MessageWriter<Demande>,
) {
    affectations.0.clear();
    let Some(r) = catalogue.sante().copied() else { return };
    let creneau_du_tick = tick.0 % PERIODE;
    // Au sol seulement : à bord, rien à demander.
    let du_creneau = registre.du_creneau(creneau_du_tick);
    let liste: Vec<_> = du_creneau.iter().filter_map(|&(_, e)| personnes.get(e).ok()).collect();
    let grave = liste.iter().any(|(.., s, _)| matches!(s.blessure, Blessure::Grave { .. }));
    if grave || a_bord.grave(du_creneau) {
        let infirmiers = registre.infirmiers.values().filter_map(|&e| personnes.get(e).ok());
        let soignants: Vec<Pos> = infirmiers.filter(|(.., s, _)| s.peut_travailler()).map(|(_, m, ..)| m.pos).collect();
        let mut ouverts = hopitaux(&catalogue, &r, &courant, &soignants, &constructions);
        ouverts.extend(a_bord.hopitaux(&catalogue));
        let au_sol = personnes.iter().map(|(u, m, s, _)| (u.numero, Endroit::Sol(m.pos), s.blessure));
        affectations.0 = operations(&ouverts, au_sol.chain(a_bord.blesses()), creneau_du_tick);
    }
    let heure = horloge.heure(tick.0);
    let complete = tick.0 % PERIODE_PLEIN < PERIODE;
    let mut d = |u: &Unite, pos: Pos, ressource: IdRessource, quantite: f32| {
        if quantite > 0.0 {
            demandes.write(Demande {
                demandeur: Demandeur::Unite(u.numero),
                portee: 0.0,
                pos,
                ressource,
                secours: None,
                quantite,
            });
        }
    };
    let chaud = catalogue.repas_chaud();
    for (u, m, s, dedans) in liste {
        let logee = loges.0.contains_key(&u.numero);
        if let Some(x) = cuisine::commander(&r, chaud, logee, s) {
            d(u, m.pos, x.ressource, x.quantite);
        }
        if froid_brut(&r, meteo.au_point(m.pos, heure)) > 0.0 {
            if s.equipement & VETEMENTS == 0 {
                d(u, m.pos, r.vetements, 1.0);
            }
            if s.equipement & COUVERTURE == 0 {
                d(u, m.pos, r.couvertures, 1.0);
            }
            // Sa part du feu, pour une heure.
            if s.chauffe <= tick.0 && (dedans || logee) {
                d(u, m.pos, r.bois, r.bois_par_heure);
            }
        }
        let operation = affectations.0.get(&u.numero);
        let depot = operation.and_then(Operation::depot);
        let (cout, sang) = operation.map(|x| x.cout(&r)).unwrap_or_default();
        d(u, depot.unwrap_or(m.pos), r.sang, sang - s.sang);
        let vide = Provisions::default();
        let emporte = if complete { plein(catalogue.unite(u.genre)) } else { vide };
        let Some(repas) = catalogue.unite(u.genre).and_then(|t| catalogue.repas(t)) else { continue };
        for (k, (ressource, q)) in manque(&r, s, &emporte, &cout).par_ressource(&r, repas).into_iter().enumerate() {
            // L'opération puise son eau et ses soins au dépôt de l'hôpital.
            let pos = depot.filter(|_| (1..=3).contains(&k)).unwrap_or(m.pos);
            d(u, pos, ressource, q);
        }
    }
}

/// Ce qui manque à l'inventaire d'une personne : de quoi avoir `plein`, ou au moins ce dont elle a
/// besoin tout de suite (une ration, une prise d'eau, les soins de son état, ce que coûte son `operation`).
fn manque(r: &ReglesSante, s: &Sante, plein: &Provisions, operation: &Provisions) -> Provisions {
    let si = |oui: bool, q: f32| if oui { q } else { 0.0 };
    let besoin = Provisions {
        rations: si(s.faim > r.seuil_vivres, 1.0),
        eau: si(s.soif > r.seuil_vivres, r.eau_par_prise) + operation.eau,
        medicaments: si(s.malade == Some(0), r.medicaments_maladie) + operation.medicaments,
        materiel: si(s.blessure == (Blessure::Legere { gueri_au: 0 }), r.materiel_legere) + operation.materiel,
        piles: 0.0,
    };
    let reste = |plein: f32, besoin: f32, porte: f32| (plein.max(besoin) - porte).max(0.0);
    let p = &s.provisions;
    Provisions {
        rations: reste(plein.rations, besoin.rations, p.rations),
        eau: reste(plein.eau, besoin.eau, p.eau),
        medicaments: reste(plein.medicaments, besoin.medicaments, p.medicaments),
        materiel: reste(plein.materiel, besoin.materiel, p.materiel),
        // On ne change pas des piles à peine entamées.
        piles: si(p.piles < plein.piles * A_CHANGER, plein.piles - p.piles),
    }
}

/// Aléa uniforme dans [0, 1[ pour l'unité `numero` au tick `t`, tirage `sel`.
fn alea(graine: u64, numero: u32, t: u64, sel: u64) -> f32 {
    uniform(hash3(graine ^ u64::from(numero) << 32, t, sel))
}

/// Ajoute à une jauge, bornée à [0, 1].
fn jauge(x: &mut f32, d: f32) {
    *x = (*x + d).clamp(0.0, 1.0);
}

/// Une nouvelle blessure : grave avec la part du catalogue ; une blessure grave en cours le
/// reste, une légère peut s'aggraver.
fn blesser(s: &mut Sante, r: &ReglesSante, grave: bool, t: u64) {
    match (s.blessure, grave) {
        (Blessure::Aucune | Blessure::Legere { .. } | Blessure::Convalescence { .. }, true) => {
            s.blessure = Blessure::Grave { meurt_au: t + crate::app::ticks_de(r.delai_chirurgie) };
        }
        (Blessure::Aucune, false) => s.blessure = Blessure::Legere { gueri_au: 0 },
        _ => {}
    }
}

/// Durée d'une période (s).
const DT: f32 = PERIODE as f32 / beta1_common::protocol::TICKS_PER_SECOND as f32;
/// Durée d'une période (h) : les taux du catalogue sont par heure.
const H: f32 = DT / HEURE;

/// Chef de chaque formation des personnes du créneau (D-01 : le plus petit rang des vivants ; un
/// chef tué est remplacé par le suivant) : (rang, numéro, position au sol).
type Chefs = BTreeMap<u32, (u16, u32, Option<Pos>)>;

/// Véhicules, aéronefs et navires qui portent des personnes du créneau.
#[derive(Debug, Default)]
struct Transports {
    /// Véhicules terrestres en marche : leurs passagers risquent l'accident.
    en_marche: BTreeSet<u32>,
    /// Aéronefs : pas d'accident.
    volants: BTreeSet<u32>,
    /// Ce qui nourrit ses passagers : les navires, sauf les engins de débarquement, et les véhicules à leur bord.
    nourriciers: BTreeSet<u32>,
}

/// Ce que la mise à jour d'une personne sait du monde, à ce tick.
struct Contexte<'a, 'w, 's> {
    /// Règles de santé.
    r: ReglesSante,
    /// Catalogue.
    catalogue: &'a Catalogue,
    /// Tick.
    t: u64,
    /// Graine du scénario, pour le hasard.
    graine: u64,
    /// Heure (ms UTC), pour la météo.
    heure: i64,
    /// Météo.
    meteo: &'a Meteo,
    /// Carte de risque sanitaire.
    carte: &'a CarteSanitaire,
    /// Zombies autour d'elles.
    presence: &'a Presence<'w, 's>,
    /// Livraisons de ce tick, par (demandeur, ressource).
    recues: BTreeMap<(u32, IdRessource), f32>,
    /// Opérations choisies à ce tick.
    affectations: &'a Affectations,
    /// Pertes et éclats en attente.
    file: &'a FileSante,
    /// Zombies abattus par les personnes du créneau, par tireur.
    abattus: BTreeMap<u32, u32>,
    /// Blessures venues d'ailleurs des personnes du créneau : (unité, grave).
    blesses: Vec<(u32, bool)>,
    /// Chef de chaque formation.
    chefs: Chefs,
    /// Ce qui porte les personnes du créneau.
    transports: Transports,
    /// Ce que pèse sur le moral chaque site de traitement des corps, par numéro.
    sites: BTreeMap<u32, f32>,
}

impl Contexte<'_, '_, '_> {
    /// Aléa uniforme dans [0, 1[ pour l'unité `numero` à ce tick, tirage `sel`.
    fn alea(&self, numero: u32, sel: u64) -> f32 {
        alea(self.graine, numero, self.t, sel)
    }

    /// Le chef de sa formation, s'il n'est pas elle, est vivant et à portée.
    fn chef_a_portee(&self, u: &Unite, pos: Option<Pos>) -> bool {
        self.chef(u.formation).is_some_and(|(_, n, c)| {
            n != u.numero && c.zip(pos).is_some_and(|(c, p)| c.distance(p) <= self.r.rayon_chef)
        })
    }

    /// Chef de la formation `f`, une formation de personnes du créneau.
    fn chef(&self, f: u32) -> Option<(u16, u32, Option<Pos>)> {
        self.chefs.get(&f).copied()
    }
}

/// Ce que fait une personne à cette mise à jour.
#[derive(Debug, Clone, Copy)]
struct Activite {
    /// Position au sol.
    pos: Option<Pos>,
    /// Véhicule, aéronef ou navire qui la porte.
    a_bord: Option<u32>,
    /// Elle est à l'abri : dans un bâtiment, une tente, un abri modulaire ([`abris`]).
    logee: bool,
    /// À l'arrêt.
    arret: bool,
    /// Elle court.
    course: bool,
    /// Au combat : une arme qui a tiré (ou vu un zombie) depuis peu.
    combat: bool,
    /// À sa place sur un chantier.
    chantier: bool,
    /// Elle manipule des corps.
    corps: Option<Corvee>,
    /// Elle travaille : à sa place, et apte.
    travail: bool,
}

impl Activite {
    /// L'activité à ce tick de la personne lue `l`, de santé `s`.
    fn de(t: u64, ty: &TypeUnite, l: &Lue, s: &Sante) -> Activite {
        let vitesse = l.mobile.map_or(0.0, |m| m.vitesse[0].hypot(m.vitesse[1]));
        Activite {
            pos: l.mobile.map(|m| m.pos),
            a_bord: l.a_bord,
            logee: l.logee,
            arret: vitesse < ARRET,
            course: vitesse > ty.vitesse_marche * 1.2,
            combat: l.dernier > 0 && t.saturating_sub(l.dernier) < COMBAT,
            chantier: l.chantier,
            corps: l.corps,
            travail: (l.chantier || l.corps.is_some()) && s.peut_travailler(),
        }
    }

    /// Au repos : à l'arrêt ou à bord.
    fn au_repos(&self) -> bool {
        self.arret || self.a_bord.is_some()
    }

    /// Au repos dans une tile sûre, hors de tout combat.
    fn en_lieu_sur(&self, presence: &Presence) -> bool {
        self.au_repos() && !self.combat && self.pos.is_some_and(|p| presence.sure(p.tile))
    }
}

/// À sa place sur un chantier ; auprès des corps, et le site où elle les porte : d'après son ordre et
/// sa position au sol.
fn au_travail(ordre: &Ordre, pos: Option<Pos>) -> (bool, Option<Corvee>) {
    let Some(p) = pos else { return (false, None) };
    let ici = |b: Option<Pos>| b.is_some_and(|b| p.distance(b) < AU_TRAVAIL);
    match *ordre {
        Ordre::Batir { chantier: Some(_), but, .. } => (ici(but), None),
        Ordre::Decontaminer { but, .. } => (false, ici(but).then_some(Corvee { site: None })),
        // Porter un corps, c'est encore le manipuler.
        Ordre::TraiterCorps { site, etape, but, .. } => {
            let la = etape == EtapeCorps::Porte || (etape == EtapeCorps::Cherche && ici(but));
            (false, la.then_some(Corvee { site: Some(site) }))
        }
        _ => (false, None),
    }
}

/// Une personne manipule des corps (A-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Corvee {
    /// Incinérateur ou fosse commune où elle les porte (son numéro) ; `None` : au tas de la zone
    /// qu'elle décontamine.
    site: Option<u32>,
}

/// Ce que pèse sur le moral chaque site de traitement où travaille une des personnes `lues`
/// ([`beta1_common::catalogue::Traitement::moral`]).
fn poids_des_sites(catalogue: &Catalogue, constructions: &Query<&Construction>, lues: &[Lue]) -> BTreeMap<u32, f32> {
    let sites: BTreeSet<u32> = lues.iter().filter_map(|l| l.corps?.site).collect();
    if sites.is_empty() {
        return BTreeMap::new();
    }
    let traitement = |c: &Construction| catalogue.construction(c.genre)?.traitement;
    let siens = constructions.iter().filter(|c| sites.contains(&c.numero));
    siens.filter_map(|c| Some((c.numero, traitement(c)?.moral))).collect()
}

/// Ce que le plugin des unités doit faire d'une personne mise à jour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Suite {
    /// Elle meurt de ses blessures ou de maladie.
    mort: bool,
    /// Amputée, elle prend ce poste à l'arrière.
    reaffectation: Option<IdUnite>,
}

/// Ce qui peut porter une personne : véhicules (sans santé), aéronefs, navires, trains.
type Porteurs<'w, 's> = (
    Query<'w, 's, (&'static Unite, &'static Mobile), Without<Sante>>,
    Query<'w, 's, &'static Aeronef>,
    Query<'w, 's, &'static crate::navires::Navire>,
    Query<'w, 's, (&'static Unite, &'static ABord), Without<Sante>>,
    Query<'w, 's, (&'static Train, &'static Roulage)>,
);

/// Ce que la santé lit d'une personne, en plus d'elle.
type Personne = (
    Entity,
    &'static Unite,
    Option<&'static Mobile>,
    Option<&'static ABord>,
    Has<Dedans>,
    &'static Ordre,
    Option<&'static Feu>,
    &'static mut Sante,
);

/// Mise à jour des jauges des personnes du créneau de ce tick ([`creneau`]), par numéro
/// croissant : chacune une fois par seconde.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn mettre_a_jour(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    (meteo, horloge, carte): (Res<Meteo>, Res<Horloge>, Res<CarteSanitaire>),
    (presence, constructions): (Presence, Query<&Construction>),
    transports: Porteurs,
    (registre, affectations, loges): (Res<Registre>, Res<Affectations>, Res<abris::Loges>),
    mut livraisons: MessageReader<Livraison>,
    mut file: ResMut<FileSante>,
    mut personnes: Query<Personne>,
    (mut deces, mut reaffectations): (MessageWriter<Deces>, MessageWriter<Reaffectation>),
    prises: Prises,
) {
    let recues = crate::logistique::livrees(livraisons.read());
    let t = tick.0;
    let (abattus, blesses) = file.prendre(t % PERIODE);
    if let Some(r) = catalogue.sante().copied() {
        let mut lues = lire(&personnes, registre.du_creneau(t % PERIODE), &loges);
        let chefs = chefs(&registre, &personnes, &lues, &file.pertes);
        soigner(&r, &registre, &mut personnes, &mut lues);
        let portes: BTreeSet<u32> = lues.iter().filter_map(|l| l.a_bord).collect();
        let c = Contexte {
            r,
            catalogue: &catalogue,
            t,
            graine: scenario.0.as_ref().map_or(0, |s| s.graine),
            heure: horloge.heure(t),
            meteo: &meteo,
            carte: &carte,
            presence: &presence,
            recues,
            affectations: &affectations,
            file: &file,
            abattus,
            blesses,
            chefs,
            transports: porteurs(&catalogue, &portes, &transports),
            sites: poids_des_sites(&catalogue, &constructions, &lues),
        };
        let mut optiques = Optiques::new(r, Ciel::new(t, &horloge, &meteo), prises);
        for l in &lues {
            let (u, mut s) = (&l.unite, l.sante);
            if let Some(ty) = catalogue.unite(u.genre) {
                let a = Activite::de(t, ty, l, &s);
                let suite = une_personne(&c, u, ty, &a, &mut s);
                s.provisions.piles = optiques.suivre(ty, &a, a.en_lieu_sur(&presence), s.provisions.piles);
                if let Some(genre) = suite.reaffectation {
                    reaffectations.write(Reaffectation { unite: u.numero, genre });
                }
                if suite.mort {
                    deces.write(Deces { unite: u.numero });
                }
            }
            // La plupart, à bord d'un navire, ne changent pas d'une seconde à l'autre.
            if (l.soignee || s != l.sante)
                && let Ok((.., mut sante)) = personnes.get_mut(l.entite)
            {
                *sante = s;
            }
        }
    }
    file.oublier(t);
}

/// Ce que la mise à jour lit de chaque personne du créneau, en une fois et d'affilée : lus un
/// par un au fil du calcul, les composants d'une personne coûtent un défaut de cache chacun, lus
/// d'affilée ils se recouvrent. Les chefs, les soins, les véhicules et la mise à jour ne lisent
/// plus qu'elle ; seules les santés qui changent sont écrites.
#[derive(Debug, Clone, Copy)]
struct Lue {
    /// Entité.
    entite: Entity,
    /// Identité.
    unite: Unite,
    /// Position et mouvement, au sol ou sans véhicule.
    mobile: Option<Mobile>,
    /// Véhicule, aéronef ou navire qui la porte.
    a_bord: Option<u32>,
    /// Elle est à l'abri : dans un bâtiment, une tente, un abri modulaire ([`abris`]).
    logee: bool,
    /// À sa place sur un chantier ([`au_travail`]).
    chantier: bool,
    /// Elle manipule des corps ([`au_travail`]).
    corps: Option<Corvee>,
    /// Tick du dernier coup ou contact de ses armes (0 : jamais, ou sans arme).
    dernier: u64,
    /// Santé, telle que lue puis soignée ([`soigner`]).
    sante: Sante,
    /// Les soins ont changé sa santé : à écrire.
    soignee: bool,
}

impl Lue {
    /// Ce que les soins savent d'elle.
    fn patient(&self) -> Patient {
        Patient {
            pos: self.mobile.filter(|_| self.a_bord.is_none()).map(|m| m.pos),
            materiel: self.sante.provisions.materiel,
            blessure: self.sante.blessure,
        }
    }
}

/// Lit les personnes du créneau (`du_creneau`, par numéro) qui existent encore.
fn lire(personnes: &Query<Personne>, du_creneau: &[(u32, Entity)], loges: &abris::Loges) -> Vec<Lue> {
    du_creneau
        .iter()
        .filter_map(|&(_, e)| personnes.get(e).ok())
        .map(|(e, u, m, a_bord, dedans, ordre, feu, s)| {
            let (chantier, corps) = au_travail(ordre, m.map(|m| m.pos));
            Lue {
                entite: e,
                unite: *u,
                mobile: m.copied(),
                a_bord: a_bord.map(|b| b.vehicule),
                logee: dedans || loges.0.contains_key(&u.numero),
                chantier,
                corps,
                dernier: feu.map_or(0, Feu::dernier),
                sante: *s,
                soignee: false,
            }
        })
        .collect()
}

/// Chef de chaque formation des personnes du créneau (`lues`) dont on lira le chef : celles au
/// sol (chef à portée), celles d'une formation qui a perdu quelqu'un (`pertes`). Le premier
/// vivant de ses membres, par rang (D-01) ; il est le plus souvent du créneau, et déjà lu.
fn chefs(registre: &Registre, personnes: &Query<Personne>, lues: &[Lue], pertes: &[(u64, UnitePerdue)]) -> Chefs {
    let mut chefs = Chefs::new();
    let mut precedente = None;
    let utile = |l: &&Lue| l.mobile.is_some() || pertes.iter().any(|(_, p)| p.formation == l.unite.formation);
    for l in lues.iter().filter(utile) {
        let f = l.unite.formation;
        // Les membres d'une formation se suivent le plus souvent.
        if precedente.replace(f) == Some(f) || chefs.contains_key(&f) {
            continue;
        }
        let chef = registre.membres(f).find_map(|(rang, numero, e)| {
            let pos = match lues.binary_search_by_key(&numero, |x| x.unite.numero) {
                Ok(k) => lues[k].mobile.map(|m| m.pos),
                Err(_) => personnes.get(e).ok()?.2.map(|m| m.pos),
            };
            Some((rang, numero, pos))
        });
        if let Some(c) = chef {
            chefs.insert(f, c);
        }
    }
    chefs
}

/// Ce que la santé sait des véhicules `portes`, qui portent des personnes du créneau.
fn porteurs(
    catalogue: &Catalogue,
    portes: &BTreeSet<u32>,
    (vehicules, aeronefs, navires, embarques, trains): &Porteurs,
) -> Transports {
    if portes.is_empty() {
        return Transports::default();
    }
    let nourrit = |n: &&crate::navires::Navire| catalogue.navire(n.genre).is_some_and(|t| !t.embarcation);
    let mut nourriciers: BTreeSet<u32> = navires.iter().filter(nourrit).map(|n| n.numero).collect();
    // Qui est dans un véhicule à bord mange à bord.
    let dedans = embarques.iter().filter(|(u, b)| portes.contains(&u.numero) && nourriciers.contains(&b.vehicule));
    let dedans: Vec<u32> = dedans.map(|(u, _)| u.numero).collect();
    nourriciers.extend(dedans);
    Transports {
        en_marche: vehicules
            .iter()
            .filter(|(u, m)| portes.contains(&u.numero) && m.vitesse[0].hypot(m.vitesse[1]) >= ARRET)
            .map(|(u, _)| u.numero)
            .chain(trains.iter().filter(|(_, r)| r.vitesse >= ARRET).map(|(n, _)| n.numero))
            .collect(),
        volants: aeronefs.iter().filter(|a| portes.contains(&a.numero)).map(|a| a.numero).collect(),
        nourriciers,
    }
}

/// Met à jour une personne `s`, d'après ce qu'elle fait (`a`).
fn une_personne(c: &Contexte, u: &Unite, ty: &TypeUnite, a: &Activite, s: &mut Sante) -> Suite {
    let r = &c.r;
    let regiment = s.regiment.and_then(|x| c.catalogue.regiment(x));
    let (trait_moral, trait_debandade) = regiment.map_or((1.0, 1.0), |x| (x.moral, x.debandade));
    let resistance = 1.0 - r.resistance_xp * s.experience;
    recevoir(c, u.numero, (c.catalogue.repas(ty), a.logee), s);
    let (froid, chaleur) = abris::temps(c, u.numero, a, s);
    let pressant = besoins(c, a, chaleur, &plein(Some(ty)), s);
    let chef = c.chef_a_portee(u, a.pos);
    // Moral et usure : les pertes de ce qui s'est passé.
    let (mut moral, mut usure) = (0.0f32, 0.0f32);
    if a.combat {
        moral -= r.moral_combat_par_heure * H;
        usure += r.usure_combat_par_heure * H;
    }
    if pressant {
        moral -= r.moral_besoins_par_heure * H;
    }
    if let Some(x) = a.corps.filter(|_| s.peut_travailler()) {
        // Brûler les corps pèse plus que les mettre en terre (A-16) ; personne ne s'y habitue.
        let poids = x.site.and_then(|n| c.sites.get(&n)).copied().unwrap_or(1.0);
        moral -= r.moral_corps_par_heure * poids * H;
        usure += r.usure_corps_par_heure * H;
    }
    (moral, usure) = pertes(c, u, a.pos, (moral, usure));
    moral *= trait_moral;
    if !a.combat && !pressant {
        moral += r.moral_repos_par_heure * H;
        if chef {
            moral += r.moral_chef_par_heure * H;
        }
    }
    jauge(&mut s.moral, moral);
    // Repos en tile sûre : l'usure baisse, le blessé psychique guérit.
    let sure = a.en_lieu_sur(c.presence);
    if sure {
        usure -= r.usure_repos_par_heure * H;
    }
    jauge(&mut s.usure, if usure > 0.0 { usure * resistance } else { usure });
    psychique(c, u.numero, sure, s);
    // Expérience : au combat, au travail.
    let mut xp = 0.0;
    if a.combat {
        xp += r.xp_combat_par_heure * H;
    }
    if a.travail {
        xp += r.xp_travail_par_heure * H;
    }
    xp += r.xp_abattu * c.abattus.get(&u.numero).copied().unwrap_or(0) as f32;
    jauge(&mut s.experience, xp);
    blessures(c, u.numero, a, s);
    let mut suite = suites_des_blessures(c, u.numero, ty, s);
    suite.mort = maladie(c, u, ty, (a, froid), suite.mort, s);
    debandade(c, u.numero, a.pos, r.seuil_debandade * trait_debandade, s);
    effets(r, chef, s);
    suite
}

/// Livraisons reçues à ce tick, rangées dans son inventaire (ce qu'elle mange, en `repas`), ou mangées chaudes si elle est
/// `logee` ; équipement contre le froid.
fn recevoir(c: &Contexte, numero: u32, (repas, logee): (Option<Repas>, bool), s: &mut Sante) {
    let r = &c.r;
    let recu = |ressource: IdRessource| c.recues.get(&(numero, ressource)).copied();
    if recu(r.vetements).is_some_and(|q| q >= 1.0) {
        s.equipement |= VETEMENTS;
    }
    if recu(r.couvertures).is_some_and(|q| q >= 1.0) {
        s.equipement |= COUVERTURE;
    }
    if let Some(bois) = recu(r.bois) {
        s.chauffe = chauffe_jusqua(r, c.t, bois);
    }
    cuisine::servir(r, (repas, c.catalogue.repas_chaud()), logee, recu, s);
    let p = &mut s.provisions;
    p.eau += recu(r.eau).unwrap_or(0.0);
    p.medicaments += recu(r.medicaments).unwrap_or(0.0);
    p.materiel += recu(r.materiel).unwrap_or(0.0);
    p.piles += recu(r.piles).unwrap_or(0.0);
    s.sang += recu(r.sang).unwrap_or(0.0);
}

/// Faim, soif (à bord d'un navire, les vivres, l'eau et le courant du bord, G-06 ; sinon, ce que porte son
/// inventaire, D-05) et fatigue, que la `chaleur` ressentie accroît ; `plein` : ses provisions au
/// complet. Rend si un besoin est pressant.
fn besoins(c: &Contexte, a: &Activite, chaleur: f32, plein: &Provisions, s: &mut Sante) -> bool {
    let r = &c.r;
    if a.a_bord.is_some_and(|v| c.transports.nourriciers.contains(&v)) {
        (s.faim, s.soif) = (0.0, 0.0);
        // Elle débarque l'inventaire plein.
        let p = &mut s.provisions;
        (p.rations, p.eau) = (p.rations.max(plein.rations), p.eau.max(plein.eau));
        p.piles = p.piles.max(plein.piles);
    } else {
        jauge(&mut s.faim, r.faim_par_heure * H);
        jauge(&mut s.soif, r.soif_par_heure * (1.0 + r.soif_chaleur * chaleur) * H);
        if s.faim > r.seuil_vivres && employer(&mut s.provisions.rations, 1.0) {
            s.faim = 0.0;
        }
        if s.soif > r.seuil_vivres && employer(&mut s.provisions.eau, r.eau_par_prise) {
            s.soif = 0.0;
        }
    }
    let mut fatigue = 0.0;
    if !a.arret {
        fatigue += if a.course { r.fatigue_course_par_heure } else { r.fatigue_marche_par_heure };
    }
    if a.travail {
        fatigue += r.fatigue_travail_par_heure;
    }
    if a.combat {
        fatigue += r.fatigue_combat_par_heure;
    }
    fatigue *= 1.0 + r.fatigue_chaleur * chaleur;
    if fatigue == 0.0 && a.au_repos() {
        fatigue = -r.repos_par_heure;
    }
    jauge(&mut s.fatigue, fatigue * H);
    s.faim > r.seuil_besoins || s.soif > r.seuil_besoins || s.fatigue > r.seuil_besoins
}

/// Moral et usure, ajoutés à `(moral, usure)`, perdus aux pertes arrivées depuis la dernière
/// mise à jour : le chef de sa formation (il commandait les vivants), un ami tué près d'elle, ou des
/// civils, qui ne pèsent pas plus, d'un coup, qu'un ami.
fn pertes(c: &Contexte, u: &Unite, pos: Option<Pos>, (mut moral, mut usure): (f32, f32)) -> (f32, f32) {
    let r = &c.r;
    for (_, p) in &c.file.pertes {
        if p.numero == u.numero {
            continue;
        }
        let chef_perdu = p.formation == u.formation && c.chef(p.formation).is_none_or(|(rang, ..)| p.rang < rang);
        if chef_perdu {
            moral -= r.moral_perte_chef;
            usure += r.usure_perte_chef;
        } else if pos.is_some_and(|q| q.distance(p.pos) <= r.rayon_pertes) {
            moral -= r.moral_perte_ami;
            usure += r.usure_perte_ami;
        }
    }
    for (_, d) in &c.file.deuils {
        if pos.is_some_and(|q| q.distance(d.pos) <= r.rayon_pertes) {
            moral -= (f32::from(d.nombre) * r.moral_perte_civil).min(r.moral_perte_ami);
        }
    }
    (moral, usure)
}

/// Blessé psychique : il guérit au repos en tile sûre, puis revient juste sous le seuil ; au
/// seuil d'usure, une personne le devient.
fn psychique(c: &Contexte, numero: u32, sure: bool, s: &mut Sante) {
    let r = &c.r;
    if s.psychique > 0.0 {
        if sure {
            s.psychique = (s.psychique - DT).max(0.0);
            if s.psychique == 0.0 {
                s.usure = (r.seuil_psychique - r.marge_retour).max(0.0);
            }
        }
    } else if s.usure >= r.seuil_psychique && !s.blesse_guerre {
        s.psychique = r.duree_psychique.max(DT);
        s.debandade = None;
        info!("unité {numero} : blessé psychique au tick {}", c.t);
    }
}

/// Nouvelles blessures : accidents (chantier, véhicule en marche), éclats d'obus amis arrivés
/// depuis la dernière mise à jour, blessures venues d'ailleurs.
fn blessures(c: &Contexte, numero: u32, a: &Activite, s: &mut Sante) {
    let (r, t) = (&c.r, c.t);
    let en_vehicule =
        a.a_bord.is_some_and(|v| !c.transports.volants.contains(&v) && c.transports.en_marche.contains(&v));
    let accident = r.accident_chantier_par_heure * f32::from(u8::from(a.chantier && a.travail))
        + r.accident_vehicule_par_heure * f32::from(u8::from(en_vehicule));
    let mut nouvelles: Vec<bool> = Vec::new();
    if accident > 0.0 && c.alea(numero, 1) < accident * H * (1.0 + r.facteur_fatigue * s.fatigue) {
        nouvelles.push(c.alea(numero, 2) < r.part_grave);
    }
    if let Some(p) = a.pos {
        for e in &c.file.eclats {
            let d = p.distance(e.pos);
            if d < e.rayon && alea(c.graine, numero, e.tirage, 3) < r.eclats * (1.0 - d / e.rayon) {
                nouvelles.push(alea(c.graine, numero, e.tirage, 4) < r.part_grave);
            }
        }
    }
    nouvelles.extend(c.blesses.iter().filter(|(n, _)| *n == numero).map(|&(_, g)| g));
    for grave in nouvelles {
        blesser(s, r, grave, t);
        info!("unité {numero} blessée ({}) au tick {t}", if grave { "grave" } else { "légère" });
    }
}

/// Soins et suites des blessures : pansement, guérison, opération si elle a été choisie (et
/// que ses provisions suffisent), mort sans elle, convalescence, amputation.
fn suites_des_blessures(c: &Contexte, numero: u32, ty: &TypeUnite, s: &mut Sante) -> Suite {
    let (r, t) = (&c.r, c.t);
    let mut suite = Suite::default();
    match s.blessure {
        Blessure::Aucune => {}
        Blessure::Legere { gueri_au: 0 } => {
            if employer(&mut s.provisions.materiel, r.materiel_legere) {
                s.blessure = Blessure::Legere { gueri_au: t + crate::app::ticks_de(r.duree_legere) };
            }
        }
        Blessure::Legere { gueri_au } => {
            if t >= gueri_au {
                s.blessure = Blessure::Aucune;
            }
        }
        Blessure::Grave { meurt_au } => {
            if let Some(hopital) = c.affectations.0.get(&numero).and_then(|x| x.commencer(r, s)) {
                s.blessure = Blessure::Operee { hopital, fin: t + crate::app::ticks_de(r.duree_chirurgie) };
                info!("unité {numero} opérée à l'hôpital {hopital:#x} au tick {t}");
            } else if t >= meurt_au {
                suite.mort = true;
                info!("unité {numero} morte de ses blessures au tick {t}");
            }
        }
        Blessure::Operee { fin, .. } => {
            if t >= fin {
                let amputee = c.alea(numero, 5) < r.part_amputation;
                s.blessure = Blessure::Convalescence { fin: t + crate::app::ticks_de(r.duree_convalescence), amputee };
            }
        }
        Blessure::Convalescence { fin, amputee } => {
            if t >= fin {
                s.blessure = Blessure::Aucune;
                if amputee {
                    // Il reste militaire, non combattant, et perd son expérience.
                    s.experience = 0.0;
                    match ty.reaffectation {
                        Some(genre) => {
                            suite.reaffectation = Some(genre);
                            info!("unité {numero} amputée, réaffectée au tick {t}");
                        }
                        None => {
                            s.blesse_guerre = true;
                            info!("unité {numero} amputée, blessé de guerre au tick {t}");
                        }
                    }
                }
            }
        }
    }
    suite
}

/// Maladie (A-17) : chance de tomber malade (risque sanitaire, `froid` ressenti, faim et fatigue),
/// guérison par les médicaments, sinon une chance de mourir. Rend `mort`, ou la mort de maladie.
fn maladie(c: &Contexte, u: &Unite, ty: &TypeUnite, (a, froid): (&Activite, f32), mort: bool, s: &mut Sante) -> bool {
    let (r, t, numero) = (&c.r, c.t, u.numero);
    match s.malade {
        None if !mort => {
            let mut risque = r.risque_fond + a.pos.map_or(0.0, |p| c.carte.en(p));
            if a.corps.is_some() && !ty.sanitaire {
                risque += r.risque_decontamination;
            }
            let p = r.maladie_par_heure * H * risque * (1.0 + froid) * (1.0 + s.faim + s.fatigue);
            if c.alea(numero, 6) < p {
                s.malade = Some(0);
                info!("unité {numero} malade au tick {t}");
            }
        }
        Some(0) => {
            if employer(&mut s.provisions.medicaments, r.medicaments_maladie) {
                s.malade = Some(t + crate::app::ticks_de(r.duree_guerison));
            } else if c.alea(numero, 7) < r.mortalite_par_heure * H {
                info!("unité {numero} morte de maladie au tick {t}");
                return true;
            }
        }
        Some(fin) if t >= fin => s.malade = None,
        Some(_) | None => {}
    }
    mort
}

/// Débandade : sous le `seuil` (réduit par le régiment), elle fuit ce qui la menace, jusqu'à
/// retrouver un moral suffisant ; une personne inapte ne se débande pas.
fn debandade(c: &Contexte, numero: u32, pos: Option<Pos>, seuil: f32, s: &mut Sante) {
    let (r, t) = (&c.r, c.t);
    if s.inapte() {
        s.debandade = None;
    } else if s.debandade.is_some() {
        if s.moral >= r.sortie_debandade {
            s.debandade = None;
            info!("unité {numero} se ressaisit au tick {t}");
        }
    } else if s.moral < seuil
        && let Some(p) = pos
    {
        let menace = c.presence.plus_proche(p, RAYON_MENACE);
        let v = menace.map_or([0.0, 0.0], |z| z.vector_to(p));
        let n = v[0].hypot(v[1]);
        let fuite = if n > 0.0 {
            p.offset([v[0] / n * r.distance_fuite, v[1] / n * r.distance_fuite])
        } else {
            // Rien en vue : elle se terre sur place.
            p
        };
        s.debandade = Some(fuite);
        info!("unité {numero} se débande au tick {t}");
    }
}

/// Effets sur le tir et la marche : expérience, chef à portée, blessure, maladie.
fn effets(r: &ReglesSante, chef: bool, s: &mut Sante) {
    let diminue = matches!(s.blessure, Blessure::Legere { .. }) || s.malade.is_some();
    let mut precision = 1.0 + r.precision_xp * s.experience;
    if chef {
        precision *= 1.0 + r.precision_chef;
    }
    if diminue {
        precision *= r.malus;
    }
    s.precision = precision;
    s.vitesse = match s.blessure {
        Blessure::Grave { .. } => r.vitesse_grave,
        Blessure::Operee { .. } => 0.0,
        _ if diminue => r.malus,
        _ => 1.0,
    };
}

crate::etat::format::sauver_struct!(Sante {
    fatigue,
    moral,
    faim,
    soif,
    usure,
    experience,
    blessure,
    psychique,
    malade,
    debandade,
    blesse_guerre,
    equipement,
    chauffe,
    provisions,
    sang,
    regiment,
    precision,
    vitesse
});
crate::etat::format::sauver_struct!(Provisions { rations, eau, medicaments, materiel, piles });
crate::etat::format::sauver_struct!(FileSante { pertes, abattus, blesses, eclats, deuils });
crate::etat::format::sauver_struct!(UnitePerdue { numero, formation, rang, pos });
crate::etat::format::sauver_struct!(Eclats { tick, pos, rayon, tirage });
crate::etat::format::sauver_struct!(CivilsPerdus { pos, nombre });
crate::etat::format::sauver_struct!(CarteSanitaire { tiles });

impl crate::etat::format::Sauver for Blessure {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match *self {
            Blessure::Aucune => w.u8(0),
            Blessure::Legere { gueri_au } => {
                w.u8(1);
                w.u64(gueri_au);
            }
            Blessure::Grave { meurt_au } => {
                w.u8(2);
                w.u64(meurt_au);
            }
            Blessure::Operee { hopital, fin } => {
                w.u8(3);
                w.u32(hopital);
                w.u64(fin);
            }
            Blessure::Convalescence { fin, amputee } => {
                w.u8(4);
                w.u64(fin);
                w.u8(u8::from(amputee));
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => Blessure::Aucune,
            1 => Blessure::Legere { gueri_au: r.u64()? },
            2 => Blessure::Grave { meurt_au: r.u64()? },
            3 => Blessure::Operee { hopital: r.u32()?, fin: r.u64()? },
            4 => Blessure::Convalescence { fin: r.u64()?, amputee: r.u8()? != 0 },
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventaire_complete_ou_besoin_du_moment() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.seuil_vivres, r.eau_par_prise, r.materiel_legere, r.materiel_chirurgie) = (0.5, 2.0, 0.2, 2.0);
        let plein = Provisions { rations: 2.0, eau: 4.0, medicaments: 0.0, materiel: 0.2, piles: 1.0 };
        let mut s = Sante::neuve(None);
        s.provisions = Provisions { eau: 1.0, ..plein };
        let vide = Provisions::default();
        // Rien ne presse : seulement de quoi compléter, quand c'est le moment.
        assert_eq!(manque(&r, &s, &vide, &vide), vide);
        assert_eq!(manque(&r, &s, &plein, &vide), Provisions { eau: 3.0, ..vide });
        // La soif, une blessure légère déjà couverte par son pansement, une opération.
        (s.soif, s.blessure) = (0.8, Blessure::Legere { gueri_au: 0 });
        assert_eq!(manque(&r, &s, &vide, &vide), Provisions { eau: 1.0, ..vide });
        s.blessure = Blessure::Grave { meurt_au: 10 };
        let operation = Provisions { eau: 20.0, medicaments: 1.0, materiel: 2.0, ..vide };
        let o = manque(&r, &s, &vide, &operation);
        assert!((o.materiel - 1.8).abs() < 1e-6 && o.medicaments == 1.0, "{o:?}");
        assert_eq!(o.eau, r.eau_par_prise + 20.0 - s.provisions.eau, "il a soif, et on l'opère");
        // Son pansement, complété au dépôt de l'hôpital : assez pour opérer, malgré l'arrondi.
        let mut materiel = s.provisions.materiel + o.materiel;
        assert!(employer(&mut materiel, r.materiel_chirurgie) && materiel < 1e-6, "{materiel}");
        assert!(!employer(&mut 1.5, 2.0));
        // Vue du client : en part du plein, au complet s'il n'en emporte pas.
        assert_eq!(s.vue(&plein).provisions, [255, 64, 255, 255, 255]);
    }

    #[test]
    fn des_piles_a_peine_entamees_ne_se_changent_pas() {
        let r = ReglesSante::uniformes(IdRessource(0), 1.0);
        let plein = Provisions { piles: 2.0, ..Provisions::default() };
        let mut s = Sante::neuve(None);
        for (piles, demande) in [(2.0, 0.0), (1.1, 0.0), (0.9, 1.1), (0.0, 2.0)] {
            s.provisions.piles = piles;
            assert_eq!(manque(&r, &s, &plein, &Provisions::default()).piles, demande, "{piles}");
        }
    }

    #[test]
    fn creneaux_par_blocs_repartis_sur_la_seconde() {
        // Un bloc de numéros consécutifs partage son créneau.
        assert!((0..BLOC).all(|n| creneau(n) == 0));
        assert_eq!(creneau(BLOC), 1);
        // Chaque créneau a autant de numéros, sur une période de blocs.
        let mut par_creneau = [0u32; PERIODE as usize];
        for n in 0..BLOC * PERIODE as u32 * 3 {
            par_creneau[creneau(n) as usize] += 1;
        }
        assert!(par_creneau.iter().all(|&k| k == 3 * BLOC), "{par_creneau:?}");
    }

    #[test]
    fn cases_de_100_m() {
        assert_eq!(case_risque([-500.0, -500.0]), Some(0));
        assert_eq!(case_risque([-399.0, -500.0]), Some(1));
        assert_eq!(case_risque([499.9, 499.9]), Some(99));
        assert_eq!(case_risque([500.0, 0.0]), None);
    }

    #[test]
    fn blessure_aggravee_jamais_allegee() {
        let r = ReglesSante::uniformes(IdRessource(0), 1.0);
        let mut s = Sante::neuve(None);
        blesser(&mut s, &r, false, 10);
        assert_eq!(s.blessure, Blessure::Legere { gueri_au: 0 });
        assert!(!s.inapte() && s.peut_tirer());
        blesser(&mut s, &r, true, 10);
        assert_eq!(s.blessure, Blessure::Grave { meurt_au: 30 });
        assert!(s.inapte() && !s.peut_tirer());
        blesser(&mut s, &r, false, 20);
        assert_eq!(s.blessure, Blessure::Grave { meurt_au: 30 });
        let v = s.vue(&Provisions::default());
        assert_eq!(v.etat & (S_GRAVE | S_INAPTE), S_GRAVE | S_INAPTE);
    }
}
