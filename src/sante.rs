//! Santé, moral et usure des personnes (A-16, A-17, A-18 ; SYSTEMES, soldats, corps et maladies).
//!
//! Chaque fantassin porte un [`Sante`] : jauges de **fatigue**, de **moral**, de **faim**, de
//! **soif**, d'**usure psychologique** et d'**expérience**, blessure, maladie, débandade. Les
//! véhicules n'en ont pas : leur équipage n'est pas simulé.
//!
//! **Une fois par seconde** ([`PERIODE`]), pas à chaque tick : les jauges changent lentement,
//! et cela divise leur coût par 20 (P-00). Les **événements ponctuels** (un ami tué près de
//! soi, le chef de groupe perdu, un zombie abattu, un éclat d'obus ami, une blessure par le
//! souffle) sont mis en file à chaque tick ([`FileSante`]) et appliqués à la mise à jour
//! suivante ; leurs effets s'additionnent dans un ordre fixe : l'ordre d'arrivée au cours
//! d'une seconde ne change pas le résultat. Comme un journal d'événements rejoué à chaque
//! intervalle de collecte, plutôt qu'une alerte traitée à chaud.
//!
//! - **Besoins** : faim et soif montent (sauf à bord d'un navire, qui nourrit ses passagers) ;
//!   au-delà du seuil, la personne demande une ration ou de l'eau au dépôt à portée (ou à un
//!   véhicule logistique arrêté près d'elle, [`crate::logistique`]) ; servie, sa jauge retombe à zéro. Par temps froid, elle demande
//!   aussi des vêtements chauds et une couverture, gardés ensuite.
//! - **Fatigue** : la marche, la course, le travail et le combat la font monter, le repos
//!   la fait baisser. Elle augmente le risque d'accident et de maladie.
//! - **Moral** : le combat, les besoins pressants, les pertes et les corps le font baisser ;
//!   le repos et un chef de groupe vivant à portée le remontent. Sous un seuil, la personne
//!   se **débande** : elle n'obéit plus, ne tire plus, et fuit à l'opposé du zombie le plus
//!   proche ([`but_voulu`]) jusqu'à retrouver un moral suffisant. Les traits de son régiment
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

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IdRegiment, IdRessource, IdUnite, ReglesSante};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    CASE_CORPS, CASES_CORPS, S_BLESSE, S_BLESSE_GUERRE, S_DEBANDADE, S_GRAVE, S_INAPTE, S_MALADE, S_OPERE, S_PSYCHIQUE,
    SanteVue,
};
use beta1_common::rng::{hash3, uniform};

use crate::aeronefs::Aeronef;
use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::corps::Corps;
use crate::logistique::{Demande, Depot, Livraison, Service};
use crate::meteo::{Horloge, Meteo};
use crate::tiles::{Donnees, TilesActives};
use crate::unites::{ABord, Feu, Mobile, Ordre, TirEffectue, Unite};
use crate::zombies::{Stocks, Zombies};

/// Période de la mise à jour des jauges (ticks) : 1 s.
pub const PERIODE: u64 = 20;
/// Période de la carte de risque sanitaire (ticks) : 1 min de jeu.
pub const PERIODE_CARTE: u64 = 1200;
/// Tick de la carte dans sa période : à l'écart des autres tâches à la minute.
const PHASE_CARTE: u64 = 600;
/// Une arme qui a tiré (ou vu un zombie) depuis moins que cela : la personne est au combat (ticks).
const COMBAT: u64 = 200;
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
    /// Soins reçus pas encore employés : médicaments, matériel médical.
    pub reserve: [f32; 2],
    /// Régiment, dont les traits s'appliquent.
    pub regiment: Option<IdRegiment>,
    /// Facteur de précision du tir (expérience, chef, blessure, maladie), recalculé chaque seconde.
    pub precision: f32,
    /// Facteur de vitesse (blessure, maladie), recalculé chaque seconde.
    pub vitesse: f32,
}

impl Sante {
    /// Personne fraîche au départ : reposée, nourrie, moral entier, sans expérience.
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
            reserve: [0.0; 2],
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

    /// État vu par le client.
    pub fn vue(&self) -> SanteVue {
        let o = |x: f32| (x * 255.0).round().clamp(0.0, 255.0) as u8;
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
        SanteVue {
            fatigue: o(self.fatigue),
            moral: o(self.moral),
            faim: o(self.faim),
            soif: o(self.soif),
            usure: o(self.usure),
            experience: o(self.experience),
            etat,
        }
    }
}

