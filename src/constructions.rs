//! Constructions (CONSTRUCTIONS.md, B-05) : chantiers posés par les joueurs, bâtis
//! par des bâtisseurs avec des matériaux pris au dépôt ; bâtis, ils ferment le
//! passage de leurs cases.
//!
//! Comme un déploiement déclaratif : poser un chantier écrit l'état voulu (un
//! élément, ici) ; les bâtisseurs envoyés bâtir une zone ([`crate::unites`],
//! ordre `Batir`) choisissent eux-mêmes un chantier ouvert, et le chantier
//! avance quand tout ce qu'il lui faut est réuni.
//!
//! - **Pose** (phase Entrees) : ordre `Construire`, avec ou sans unité : un élément,
//!   une ligne ou une part d'un plan, chaque élément jugé seul, dans l'ordre. Refusé
//!   hors des tiles actives, hors de la terre où l'on marche, dans l'eau, sur
//!   une autre construction du même niveau, ou sans l'élément du dessous (même
//!   type, même centre, même cap) ; les refus vont à l'auteur de l'ordre
//!   ([`PoseJugee`], que le réseau lui envoie). Le chantier prend son numéro dans
//!   la suite des unités : les livraisons des dépôts le désignent comme elles.
//! - **Matériaux** (phase Logistique) : quand ses bâtisseurs sont là, le
//!   chantier demande une fois par seconde ce qui lui manque aux dépôts à moins de
//!   sa portée des matériaux (catalogue) ([`crate::logistique`]) ; la terre se prend
//!   sur place.
//! - **Travail** (phase Logistique, après le service des dépôts) : il avance à chaque
//!   tick où il a au moins `batisseurs_min` bâtisseurs à pied d'œuvre, tous ses
//!   matériaux, une emprise libre (ni zombie, ni unité, ni corps) et l'élément du
//!   dessous bâti ; d'autant plus vite qu'il a de bâtisseurs, jusqu'au double du
//!   minimum (deux fois plus vite). Le plugin des unités, qui connaît leurs ordres et
//!   leur santé, annonce les bâtisseurs ([`Batisseur`]) et les unités dans l'emprise
//!   ([`Degager`]), qu'il en écarte. Sans avancer depuis 2 min, ses bâtisseurs là, il
//!   est bloqué (`C_BLOQUE`, alerte commune).
//! - **Bâtie** : les cases de 2 m que touche son emprise perdent le passage des
//!   piétons et des zombies ; un élément dont le haut dépasse l'œil coupe aussi
//!   la vue (on tire par-dessus un mur de HESCO, pas par-dessus un conteneur).
//!   Le plugin des tiles l'applique ([`Bloquer`]) ; disparue, il les rouvre
//!   ([`crate::tiles::Debloquer`]).
//! - **Barre de vie** ([`vie`]) : le souffle et les zombies en chasse qu'elle arrête l'entament ;
//!   à zéro, elle est détruite avec ce qui est empilé dessus. Endommagée, elle sert encore, et
//!   les bâtisseurs envoyés bâtir sa zone la **réparent**, avec des matériaux au prorata.
//! - **Démontage** : l'ordre `Demonter`, avec ou sans unité, la fait démonter par les mêmes
//!   bâtisseurs, du haut de la pile vers le bas ; elle rend une part de ses matériaux, laissés
//!   au sol ([`MateriauxRendus`]). Les travaux des trois sortes ([`Ouvrage`]) sont dans
//!   [`travaux`].
//! - **Remise en état** (B-05) : un comblement ou une réparation de pont se pose sur ce qu'il
//!   remet en état (refusé sinon) ; bâti, il comble les cratères dont le centre est sous son
//!   emprise, ou répare les ponts qu'elle touche ([`RemiseFaite`]), puis disparaît. Une
//!   réparation de pont se pose sur le tablier, au-dessus de l'eau.
//!
//! Viendront : tirs directs sur les constructions, franchissement par entassement (A-05),
//! remblai compté, engins du génie.

mod travaux;
pub mod vie;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::{ConstructionInitiale, IdConstruction, IdRessource, IdUnite, Remise, TypeConstruction};
use beta1_common::codec::Reader;
pub use beta1_common::emprise::{Emprise, TOLERANCE};
use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::RefPiste;
use beta1_common::protocol::{
    BATIE, C_BATISSEURS, C_MATERIAUX, Consigne, ConstructionVue, ConstructionsTile, ElementPose, INTACTE,
    MAX_MANQUES_TILE, ManqueChantier, RefusChantier,
};
use beta1_common::tile::sections::GRID;

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::etat::{Inscrire, Rang, relever_entites, reprendre_entites};
use crate::explosions::{Crateres, RemiseFaite};
use crate::logistique::{Demande, Service};
use crate::tiles::terrain::{CASE, P_EAU, P_PIETON};
use crate::tiles::{Bloquer, Debloquer, MiseEnService, TileActive, TilesActives};
use crate::unites::{OrdreJoueur, ProchaineUnite, ReceptionOrdres};

