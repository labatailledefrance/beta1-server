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
//!   minimum (deux fois plus vite). Un engin du génie en vaut plusieurs, sans ce
//!   plafond, et brûle son carburant à l'ouvrage ([`crate::vehicules::AuTravail`]) ; ce qui ne se porte pas (mur
//!   Bremer, conteneur) en demande un, une grue ([`Ouvrage::leve`]). Le plugin
//!   des unités, qui connaît leurs ordres et leur santé, annonce les bâtisseurs ([`Batisseur`])
//!   et les unités dans l'emprise ([`Degager`]), qu'il en écarte. Sans avancer depuis 2 min, ses bâtisseurs là, il
//!   est bloqué (`C_BLOQUE`, alerte commune).
//! - **Bâtie** : les cases de 2 m que touche son emprise perdent le passage des
//!   piétons et des zombies ; un élément dont le haut dépasse l'œil coupe aussi
//!   la vue (on tire par-dessus un mur de HESCO, pas par-dessus un conteneur).
//!   Le plugin des tiles l'applique ([`Bloquer`]) ; disparue, il les rouvre
//!   ([`crate::tiles::Debloquer`]). Sur l'axe d'une route, elle la coupe
//!   ([`crate::routes`]).
//! - **Fossé, talus** (B-05) : bâti, il ferme ses cases comme un mur ; un fossé laisse voir et tirer
//!   par-dessus. Les coups des zombies ne l'entament pas. Son relief se tire de son type, au client
//!   ([`beta1_common::terrassement`]).
//! - **Barre de vie** ([`vie`]) : le souffle et les zombies en chasse qu'elle arrête l'entament ;
//!   à zéro, elle est détruite avec ce qui est empilé dessus. Endommagée, elle sert encore, et
//!   les bâtisseurs envoyés bâtir sa zone la **réparent**, avec des matériaux au prorata.
//! - **Démontage** : l'ordre `Demonter`, avec ou sans unité, la fait démonter par les mêmes
//!   bâtisseurs, du haut de la pile vers le bas ; elle rend une part de ses matériaux, laissés
//!   au sol ([`StocksATerre`]). Un chantier, lui, disparaît aussitôt, même entamé. Les travaux des
//!   trois sortes ([`Ouvrage`]) sont dans [`travaux`].
//! - **Remise en état** ([`remises`], B-05) : un comblement, une réparation de pont ou un déblaiement se pose
//!   sur ce qu'il remet en état (refusé sinon) ; bâti, il comble les cratères dont le centre est sous
//!   son emprise, répare les ponts qu'elle touche ([`crate::explosions::RemiseFaite`]), ou en dégage les
//!   gravats (B-02) ou les épaves ([`Debloquer`]), puis disparaît. Une réparation de pont se pose sur le
//!   tablier, au-dessus de l'eau ; un déblaiement, sur les gravats ou les épaves, où rien d'autre ne se
//!   bâtit. Rien ne se bâtit non plus sur un cratère ([`Crateres::genent`]), sauf de quoi le combler.
//! - **Remblai** ([`Assise`]) : sur une pente, la terre à mettre dessous allonge le chantier.
//! - **Ponts du génie** ([`ponts`], A-08) : posés par-dessus l'eau, ils ouvrent ses cases au lieu de les fermer.
//! - **Pistes sommaires** ([`pistes`], B-07) : des tronçons bâtis bout à bout en font une ; refusés sur un terrain en pente.
//! - **Porte** (point de contrôle) : bâtie, elle n'arrête que les zombies, et ne coupe pas la route.
//! - **Une pose, une zone** ([`zone`]) : les chantiers d'une ligne ou d'un plan se bâtissent et
//!   s'approvisionnent ensemble.
//!
//! Les zombies la franchissent en s'entassant à son pied, ou la traversent au ralenti si elle
//! n'arrête personne (A-05, `zombies/entassement.rs`).
//!
//! Viendront : tirs directs sur les constructions.