/// Point que l'unité veut rejoindre : sa fuite si elle se débande, sinon le but de son ordre.
pub fn but_voulu(ordre: &Ordre, sante: Option<&Sante>) -> Option<Pos> {
    match sante.and_then(|s| s.debandade) {
        Some(fuite) => Some(fuite),
        None => ordre.but(),
    }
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

/// Événements ponctuels en attente de la prochaine mise à jour.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct FileSante {
    /// Unités perdues : (numéro, (formation, rang), position).
    pub pertes: Vec<(u32, (u32, u16), Pos)>,
    /// Zombies abattus, par tireur.
    pub abattus: BTreeMap<u32, u32>,
    /// Blessures venues d'ailleurs : (unité, grave).
    pub blesses: Vec<(u32, bool)>,
    /// Impacts d'obus amis : (point, rayon d'effet, tirage).
    pub eclats: Vec<(Pos, f32, u64)>,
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

/// Patients choisis pour une opération à cette seconde : patient → (hôpital, position de l'hôpital).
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
        let hopitaux = hopitaux_fixes(app);
        app.insert_resource(HopitauxFixes(hopitaux))
            .init_resource::<FileSante>()
            .init_resource::<CarteSanitaire>()
            .init_resource::<Affectations>()
            .add_message::<UnitePerdue>()
            .add_message::<Blesse>()
            .add_message::<Deces>()
            .add_message::<Reaffectation>()
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(crate::unites::Deploiement))
            .add_systems(FixedUpdate, cartographier.in_set(Phase::Perception))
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
            commands.entity(e).insert(s);
        }
    }
}