/// Période des demandes de matériaux et de l'examen de l'emprise (ticks) : 1 s.
pub const PERIODE: u64 = crate::app::secondes(1);
/// Période de la vue des constructions envoyée aux clients (ticks) : 0,5 s.
pub const PERIODE_VUE: u64 = crate::app::fraction(1, 2);
/// Distance à l'emprise sous laquelle un bâtisseur travaille (m) : les cases fermées par un
/// voisin bâti débordent de son emprise jusqu'à 2 m, la place peut s'en trouver repoussée.
pub const PORTEE_TRAVAIL: f32 = 4.0;
/// Écart entre l'emprise et la place d'un bâtisseur (m).
pub const ECART_PLACE: f32 = 1.2;
/// Rayon de la zone d'un ordre `Batir` (m) : les chantiers ouverts dont le centre y est.
pub const RAYON_ZONE: f32 = 60.0;
/// Marge ajoutée au rayon de la zone d'une pose, au-delà de son élément le plus éloigné du centre (m).
const MARGE_ZONE: f32 = 10.0;
/// Hauteur de l'œil (m) : un élément dont le haut la dépasse coupe la vue.
pub const HAUTEUR_OEIL: f32 = 1.8;
/// Écart de centre (m) sous lequel un élément est posé sur un autre.
pub const EMPILE: f32 = 0.1;

/// Une construction posée : un chantier tant que son travail n'est pas fait, bâtie ensuite.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Construction {
    /// Numéro, dans la suite des unités.
    pub numero: u32,
    /// Type.
    pub genre: IdConstruction,
    /// Centre de l'emprise.
    pub pos: Pos,
    /// Cap de son axe (1/256 de tour depuis l'est).
    pub cap: u8,
    /// Niveau : 0 au sol, 1 sur un élément du même type, etc.
    pub niveau: u8,
    /// Travail fait, en parts : un tick avec `batisseurs_min` bâtisseurs en vaut `batisseurs_min`.
    pub travail: u32,
    /// Travail à faire, en parts : la durée du catalogue en ticks, fois `batisseurs_min`.
    pub duree: u32,
    /// Ticks de suite sans avancer, des bâtisseurs à pied d'œuvre ; `ATTENTE_BLOQUE` : bloqué.
    pub attente: u32,
    /// Matériaux qui manquent encore : (ressource, quantité), ressources triées.
    pub manque: Vec<(IdRessource, f32)>,
    /// Bâtisseurs à pied d'œuvre au dernier tick.
    pub presents: u16,
    /// Drapeaux `C_*` du protocole, pour la vue (0 si l'on n'a rien à y faire).
    pub drapeaux: u8,
    /// Barre de vie, de 1 (intacte) à 0 (détruite) : seule une construction bâtie s'abîme.
    pub vie: f32,
    /// Tick du dernier dégât ; 0 : aucun.
    pub attaquee: u64,
    /// Réparation en cours.
    pub reparation: Option<Reparation>,
    /// À démonter.
    pub demontage: bool,
    /// Emplacement d'avion : la piste où il s'est rattaché à la pose (il n'en change jamais).
    pub piste: Option<RefPiste>,
    /// Incinérateur : la commune de sa case de 10 m, à la pose (un par commune, A-16) ;
    /// `None` hors d'une commune connue, et pour les autres constructions.
    pub commune: Option<u32>,
}

/// Une tranche de réparation, fixée quand ses bâtisseurs arrivent : la barre de vie remonte à
/// mesure du travail, les dégâts d'après attendent la suivante. Ses matériaux sont dans
/// [`Construction::manque`], au prorata de la part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reparation {
    /// Part de la barre de vie qu'elle rend.
    pub part: f32,
    /// Travail fait, en parts.
    pub travail: u32,
    /// Travail à faire : celui du chantier, au prorata de la part.
    pub duree: u32,
}

/// Ce que des bâtisseurs ont à faire d'une construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ouvrage {
    /// Un chantier à bâtir.
    Batir,
    /// Une construction bâtie et endommagée, à réparer.
    Reparer,
    /// Une construction à démonter, bâtie ou non.
    Demonter,
}

/// Matériaux d'une construction démontée (phases Entrees et Logistique) : le plugin de la
/// logistique les laisse au sol.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct MateriauxRendus {
    /// Où elle était.
    pub pos: Pos,
    /// Ressource et quantité, plus de zéro.
    pub stocks: Vec<(IdRessource, f32)>,
}

/// Travail d'un élément du type `t`, en parts ([`Construction::duree`]).
fn duree_de(t: &TypeConstruction) -> u32 {
    let ticks = ((t.duree * beta1_common::protocol::TICKS_PER_SECOND as f32).round() as u32).max(1);
    ticks.saturating_mul(u32::from(t.batisseurs_min.max(1)))
}

/// Parts de travail d'un tick avec `presents` bâtisseurs à pied d'œuvre : autant que de
/// bâtisseurs, jusqu'au double du minimum ; rien sous le minimum.
pub fn parts(t: &TypeConstruction, presents: u16) -> u32 {
    if presents < t.batisseurs_min { 0 } else { u32::from(presents.min(t.batisseurs_min.saturating_mul(2))) }
}

impl Construction {
    /// Élément intact du type `t` posé en (centre, cap, niveau) : un chantier, ou `batie` d'emblée.
    pub fn nouvelle(
        numero: u32,
        (genre, t): (IdConstruction, &TypeConstruction),
        (pos, cap, niveau): (Pos, u8, u8),
        batie: bool,
    ) -> Construction {
        let duree = duree_de(t);
        Construction {
            numero,
            genre,
            pos,
            cap,
            niveau,
            travail: if batie { duree } else { 0 },
            duree,
            attente: 0,
            manque: if batie { Vec::new() } else { t.cout.clone() },
            presents: 0,
            drapeaux: if batie { 0 } else { C_BATISSEURS },
            vie: 1.0,
            attaquee: 0,
            reparation: None,
            demontage: false,
            piste: None,
            commune: None,
        }
    }