pub mod feu;
pub mod installations;
pub mod pistes;
pub mod ponts;
mod remises;
mod travaux;
pub mod vie;
pub mod zone;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::assise::Assise;
use beta1_common::catalogue::{
    ConstructionInitiale, IdConstruction, IdRegiment, IdRessource, IdUnite, Remise, TypeConstruction,
};
use beta1_common::codec::Reader;
pub use beta1_common::emprise::{EMPILE, Emprise, TOLERANCE, genent};
use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::RefPiste;
use beta1_common::protocol::{
    BATIE, C_BATISSEURS, C_MATERIAUX, Consigne, ConstructionVue, ConstructionsTile, ElementPose, INTACTE,
    MAX_MANQUES_TILE, ManqueChantier, RefusChantier, ZonePose,
};

use crate::app::{Phase, ScenarioEnCours, Tick, a_son_tour};
use crate::catalogue::Catalogue;
use crate::etat::{Inscrire, Rang, relever_entites, reprendre_entites};
use crate::explosions::Crateres;
use crate::horaire;
use crate::logistique::{Demande, Demandeur, RAYON_SOL, Service, StocksATerre};
use crate::mairies::Ruines;
use crate::rails::VoiesCoupees;
use crate::tiles::terrain::{Obstacle, Terrain, a_pied};
use crate::tiles::{
    Bloquer, Debloquer, FermerLu, Fermeture, MiseEnService, Refermer, Refermeture, Rouverture, TerrainsLus, TileActive,
    TilesActives,
};
use crate::unites::{OrdreJoueur, ProchaineUnite, ReceptionOrdres};
pub use ponts::Appuis;

/// Période des demandes de matériaux et de l'examen de l'emprise (ticks) : 1 s.
pub const PERIODE: u64 = crate::app::secondes(1);
/// Période de la vue des constructions envoyée aux clients (ticks) : 0,5 s.
pub const PERIODE_VUE: u64 = crate::app::fraction(1, 2);

/// Le tick, chaque seconde, où l'emprise des chantiers est examinée et où leurs bâtisseurs demandent les matériaux : ceux
/// qui les occupent s'annoncent au même.
pub fn au_tour_des_chantiers(tick: u64) -> bool {
    a_son_tour(tick, PERIODE, horaire::CHANTIERS)
}
/// Distance à l'emprise sous laquelle un bâtisseur travaille (m) : les cases fermées par un
/// voisin bâti débordent de son emprise jusqu'à 2 m, la place peut s'en trouver repoussée.
pub const PORTEE_TRAVAIL: f32 = 4.0;
/// Écart entre l'emprise et la place d'un bâtisseur (m).
pub const ECART_PLACE: f32 = 1.2;
/// Rayon de la zone d'un ordre `Batir` donné en un point (m) : les chantiers ouverts dont le centre
/// y est.
pub const RAYON_ZONE: f32 = beta1_common::protocol::RAYON_ZONE as f32;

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
    /// Bâtisseurs à pied d'œuvre au dernier tick, bras de leurs engins compris.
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
    /// Emplacement d'avion : la piste où il s'est rattaché à la pose ; il n'en change que si c'est une piste sommaire qui
    /// change ([`pistes`]).
    pub piste: Option<RefPiste>,
    /// Site de traitement des corps : la commune de sa case de 10 m, à la pose (ses équipes n'en
    /// sortent pas ; un seul incinérateur par commune, A-16) ; `None` hors d'une commune connue, et
    /// pour les autres constructions.
    pub commune: Option<u32>,
    /// Zone de la pose dont elle fait partie ([`zone`]) ; `None` : bâtie au départ.
    pub pose: Option<ZonePose>,
    /// Pont du génie : ce qui en touche la terre, à la pose.
    pub appuis: Appuis,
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

impl Ouvrage {
    /// Il faut une grue pour le faire à un élément du type `t` : on répare sur place ce qui ne se porte pas, on ne le
    /// pose ni ne l'enlève sans elle.
    pub fn leve(self, t: &TypeConstruction) -> bool {
        t.levage && self != Ouvrage::Reparer
    }
}

/// Travail d'un élément du type `t` sur `terre` m³ de remblai, en parts ([`Construction::duree`]).
fn duree_de(t: &TypeConstruction, terre: f32) -> u32 {
    let ticks = ((t.duree_sur(terre) * beta1_common::protocol::TICKS_PER_SECOND as f32).round() as u32).max(1);
    ticks.saturating_mul(u32::from(t.batisseurs_min.max(1)))
}