/// Met en file les événements de ce tick : pertes, zombies abattus, blessures, éclats.
fn collecter(
    catalogue: Res<Catalogue>,
    mut pertes: MessageReader<UnitePerdue>,
    mut abattus: MessageReader<crate::unites::Abattu>,
    mut blesses: MessageReader<Blesse>,
    mut tirs: MessageReader<TirEffectue>,
    tick: Res<Tick>,
    mut file: ResMut<FileSante>,
) {
    let f = &mut *file;
    for p in pertes.read() {
        f.pertes.push((p.numero, (p.formation, p.rang), p.pos));
    }
    for a in abattus.read() {
        *f.abattus.entry(a.tireur).or_insert(0) += 1;
    }
    for b in blesses.read() {
        f.blesses.push((b.unite, b.grave));
    }
    for (k, t) in tirs.read().enumerate() {
        let rayon = catalogue
            .arme(t.arme)
            .and_then(|a| a.munitions.get(usize::from(t.munition)))
            .map_or(0.0, |m| m.rayon_effet);
        if rayon > 0.0 {
            f.eclats.push((t.vers, rayon, hash3(tick.0, k as u64, 0x45_434c)));
        }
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

/// Ce que la santé lit d'une personne.
type Personne = (
    &'static Unite,
    Option<&'static Mobile>,
    Option<&'static ABord>,
    &'static Ordre,
    Option<&'static Feu>,
    &'static mut Sante,
);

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

/// Tile sûre (provisoire, en attendant les tiles sûres de la colonisation, A-15) : la tile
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

/// Une fois par seconde, ce que les personnes demandent aux dépôts : vivres, eau, équipement
/// contre le froid, soins ; et les blessés graves choisis pour une opération.
#[allow(clippy::too_many_arguments)]
fn demander(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (meteo, horloge): (Res<Meteo>, Res<Horloge>),
    fixes: Res<HopitauxFixes>,
    actives: Res<TilesActives>,
    zombies: Query<&Zombies>,
    constructions: Query<&Construction>,
    personnes: Query<(&Unite, &Mobile, &Sante)>,
    mut affectations: ResMut<Affectations>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    affectations.0.clear();
    let Some(r) = catalogue.sante().copied() else { return };
    let heure = horloge.heure(tick.0);
    let mut liste: Vec<_> = personnes.iter().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let mut d = |u: &Unite, pos: Pos, ressource: IdRessource, quantite: f32| {
        if quantite > 0.0 {
            demandes.write(Demande { demandeur: u.numero, chantier: false, portee: 0.0, pos, ressource, quantite });
        }
    };
    // Opérations : les blessés graves dans le rayon d'un hôpital qui a un lit libre, ceux qui
    // ont le moins de temps d'abord.
    let hop = hopitaux(&catalogue, &r, &fixes, &constructions, &actives, &zombies);
    let mut occupes: BTreeMap<u32, u16> = BTreeMap::new();
    for (_, _, s) in &liste {
        if let Blessure::Operee { hopital, .. } = s.blessure {
            *occupes.entry(hopital).or_insert(0) += 1;
        }
    }
    let mut graves: Vec<(u64, u32, Pos)> = liste
        .iter()
        .filter_map(|(u, m, s)| match s.blessure {
            Blessure::Grave { meurt_au } => Some((meurt_au, u.numero, m.pos)),
            _ => None,
        })
        .collect();
    graves.sort_unstable_by_key(|g| (g.0, g.1));
    for (_, numero, p) in graves {
        let libre = hop
            .iter()
            .find(|(n, q, rayon, lits)| p.distance(*q) <= *rayon && occupes.get(n).copied().unwrap_or(0) < *lits);
        if let Some(&(n, q, _, _)) = libre {
            *occupes.entry(n).or_insert(0) += 1;
            affectations.0.insert(numero, (n, q));
        }
    }
    for (u, m, s) in liste {
        if s.faim > r.seuil_vivres {
            d(u, m.pos, r.ration, 1.0);
        }
        if s.soif > r.seuil_vivres {
            d(u, m.pos, r.eau, r.eau_par_prise);
        }
        if froid_brut(&r, meteo.au_point(m.pos, heure)) > 0.0 {
            if s.equipement & VETEMENTS == 0 {
                d(u, m.pos, r.vetements, 1.0);
            }
            if s.equipement & COUVERTURE == 0 {
                d(u, m.pos, r.couvertures, 1.0);
            }
        }
        // Soins : ce qui manque à la réserve.
        let (mut medicaments, mut materiel) = (0.0f32, 0.0f32);
        if s.malade == Some(0) {
            medicaments += r.medicaments_maladie;
        }
        if s.blessure == (Blessure::Legere { gueri_au: 0 }) {
            materiel += r.materiel_legere;
        }
        // Trousse de l'infirmier : il la refait au dépôt.
        if catalogue.unite(u.genre).is_some_and(|t| t.infirmier) {
            materiel += r.trousse;
        }
        if let Some(&(_, q)) = affectations.0.get(&u.numero) {
            // L'opération puise au dépôt de l'hôpital.
            d(u, q, r.medicaments, (r.medicaments_chirurgie + medicaments - s.reserve[0]).max(0.0));
            d(u, q, r.materiel, (r.materiel_chirurgie + materiel - s.reserve[1]).max(0.0));
            continue;
        }
        d(u, m.pos, r.medicaments, (medicaments - s.reserve[0]).max(0.0));
        d(u, m.pos, r.materiel, (materiel - s.reserve[1]).max(0.0));
    }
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

/// Ce que [`soins`] sait d'une personne.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Patient {
    /// Position, au sol (ni à bord ni sans position).
    pos: Option<Pos>,
    /// Infirmier apte.
    infirmier: bool,
    /// Matériel médical de sa réserve (sa trousse, pour un infirmier).
    materiel: f32,
    /// Blessure.
    blessure: Blessure,
}

/// Soins des infirmiers (A-18), une fois par seconde (`h` : la période en heures) : chaque
/// blessé au sol, par rang, est pris par l'infirmier apte le plus proche à moins de
/// `rayon_soins` qui a de quoi (à égalité, le premier). Blessé léger pas encore soigné et sans
/// matériel : l'infirmier lui donne de sa trousse ce qui manque à un pansement. Blessé grave :
/// il le stabilise, pour un peu de matériel ; le délai avant sa mort ne court plus qu'à la
/// vitesse `stabilisation`. Rend (rang, matériel en plus ou en moins, ticks de sursis).
fn soins(r: &ReglesSante, patients: &[Patient], h: f32) -> Vec<(usize, f32, u64)> {
    let mut trousses: Vec<(usize, Pos, f32)> = patients
        .iter()
        .enumerate()
        .filter(|(_, p)| p.infirmier)
        .filter_map(|(k, p)| p.pos.map(|q| (k, q, p.materiel)))
        .collect();
    let mut faits = Vec::new();
    if trousses.is_empty() {
        return faits;
    }
    let cout_grave = r.materiel_stabilisation_par_heure * h;
    let sursis = ((1.0 - r.stabilisation) * PERIODE as f32).round() as u64;
    for (k, p) in patients.iter().enumerate() {
        let Some(q) = p.pos else { continue };
        let (besoin, gagne) = match p.blessure {
            Blessure::Legere { gueri_au: 0 } if p.materiel < r.materiel_legere => (r.materiel_legere - p.materiel, 0),
            Blessure::Grave { .. } => (cout_grave, sursis),
            _ => continue,
        };
        let choisi = trousses
            .iter_mut()
            .filter(|(_, x, m)| q.distance(*x) <= r.rayon_soins && *m >= besoin)
            .min_by(|a, b| q.distance(a.1).total_cmp(&q.distance(b.1)).then(a.0.cmp(&b.0)));
        let Some((j, _, m)) = choisi else { continue };
        *m -= besoin;
        faits.push((*j, -besoin, 0));
        // Pansement : le matériel passe dans sa réserve ; stabilisation : le matériel est usé.
        faits.push((k, if gagne == 0 { besoin } else { 0.0 }, gagne));
    }
    faits
}

/// Une nouvelle blessure : grave avec la part du catalogue ; une blessure grave en cours le
/// reste, une légère peut s'aggraver.
fn blesser(s: &mut Sante, r: &ReglesSante, grave: bool, t: u64) {
    match (s.blessure, grave) {
        (Blessure::Aucune | Blessure::Legere { .. } | Blessure::Convalescence { .. }, true) => {
            s.blessure = Blessure::Grave { meurt_au: t + (r.delai_chirurgie * 20.0) as u64 };
        }
        (Blessure::Aucune, false) => s.blessure = Blessure::Legere { gueri_au: 0 },
        _ => {}
    }
}

/// Mise à jour des jauges, une fois par seconde, par numéro croissant.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn mettre_a_jour(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    (meteo, horloge, carte): (Res<Meteo>, Res<Horloge>, Res<CarteSanitaire>),
    (actives, stocks, donnees): (Res<TilesActives>, Res<Stocks>, Res<Donnees>),
    zombies: Query<&Zombies>,
    vehicules: Query<(&Unite, &Mobile), Without<Sante>>,
    (aeronefs, navires): (Query<&Aeronef>, Query<&crate::navires::Navire>),
    affectations: Res<Affectations>,
    mut livraisons: MessageReader<Livraison>,
    mut file: ResMut<FileSante>,
    mut personnes: Query<Personne>,
    (mut deces, mut reaffectations): (MessageWriter<Deces>, MessageWriter<Reaffectation>),
) {
    let recues = crate::logistique::livrees(livraisons.read());
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let Some(r) = catalogue.sante().copied() else { return };
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let heure = horloge.heure(t);
    let dt = PERIODE as f32 / beta1_common::protocol::TICKS_PER_SECOND as f32;
    let h = dt / HEURE;
    let evenements = std::mem::take(&mut *file);
    // Véhicules terrestres en marche (accidents des passagers) ; aéronefs : pas d'accident.
    let en_marche: BTreeMap<u32, bool> =
        vehicules.iter().map(|(u, m)| (u.numero, m.vitesse[0].hypot(m.vitesse[1]) >= ARRET)).collect();
    let volants: std::collections::BTreeSet<u32> = aeronefs.iter().map(|a| a.numero).collect();
    // Navires qui nourrissent leurs passagers : tous, sauf les engins de débarquement.
    let nourriciers: std::collections::BTreeSet<u32> = navires
        .iter()
        .filter(|n| catalogue.navire(n.genre).is_some_and(|t| !t.embarcation))
        .map(|n| n.numero)
        .collect();
    let mut liste: Vec<_> = personnes.iter_mut().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    // Soins des infirmiers, avant les suites des blessures.
    let patients: Vec<Patient> = liste
        .iter()
        .map(|(u, m, a_bord, _, _, s)| Patient {
            pos: m.filter(|_| a_bord.is_none()).map(|m| m.pos),
            infirmier: catalogue.unite(u.genre).is_some_and(|t| t.infirmier) && s.peut_travailler(),
            materiel: s.reserve[1],
            blessure: s.blessure,
        })
        .collect();
    for (rang, materiel, sursis) in soins(&r, &patients, h) {
        let s = &mut liste[rang].5;
        s.reserve[1] = (s.reserve[1] + materiel).max(0.0);
        if let Blessure::Grave { meurt_au } = s.blessure {
            s.blessure = Blessure::Grave { meurt_au: meurt_au + sursis };
        }
    }
    // Chef de chaque formation : le plus petit rang des vivants (D-01 : un chef tué est
    // remplacé par le suivant) ; formation → (rang, numéro, position au sol).
    let mut chefs: BTreeMap<u32, (u16, u32, Option<Pos>)> = BTreeMap::new();
    for (u, m, ..) in &liste {
        let c = chefs.entry(u.formation).or_insert((u.rang, u.numero, m.map(|m| m.pos)));
        if (u.rang, u.numero) < (c.0, c.1) {
            *c = (u.rang, u.numero, m.map(|m| m.pos));
        }
    }
    for (u, m, a_bord, ordre, feu, sante) in liste {
        let mut s = *sante;
        let Some(ty) = catalogue.unite(u.genre) else { continue };
        let pos = m.map(|m| m.pos);
        let trait_moral = s.regiment.and_then(|x| catalogue.regiment(x)).map_or(1.0, |x| x.moral);
        let trait_debandade = s.regiment.and_then(|x| catalogue.regiment(x)).map_or(1.0, |x| x.debandade);
        let resistance = 1.0 - r.resistance_xp * s.experience;
        let sel = |k: u64| alea(graine, u.numero, t, k);
        // Activité.
        let vitesse = m.map_or(0.0, |m| m.vitesse[0].hypot(m.vitesse[1]));
        let a_l_arret = vitesse < ARRET;
        let course = vitesse > ty.vitesse_marche * 1.2;
        let combat = feu.is_some_and(|f| f.dernier() > 0 && t.saturating_sub(f.dernier()) < COMBAT);
        let (chantier, corps) = match (*ordre, pos) {
            (Ordre::Batir { chantier: Some(_), but: Some(b), .. }, Some(p)) => (p.distance(b) < AU_TRAVAIL, false),
            (Ordre::Decontaminer { but: Some(b), .. }, Some(p)) => (false, p.distance(b) < AU_TRAVAIL),
            (Ordre::Incinerer { etape: crate::unites::EtapeIncineration::Cherche, but: Some(b), .. }, Some(p)) => {
                (false, p.distance(b) < AU_TRAVAIL)
            }
            _ => (false, false),
        };
        let travail = (chantier || corps) && s.peut_travailler();
        // Livraisons.
        if recues.get(&(u.numero, r.ration)).is_some_and(|&q| q >= 1.0) {
            s.faim = 0.0;
        }
        if recues.get(&(u.numero, r.eau)).is_some_and(|&q| q >= r.eau_par_prise * 0.999) {
            s.soif = 0.0;
        }
        if recues.get(&(u.numero, r.vetements)).is_some_and(|&q| q >= 1.0) {
            s.equipement |= VETEMENTS;
        }
        if recues.get(&(u.numero, r.couvertures)).is_some_and(|&q| q >= 1.0) {
            s.equipement |= COUVERTURE;
        }
        s.reserve[0] += recues.get(&(u.numero, r.medicaments)).copied().unwrap_or(0.0);
        s.reserve[1] += recues.get(&(u.numero, r.materiel)).copied().unwrap_or(0.0);
        // Besoins ; à bord d'un navire, les vivres et l'eau du bord (G-06).
        if a_bord.is_some_and(|b| nourriciers.contains(&b.vehicule)) {
            (s.faim, s.soif) = (0.0, 0.0);
        } else {
            jauge(&mut s.faim, r.faim_par_heure * h);
            jauge(&mut s.soif, r.soif_par_heure * h);
        }
        let mut fatigue = 0.0;
        if !a_l_arret {
            fatigue += if course { r.fatigue_course_par_heure } else { r.fatigue_marche_par_heure };
        }
        if travail {
            fatigue += r.fatigue_travail_par_heure;
        }
        if combat {
            fatigue += r.fatigue_combat_par_heure;
        }
        if fatigue == 0.0 && (a_l_arret || a_bord.is_some()) {
            fatigue = -r.repos_par_heure;
        }
        jauge(&mut s.fatigue, fatigue * h);
        let pressant = s.faim > r.seuil_besoins || s.soif > r.seuil_besoins || s.fatigue > r.seuil_besoins;
        // Chef de groupe vivant à portée.
        let chef = chefs
            .get(&u.formation)
            .is_some_and(|&(_, n, c)| n != u.numero && c.zip(pos).is_some_and(|(c, p)| c.distance(p) <= r.rayon_chef));
        // Moral et usure : les pertes de ce qui s'est passé.
        let (mut moral, mut usure) = (0.0f32, 0.0f32);
        if combat {
            moral -= r.moral_combat_par_heure * h;
            usure += r.usure_combat_par_heure * h;
        }
        if pressant {
            moral -= r.moral_besoins_par_heure * h;
        }
        if corps && s.peut_travailler() {
            moral -= r.moral_corps_par_heure * h;
            usure += r.usure_corps_par_heure * h;
        }
        for &(numero, (formation, rang), lieu) in &evenements.pertes {
            if numero == u.numero {
                continue;
            }
            // Le chef de sa formation : il commandait les vivants.
            let chef_perdu = formation == u.formation && chefs.get(&formation).is_none_or(|&(r, ..)| rang < r);
            if chef_perdu {
                moral -= r.moral_perte_chef;
                usure += r.usure_perte_chef;
            } else if pos.is_some_and(|p| p.distance(lieu) <= r.rayon_pertes) {
                moral -= r.moral_perte_ami;
                usure += r.usure_perte_ami;
            }
        }
        moral *= trait_moral;
        if !combat && !pressant {
            moral += r.moral_repos_par_heure * h;
            if chef {
                moral += r.moral_chef_par_heure * h;
            }
        }
        jauge(&mut s.moral, moral);
        // Repos en tile sûre : l'usure baisse, le blessé psychique guérit.
        let sure = (a_l_arret || a_bord.is_some())
            && !combat
            && pos.is_some_and(|p| tile_sure(p, &actives, &zombies, &stocks, &donnees));
        if sure {
            usure -= r.usure_repos_par_heure * h;
        }
        jauge(&mut s.usure, if usure > 0.0 { usure * resistance } else { usure });
        if s.psychique > 0.0 {
            if sure {
                s.psychique = (s.psychique - dt).max(0.0);
                if s.psychique == 0.0 {
                    s.usure = (r.seuil_psychique - r.marge_retour).max(0.0);
                }
            }
        } else if s.usure >= r.seuil_psychique && !s.blesse_guerre {
            s.psychique = r.duree_psychique.max(dt);
            s.debandade = None;
            info!("unité {} : blessé psychique au tick {t}", u.numero);
        }
        // Expérience : au combat, au travail.
        let mut xp = 0.0;
        if combat {
            xp += r.xp_combat_par_heure * h;
        }
        if travail {
            xp += r.xp_travail_par_heure * h;
        }
        xp += r.xp_abattu * evenements.abattus.get(&u.numero).copied().unwrap_or(0) as f32;
        jauge(&mut s.experience, xp);
        // Blessures : accidents, éclats d'obus amis, souffle.
        let accident = r.accident_chantier_par_heure * f32::from(u8::from(chantier && travail))
            + r.accident_vehicule_par_heure
                * f32::from(u8::from(
                    a_bord.is_some_and(|b| !volants.contains(&b.vehicule) && en_marche.get(&b.vehicule) == Some(&true)),
                ));
        let mut blessures: Vec<bool> = Vec::new();
        if accident > 0.0 && sel(1) < accident * h * (1.0 + r.facteur_fatigue * s.fatigue) {
            blessures.push(sel(2) < r.part_grave);
        }
        if let Some(p) = pos {
            for (k, &(impact, rayon, id)) in evenements.eclats.iter().enumerate() {
                let d = p.distance(impact);
                if d < rayon && alea(graine, u.numero, id, 3 + k as u64) < r.eclats * (1.0 - d / rayon) {
                    blessures.push(alea(graine, u.numero, id, 4 + k as u64) < r.part_grave);
                }
            }
        }
        blessures.extend(evenements.blesses.iter().filter(|(n, _)| *n == u.numero).map(|&(_, g)| g));
        for grave in blessures {
            blesser(&mut s, &r, grave, t);
            info!("unité {} blessée ({}) au tick {t}", u.numero, if grave { "grave" } else { "légère" });
        }
        // Soins et suites des blessures.
        let mut mort = false;
        match s.blessure {
            Blessure::Aucune => {}
            Blessure::Legere { gueri_au: 0 } => {
                if s.reserve[1] >= r.materiel_legere {
                    s.reserve[1] -= r.materiel_legere;
                    s.blessure = Blessure::Legere { gueri_au: t + (r.duree_legere * 20.0) as u64 };
                }
            }
            Blessure::Legere { gueri_au } => {
                if t >= gueri_au {
                    s.blessure = Blessure::Aucune;
                }
            }
            Blessure::Grave { meurt_au } => {
                let soins = s.reserve[0] >= r.medicaments_chirurgie && s.reserve[1] >= r.materiel_chirurgie;
                if let (Some(&(hopital, _)), true) = (affectations.0.get(&u.numero), soins) {
                    s.reserve[0] -= r.medicaments_chirurgie;
                    s.reserve[1] -= r.materiel_chirurgie;
                    s.blessure = Blessure::Operee { hopital, fin: t + (r.duree_chirurgie * 20.0) as u64 };
                    info!("unité {} opérée à l'hôpital {hopital:#x} au tick {t}", u.numero);
                } else if t >= meurt_au {
                    mort = true;
                    info!("unité {} morte de ses blessures au tick {t}", u.numero);
                }
            }
            Blessure::Operee { fin, .. } => {
                if t >= fin {
                    let amputee = sel(5) < r.part_amputation;
                    s.blessure = Blessure::Convalescence { fin: t + (r.duree_convalescence * 20.0) as u64, amputee };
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
                                reaffectations.write(Reaffectation { unite: u.numero, genre });
                                info!("unité {} amputée, réaffectée au tick {t}", u.numero);
                            }
                            None => {
                                s.blesse_guerre = true;
                                info!("unité {} amputée, blessé de guerre au tick {t}", u.numero);
                            }
                        }
                    }
                }
            }
        }
        // Maladie.
        match s.malade {
            None if !mort => {
                let mut froid = pos.map_or(0.0, |p| froid_brut(&r, meteo.au_point(p, heure)));
                if s.equipement & VETEMENTS != 0 {
                    froid *= 1.0 - r.protection_vetements;
                }
                if s.equipement & COUVERTURE != 0 {
                    froid *= 1.0 - r.protection_couvertures;
                }
                if a_bord.is_some() {
                    froid *= 1.0 - r.protection_abri;
                }
                let mut risque = r.risque_fond + pos.map_or(0.0, |p| carte.en(p));
                if corps && !ty.sanitaire {
                    risque += r.risque_decontamination;
                }
                let p = r.maladie_par_heure * h * risque * (1.0 + froid) * (1.0 + s.faim + s.fatigue);
                if sel(6) < p {
                    s.malade = Some(0);
                    info!("unité {} malade au tick {t}", u.numero);
                }
            }
            Some(0) => {
                if s.reserve[0] >= r.medicaments_maladie {
                    s.reserve[0] -= r.medicaments_maladie;
                    s.malade = Some(t + (r.duree_guerison * 20.0) as u64);
                } else if sel(7) < r.mortalite_par_heure * h {
                    mort = true;
                    info!("unité {} morte de maladie au tick {t}", u.numero);
                }
            }
            Some(fin) if t >= fin => s.malade = None,
            Some(_) | None => {}
        }
        // Débandade : sous le seuil (réduit par le régiment), elle fuit ce qui la menace.
        let seuil = r.seuil_debandade * trait_debandade;
        if s.inapte() {
            s.debandade = None;
        } else if s.debandade.is_some() {
            if s.moral >= r.sortie_debandade {
                s.debandade = None;
                info!("unité {} se ressaisit au tick {t}", u.numero);
            }
        } else if s.moral < seuil
            && let Some(p) = pos
        {
            let menace = plus_proche_zombie(p, RAYON_MENACE, &actives, &zombies);
            let v = menace.map_or([0.0, 0.0], |z| z.vector_to(p));
            let n = v[0].hypot(v[1]);
            let fuite = if n > 0.0 {
                p.offset([v[0] / n * r.distance_fuite, v[1] / n * r.distance_fuite])
            } else {
                // Rien en vue : elle se terre sur place.
                p
            };
            s.debandade = Some(fuite);
            info!("unité {} se débande au tick {t}", u.numero);
        }
        // Effets.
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
        if mort {
            deces.write(Deces { unite: u.numero });
        }
        if *sante != s {
            let mut sante = sante;
            *sante = s;
        }
    }
}

