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
//!   retombe à zéro. Par temps froid, elle demande des vêtements chauds et une couverture,
//!   gardés ensuite.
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
//!   repos en **tile sûre** ([`tile_sure`]). Au-delà d'un seuil, la personne devient **blessé
//!   psychique** : inapte, il ne guérit qu'en tile sûre, puis revient juste sous le seuil.
//! - **Blessures** : d'origine humaine seulement (éclats d'obus amis, souffle, accidents de
//!   chantier et de véhicule). Légère : la personne est diminuée jusqu'à être soignée
//!   (matériel médical, puis un temps de guérison). Grave : inapte, portée par ses camarades,
//!   elle **meurt** si elle n'est pas opérée à temps dans un **hôpital** : un hôpital de
//!   campagne bâti (construction) ou un hôpital fixe (lieu « hopitaux ») sans zombie autour.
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

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::prelude::*;

use beta1_common::catalogue::{IdRegiment, IdRessource, IdUnite, Provisions, ReglesSante, TypeUnite};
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
use crate::etat::Inscrire;
use crate::logistique::{Demande, Depot, Livraison, Service};
use crate::meteo::{Horloge, Meteo};
use crate::tiles::{Donnees, TilesActives};
use crate::unites::{ABord, EtapeCorps, Feu, Mobile, Ordre, Unite};
use crate::zombies::{Stocks, Zombies};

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
/// Bit de [`Sante::equipement`] : vêtements chauds.
pub const VETEMENTS: u8 = 1;
/// Bit de [`Sante::equipement`] : couverture.
pub const COUVERTURE: u8 = 2;
/// Bit des hôpitaux fixes dans le numéro d'hôpital (les autres : constructions).
const HOPITAL_FIXE: u32 = 1 << 31;
/// Une heure de jeu en secondes : les taux du catalogue sont par heure.
const HEURE: f32 = 3600.0;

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
    /// Vivres, eau et soins de son inventaire (D-05).
    pub provisions: Provisions,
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
            provisions: Provisions::default(),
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
        [(p.rations, q.rations), (p.eau, q.eau), (p.medicaments, q.medicaments), (p.materiel, q.materiel)].map(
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
    }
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

/// Patients du créneau de ce tick choisis pour une opération : patient → (hôpital, position de
/// l'hôpital).
#[derive(Resource, Debug, Clone, Default)]
pub struct Affectations(pub BTreeMap<u32, (u32, Pos)>);

/// Hôpitaux fixes de la publication (lieux « hopitaux »), dans l'ordre de `lieux.bin`.
#[derive(Resource, Debug, Clone, Default)]
pub struct HopitauxFixes(pub Vec<Pos>);

/// Mise à jour des jauges : qui lit l'état de santé à jour se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MiseAJour;

/// Collecte des événements : après les pertes de ce tick.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Collecte;

/// Plugin de la santé.
pub struct SantePlugin;