    /// Le travail est fait.
    pub fn batie(&self) -> bool {
        self.travail >= self.duree
    }

    /// Avancement en 1/255 ([`BATIE`] : bâtie).
    pub fn avancement(&self) -> u8 {
        if self.batie() { BATIE } else { (u64::from(self.travail) * 254 / u64::from(self.duree.max(1))) as u8 }
    }

    /// Barre de vie en 1/255, pour la vue : jamais 0 ; [`INTACTE`] aussi pour un chantier.
    pub fn vie_vue(&self) -> u8 {
        if self.batie() { ((self.vie * f32::from(INTACTE)).round() as u8).max(1) } else { INTACTE }
    }

    /// Ce que des bâtisseurs ont à y faire ; `None` : bâtie, intacte et à garder.
    pub fn ouvrage(&self) -> Option<Ouvrage> {
        if self.demontage {
            Some(Ouvrage::Demonter)
        } else if !self.batie() {
            Some(Ouvrage::Batir)
        } else if self.vie_vue() < INTACTE {
            Some(Ouvrage::Reparer)
        } else {
            None
        }
    }

    /// L'élément est dans la même pile que `o` : même type, même cap, même centre.
    pub fn empilee_avec(&self, o: &Construction) -> bool {
        o.genre == self.genre && o.cap == self.cap && o.pos.distance(self.pos) < EMPILE
    }

    /// L'élément est posé exactement sur `o`, un niveau plus haut.
    pub fn sur(&self, o: &Construction) -> bool {
        o.niveau + 1 == self.niveau && self.empilee_avec(o)
    }

    /// Des bâtisseurs peuvent y travailler : un chantier dont l'élément du dessous est bâti, une
    /// construction à réparer, une construction à démonter qui ne porte plus rien.
    pub fn ouverte<'a>(&self, toutes: impl IntoIterator<Item = &'a Construction>) -> bool {
        let mut toutes = toutes.into_iter();
        match self.ouvrage() {
            Some(Ouvrage::Batir) => self.niveau == 0 || toutes.any(|o| self.sur(o) && o.batie()),
            Some(Ouvrage::Reparer) => true,
            Some(Ouvrage::Demonter) => !toutes.any(|o| o.sur(self)),
            None => false,
        }
    }
}

/// Commune d'un incinérateur posé en `pos` (celle de sa case de 10 m, A-16), lue dans la carte
/// des communes de sa tile ; `None` pour une autre construction, ou sans carte.
pub fn commune_incinerateur(
    t: &TypeConstruction,
    pos: Pos,
    terrain: Option<&crate::tiles::terrain::Terrain>,
) -> Option<u32> {
    t.incinerateur?;
    terrain?.communes.as_ref()?.code_10m(pos.local)
}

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

/// Un incinérateur est déjà posé dans la commune `commune` (en chantier ou bâti).
pub fn incinerateur_dans(commune: Option<u32>, toutes: &[&Construction]) -> bool {
    commune.is_some() && toutes.iter().any(|o| o.commune == commune)
}

/// Constructions vues par les clients, par tile : (version : tick du dernier changement, état).
#[derive(Resource, Debug, Default, Clone)]
pub struct VueConstructions(pub Arc<BTreeMap<TileId, (u64, Arc<ConstructionsTile>)>>);

/// Réponse à une pose ([`Consigne::Construire`]) : ses éléments refusés, pour son auteur ; le
/// réseau la lui envoie ([`beta1_common::protocol::ServerMessage::AccusePose`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct PoseJugee {
    /// Connexion de l'auteur (0 : aucune, rien à envoyer).
    pub origine: u64,
    /// Jeton de l'ordre.
    pub jeton: u16,
    /// Éléments de la pose.
    pub elements: u16,
    /// (rang, raison), rangs croissants.
    pub refus: Vec<(u16, RefusChantier)>,
}

/// Des unités sont dans l'emprise d'un chantier (phase Logistique, une fois par seconde, avant
/// les travaux) : le plugin des unités, qui les y voit, l'annonce ; le chantier attend, et les
/// unités s'en écartent (réflexe d'écartement, D-02).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Degager {
    /// Numéro du chantier.
    pub chantier: u32,
    /// Son emprise.
    pub emprise: Emprise,
}

/// Un bâtisseur à son chantier, en état de travailler (phase Logistique, avant les travaux) :
/// le plugin des unités, qui connaît ses ordres et sa santé, l'annonce à chaque tick.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Batisseur {
    /// Numéro du chantier.
    pub chantier: u32,
    /// Type d'unité.
    pub genre: IdUnite,
    /// Où il est.
    pub pos: Pos,
    /// Chance de rendement que lui donne son expérience (A-18).
    pub bonus: f32,
}

/// Ordres qui posent des chantiers et en font démonter (phase Entrees) : les unités qui les
/// reçoivent aussi se rangent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct OrdresDeChantier;

/// Demandes de matériaux des chantiers : après les pleins des véhicules, avant le service.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DemandesChantiers;

/// Constructions du scénario pas encore posées, dans l'ordre du fichier : (rang dans le
/// fichier, construction). Elles attendent que leur tile entre en service.
#[derive(Resource, Debug, Clone, Default)]
pub struct ConstructionsEnAttente(pub Vec<(u32, ConstructionInitiale)>);

/// Travail des chantiers (phase Logistique, après le service des dépôts).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Travaux;

/// Déploiement des constructions du scénario : qui numérote après elles se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeploiementConstructions;

/// Plugin des constructions.
pub struct ConstructionsPlugin;