crate::sauvegarde::format::sauver_struct!(Sante {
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
    reserve,
    regiment,
    precision,
    vitesse
});
crate::sauvegarde::format::sauver_struct!(FileSante { pertes, abattus, blesses, eclats });
crate::sauvegarde::format::sauver_struct!(CarteSanitaire { tiles });

impl crate::sauvegarde::format::Sauver for Blessure {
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

impl Blessure {
    /// Code et paramètres, pour le hash d'état.
    pub fn code(&self) -> (u64, u64) {
        match *self {
            Blessure::Aucune => (0, 0),
            Blessure::Legere { gueri_au } => (1, gueri_au),
            Blessure::Grave { meurt_au } => (2, meurt_au),
            Blessure::Operee { hopital, fin } => (3 | u64::from(hopital) << 8, fin),
            Blessure::Convalescence { fin, amputee } => (4 | u64::from(amputee) << 8, fin),
        }
    }
}

/// Hash d'une santé, pour le hash d'état.
pub fn hacher(mut h: u64, s: &Sante) -> u64 {
    let b = |x: f32| u64::from(x.to_bits());
    h = hash3(h ^ b(s.fatigue) << 32 ^ b(s.moral), b(s.faim) << 32 | b(s.soif), b(s.usure) << 32 | b(s.experience));
    let (c, x) = s.blessure.code();
    h = hash3(h ^ c, x, b(s.psychique) | u64::from(s.blesse_guerre) << 32 | u64::from(s.equipement) << 40);
    h = hash3(h, s.malade.unwrap_or(u64::MAX), s.debandade.map_or(u64::MAX, crate::determinisme::pos_bits));
    h = hash3(h, b(s.reserve[0]) << 32 | b(s.reserve[1]), s.regiment.map_or(u64::MAX, |x| u64::from(x.0)));
    hash3(h, b(s.precision), b(s.vitesse))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l_infirmier_soigne_et_stabilise_a_portee() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.rayon_soins, r.trousse, r.stabilisation, r.materiel_stabilisation_par_heure) = (30.0, 3.0, 0.25, 0.25);
        r.materiel_legere = 0.2;
        let o = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let p = |pos: Option<Pos>, infirmier: bool, materiel: f32, blessure: Blessure| Patient {
            pos,
            infirmier,
            materiel,
            blessure,
        };
        let h = 1.0 / 3600.0;
        let patients = [
            // L'infirmier, sa trousse pleine.
            p(Some(o), true, 3.0, Blessure::Aucune),
            // Un blessé léger sans matériel à 10 m, un autre à 50 m (trop loin).
            p(Some(o.offset([10.0, 0.0])), false, 0.0, Blessure::Legere { gueri_au: 0 }),
            p(Some(o.offset([50.0, 0.0])), false, 0.0, Blessure::Legere { gueri_au: 0 }),
            // Un blessé grave à 20 m ; un autre à bord (sans position au sol).
            p(Some(o.offset([0.0, 20.0])), false, 0.0, Blessure::Grave { meurt_au: 1000 }),
            p(None, false, 0.0, Blessure::Grave { meurt_au: 1000 }),
        ];
        let faits = soins(&r, &patients, h);
        // Pansement : 0,2 de la trousse au blessé léger proche.
        assert!(faits.iter().any(|&(k, m, s)| k == 1 && (m - 0.2).abs() < 1e-6 && s == 0));
        assert!(!faits.iter().any(|&(k, ..)| k == 2 || k == 4));
        // Stabilisation : le délai ne court plus qu'au quart, 15 ticks de sursis par seconde.
        assert!(faits.iter().any(|&(k, m, s)| k == 3 && m == 0.0 && s == 15));
        // La trousse paie les deux.
        let pris: f32 = faits.iter().filter(|f| f.0 == 0).map(|f| f.1).sum();
        assert!((pris + 0.2 + 0.25 * h).abs() < 1e-6, "{pris}");
        // Trousse vide, ou infirmier inapte : rien.
        let mut vide = patients;
        vide[0].materiel = 0.0;
        assert!(soins(&r, &vide, h).is_empty());
        vide[0] = p(Some(o), false, 3.0, Blessure::Aucune);
        assert!(soins(&r, &vide, h).is_empty());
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
        let v = s.vue();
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

    #[test]
    fn debandade_suit_la_fuite() {
        let p = Pos { tile: TileId { ix: 1, iy: 2 }, local: [0.0, 0.0] };
        let q = p.offset([100.0, 0.0]);
        let mut s = Sante::neuve(None);
        assert_eq!(but_voulu(&Ordre::Rejoindre { but: q }, Some(&s)), Some(q));
        s.debandade = Some(p);
        assert_eq!(but_voulu(&Ordre::Rejoindre { but: q }, Some(&s)), Some(p));
        assert_eq!(but_voulu(&Ordre::Tenir, None), None);
    }
}