/// Parts de travail d'un tick avec `hommes` bâtisseurs à pied d'œuvre et les `bras` de leurs engins : autant que
/// d'hommes, jusqu'au double du minimum (au-delà, ils se gênent), et que de bras ; rien sous le minimum.
pub fn parts(t: &TypeConstruction, hommes: u16, bras: u16) -> u32 {
    if hommes.saturating_add(bras) < t.batisseurs_min {
        return 0;
    }
    u32::from(hommes.min(t.batisseurs_min.saturating_mul(2))) + u32::from(bras)
}

impl Construction {
    /// Élément intact du type `t` posé en (centre, cap, niveau) : un chantier, ou `batie` d'emblée.
    pub fn nouvelle(
        numero: u32,
        (genre, t): (IdConstruction, &TypeConstruction),
        (pos, cap, niveau): (Pos, u8, u8),
        batie: bool,
    ) -> Construction {
        let duree = duree_de(t, 0.0);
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
            pose: None,
            appuis: Appuis::default(),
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

    /// Ce que rend un chantier du type `t` qu'on supprime : ce qui lui a été livré, dont la part déjà bâtie ne rend que
    /// ce qu'un démontage en récupère.
    fn rendu(&self, t: &TypeConstruction) -> impl Iterator<Item = (IdRessource, f32)> {
        let bati = self.travail as f32 / self.duree.max(1) as f32;
        let part = 1.0 - bati * (1.0 - t.solidite.recuperation);
        let manque = move |r: IdRessource| self.manque.iter().find(|m| m.0 == r).map_or(0.0, |m| m.1);
        t.cout.iter().map(move |&(r, q)| (r, (q - manque(r)) * part))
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

    /// Son emprise doit être vide pour qu'on y travaille : un chantier, un pont du génie ou un tronçon de piste à
    /// démonter (`t` : son type).
    pub fn a_vider(&self, t: &TypeConstruction) -> bool {
        let ouvrage = self.ouvrage();
        ouvrage == Some(Ouvrage::Batir)
            || (ouvrage == Some(Ouvrage::Demonter) && (t.pont.is_some() || t.piste.is_some()))
    }

    /// Des bâtisseurs peuvent y travailler : un chantier dont l'élément du dessous est bâti, une
    /// construction à réparer, une construction à démonter qui ne porte plus rien ; un module de pont
    /// flottant, quand c'est son tour ([`ponts::a_son_tour`]).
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

/// Commune d'un site de traitement des corps posé en `pos` (celle de sa case de 10 m, A-16), lue dans
/// la carte des communes de sa tile ; `None` pour une autre construction, ou sans carte.
pub fn commune_du_site(t: &TypeConstruction, pos: Pos, terrain: Option<&Terrain>) -> Option<u32> {
    t.traitement?;
    terrain?.communes.as_ref()?.code_10m(pos.local)
}

/// Un incinérateur ; pas une fosse commune, dont une commune peut avoir plusieurs (A-16).
pub fn est_incinerateur(t: &TypeConstruction) -> bool {
    t.traitement.is_some_and(|x| !x.fosse())
}

/// `t` est un incinérateur, et la commune `commune` en a déjà un (en chantier ou bâti).
fn incinerateur_de_trop(
    catalogue: &Catalogue,
    t: &TypeConstruction,
    commune: Option<u32>,
    toutes: &[&Construction],
) -> bool {
    let deja =
        |o: &&Construction| o.commune == commune && catalogue.construction(o.genre).is_some_and(est_incinerateur);
    est_incinerateur(t) && commune.is_some() && toutes.iter().any(deja)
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
    /// Son régiment.
    pub regiment: Option<IdRegiment>,
    /// Où il est.
    pub pos: Pos,
    /// Chance de rendement que lui donne son expérience (A-18).
    pub bonus: f32,
    /// Un engin du génie ; `None` : une personne.
    pub engin: Option<Engin>,
}

/// Un engin du génie à son chantier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Engin {
    /// Son numéro.
    pub numero: u32,
    /// Bâtisseurs qu'il vaut.
    pub bras: u16,
    /// Sa demi-longueur (m) : sa lame porte d'autant plus loin de son centre.
    pub demi: f32,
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

/// Les plateformes de largage arrivées au sol y sont posées (phase Logistique, après [`Travaux`]) : qui lit ensuite les
/// constructions se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlateformesPosees;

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
            .inscrire_ressource::<installations::Services>("constructions.services")
            .inscrire_messages::<Degager>("constructions.a_degager");
        vie::inscrire(app);
        pistes::inscrire(app);
        app.init_resource::<VueConstructions>()
            .init_resource::<installations::VueInstallations>()
            .init_resource::<installations::Services>()
            .add_message::<installations::EnService>()
            .add_message::<PoseJugee>()
            .add_message::<Batisseur>()
            .insert_resource(ConstructionsEnAttente(attente))
            .add_systems(
                FixedUpdate,
                (refermer, deployer)
                    .chain()
                    .in_set(Phase::Tiles)
                    .in_set(DeploiementConstructions)
                    .after(MiseEnService)
                    .before(Refermeture),
            )
            // Avant les groupes, les aéronefs et les zombies : ils ne se posent pas dans un mur.
            .configure_sets(FixedUpdate, Refermeture.before(crate::unites::Deploiement).before(crate::zombies::peupler))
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
                (travaux::travailler, travaux::retirer, remises::remettre_en_etat, pistes::suivre)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(Travaux)
                    .after(Service),
            )
            .add_systems(
                FixedUpdate,
                poser_plateformes.in_set(Phase::Logistique).in_set(PlateformesPosees).after(Travaux),
            )
            .add_systems(
                FixedUpdate,
                (installations::retenir, publier, installations::relever).chain().in_set(Phase::Nettoyage),
            );
    }
}