impl Plugin for ConstructionsPlugin {
    fn build(&self, app: &mut App) {
        let attente = app
            .world()
            .resource::<ScenarioEnCours>()
            .0
            .as_ref()
            .map(|s| s.constructions.iter().cloned().enumerate().map(|(k, c)| (k as u32, c)).collect())
            .unwrap_or_default();
        app.inscrire("constructions", Rang::Entites, relever_entites::<Construction>, reprendre)
            .inscrire_ressource::<ConstructionsEnAttente>("constructions.attente")
            .inscrire_messages::<Degager>("constructions.a_degager");
        vie::inscrire(app);
        app.init_resource::<VueConstructions>()
            .add_message::<PoseJugee>()
            .add_message::<Batisseur>()
            .add_message::<MateriauxRendus>()
            .insert_resource(ConstructionsEnAttente(attente))
            // Avant les groupes, les aéronefs et les zombies : ils ne se posent pas dans un mur.
            .add_systems(
                FixedUpdate,
                (refermer, deployer)
                    .chain()
                    .in_set(Phase::Tiles)
                    .in_set(DeploiementConstructions)
                    .after(MiseEnService)
                    .before(crate::unites::Deploiement)
                    .before(crate::zombies::peupler),
            )
            .add_systems(
                FixedUpdate,
                (poser, demonter)
                    .chain()
                    .in_set(Phase::Entrees)
                    .in_set(OrdresDeChantier)
                    .after(ReceptionOrdres)
                    .after(crate::routes::ReseauAJour),
            )
            .add_systems(
                FixedUpdate,
                demander_materiaux
                    .in_set(Phase::Logistique)
                    .in_set(DemandesChantiers)
                    .after(crate::vehicules::PleinsVehicules)
                    .before(Service),
            )
            .add_systems(
                FixedUpdate,
                (travaux::travailler, travaux::retirer, remettre_en_etat)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(Travaux)
                    .after(Service),
            )
            .add_systems(FixedUpdate, poser_plateformes.in_set(Phase::Logistique).after(Travaux))
            .add_systems(FixedUpdate, publier.in_set(Phase::Nettoyage));
    }
}

/// Une construction qui se pose **par-dessus** les autres et les unités (filet de camouflage,
/// CONSTRUCTIONS.md) : franchissable, ni emplacement d'avion ni hôpital, plus haute que l'œil (elle
/// couvre) ; elle ne gêne aucune construction et aucune ne la gêne, son chantier accepte des
/// unités dans son emprise. Une construction franchissable au ras du sol (zone de poser, emplacement)
/// n'est pas « par-dessus ».
pub fn par_dessus(t: &TypeConstruction) -> bool {
    t.franchissable && t.emplacement.is_none() && t.hopital.is_none() && t.hauteur >= HAUTEUR_OEIL
}

/// Deux constructions `a` et `b` posées sur le même niveau se gênent : leurs emprises se
/// recouvrent, et aucune n'est par-dessus.
fn genent(a: (&TypeConstruction, &Emprise), b: (&TypeConstruction, &Emprise)) -> bool {
    !par_dessus(a.0) && !par_dessus(b.0) && a.1.recouvre(b.1)
}

/// Une case où l'on peut poser un élément au sol : terre où l'on marche, hors de l'eau, même
/// fermée par une construction voisine (un élément accolé y déborde).
fn case_constructible(tile: &TileActive, k: usize) -> bool {
    let p = tile.terrain.naturel(k as u32);
    p & P_PIETON != 0 && p & P_EAU == 0
}

/// Tiles d'un monde neuf où le scénario pose des constructions : celles de leurs emprises.
pub fn tiles_des_constructions(
    catalogue: &beta1_common::catalogue::Catalogue,
    c: &[ConstructionInitiale],
) -> Vec<TileId> {
    let mut v: Vec<TileId> = c
        .iter()
        .filter_map(|x| catalogue.construction(x.genre).map(|t| Emprise::de(t, x.position, x.cap)))
        .flat_map(|e| e.cases().into_iter().map(|(t, _)| t))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Une tile qui entre de nouveau en service a relu son terrain dans les données : les cases
/// que ferment les constructions bâties s'y referment (A-01), avant que les zombies et les
/// groupes s'y placent. Les constructions restent en mémoire quand leur tile se désactive.
fn refermer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    mut tiles: Query<&mut TileActive>,
    constructions: Query<&Construction>,
) {
    let neuves: std::collections::BTreeSet<TileId> =
        actives.0.iter().filter(|(_, e)| tiles.get(**e).is_ok_and(|t| t.depuis == tick.0)).map(|(t, _)| *t).collect();
    if neuves.is_empty() {
        return;
    }
    let mut baties: Vec<&Construction> = constructions.iter().filter(|c| c.batie()).collect();
    baties.sort_unstable_by_key(|c| c.numero);
    for c in baties {
        let Some((vue, cases)) = catalogue.construction(c.genre).and_then(|t| cases_fermees(c, t)) else { continue };
        for (tile, k) in cases.into_iter().filter(|(t, _)| neuves.contains(t)) {
            let Some(mut t) = actives.0.get(&tile).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
            Arc::make_mut(&mut t.terrain).fermer(&[k as u32], vue);
        }
    }
}