impl Plugin for SantePlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_composant::<Unite, Sante>("sante")
            .inscrire_ressource::<FileSante>("sante.file")
            .inscrire_ressource::<CarteSanitaire>("sante.carte");
        let hopitaux = hopitaux_fixes(app);
        app.insert_resource(HopitauxFixes(hopitaux))
            .init_resource::<FileSante>()
            .init_resource::<CarteSanitaire>()
            .init_resource::<Affectations>()
            .init_resource::<Registre>()
            .add_message::<UnitePerdue>()
            .add_message::<Blesse>()
            .add_message::<Deces>()
            .add_message::<Reaffectation>()
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(crate::unites::Deploiement))
            .add_systems(FixedUpdate, cartographier.in_set(Phase::Perception))
            .add_systems(FixedUpdate, inscrire.in_set(Phase::Logistique).before(demander))
            .add_systems(
                FixedUpdate,
                demander
                    .in_set(Phase::Logistique)
                    .after(crate::vehicules::PleinsVehicules)
                    .after(crate::unites::combat::demander_munitions)
                    .after(crate::constructions::DemandesChantiers)
                    .before(Service),
            )
            .add_systems(
                FixedUpdate,
                mettre_a_jour
                    .in_set(Phase::Logistique)
                    .after(Service)
                    .after(crate::constructions::Travaux)
                    .after(crate::unites::combat::recevoir_munitions)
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

/// Positions des hôpitaux fixes : lieux de la catégorie « hopitaux » de la publication.
fn hopitaux_fixes(app: &App) -> Vec<Pos> {
    let Some(categorie) = beta1_common::lieux::CATEGORIES.iter().position(|c| *c == "hopitaux") else {
        return Vec::new();
    };
    let racine = app.world().get_resource::<Donnees>().and_then(|d| d.0.clone()).map(|p| p.racine.clone());
    let Some(Ok(octets)) = racine.map(|r| std::fs::read(r.join("lieux.bin"))) else { return Vec::new() };
    match beta1_common::lieux::Lieux::decode(&octets) {
        Ok(lieux) => lieux.lieux().iter().filter(|l| usize::from(l.categorie) == categorie).map(|l| l.pos).collect(),
        Err(_) => Vec::new(),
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

/// Met en file les événements de ce tick : pertes, zombies abattus, blessures, éclats.
fn collecter(
    mut pertes: MessageReader<UnitePerdue>,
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

/// Hôpitaux en service : (numéro, position, rayon, lits).
fn hopitaux(
    catalogue: &Catalogue,
    r: &ReglesSante,
    fixes: &HopitauxFixes,
    constructions: &Query<&Construction>,
    actives: &TilesActives,
    zombies: &Query<&Zombies>,
) -> Vec<(u32, Pos, f32, u16)> {
    let mut v: Vec<(u32, Pos, f32, u16)> = Vec::new();
    let mut liste: Vec<&Construction> = constructions.iter().filter(|c| c.batie()).collect();
    liste.sort_unstable_by_key(|c| c.numero);
    for c in liste {
        if let Some(h) = catalogue.construction(c.genre).and_then(|t| t.hopital) {
            v.push((c.numero, c.pos, h.rayon, h.lits));
        }
    }
    let lits = r.lits_hopital.round().clamp(0.0, f32::from(u16::MAX)) as u16;
    if lits > 0 {
        for (k, &p) in fixes.0.iter().enumerate() {
            // Un hôpital fixe opère dans une tile active, sans zombie autour.
            if actives.0.contains_key(&p.tile) && !zombie_a_moins_de(p, r.rayon_tenu, actives, zombies) {
                v.push((k as u32 | HOPITAL_FIXE, p, r.rayon_hopital, lits));
            }
        }
    }
    v
}

/// Un zombie des tiles actives à moins de `rayon` de `p`.
fn zombie_a_moins_de(p: Pos, rayon: f32, actives: &TilesActives, zombies: &Query<&Zombies>) -> bool {
    plus_proche_zombie(p, rayon, actives, zombies).is_some()
}

/// Zombie des tiles actives le plus proche de `p`, à moins de `rayon`.
fn plus_proche_zombie(p: Pos, rayon: f32, actives: &TilesActives, zombies: &Query<&Zombies>) -> Option<Pos> {
    let mut meilleur: Option<(f32, Pos)> = None;
    for di in -1..=1 {
        for dj in -1..=1 {
            let t = TileId { ix: p.tile.ix + di, iy: p.tile.iy + dj };
            let Some(z) = actives.0.get(&t).and_then(|&e| zombies.get(e).ok()) else { continue };
            for x in &z.liste {
                let q = Pos { tile: t, local: x.local };
                let d = p.distance(q);
                if d < rayon && meilleur.is_none_or(|(m, _)| d < m) {
                    meilleur = Some((d, q));
                }
            }
        }
    }
    meilleur.map(|(_, q)| q)
}

/// Tile sûre (provisoire, en attendant l'état « sûre » des tiles, A-14) : la tile
/// de `p` et ses huit voisines n'ont aucun zombie, actives ou inertes.
pub fn tile_sure(
    p: Pos,
    actives: &TilesActives,
    zombies: &Query<&Zombies>,
    stocks: &Stocks,
    donnees: &Donnees,
) -> bool {
    for di in -1..=1 {
        for dj in -1..=1 {
            let t = TileId { ix: p.tile.ix + di, iy: p.tile.iy + dj };
            let vide = match actives.0.get(&t) {
                Some(&e) => zombies.get(e).is_ok_and(|z| z.total() == 0),
                None => donnees.0.as_ref().and_then(|x| x.national.rank(t)).is_none_or(|k| stocks.n(k) == 0),
            };
            if !vide {
                return false;
            }
        }
    }
    true
}

/// Ce que les personnes du créneau de ce tick demandent aux dépôts : de quoi compléter leur
/// inventaire ([`manque`]), équipement contre le froid ; et celles d'entre elles choisies pour
/// une opération ([`operations`]).
#[allow(clippy::too_many_arguments)]
fn demander(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (meteo, horloge): (Res<Meteo>, Res<Horloge>),
    fixes: Res<HopitauxFixes>,
    actives: Res<TilesActives>,
    zombies: Query<&Zombies>,
    constructions: Query<&Construction>,
    (registre, personnes): (Res<Registre>, Query<(&Unite, &Mobile, &Sante)>),
    mut affectations: ResMut<Affectations>,
    mut demandes: MessageWriter<Demande>,
) {
    affectations.0.clear();
    let Some(r) = catalogue.sante().copied() else { return };
    let creneau_du_tick = tick.0 % PERIODE;
    // Au sol seulement (à bord, ni demande ni opération).
    let liste: Vec<_> =
        registre.du_creneau(creneau_du_tick).iter().filter_map(|&(_, e)| personnes.get(e).ok()).collect();
    if liste.iter().any(|(.., s)| matches!(s.blessure, Blessure::Grave { .. })) {
        let hop = hopitaux(&catalogue, &r, &fixes, &constructions, &actives, &zombies);
        let tous = personnes.iter().map(|(u, m, s)| (u.numero, m.pos, s.blessure));
        affectations.0 = operations(&hop, tous, creneau_du_tick);
    }
    let heure = horloge.heure(tick.0);
    let complete = tick.0 % PERIODE_PLEIN < PERIODE;
    let mut d = |u: &Unite, pos: Pos, ressource: IdRessource, quantite: f32| {
        if quantite > 0.0 {
            demandes.write(Demande { demandeur: u.numero, chantier: false, portee: 0.0, pos, ressource, quantite });
        }
    };
    for (u, m, s) in liste {
        if froid_brut(&r, meteo.au_point(m.pos, heure)) > 0.0 {
            if s.equipement & VETEMENTS == 0 {
                d(u, m.pos, r.vetements, 1.0);
            }
            if s.equipement & COUVERTURE == 0 {
                d(u, m.pos, r.couvertures, 1.0);
            }
        }
        let affectation = affectations.0.get(&u.numero).map(|x| x.1);
        let vide = Provisions::default();
        let emporte = if complete { plein(catalogue.unite(u.genre)) } else { vide };
        for (k, (ressource, q)) in
            manque(&r, s, &emporte, affectation.is_some()).par_ressource(&r).into_iter().enumerate()
        {
            // L'opération puise ses soins au dépôt de l'hôpital.
            let pos = affectation.filter(|_| k >= 2).unwrap_or(m.pos);
            d(u, pos, ressource, q);
        }
    }
}

/// Ce qui manque à l'inventaire d'une personne : de quoi avoir `plein`, ou au moins ce dont elle a
/// besoin tout de suite (une ration, une prise d'eau, les soins de son état, d'une opération).
fn manque(r: &ReglesSante, s: &Sante, plein: &Provisions, operation: bool) -> Provisions {
    let si = |oui: bool, q: f32| if oui { q } else { 0.0 };
    let besoin = Provisions {
        rations: si(s.faim > r.seuil_vivres, 1.0),
        eau: si(s.soif > r.seuil_vivres, r.eau_par_prise),
        medicaments: si(s.malade == Some(0), r.medicaments_maladie) + si(operation, r.medicaments_chirurgie),
        materiel: si(s.blessure == (Blessure::Legere { gueri_au: 0 }), r.materiel_legere)
            + si(operation, r.materiel_chirurgie),
    };
    let reste = |plein: f32, besoin: f32, porte: f32| (plein.max(besoin) - porte).max(0.0);
    let p = &s.provisions;
    Provisions {
        rations: reste(plein.rations, besoin.rations, p.rations),
        eau: reste(plein.eau, besoin.eau, p.eau),
        medicaments: reste(plein.medicaments, besoin.medicaments, p.medicaments),
        materiel: reste(plein.materiel, besoin.materiel, p.materiel),
    }
}

/// Opérations (A-18) : les blessés graves au sol dans le rayon d'un hôpital (`hop`) qui a un lit
/// libre, ceux qui ont le moins de temps d'abord, tous créneaux confondus ; rend ceux du créneau
/// `creneau_du_tick` : patient → (hôpital, position de l'hôpital).
fn operations(
    hop: &[(u32, Pos, f32, u16)],
    personnes: impl Iterator<Item = (u32, Pos, Blessure)>,
    creneau_du_tick: u64,
) -> BTreeMap<u32, (u32, Pos)> {
    let mut occupes: BTreeMap<u32, u16> = BTreeMap::new();
    let mut graves: Vec<(u64, u32, Pos)> = Vec::new();
    for (numero, pos, blessure) in personnes {
        match blessure {
            Blessure::Operee { hopital, .. } => *occupes.entry(hopital).or_insert(0) += 1,
            Blessure::Grave { meurt_au } => graves.push((meurt_au, numero, pos)),
            _ => {}
        }
    }
    graves.sort_unstable_by_key(|g| (g.0, g.1));
    let mut choisis = BTreeMap::new();
    for (_, numero, p) in graves {
        let libre = hop
            .iter()
            .find(|(n, q, rayon, lits)| p.distance(*q) <= *rayon && occupes.get(n).copied().unwrap_or(0) < *lits);
        if let Some(&(n, q, _, _)) = libre {
            *occupes.entry(n).or_insert(0) += 1;
            if creneau(numero) == creneau_du_tick {
                choisis.insert(numero, (n, q));
            }
        }
    }
    choisis
}

/// Froid ressenti avant protection : 0 au-dessus de la température de froid, 1 un écart
/// d'échelle plus bas. Le vent et la pluie refroidissent.
fn froid_brut(r: &ReglesSante, m: beta1_common::protocol::MeteoLocale) -> f32 {
    let vent = (f32::from(m.vent[0]).hypot(f32::from(m.vent[1]))) * 0.5;
    let mouille = if m.pluie > 0 || m.neige > 0 { 3.0 } else { 0.0 };
    let ressentie = f32::from(m.temperature) - 0.5 * vent - mouille;
    ((r.temperature_froid - ressentie) / r.echelle_froid.max(0.1)).max(0.0)
}

/// Aléa uniforme dans [0, 1[ pour l'unité `numero` au tick `t`, tirage `sel`.
fn alea(graine: u64, numero: u32, t: u64, sel: u64) -> f32 {
    uniform(hash3(graine ^ u64::from(numero) << 32, t, sel))
}

/// Ajoute à une jauge, bornée à [0, 1].
fn jauge(x: &mut f32, d: f32) {
    *x = (*x + d).clamp(0.0, 1.0);
}

/// Un blessé, pour [`soins`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct Patient {
    /// Position, au sol (ni à bord ni sans position).
    pos: Option<Pos>,
    /// Matériel médical de son inventaire.
    materiel: f32,
    /// Blessure.
    blessure: Blessure,
}

impl Patient {
    /// Ce qu'un infirmier lui donnerait (matériel, ticks de sursis) : blessé léger pas encore
    /// soigné et sans matériel, ce qui manque à un pansement ; blessé grave, de quoi le
    /// stabiliser (`h` : la période en heures). Rien sans position au sol.
    fn besoin(&self, r: &ReglesSante, h: f32) -> Option<(f32, u64)> {
        self.pos?;
        match self.blessure {
            Blessure::Legere { gueri_au: 0 } if self.materiel < r.materiel_legere => {
                Some((r.materiel_legere - self.materiel, 0))
            }
            Blessure::Grave { .. } => Some((
                r.materiel_stabilisation_par_heure * h,
                ((1.0 - r.stabilisation) * PERIODE as f32).round() as u64,
            )),
            _ => None,
        }
    }
}

/// Un infirmier apte au sol, pour [`soins`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct Infirmier {
    /// Numéro.
    numero: u32,
    /// Entité.
    entite: Entity,
    /// Position.
    pos: Pos,
    /// Matériel médical de sa trousse.
    materiel: f32,
}

/// Soins des infirmiers (A-18), une fois par seconde (`h` : la période en heures) : chaque
/// blessé au sol, par rang, est pris par l'infirmier le plus proche à moins de `rayon_soins`
/// qui a de quoi (à égalité, le plus petit numéro). Blessé léger : l'infirmier lui donne de sa
/// trousse ce qui manque à un pansement. Blessé grave : il le stabilise, pour un peu de
/// matériel ; le délai avant sa mort ne court plus qu'à la vitesse `stabilisation`. Rend (rang,
/// matériel en plus, ticks de sursis) ; la trousse des infirmiers diminue dans `infirmiers`.
fn soins(r: &ReglesSante, patients: &[Patient], infirmiers: &mut [Infirmier], h: f32) -> Vec<(usize, f32, u64)> {
    let mut faits = Vec::new();
    for (k, p) in patients.iter().enumerate() {
        let (Some(q), Some((besoin, gagne))) = (p.pos, p.besoin(r, h)) else { continue };
        let choisi = infirmiers
            .iter_mut()
            .filter(|i| q.distance(i.pos) <= r.rayon_soins && i.materiel >= besoin)
            .min_by(|a, b| q.distance(a.pos).total_cmp(&q.distance(b.pos)).then(a.numero.cmp(&b.numero)));
        let Some(i) = choisi else { continue };
        i.materiel -= besoin;
        // Pansement : le matériel passe dans son inventaire ; stabilisation : le matériel est usé.
        faits.push((k, if gagne == 0 { besoin } else { 0.0 }, gagne));
    }
    faits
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
    /// Navires qui nourrissent leurs passagers : tous, sauf les engins de débarquement.
    nourriciers: BTreeSet<u32>,
}

/// Ce que la mise à jour d'une personne sait du monde, à ce tick.
struct Contexte<'a, 'w, 's, 'z> {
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
    /// Tiles actives.
    actives: &'a TilesActives,
    /// Zombies des tiles actives.
    zombies: &'a Query<'w, 's, &'z Zombies>,
    /// Zombies des tiles inertes.
    stocks: &'a Stocks,
    /// Publication de tiles.
    donnees: &'a Donnees,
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

impl Contexte<'_, '_, '_, '_> {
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

/// Ce qui peut porter une personne : véhicules (sans santé), aéronefs, navires.
type Porteurs<'w, 's> = (
    Query<'w, 's, (&'static Unite, &'static Mobile), Without<Sante>>,
    Query<'w, 's, &'static Aeronef>,
    Query<'w, 's, &'static crate::navires::Navire>,
);

/// Ce que la santé lit d'une personne, en plus d'elle.
type Personne = (
    Entity,
    &'static Unite,
    Option<&'static Mobile>,
    Option<&'static ABord>,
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
    (actives, stocks, donnees): (Res<TilesActives>, Res<Stocks>, Res<Donnees>),
    (zombies, constructions): (Query<&Zombies>, Query<&Construction>),
    transports: Porteurs,
    (registre, affectations): (Res<Registre>, Res<Affectations>),
    mut livraisons: MessageReader<Livraison>,
    mut file: ResMut<FileSante>,
    mut personnes: Query<Personne>,
    (mut deces, mut reaffectations): (MessageWriter<Deces>, MessageWriter<Reaffectation>),
) {
    let recues = crate::logistique::livrees(livraisons.read());
    let t = tick.0;
    let (abattus, blesses) = file.prendre(t % PERIODE);
    if let Some(r) = catalogue.sante().copied() {
        let mut lues = lire(&personnes, registre.du_creneau(t % PERIODE));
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
            actives: &actives,
            zombies: &zombies,
            stocks: &stocks,
            donnees: &donnees,
            recues,
            affectations: &affectations,
            file: &file,
            abattus,
            blesses,
            chefs,
            transports: porteurs(&catalogue, &portes, &transports),
            sites: poids_des_sites(&catalogue, &constructions, &lues),
        };
        for l in &lues {
            let (u, mut s) = (&l.unite, l.sante);
            if let Some(ty) = catalogue.unite(u.genre) {
                let suite = une_personne(&c, u, ty, &Activite::de(t, ty, l, &s), &mut s);
                if let Some(genre) = suite.reaffectation {
                    reaffectations.write(Reaffectation { unite: u.numero, genre });
                }
                if suite.mort {
                    deces.write(Deces { unite: u.numero });
                }
            }
            // La plupart, à bord d'un navire, ne changent pas d'une seconde à l'autre.
            if (l.soignee || s != l.sante)
                && let Ok(mut x) = personnes.get_mut(l.entite)
            {
                *x.6 = s;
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
fn lire(personnes: &Query<Personne>, du_creneau: &[(u32, Entity)]) -> Vec<Lue> {
    du_creneau
        .iter()
        .filter_map(|&(_, e)| personnes.get(e).ok())
        .map(|(e, u, m, a_bord, ordre, feu, s)| {
            let (chantier, corps) = au_travail(ordre, m.map(|m| m.pos));
            Lue {
                entite: e,
                unite: *u,
                mobile: m.copied(),
                a_bord: a_bord.map(|b| b.vehicule),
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

/// Soins des infirmiers aux blessés du créneau ([`soins`]), avant les suites des blessures : sur
/// les santés lues (`lues`), et sur celles des infirmiers d'un autre créneau.
fn soigner(r: &ReglesSante, registre: &Registre, personnes: &mut Query<Personne>, lues: &mut [Lue]) {
    let patients: Vec<Patient> = lues.iter().map(Lue::patient).collect();
    // Les infirmiers ne sont cherchés que s'il y a quelqu'un à soigner.
    if !patients.iter().any(|p| p.besoin(r, H).is_some()) {
        return;
    }
    let mut infirmiers: Vec<Infirmier> = registre
        .infirmiers
        .values()
        .filter_map(|&e| personnes.get(e).ok())
        .filter(|(.., s)| s.peut_travailler())
        .filter_map(|(e, u, m, a_bord, .., s)| {
            let pos = m.filter(|_| a_bord.is_none()).map(|m| m.pos)?;
            Some(Infirmier { numero: u.numero, entite: e, pos, materiel: s.provisions.materiel })
        })
        .collect();
    let avant: Vec<f32> = infirmiers.iter().map(|i| i.materiel).collect();
    let faits = soins(r, &patients, &mut infirmiers, H);
    for (i, materiel) in infirmiers.iter().zip(avant) {
        if i.materiel == materiel {
            continue;
        }
        match lues.binary_search_by_key(&i.numero, |l| l.unite.numero) {
            Ok(k) => {
                lues[k].sante.provisions.materiel = i.materiel;
                lues[k].soignee = true;
            }
            Err(_) => {
                if let Ok(mut x) = personnes.get_mut(i.entite) {
                    x.6.provisions.materiel = i.materiel;
                }
            }
        }
    }
    for (k, materiel, sursis) in faits {
        lues[k].soignee = true;
        let s = &mut lues[k].sante;
        s.provisions.materiel = (s.provisions.materiel + materiel).max(0.0);
        if let Blessure::Grave { meurt_au } = s.blessure {
            s.blessure = Blessure::Grave { meurt_au: meurt_au + sursis };
        }
    }
}

/// Ce que la santé sait des véhicules `portes`, qui portent des personnes du créneau.
fn porteurs(catalogue: &Catalogue, portes: &BTreeSet<u32>, (vehicules, aeronefs, navires): &Porteurs) -> Transports {
    if portes.is_empty() {
        return Transports::default();
    }
    Transports {
        en_marche: vehicules
            .iter()
            .filter(|(u, m)| portes.contains(&u.numero) && m.vitesse[0].hypot(m.vitesse[1]) >= ARRET)
            .map(|(u, _)| u.numero)
            .collect(),
        volants: aeronefs.iter().filter(|a| portes.contains(&a.numero)).map(|a| a.numero).collect(),
        nourriciers: navires
            .iter()
            .filter(|n| portes.contains(&n.numero) && catalogue.navire(n.genre).is_some_and(|t| !t.embarcation))
            .map(|n| n.numero)
            .collect(),
    }
}

/// Met à jour une personne `s`, d'après ce qu'elle fait (`a`).
fn une_personne(c: &Contexte, u: &Unite, ty: &TypeUnite, a: &Activite, s: &mut Sante) -> Suite {
    let r = &c.r;
    let regiment = s.regiment.and_then(|x| c.catalogue.regiment(x));
    let (trait_moral, trait_debandade) = regiment.map_or((1.0, 1.0), |x| (x.moral, x.debandade));
    let resistance = 1.0 - r.resistance_xp * s.experience;
    recevoir(c, u.numero, s);
    let pressant = besoins(c, a, &plein(Some(ty)), s);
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
    let sure =
        a.au_repos() && !a.combat && a.pos.is_some_and(|p| tile_sure(p, c.actives, c.zombies, c.stocks, c.donnees));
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
    suite.mort = maladie(c, u.numero, ty, a, suite.mort, s);
    debandade(c, u.numero, a.pos, r.seuil_debandade * trait_debandade, s);
    effets(r, chef, s);
    suite
}

/// Livraisons reçues à ce tick, rangées dans son inventaire ; équipement contre le froid.
fn recevoir(c: &Contexte, numero: u32, s: &mut Sante) {
    let r = &c.r;
    let recu = |ressource: IdRessource| c.recues.get(&(numero, ressource)).copied();
    if recu(r.vetements).is_some_and(|q| q >= 1.0) {
        s.equipement |= VETEMENTS;
    }
    if recu(r.couvertures).is_some_and(|q| q >= 1.0) {
        s.equipement |= COUVERTURE;
    }
    let p = &mut s.provisions;
    p.rations += recu(r.ration).unwrap_or(0.0);
    p.eau += recu(r.eau).unwrap_or(0.0);
    p.medicaments += recu(r.medicaments).unwrap_or(0.0);
    p.materiel += recu(r.materiel).unwrap_or(0.0);
}

/// Faim, soif (à bord d'un navire, les vivres et l'eau du bord, G-06 ; sinon, ce que porte son
/// inventaire, D-05) et fatigue ; `plein` : ses provisions au complet. Rend si un besoin est
/// pressant.
fn besoins(c: &Contexte, a: &Activite, plein: &Provisions, s: &mut Sante) -> bool {
    let r = &c.r;
    if a.a_bord.is_some_and(|v| c.transports.nourriciers.contains(&v)) {
        (s.faim, s.soif) = (0.0, 0.0);
        // Elle débarque l'inventaire plein.
        let p = &mut s.provisions;
        (p.rations, p.eau) = (p.rations.max(plein.rations), p.eau.max(plein.eau));
    } else {
        jauge(&mut s.faim, r.faim_par_heure * H);
        jauge(&mut s.soif, r.soif_par_heure * H);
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
    if fatigue == 0.0 && a.au_repos() {
        fatigue = -r.repos_par_heure;
    }
    jauge(&mut s.fatigue, fatigue * H);
    s.faim > r.seuil_besoins || s.soif > r.seuil_besoins || s.fatigue > r.seuil_besoins
}

/// Moral et usure, ajoutés à `(moral, usure)`, perdus aux pertes arrivées depuis la dernière
/// mise à jour : le chef de sa formation (il commandait les vivants), ou un ami tué près d'elle.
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
            let soins = suffit(s.provisions.medicaments, r.medicaments_chirurgie)
                && suffit(s.provisions.materiel, r.materiel_chirurgie);
            if let (Some(&(hopital, _)), true) = (c.affectations.0.get(&numero), soins) {
                employer(&mut s.provisions.medicaments, r.medicaments_chirurgie);
                employer(&mut s.provisions.materiel, r.materiel_chirurgie);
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

/// Maladie (A-17) : chance de tomber malade (risque sanitaire, froid, faim et fatigue),
/// guérison par les médicaments, sinon une chance de mourir. Rend `mort`, ou la mort de maladie.
fn maladie(c: &Contexte, numero: u32, ty: &TypeUnite, a: &Activite, mort: bool, s: &mut Sante) -> bool {
    let (r, t) = (&c.r, c.t);
    match s.malade {
        None if !mort => {
            let mut froid = a.pos.map_or(0.0, |p| froid_brut(r, c.meteo.au_point(p, c.heure)));
            if s.equipement & VETEMENTS != 0 {
                froid *= 1.0 - r.protection_vetements;
            }
            if s.equipement & COUVERTURE != 0 {
                froid *= 1.0 - r.protection_couvertures;
            }
            if a.a_bord.is_some() {
                froid *= 1.0 - r.protection_abri;
            }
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
        let menace = plus_proche_zombie(p, RAYON_MENACE, c.actives, c.zombies);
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
    provisions,
    regiment,
    precision,
    vitesse
});
crate::etat::format::sauver_struct!(Provisions { rations, eau, medicaments, materiel });
crate::etat::format::sauver_struct!(FileSante { pertes, abattus, blesses, eclats });
crate::etat::format::sauver_struct!(UnitePerdue { numero, formation, rang, pos });
crate::etat::format::sauver_struct!(Eclats { tick, pos, rayon, tirage });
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
    fn l_infirmier_soigne_et_stabilise_a_portee() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.rayon_soins, r.stabilisation, r.materiel_stabilisation_par_heure) = (30.0, 0.25, 0.25);
        r.materiel_legere = 0.2;
        let o = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let p = |pos: Option<Pos>, materiel: f32, blessure: Blessure| Patient { pos, materiel, blessure };
        let h = 1.0 / 3600.0;
        let patients = [
            // Un indemne.
            p(Some(o), 3.0, Blessure::Aucune),
            // Un blessé léger sans matériel à 10 m, un autre à 50 m (trop loin).
            p(Some(o.offset([10.0, 0.0])), 0.0, Blessure::Legere { gueri_au: 0 }),
            p(Some(o.offset([50.0, 0.0])), 0.0, Blessure::Legere { gueri_au: 0 }),
            // Un blessé grave à 20 m ; un autre à bord (sans position au sol).
            p(Some(o.offset([0.0, 20.0])), 0.0, Blessure::Grave { meurt_au: 1000 }),
            p(None, 0.0, Blessure::Grave { meurt_au: 1000 }),
        ];
        // L'infirmier, sa trousse pleine ; un autre à 25 m, plus loin de chacun.
        let infirmier = |numero: u32, pos: Pos, materiel: f32| Infirmier {
            numero,
            entite: Entity::from_raw_u32(numero).unwrap(),
            pos,
            materiel,
        };
        let mut infirmiers = [infirmier(1, o, 3.0), infirmier(2, o.offset([-25.0, 0.0]), 3.0)];
        let faits = soins(&r, &patients, &mut infirmiers, h);
        // Pansement : 0,2 de la trousse au blessé léger proche.
        assert!(faits.iter().any(|&(k, m, s)| k == 1 && (m - 0.2).abs() < 1e-6 && s == 0));
        assert!(!faits.iter().any(|&(k, ..)| k == 0 || k == 2 || k == 4));
        // Stabilisation : le délai ne court plus qu'au quart, 15 ticks de sursis par seconde.
        assert!(faits.iter().any(|&(k, m, s)| k == 3 && m == 0.0 && s == 15));
        // La trousse du plus proche paie les deux.
        assert!((infirmiers[0].materiel - (3.0 - 0.2 - 0.25 * h)).abs() < 1e-6, "{:?}", infirmiers[0]);
        assert_eq!(infirmiers[1].materiel, 3.0);
        // Trousses vides : rien.
        let mut vides = [infirmier(1, o, 0.0)];
        assert!(soins(&r, &patients, &mut vides, h).is_empty());
        assert!(soins(&r, &patients, &mut [], h).is_empty());
    }

    #[test]
    fn inventaire_complete_ou_besoin_du_moment() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.seuil_vivres, r.eau_par_prise, r.materiel_legere, r.materiel_chirurgie) = (0.5, 2.0, 0.2, 2.0);
        let plein = Provisions { rations: 2.0, eau: 4.0, medicaments: 0.0, materiel: 0.2 };
        let mut s = Sante::neuve(None);
        s.provisions = Provisions { eau: 1.0, ..plein };
        let vide = Provisions::default();
        // Rien ne presse : seulement de quoi compléter, quand c'est le moment.
        assert_eq!(manque(&r, &s, &vide, false), vide);
        assert_eq!(manque(&r, &s, &plein, false), Provisions { eau: 3.0, ..vide });
        // La soif, une blessure légère déjà couverte par son pansement, une opération.
        (s.soif, s.blessure) = (0.8, Blessure::Legere { gueri_au: 0 });
        assert_eq!(manque(&r, &s, &vide, false), Provisions { eau: 1.0, ..vide });
        s.blessure = Blessure::Grave { meurt_au: 10 };
        let o = manque(&r, &s, &vide, true);
        assert!((o.materiel - 1.8).abs() < 1e-6 && o.medicaments == 1.0, "{o:?}");
        // Son pansement, complété au dépôt de l'hôpital : assez pour opérer, malgré l'arrondi.
        let mut materiel = s.provisions.materiel + o.materiel;
        assert!(employer(&mut materiel, r.materiel_chirurgie) && materiel < 1e-6, "{materiel}");
        assert!(!employer(&mut 1.5, 2.0));
        // Vue du client : en part du plein, au complet s'il n'en emporte pas.
        assert_eq!(s.vue(&plein).provisions, [255, 64, 255, 255]);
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

    #[test]
    fn froid_vent_et_pluie() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        r.temperature_froid = 5.0;
        r.echelle_froid = 10.0;
        let calme = beta1_common::protocol::MeteoLocale::CALME;
        let doux = beta1_common::protocol::MeteoLocale { temperature: 20, vent: [0, 0], pluie: 0, neige: 0, ..calme };
        assert_eq!(froid_brut(&r, doux), 0.0);
        let gel = beta1_common::protocol::MeteoLocale { temperature: -5, ..doux };
        assert!((froid_brut(&r, gel) - 1.0).abs() < 1e-6);
        let tempete = beta1_common::protocol::MeteoLocale { vent: [20, 0], pluie: 5, ..gel };
        assert!(froid_brut(&r, tempete) > 1.5);
    }
}