/// Une case où l'on peut poser un élément au sol : terre où l'on marche, hors de l'eau, des
/// gravats (B-02) et des épaves, même fermée par une construction voisine (un élément accolé y déborde).
fn case_constructible(tile: &TileActive, k: usize) -> bool {
    let (terrain, k) = (&tile.terrain, k as u32);
    a_pied(terrain.naturel(k)) && !terrain.ensevelie(k) && !terrain.encombree(k)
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
/// groupes s'y placent. Les constructions restent en mémoire quand leur tile se désactive. Un
/// terrain lu sans activer sa tile les retrouve au tick suivant ([`FermerLu`]).
fn refermer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    lus: Res<TerrainsLus>,
    tiles: Query<&TileActive>,
    constructions: Query<&Construction>,
    (mut refermer, mut fermer_lus): (MessageWriter<Refermer>, MessageWriter<FermerLu>),
) {
    let neuves: BTreeSet<TileId> =
        actives.0.iter().filter(|(_, e)| tiles.get(**e).is_ok_and(|t| t.depuis == tick.0)).map(|(t, _)| *t).collect();
    let lues: BTreeSet<TileId> = lus.neufs(tick.0).collect();
    if neuves.is_empty() && lues.is_empty() {
        return;
    }
    let baties = || constructions.iter().filter(|c| c.batie());
    refermer.write_batch(fermetures(&catalogue, baties(), |t| neuves.contains(&t)).map(Refermer));
    fermer_lus.write_batch(fermetures(&catalogue, baties(), |t| lues.contains(&t)).map(FermerLu));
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
    (actives, tiles): (Res<TilesActives>, Query<&TileActive>),
    mut attente: ResMut<ConstructionsEnAttente>,
    existantes: Query<&Construction>,
    mut prochaine: ResMut<ProchaineUnite>,
    mut commands: Commands,
    (mut refermer, mut sortie): (MessageWriter<Refermer>, MessageWriter<AppExit>),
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
        let terrain = |id| actives.0.get(&id).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain);
        let mut appuis = Appuis::default();
        // Sans publication (essais), tout est mer : les cases ne sont pas examinées.
        let refus = if let Some(p) = t.pont.filter(|_| donnees.0.is_some()) {
            let juge = ponts::juger(&catalogue, p, &emprise, &toutes, terrain);
            appuis = juge.unwrap_or_default();
            juge.is_err().then_some("un pont tient par ses bouts, ou flotte depuis la berge")
        } else if x.niveau == 0 {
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
        // Sans publication (essais), il n'y a pas de piste : l'emplacement n'est pas examiné.
        let piste = rattacher(&catalogue, t, &emprise, terrain, &toutes);
        let mal_place = piste.as_ref().err().filter(|_| donnees.0.is_some()).map(|r| match r {
            RefusChantier::SurPiste => "emplacement d'avion sur une piste",
            _ => "emplacement d'avion sans piste à portée",
        });
        let commune = commune_du_site(t, pos, terrain(pos.tile));
        let refus = refus
            .or(recouvre.then_some("emprise prise par une autre construction"))
            .or(mal_place)
            .or(incinerateur_de_trop(&catalogue, t, commune, &toutes)
                .then_some("un incinérateur est déjà dans cette commune"));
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
        posees.push(Construction { piste: piste.ok().flatten(), commune, appuis, ..nouvelle });
        prochaine.0 += 1;
    }
    refermer.write_batch(fermetures(&catalogue, posees.iter(), |_| true).map(Refermer));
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
    mut lues: MessageReader<crate::largages::PlateformeAuSol>,
    existantes: Query<&Construction>,
    mut prochaine: ResMut<ProchaineUnite>,
    mut bloquer: MessageWriter<Bloquer>,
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
        posees.push(Construction::nouvelle(prochaine.0, (p.plateforme, t), (p.pos, p.cap, 0), true));
        prochaine.0 += 1;
    }
    bloquer.write_batch(fermetures(&catalogue, posees.iter(), |_| true));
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
    voies: Res<VoiesCoupees>,
    ruines: Res<Ruines>,
    existantes: Query<&Construction>,
    mut prochaine: ResMut<ProchaineUnite>,
    mut jugees: MessageWriter<PoseJugee>,
    mut commands: Commands,
) {
    let a_remettre = |q: Remise, e: &Emprise| match q {
        Remise::Cratere => crateres.sous(e),
        Remise::Pont => routes.0.as_ref().is_some_and(|r| !ponts.sous(r, e).is_empty()),
        Remise::Gravats => e.cases().iter().any(|(id, k)| {
            actives.0.get(id).and_then(|&x| tiles.get(x).ok()).is_some_and(|t| t.terrain.ensevelie(*k as u32))
        }),
        Remise::Mairie => ruines.sous(e).is_some(),
        Remise::Voie => voies.sous(e),
        Remise::Epaves => remises::par_tile(e).iter().any(|(id, cases)| {
            let tile = actives.0.get(id).and_then(|&x| tiles.get(x).ok());
            tile.is_some_and(|t| t.terrain.epaves_sous(cases).next().is_some())
        }),
    };
    let mut nouvelles: Vec<Construction> = Vec::new();
    for o in lus.read() {
        let Consigne::Construire { elements, zone, jeton } = &o.consigne else { continue };
        let pose = Some(zone::de_la_pose(elements, *zone));
        let mut refus = Vec::new();
        for (rang, e) in elements.iter().enumerate() {
            let toutes: Vec<&Construction> = existantes.iter().chain(nouvelles.iter()).collect();
            match juger(&catalogue, e, &toutes, (&actives, &tiles), &a_remettre, &crateres) {
                Ok(Jugee { t, piste, commune, appuis, terre }) => {
                    let numero = prochaine.0;
                    prochaine.0 += 1;
                    let place = (e.pos.normalized(), e.cap, e.niveau);
                    let c = Construction::nouvelle(numero, (IdConstruction(e.construction), t), place, false);
                    nouvelles.push(Construction { piste, commune, pose, appuis, duree: duree_de(t, terre), ..c });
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

/// Un élément d'une pose, qui tient.
struct Jugee<'a> {
    /// Son type.
    t: &'a TypeConstruction,
    /// Piste où se rattache un emplacement d'avion.
    piste: Option<RefPiste>,
    /// Commune d'un site de traitement des corps.
    commune: Option<u32>,
    /// Ce qui touche la terre d'un pont du génie.
    appuis: Appuis,
    /// Terre à mettre sous lui, sur une pente (m³) : elle allonge le chantier.
    terre: f32,
}

/// Un élément d'une pose tient-il ? Ce qu'il prend à son terrain ; la raison du refus sinon.
fn juger<'a>(
    catalogue: &'a Catalogue,
    e: &ElementPose,
    toutes: &[&Construction],
    (actives, tiles): (&TilesActives, &Query<&TileActive>),
    a_remettre: &dyn Fn(Remise, &Emprise) -> bool,
    crateres: &Crateres,
) -> Result<Jugee<'a>, RefusChantier> {
    let genre = IdConstruction(e.construction);
    let t = catalogue.construction(genre).filter(|t| e.niveau < t.niveaux).ok_or(RefusChantier::Inconnu)?;
    let pos = e.pos.normalized();
    let emprise = Emprise::de(t, pos, e.cap);
    if t.remise.is_some_and(|q| !a_remettre(q, &emprise)) {
        return Err(RefusChantier::Rien);
    }
    let terrain = |id| actives.0.get(&id).and_then(|&x| tiles.get(x).ok()).map(|x| &*x.terrain);
    let mut appuis = Appuis::default();
    if let Some(p) = t.pont {
        appuis = ponts::juger(catalogue, p, &emprise, toutes, terrain)?;
    } else if e.niveau > 0 {
        // On n'empile rien sur ce qu'on démonte.
        let dessous = toutes.iter().any(|o| {
            let place = o.genre == genre && o.cap == e.cap && o.pos.distance(pos) < EMPILE;
            place && o.niveau + 1 == e.niveau && !o.demontage
        });
        if !dessous {
            return Err(RefusChantier::Dessous);
        }
    } else if matches!(t.remise, None | Some(Remise::Cratere)) {
        // Une réparation de pont se pose sur le tablier, au-dessus de l'eau ; un déblaiement, sur
        // les gravats ou les épaves et ce qui les touche ; la reconstruction d'une mairie, contre ses murs ; celle d'une
        // voie ferrée, sur son ballast.
        let tient = emprise.cases().iter().all(|(id, k)| {
            actives.0.get(id).and_then(|&x| tiles.get(x).ok()).is_some_and(|tile| case_constructible(tile, *k))
        });
        if !tient {
            return Err(RefusChantier::Terrain);
        }
        if crateres.genent(t, &emprise) {
            return Err(RefusChantier::Cratere);
        }
    }
    // Un plan pose des milliers d'éléments d'un coup : l'emprise des seuls voisins.
    let demi = |t: &TypeConstruction| t.longueur.hypot(t.largeur) / 2.0;
    let libre = toutes.iter().filter(|o| o.niveau == e.niveau).all(|o| {
        catalogue.construction(o.genre).is_none_or(|to| {
            o.pos.distance(pos) > demi(t) + demi(to) || !genent((t, &emprise), (to, &Emprise::de(to, o.pos, o.cap)))
        })
    });
    if !libre {
        return Err(RefusChantier::Occupee);
    }
    if t.piste.is_some_and(|p| pistes::en_pente(&emprise, p.denivele, terrain)) {
        return Err(RefusChantier::Pente);
    }
    let piste = rattacher(catalogue, t, &emprise, terrain, toutes)?;
    let commune = commune_du_site(t, pos, terrain(pos.tile));
    if incinerateur_de_trop(catalogue, t, commune, toutes) {
        return Err(RefusChantier::Incinerateur);
    }
    let terre = if e.niveau == 0 { remblai(t, &emprise, terrain) } else { 0.0 };
    Ok(Jugee { t, piste, commune, appuis, terre })
}

/// Terre à mettre sous un élément du type `t` posé sur `e` (m³) ; aucune là où le relief manque.
fn remblai<'a>(t: &TypeConstruction, e: &Emprise, terrain: impl Fn(TileId) -> Option<&'a Terrain>) -> f32 {
    Assise::de(t, e, |p| pistes::altitude(p, &terrain)).map_or(0.0, |a| a.remblai(t, e))
}

/// Ordres `Demonter` : chaque construction et celles empilées dessus, ou tous les modules d'un pont flottant, sont à
/// démonter, ou ne le sont plus. Un chantier disparaît aussitôt, entamé ou non, et rend ce qu'il a reçu
/// ([`Construction::rendu`]).
fn demonter(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    mut constructions: Query<(Entity, &mut Construction)>,
    mut rendus: MessageWriter<StocksATerre>,
    mut commands: Commands,
) {
    let ordres = lus.read().filter_map(|o| match &o.consigne {
        Consigne::Demonter { constructions, annuler } => Some(constructions.iter().map(|&n| (n, *annuler))),
        _ => None,
    });
    for (construction, annuler) in ordres.flatten() {
        let Some(base) = constructions.iter().find(|(_, c)| c.numero == construction).map(|(_, c)| c.clone()) else {
            continue;
        };
        if base.batie() && !catalogue.construction(base.genre).is_some_and(TypeConstruction::demontable) {
            info!(numero = construction, "construction : on ne rouvre pas une fosse commune");
            continue;
        }
        let pont = ponts::chaine(&catalogue, &base, constructions.iter().map(|x| x.1));
        let avec = |c: &Construction| c.niveau >= base.niveau && c.empilee_avec(&base) || pont.contains(&c.numero);
        let mut pile: Vec<(Entity, Mut<Construction>)> = constructions.iter_mut().filter(|(_, c)| avec(c)).collect();
        pile.sort_unstable_by_key(|(_, c)| c.numero);
        for (e, c) in &mut pile {
            if c.demontage == !annuler {
                continue;
            }
            if !annuler && !c.batie() {
                info!(numero = c.numero, "construction : chantier supprimé");
                if let Some(t) = catalogue.construction(c.genre) {
                    rendre(c.pos, c.rendu(t), &mut rendus);
                }
                commands.entity(*e).despawn();
                continue;
            }
            c.demontage = !annuler;
            info!(numero = c.numero, "construction : {}", if annuler { "démontage annulé" } else { "à démonter" });
            if annuler {
                continue;
            }
            // Les matériaux livrés pour une réparation restent dans la construction.
            if c.reparation.take().is_some() {
                c.manque.clear();
            }
        }
    }
}

/// Matériaux rendus en `pos`, laissés au sol : rien s'il n'y en a pas.
fn rendre(pos: Pos, stocks: impl Iterator<Item = (IdRessource, f32)>, rendus: &mut MessageWriter<StocksATerre>) {
    let stocks: Vec<(IdRessource, f32)> = stocks.filter(|x| x.1 > 1e-3).collect();
    if !stocks.is_empty() {
        rendus.write(StocksATerre { pos, portee: RAYON_SOL, stock: stocks.into() });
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
    if !au_tour_des_chantiers(tick.0) {
        return;
    }
    let mut liste: Vec<&Construction> = chantiers.iter().filter(|c| !c.manque.is_empty() && c.presents > 0).collect();
    liste.sort_unstable_by_key(|c| c.numero);
    for c in liste {
        let portee = catalogue.construction(c.genre).map_or(0.0, |t| t.portee_materiaux);
        for (ressource, quantite) in &c.manque {
            demandes.write(Demande {
                demandeur: Demandeur::Chantier(c.numero),
                pos: c.pos,
                ressource: *ressource,
                secours: None,
                quantite: *quantite,
                portee,
            });
        }
    }
}

/// Cases que ferme une construction bâtie, et ce qu'elle y oppose à la vue et aux zombies (A-05) :
/// un élément empilé rend la pile plus haute ; un fossé est haut de sa profondeur. Un pont du génie, lui, ouvre
/// les siennes. `None` : aucune (une construction franchissable, filet ou emplacement d'avion, ne ferme rien).
pub fn cases_fermees(c: &Construction, t: &TypeConstruction) -> Option<(Fermeture, Vec<(TileId, usize)>)> {
    let cases = || Emprise::de(t, c.pos, c.cap).cases();
    if t.pont.is_some() {
        return Some((Fermeture::Pont, cases()));
    }
    if !t.ferme_le_passage() {
        return None;
    }
    let sommet = t.hauteur * f32::from(c.niveau + 1);
    let obstacle = Obstacle {
        vue: t.coupe_la_vue(c.niveau),
        hauteur: (sommet * 100.0).round() as u16,
        cout: t.obstacle.cout.saturating_mul(u16::from(c.niveau) + 1),
        // Une allure infime traverse encore : jamais arrondie à 0, qui arrête.
        allure: t.obstacle.traversee.map_or(0, |a| (a * 100.0).round().max(1.0) as u8),
        porte: t.obstacle.porte,
    };
    Some((Fermeture::Construction(obstacle), cases()))
}

/// Les cases que ferment `baties`, sur les tiles de `voulue` : une annonce par tile et par obstacle.
fn fermetures<'a>(
    catalogue: &Catalogue,
    baties: impl Iterator<Item = &'a Construction>,
    voulue: impl Fn(TileId) -> bool,
) -> impl Iterator<Item = Bloquer> {
    let mut v: BTreeMap<(TileId, Fermeture), Vec<u32>> = BTreeMap::new();
    for c in baties {
        let Some((par, cases)) = catalogue.construction(c.genre).and_then(|t| cases_fermees(c, t)) else { continue };
        for (tile, k) in cases.into_iter().filter(|&(tile, _)| voulue(tile)) {
            v.entry((tile, par)).or_default().push(k as u32);
        }
    }
    v.into_iter().map(|((tile, par), cases)| Bloquer { tile, cases, par })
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
    let mut encore: BTreeMap<(TileId, Fermeture), BTreeSet<u32>> = BTreeMap::new();
    for (par, cases) in restantes.filter(|c| c.batie()).filter_map(fermees) {
        for (tile, k) in cases.into_iter().filter(|x| ouvertes.contains(x)) {
            encore.entry((tile, par)).or_default().insert(k as u32);
        }
    }
    debloquer.write_batch(par_tile.into_iter().map(|(tile, cases)| Debloquer {
        tile,
        cases,
        de: Rouverture::Constructions,
    }));
    let encore = encore.into_iter().map(|((tile, par), k)| Bloquer { tile, cases: k.into_iter().collect(), par });
    bloquer.write_batch(encore);
}

/// Piste où se rattache un emplacement d'avion du type `t` et d'emprise `emprise` (B-07), parmi celles des tiles actives
/// autour de lui et celles que bâtissent `toutes` les constructions ([`beta1_common::piste::rattacher`]) ; `None` pour
/// une autre construction. Refusé sans piste à portée, ou sur une piste.
fn rattacher<'a>(
    catalogue: &Catalogue,
    t: &TypeConstruction,
    emprise: &Emprise,
    terrain: impl Fn(TileId) -> Option<&'a Terrain>,
    toutes: &[&Construction],
) -> Result<Option<RefPiste>, RefusChantier> {
    let Some(e) = &t.emplacement else { return Ok(None) };
    let proches = pistes::proches(catalogue, emprise.centre, terrain, toutes);
    let proches = || proches.iter().map(|(r, p)| (*r, p));
    if beta1_common::piste::dessus(proches(), emprise) {
        return Err(RefusChantier::SurPiste);
    }
    beta1_common::piste::rattacher(proches(), emprise.centre, e).map(Some).ok_or(RefusChantier::Piste)
}

/// Deux fois par seconde, l'état des constructions par tile, pour les clients ; une tile
/// change de version quand l'une de ses constructions change.
fn publier(
    (tick, services): (Res<Tick>, Res<installations::Services>),
    constructions: Query<&Construction>,
    mut vue: ResMut<VueConstructions>,
) {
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
        let service = services.0.get(&c.numero).copied().filter(|_| c.batie()).unwrap_or(0);
        par_tile.entry(c.pos.tile).or_default().push(ConstructionVue {
            numero: c.numero,
            genre: c.genre.0,
            local: c.pos.local,
            cap: c.cap,
            niveau: c.niveau,
            avancement: c.avancement(),
            drapeaux: c.drapeaux | service,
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
    for (par, cases) in fermees {
        for (tile, k) in cases {
            world.resource_mut::<TerrainsLus>().refermer(tile, &[k as u32], par);
            let Some(&e) = world.resource::<TilesActives>().0.get(&tile) else { continue };
            if let Some(mut t) = world.get_mut::<TileActive>(e) {
                par.appliquer(Arc::make_mut(&mut t.terrain), &[k as u32]);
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
    commune,
    pose,
    appuis
});