/// Pose, bâties, les constructions du scénario dont les tiles viennent d'entrer en service,
/// dans l'ordre du fichier (un élément empilé après celui du dessous). Une construction qui
/// ne tient pas (case occupée : bâtiment, eau, autre construction ; rien dessous) arrête le
/// serveur avec un message qui la désigne : elle n'est jamais décalée, ses accroches
/// casseraient (G-06).
#[allow(clippy::too_many_arguments)]
fn deployer(
    catalogue: Res<Catalogue>,
    donnees: Res<crate::tiles::Donnees>,
    actives: Res<TilesActives>,
    mut tiles: Query<&mut TileActive>,
    mut attente: ResMut<ConstructionsEnAttente>,
    existantes: Query<&Construction>,
    mut prochaine: ResMut<ProchaineUnite>,
    mut commands: Commands,
    mut sortie: MessageWriter<AppExit>,
) {
    if attente.0.is_empty() {
        return;
    }
    let liste = std::mem::take(&mut attente.0);
    let mut posees: Vec<Construction> = Vec::new();
    for (k, (rang, x)) in liste.iter().enumerate() {
        let Some(t) = catalogue.construction(x.genre) else { continue };
        let pos = x.position.normalized();
        let emprise = Emprise::de(t, pos, x.cap);
        let cases = emprise.cases();
        // Une tile pas encore en service : elle et les suivantes attendent.
        if cases.iter().any(|(id, _)| !actives.0.contains_key(id)) {
            attente.0 = liste[k..].to_vec();
            break;
        }
        let toutes: Vec<&Construction> = existantes.iter().chain(posees.iter()).collect();
        // Sans publication (essais), tout est mer : les cases ne sont pas examinées.
        let refus = if x.niveau == 0 {
            let occupee = donnees.0.is_some()
                && cases.iter().any(|(id, c)| {
                    !actives.0.get(id).and_then(|&e| tiles.get(e).ok()).is_some_and(|tile| case_constructible(tile, *c))
                });
            occupee.then_some("case occupée (bâtiment, eau, hors de la zone)")
        } else {
            let dessous = toutes.iter().any(|o| {
                o.genre == x.genre && o.cap == x.cap && o.niveau + 1 == x.niveau && o.pos.distance(pos) < EMPILE
            });
            (!dessous).then_some("rien dessous (même type, même cap, même centre, un niveau plus bas)")
        };
        let recouvre = toutes.iter().filter(|o| o.niveau == x.niveau).any(|o| {
            catalogue
                .construction(o.genre)
                .is_some_and(|to| genent((t, &emprise), (to, &Emprise::de(to, o.pos, o.cap))))
        });
        let piste = rattacher(t, pos, |id| actives.0.get(&id).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain));
        // Sans publication (essais), il n'y a pas de piste : l'emplacement n'est pas examiné.
        let sans_piste = donnees.0.is_some() && t.emplacement.is_some() && piste.is_none();
        let commune = commune_incinerateur(
            t,
            pos,
            actives.0.get(&pos.tile).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain),
        );
        let refus = refus
            .or(recouvre.then_some("emprise prise par une autre construction"))
            .or(sans_piste.then_some("emplacement d'avion sans piste en dur à portée"))
            .or(incinerateur_dans(commune, &toutes).then_some("un incinérateur est déjà dans cette commune"));
        if let Some(r) = refus {
            let l = crate::catalogue::lieu_de(pos);
            error!(
                "scénario : constructions[{rang}] ({}, niveau {}) refusée en {} x {:.1} y {:.1} : {r}",
                t.id,
                x.niveau,
                beta1_common::geo::ZONES.get(usize::from(l.0)).copied().unwrap_or("?"),
                l.1,
                l.2
            );
            sortie.write(AppExit::error());
            return;
        }
        let nouvelle = Construction::nouvelle(prochaine.0, (x.genre, t), (pos, x.cap, x.niveau), true);
        let c = Construction { piste, commune, ..nouvelle };
        prochaine.0 += 1;
        if let Some((vue, fermees)) = cases_fermees(&c, t) {
            for (id, case) in fermees {
                if let Some(mut tile) = actives.0.get(&id).and_then(|&e| tiles.get_mut(e).ok()) {
                    Arc::make_mut(&mut tile.terrain).fermer(&[case as u32], vue);
                }
            }
        }
        posees.push(c);
    }
    if !posees.is_empty() {
        info!("scénario : {} constructions bâties posées", posees.len());
    }
    for c in posees {
        commands.spawn(c);
    }
}

/// Pose, bâties, les plateformes de largage arrivées au sol ([`crate::largages`]) : tombée,
/// elle n'est pas un chantier, elle se pose où elle arrive (haie, lande, talus) ; seule une
/// autre construction l'empêche (elle reste alors un dépôt au sol, sans plateforme).
#[allow(clippy::too_many_arguments)]
fn poser_plateformes(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    mut tiles: Query<&mut TileActive>,
    mut lues: MessageReader<crate::largages::PlateformeAuSol>,
    existantes: Query<&Construction>,
    mut prochaine: ResMut<ProchaineUnite>,
    mut commands: Commands,
) {
    let mut posees: Vec<Construction> = Vec::new();
    for p in lues.read() {
        let Some(t) = catalogue.construction(p.plateforme) else { continue };
        let emprise = Emprise::de(t, p.pos, p.cap);
        let tient = emprise.cases().iter().all(|(id, _)| actives.0.contains_key(id));
        let recouvre = existantes.iter().chain(posees.iter()).filter(|o| o.niveau == 0).any(|o| {
            catalogue
                .construction(o.genre)
                .is_some_and(|to| genent((t, &emprise), (to, &Emprise::de(to, o.pos, o.cap))))
        });
        if !tient || recouvre {
            info!("{} non posée en ({}, {}) : place prise", t.id, p.pos.tile.ix, p.pos.tile.iy);
            continue;
        }
        let c = Construction::nouvelle(prochaine.0, (p.plateforme, t), (p.pos, p.cap, 0), true);
        prochaine.0 += 1;
        if let Some((vue, fermees)) = cases_fermees(&c, t) {
            for (id, case) in fermees {
                if let Some(mut tile) = actives.0.get(&id).and_then(|&e| tiles.get_mut(e).ok()) {
                    Arc::make_mut(&mut tile.terrain).fermer(&[case as u32], vue);
                }
            }
        }
        posees.push(c);
    }
    for c in posees {
        commands.spawn(c);
    }
}

/// Pose les chantiers demandés, dans l'ordre des ordres et de leurs éléments ; refuse ceux qui
/// ne tiennent pas, et le dit à l'auteur de chaque ordre ([`PoseJugee`]).
#[allow(clippy::too_many_arguments)]
fn poser(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    (actives, tiles): (Res<TilesActives>, Query<&TileActive>),
    (crateres, routes, ponts): (Res<Crateres>, Res<crate::routes::Routes>, Res<crate::routes::ponts::Ponts>),
    existantes: Query<&Construction>,
    mut prochaine: ResMut<ProchaineUnite>,
    mut jugees: MessageWriter<PoseJugee>,
    mut commands: Commands,
) {
    let a_remettre = |q: Remise, e: &Emprise| match q {
        Remise::Cratere => crateres.sous(e),
        Remise::Pont => routes.0.as_ref().is_some_and(|r| !ponts.sous(r, e).is_empty()),
    };
    let mut nouvelles: Vec<Construction> = Vec::new();
    for o in lus.read() {
        let Consigne::Construire { elements, jeton } = &o.consigne else { continue };
        let mut refus = Vec::new();
        for (rang, e) in elements.iter().enumerate() {
            let toutes: Vec<&Construction> = existantes.iter().chain(nouvelles.iter()).collect();
            match juger(&catalogue, e, &toutes, (&actives, &tiles), &a_remettre) {
                Ok((t, piste, commune)) => {
                    let numero = prochaine.0;
                    prochaine.0 += 1;
                    let place = (e.pos.normalized(), e.cap, e.niveau);
                    let c = Construction::nouvelle(numero, (IdConstruction(e.construction), t), place, false);
                    nouvelles.push(Construction { piste, commune, ..c });
                }
                Err(r) => {
                    debug!("chantier refusé en {:?} (niveau {}) : {r:?}", e.pos, e.niveau);
                    refus.push((rang as u16, r));
                }
            }
        }
        jugees.write(PoseJugee { origine: o.origine, jeton: *jeton, elements: elements.len() as u16, refus });
    }
    if !nouvelles.is_empty() {
        info!("{} chantiers posés, du {} au {}", nouvelles.len(), nouvelles[0].numero, prochaine.0 - 1);
    }
    for c in nouvelles {
        commands.spawn(c);
    }
}

/// Un élément d'une pose tient-il ? Son type, la piste d'un emplacement d'avion et la commune
/// d'un incinérateur s'il tient ; la raison du refus sinon.
fn juger<'a>(
    catalogue: &'a Catalogue,
    e: &ElementPose,
    toutes: &[&Construction],
    (actives, tiles): (&TilesActives, &Query<&TileActive>),
    a_remettre: &dyn Fn(Remise, &Emprise) -> bool,
) -> Result<(&'a TypeConstruction, Option<RefPiste>, Option<u32>), RefusChantier> {
    let genre = IdConstruction(e.construction);
    let t = catalogue.construction(genre).filter(|t| e.niveau < t.niveaux).ok_or(RefusChantier::Inconnu)?;
    let pos = e.pos.normalized();
    let emprise = Emprise::de(t, pos, e.cap);
    if t.remise.is_some_and(|q| !a_remettre(q, &emprise)) {
        return Err(RefusChantier::Rien);
    }
    // Une réparation de pont se pose sur le tablier, au-dessus de l'eau.
    if e.niveau == 0 && t.remise != Some(Remise::Pont) {
        let tient = emprise.cases().iter().all(|(id, k)| {
            actives.0.get(id).and_then(|&x| tiles.get(x).ok()).is_some_and(|tile| case_constructible(tile, *k))
        });
        if !tient {
            return Err(RefusChantier::Terrain);
        }
    } else if !toutes.iter().any(|o| {
        let dessous = o.genre == genre && o.cap == e.cap && o.niveau + 1 == e.niveau && o.pos.distance(pos) < EMPILE;
        // On n'empile rien sur ce qu'on démonte.
        dessous && !o.demontage
    }) {
        return Err(RefusChantier::Dessous);
    }
    let libre = toutes.iter().filter(|o| o.niveau == e.niveau).all(|o| {
        catalogue.construction(o.genre).is_none_or(|to| !genent((t, &emprise), (to, &Emprise::de(to, o.pos, o.cap))))
    });
    if !libre {
        return Err(RefusChantier::Occupee);
    }
    let terrain = |id| actives.0.get(&id).and_then(|&x| tiles.get(x).ok()).map(|x| &*x.terrain);
    let piste = rattacher(t, pos, terrain);
    if t.emplacement.is_some() && piste.is_none() {
        return Err(RefusChantier::Piste);
    }
    let commune = commune_incinerateur(t, pos, terrain(pos.tile));
    if incinerateur_dans(commune, toutes) {
        return Err(RefusChantier::Incinerateur);
    }
    Ok((t, piste, commune))
}

/// Ordres `Demonter` : la construction et celles empilées dessus sont à démonter, ou ne le sont
/// plus. Un chantier sans travail disparaît aussitôt, et rend tout ce qui lui a été livré.
fn demonter(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    mut constructions: Query<(Entity, &mut Construction)>,
    mut rendus: MessageWriter<MateriauxRendus>,
    mut commands: Commands,
) {
    for o in lus.read() {
        let Consigne::Demonter { construction, annuler } = o.consigne else { continue };
        let Some(base) = constructions.iter().find(|(_, c)| c.numero == construction).map(|(_, c)| c.clone()) else {
            continue;
        };
        let mut pile: Vec<(Entity, Mut<Construction>)> =
            constructions.iter_mut().filter(|(_, c)| c.niveau >= base.niveau && c.empilee_avec(&base)).collect();
        pile.sort_unstable_by_key(|(_, c)| c.numero);
        for (e, c) in &mut pile {
            if c.demontage == !annuler {
                continue;
            }
            c.demontage = !annuler;
            info!("construction {} : {}", c.numero, if annuler { "démontage annulé" } else { "à démonter" });
            if annuler {
                continue;
            }
            // Les matériaux livrés pour une réparation restent dans la construction.
            if c.reparation.take().is_some() {
                c.manque.clear();
            }
            if c.travail == 0 {
                let manque = |r: IdRessource| c.manque.iter().find(|m| m.0 == r).map_or(0.0, |m| m.1);
                let cout = catalogue.construction(c.genre).map(|t| t.cout.as_slice()).unwrap_or_default();
                rendre(c.pos, cout.iter().map(|&(r, q)| (r, q - manque(r))), &mut rendus);
                commands.entity(*e).despawn();
            }
        }
    }
}

/// Matériaux rendus en `pos` : rien s'il n'y en a pas.
fn rendre(pos: Pos, stocks: impl Iterator<Item = (IdRessource, f32)>, rendus: &mut MessageWriter<MateriauxRendus>) {
    let stocks: Vec<(IdRessource, f32)> = stocks.filter(|x| x.1 > 1e-3).collect();
    if !stocks.is_empty() {
        rendus.write(MateriauxRendus { pos, stocks });
    }
}

/// Une fois par seconde, les chantiers et les réparations qui ont leurs bâtisseurs demandent les
/// matériaux qui leur manquent.
fn demander_materiaux(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    chantiers: Query<&Construction>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<&Construction> = chantiers.iter().filter(|c| !c.manque.is_empty() && c.presents > 0).collect();
    liste.sort_unstable_by_key(|c| c.numero);
    for c in liste {
        let portee = catalogue.construction(c.genre).map_or(0.0, |t| t.portee_materiaux);
        for (ressource, quantite) in &c.manque {
            demandes.write(Demande {
                demandeur: c.numero,
                chantier: true,
                pos: c.pos,
                ressource: *ressource,
                quantite: *quantite,
                portee,
            });
        }
    }
}

/// Les remises en état bâties (B-05) remettent en état ce que couvre leur emprise, puis
/// disparaissent ; leurs bâtisseurs en choisissent un autre.
fn remettre_en_etat(
    catalogue: Res<Catalogue>,
    constructions: Query<(Entity, &Construction)>,
    mut faites: MessageWriter<RemiseFaite>,
    mut commands: Commands,
) {
    let mut baties: Vec<(u32, Entity, Remise, Emprise)> = constructions
        .iter()
        .filter(|(_, c)| c.batie())
        .filter_map(|(x, c)| {
            let t = catalogue.construction(c.genre)?;
            Some((c.numero, x, t.remise?, Emprise::de(t, c.pos, c.cap)))
        })
        .collect();
    baties.sort_unstable_by_key(|x| x.0);
    for (numero, x, quoi, emprise) in baties {
        info!("remise en état {numero} faite : {quoi:?}");
        faites.write(RemiseFaite { quoi, emprise });
        commands.entity(x).despawn();
    }
}

/// Centre de la case de 2 m `k` (`j * 500 + i`) de la tile `tile`.
fn centre_de_case(tile: TileId, k: usize) -> Pos {
    let (i, j) = ((k % GRID) as f32, (k / GRID) as f32);
    Pos { tile, local: [(i + 0.5) * CASE - 500.0, (j + 0.5) * CASE - 500.0] }
}

/// Cases que ferme une construction bâtie, et si elles coupent la vue ; `None` : aucune
/// (un élément empilé plus bas que l'œil ne change rien au passage, déjà fermé dessous ;
/// une construction franchissable, filet ou emplacement d'avion, ne ferme rien).
pub fn cases_fermees(c: &Construction, t: &TypeConstruction) -> Option<(bool, Vec<(TileId, usize)>)> {
    if t.franchissable || t.remise.is_some() {
        return None;
    }
    let vue = t.hauteur * f32::from(c.niveau + 1) > HAUTEUR_OEIL;
    (c.niveau == 0 || vue).then(|| (vue, Emprise::de(t, c.pos, c.cap).cases()))
}

/// Rouvre les cases que fermaient les constructions `parties` ; celles que les `restantes` ferment
/// encore sont refermées comme elles le demandent.
fn rouvrir<'a>(
    catalogue: &Catalogue,
    parties: &[Construction],
    restantes: impl Iterator<Item = &'a Construction>,
    debloquer: &mut MessageWriter<Debloquer>,
    bloquer: &mut MessageWriter<Bloquer>,
) {
    let fermees = |c: &Construction| catalogue.construction(c.genre).and_then(|t| cases_fermees(c, t));
    let ouvertes: BTreeSet<(TileId, usize)> = parties.iter().filter_map(fermees).flat_map(|(_, cases)| cases).collect();
    if ouvertes.is_empty() {
        return;
    }
    let mut par_tile: BTreeMap<TileId, Vec<u32>> = BTreeMap::new();
    for &(tile, k) in &ouvertes {
        par_tile.entry(tile).or_default().push(k as u32);
    }
    let mut encore: BTreeMap<(TileId, bool), BTreeSet<u32>> = BTreeMap::new();
    for (vue, cases) in restantes.filter(|c| c.batie()).filter_map(fermees) {
        for (tile, k) in cases.into_iter().filter(|x| ouvertes.contains(x)) {
            encore.entry((tile, vue)).or_default().insert(k as u32);
        }
    }
    debloquer.write_batch(par_tile.into_iter().map(|(tile, cases)| Debloquer { tile, cases }));
    bloquer.write_batch(encore.into_iter().map(|((tile, vue), k)| Bloquer {
        tile,
        cases: k.into_iter().collect(),
        vue,
    }));
}

/// Piste où se rattache un emplacement d'avion du type `t` posé en `pos` : la piste en dur
/// la plus proche, à sa portée, parmi celles des tiles actives autour de lui (B-07) ;
/// `None` pour une autre construction, ou sans piste à portée.
fn rattacher<'a>(
    t: &TypeConstruction,
    pos: Pos,
    terrain: impl Fn(TileId) -> Option<&'a crate::tiles::terrain::Terrain>,
) -> Option<RefPiste> {
    let e = t.emplacement?;
    let pistes = crate::tiles::terrain::pistes_autour(pos, terrain);
    beta1_common::piste::rattacher(pistes.iter().map(|(r, p)| (*r, p)), pos, e.portee)
}

/// Deux fois par seconde, l'état des constructions par tile, pour les clients ; une tile
/// change de version quand l'une de ses constructions change.
fn publier(tick: Res<Tick>, constructions: Query<&Construction>, mut vue: ResMut<VueConstructions>) {
    if !tick.0.is_multiple_of(PERIODE_VUE) {
        return;
    }
    let mut par_tile: BTreeMap<TileId, Vec<ConstructionVue>> = BTreeMap::new();
    let mut manques: BTreeMap<TileId, Vec<ManqueChantier>> = BTreeMap::new();
    for c in &constructions {
        // Ce qui manque à un chantier qui l'a demandé en vain : à livrer.
        if c.drapeaux & C_MATERIAUX != 0 {
            let m = manques.entry(c.pos.tile).or_default();
            for &(r, q) in c.manque.iter().filter(|x| x.1 > 1e-3) {
                m.push(ManqueChantier { numero: c.numero, ressource: r.0, quantite: q });
            }
        }
        par_tile.entry(c.pos.tile).or_default().push(ConstructionVue {
            numero: c.numero,
            genre: c.genre.0,
            local: c.pos.local,
            cap: c.cap,
            niveau: c.niveau,
            avancement: c.avancement(),
            drapeaux: c.drapeaux,
            vie: c.vie_vue(),
        });
    }
    let ancienne = vue.0.clone();
    let mut nouvelle: BTreeMap<TileId, (u64, Arc<ConstructionsTile>)> = BTreeMap::new();
    let mut change = false;
    for (tile, mut liste) in par_tile {
        liste.sort_unstable_by_key(|c| c.numero);
        let mut manques = manques.remove(&tile).unwrap_or_default();
        manques.sort_unstable_by_key(|m| (m.numero, m.ressource));
        manques.truncate(MAX_MANQUES_TILE);
        match ancienne.get(&tile) {
            Some((v, t)) if t.liste == liste && t.manques == manques => {
                nouvelle.insert(tile, (*v, t.clone()));
            }
            _ => {
                change = true;
                nouvelle.insert(tile, (tick.0, Arc::new(ConstructionsTile { tile, liste, manques })));
            }
        }
    }
    if change || nouvelle.len() != ancienne.len() {
        vue.0 = Arc::new(nouvelle);
    }
}

/// Constructions de l'instantané, et les cases que ferment celles qui sont bâties sur le terrain
/// relu dans la publication.
fn reprendre(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let toutes = reprendre_entites::<Construction>(world, r)?;
    let catalogue = world.resource::<Catalogue>();
    let fermees: Vec<_> = toutes
        .iter()
        .filter(|c| c.batie())
        .filter_map(|c| catalogue.construction(c.genre).and_then(|t| cases_fermees(c, t)))
        .collect();
    for (vue, cases) in fermees {
        for (tile, k) in cases {
            let Some(&e) = world.resource::<TilesActives>().0.get(&tile) else { continue };
            if let Some(mut t) = world.get_mut::<TileActive>(e) {
                Arc::make_mut(&mut t.terrain).fermer(&[k as u32], vue);
            }
        }
    }
    Ok(())
}

impl crate::etat::Identite for Construction {
    fn numero(&self) -> u32 {
        self.numero
    }
}

crate::etat::format::sauver_newtype!(ConstructionsEnAttente);
crate::etat::format::sauver_struct!(Degager { chantier, emprise });
crate::etat::format::sauver_struct!(Reparation { part, travail, duree });
crate::etat::format::sauver_struct!(Construction {
    numero,
    genre,
    pos,
    cap,
    niveau,
    travail,
    duree,
    attente,
    manque,
    presents,
    drapeaux,
    vie,
    attaquee,
    reparation,
    demontage,
    piste,
    commune
});
