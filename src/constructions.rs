//! Constructions (CONSTRUCTIONS.md, B-05) : chantiers posés par les joueurs, bâtis
//! par des bâtisseurs avec des matériaux pris au dépôt ; bâtis, ils ferment le
//! passage de leurs cases.
//!
//! Comme un déploiement déclaratif : poser un chantier écrit l'état voulu (un
//! élément, ici) ; les bâtisseurs envoyés bâtir une zone ([`crate::unites`],
//! ordre `Batir`) choisissent eux-mêmes un chantier ouvert, et le chantier
//! avance quand tout ce qu'il lui faut est réuni.
//!
//! - **Pose** (phase Entrees) : ordre `Construire`, avec ou sans unité. Refusée
//!   hors des tiles actives, hors de la terre où l'on marche, dans l'eau, sur
//!   une autre construction du même niveau, ou sans l'élément du dessous (même
//!   type, même centre, même cap). Le chantier prend son numéro dans la suite
//!   des unités : les livraisons des dépôts le désignent comme elles.
//! - **Matériaux** (phase Logistique) : quand ses bâtisseurs sont là, le
//!   chantier demande une fois par seconde ce qui lui manque aux dépôts à
//!   portée ([`crate::logistique`]) ; la terre se prend sur place.
//! - **Travail** (phase Logistique, après le service des dépôts) : un tick de
//!   travail par tick où il a au moins `batisseurs_min` bâtisseurs à pied
//!   d'œuvre, tous ses matériaux, une emprise libre (ni zombie, ni unité, ni corps) et
//!   l'élément du dessous bâti. La durée ne dépend pas du nombre de bâtisseurs.
//! - **Bâtie** : les cases de 2 m que touche son emprise perdent le passage des
//!   piétons et des zombies ; un élément dont le haut dépasse l'œil coupe aussi
//!   la vue (on tire par-dessus un mur de HESCO, pas par-dessus un conteneur).
//!   Le plugin des tiles l'applique ([`Bloquer`]).
//!
//! Viendront : points de vie, franchissement par entassement (A-05),
//! démontage (25 % des matériaux), remblai compté (quand le serveur connaîtra
//! le relief), engins du génie, sauvegarde (A-13).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::{ConstructionInitiale, IdConstruction, IdRessource, TypeConstruction};
pub use beta1_common::emprise::{Emprise, TOLERANCE};
use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::RefPiste;
use beta1_common::protocol::{
    BATIE, C_BATISSEURS, C_MATERIAUX, C_OCCUPEE, Consigne, ConstructionVue, ConstructionsTile,
};
use beta1_common::tile::sections::GRID;

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::corps::Corps;
use crate::logistique::{Demande, Livraison, Service};
use crate::tiles::terrain::{CASE, P_EAU, P_PIETON};
use crate::tiles::{Bloquer, MiseEnService, TileActive, TilesActives, fermer};
use crate::unites::{Mobile, Ordre, OrdreJoueur, ProchaineUnite, ReceptionOrdres, Unite};
use crate::zombies::Zombies;

/// Période des demandes de matériaux et de l'examen de l'emprise (ticks) : 1 s.
pub const PERIODE: u64 = 20;
/// Période de la vue des constructions envoyée aux clients (ticks) : 0,5 s.
pub const PERIODE_VUE: u64 = 10;
/// Distance à l'emprise sous laquelle un bâtisseur travaille (m) : les cases fermées par un
/// voisin bâti débordent de son emprise jusqu'à 2 m, la place peut s'en trouver repoussée.
pub const PORTEE_TRAVAIL: f32 = 4.0;
/// Écart entre l'emprise et la place d'un bâtisseur (m).
pub const ECART_PLACE: f32 = 1.2;
/// Rayon de la zone d'un ordre `Batir` (m) : les chantiers ouverts dont le centre y est.
pub const RAYON_ZONE: f32 = 60.0;
/// Hauteur de l'œil (m) : un élément dont le haut la dépasse coupe la vue.
pub const HAUTEUR_OEIL: f32 = 1.8;
/// Écart de centre (m) sous lequel un élément est posé sur un autre.
pub const EMPILE: f32 = 0.1;
/// Marge autour de l'emprise où une unité la gêne (m).
const MARGE_UNITE: f32 = 0.3;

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
    /// Ticks de travail faits.
    pub travail: u32,
    /// Ticks de travail à faire.
    pub duree: u32,
    /// Matériaux qui manquent encore : (ressource, quantité), ressources triées.
    pub manque: Vec<(IdRessource, f32)>,
    /// Bâtisseurs à pied d'œuvre au dernier tick.
    pub presents: u16,
    /// Drapeaux `C_*` du protocole, pour la vue (0 une fois bâtie).
    pub drapeaux: u8,
    /// Emplacement d'avion : la piste où il s'est rattaché à la pose (il n'en change jamais).
    pub piste: Option<RefPiste>,
    /// Incinérateur : la commune de sa case de 10 m, à la pose (un par commune, A-16) ;
    /// `None` hors d'une commune connue, et pour les autres constructions.
    pub commune: Option<u32>,
}

impl Construction {
    /// Le travail est fait.
    pub fn batie(&self) -> bool {
        self.travail >= self.duree
    }

    /// Avancement en 1/255 ([`BATIE`] : bâtie).
    pub fn avancement(&self) -> u8 {
        if self.batie() { BATIE } else { (u64::from(self.travail) * 254 / u64::from(self.duree.max(1))) as u8 }
    }

    /// L'élément est posé exactement sur `o` (même type, même cap, même centre), un niveau plus haut.
    pub fn sur(&self, o: &Construction) -> bool {
        o.genre == self.genre && o.cap == self.cap && o.niveau + 1 == self.niveau && o.pos.distance(self.pos) < EMPILE
    }
}

/// L'élément du dessous de `c` est bâti (toujours vrai au sol).
pub fn dessous_bati(c: &Construction, toutes: &[&Construction]) -> bool {
    c.niveau == 0 || toutes.iter().any(|o| c.sur(o) && o.batie())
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

/// Un incinérateur est déjà posé dans la commune `commune` (en chantier ou bâti).
pub fn incinerateur_dans(commune: Option<u32>, toutes: &[&Construction]) -> bool {
    commune.is_some() && toutes.iter().any(|o| o.commune == commune)
}

/// Cases fermées par des constructions bâties : une construction voisine peut y déborder.
#[derive(Resource, Debug, Default)]
pub struct CasesBaties(pub BTreeSet<(TileId, usize)>);

/// Constructions vues par les clients, par tile : (version : tick du dernier changement, état).
#[derive(Resource, Debug, Default, Clone)]
pub struct VueConstructions(pub Arc<BTreeMap<TileId, (u64, Arc<ConstructionsTile>)>>);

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
        app.init_resource::<CasesBaties>()
            .init_resource::<VueConstructions>()
            .insert_resource(ConstructionsEnAttente(attente))
            // Avant les groupes, les aéronefs et les zombies : ils ne se posent pas dans un mur.
            .add_systems(
                FixedUpdate,
                deployer
                    .in_set(Phase::Tiles)
                    .in_set(DeploiementConstructions)
                    .after(MiseEnService)
                    .before(crate::unites::Deploiement)
                    .before(crate::zombies::peupler),
            )
            .add_systems(FixedUpdate, poser.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                demander_materiaux
                    .in_set(Phase::Logistique)
                    .in_set(DemandesChantiers)
                    .after(crate::vehicules::PleinsVehicules)
                    .before(Service),
            )
            .add_systems(FixedUpdate, travailler.in_set(Phase::Logistique).in_set(Travaux).after(Service))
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

/// Une case où l'on peut poser un élément au sol : terre où l'on marche, hors de l'eau, ou case
/// fermée par une construction voisine (un élément accolé y déborde).
fn case_constructible(tile: &TileActive, k: usize, baties: &CasesBaties) -> bool {
    let p = tile.terrain.passage.get(k).copied().unwrap_or(0);
    (p & P_PIETON != 0 && p & P_EAU == 0) || baties.0.contains(&(tile.id, k))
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
    mut baties: ResMut<CasesBaties>,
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
                    !actives
                        .0
                        .get(id)
                        .and_then(|&e| tiles.get(e).ok())
                        .is_some_and(|tile| case_constructible(tile, *c, &baties))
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
        let duree = ((t.duree * beta1_common::protocol::TICKS_PER_SECOND as f32).round() as u32).max(1);
        let c = Construction {
            numero: prochaine.0,
            genre: x.genre,
            pos,
            cap: x.cap,
            niveau: x.niveau,
            travail: duree,
            duree,
            manque: Vec::new(),
            presents: 0,
            drapeaux: 0,
            piste,
            commune,
        };
        prochaine.0 += 1;
        if let Some((vue, fermees)) = cases_fermees(&c, t) {
            for (id, case) in fermees {
                baties.0.insert((id, case));
                if let Some(mut tile) = actives.0.get(&id).and_then(|&e| tiles.get_mut(e).ok()) {
                    fermer(Arc::make_mut(&mut tile.terrain), &[case as u32], vue);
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
    mut baties: ResMut<CasesBaties>,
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
        let duree = ((t.duree * beta1_common::protocol::TICKS_PER_SECOND as f32).round() as u32).max(1);
        let c = Construction {
            numero: prochaine.0,
            genre: p.plateforme,
            pos: p.pos,
            cap: p.cap,
            niveau: 0,
            travail: duree,
            duree,
            manque: Vec::new(),
            presents: 0,
            drapeaux: 0,
            piste: None,
            commune: None,
        };
        prochaine.0 += 1;
        if let Some((vue, fermees)) = cases_fermees(&c, t) {
            for (id, case) in fermees {
                baties.0.insert((id, case));
                if let Some(mut tile) = actives.0.get(&id).and_then(|&e| tiles.get_mut(e).ok()) {
                    fermer(Arc::make_mut(&mut tile.terrain), &[case as u32], vue);
                }
            }
        }
        posees.push(c);
    }
    for c in posees {
        commands.spawn(c);
    }
}

/// Pose les chantiers demandés, dans l'ordre des ordres ; refuse ceux qui ne tiennent pas.
#[allow(clippy::too_many_arguments)]
fn poser(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    baties: Res<CasesBaties>,
    existantes: Query<&Construction>,
    mut prochaine: ResMut<ProchaineUnite>,
    mut commands: Commands,
) {
    let mut nouvelles: Vec<Construction> = Vec::new();
    for o in lus.read() {
        let Consigne::Construire { construction, pos, cap, niveau } = o.consigne else { continue };
        let genre = IdConstruction(construction);
        let Some(t) = catalogue.construction(genre) else { continue };
        let pos = pos.normalized();
        if niveau >= t.niveaux {
            continue;
        }
        let emprise = Emprise::de(t, pos, cap);
        let toutes: Vec<&Construction> = existantes.iter().chain(nouvelles.iter()).collect();
        let tient = if niveau == 0 {
            emprise.cases().iter().all(|(id, k)| {
                actives
                    .0
                    .get(id)
                    .and_then(|&e| tiles.get(e).ok())
                    .is_some_and(|tile| case_constructible(tile, *k, &baties))
            })
        } else {
            toutes
                .iter()
                .any(|o| o.genre == genre && o.cap == cap && o.niveau + 1 == niveau && o.pos.distance(pos) < EMPILE)
        };
        let libre = toutes.iter().filter(|o| o.niveau == niveau).all(|o| {
            catalogue
                .construction(o.genre)
                .is_none_or(|to| !genent((t, &emprise), (to, &Emprise::de(to, o.pos, o.cap))))
        });
        let piste = rattacher(t, pos, |id| actives.0.get(&id).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain));
        let commune = commune_incinerateur(
            t,
            pos,
            actives.0.get(&pos.tile).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain),
        );
        if incinerateur_dans(commune, &toutes) {
            info!("incinérateur refusé en {:?} : la commune {} en a déjà un", pos, commune.unwrap_or(0));
            continue;
        }
        if !(tient && libre) || (t.emplacement.is_some() && piste.is_none()) {
            debug!("chantier {} refusé en {:?} (niveau {niveau})", t.id, pos);
            continue;
        }
        let numero = prochaine.0;
        prochaine.0 += 1;
        nouvelles.push(Construction {
            numero,
            genre,
            pos,
            cap,
            niveau,
            travail: 0,
            duree: ((t.duree * beta1_common::protocol::TICKS_PER_SECOND as f32).round() as u32).max(1),
            manque: t.cout.clone(),
            presents: 0,
            drapeaux: C_BATISSEURS | if t.cout.is_empty() { 0 } else { C_MATERIAUX },
            piste,
            commune,
        });
    }
    for c in nouvelles {
        info!("chantier {} posé : {} niveau {}", c.numero, catalogue.constructions()[c.genre.0 as usize].id, c.niveau);
        commands.spawn(c);
    }
}

/// Une fois par seconde, les chantiers qui ont leurs bâtisseurs demandent les matériaux qui leur manquent.
fn demander_materiaux(tick: Res<Tick>, chantiers: Query<&Construction>, mut demandes: MessageWriter<Demande>) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<&Construction> = chantiers.iter().filter(|c| !c.batie() && c.presents > 0).collect();
    liste.sort_unstable_by_key(|c| c.numero);
    for c in liste {
        for (ressource, quantite) in &c.manque {
            demandes.write(Demande {
                demandeur: c.numero,
                chantier: true,
                pos: c.pos,
                ressource: *ressource,
                quantite: *quantite,
            });
        }
    }
}

/// Reçoit les matériaux, compte les bâtisseurs, fait avancer le travail ; une construction
/// qui s'achève ferme ses cases.
#[allow(clippy::too_many_arguments)]
fn travailler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<Livraison>,
    actives: Res<TilesActives>,
    (zombies, corps): (Query<&Zombies>, Res<Corps>),
    unites: Query<(&Unite, &Mobile, &Ordre, Option<&crate::sante::Sante>)>,
    mut constructions: Query<&mut Construction>,
    mut baties: ResMut<CasesBaties>,
    mut bloquer: MessageWriter<Bloquer>,
) {
    let mut recues: BTreeMap<u32, Vec<(IdRessource, f32)>> = BTreeMap::new();
    for l in livraisons.read().filter(|l| l.chantier) {
        recues.entry(l.demandeur).or_default().push((l.ressource, l.quantite));
    }
    // Bâtisseurs à pied d'œuvre, par chantier ; positions de toutes les unités (emprise libre).
    // Un inapte ou un homme en débandade ne travaille pas ; l'expérience donne du rendement (A-18).
    let mut batisseurs: BTreeMap<u32, Vec<(beta1_common::catalogue::IdUnite, Pos, f32)>> = BTreeMap::new();
    let mut positions: Vec<Pos> = Vec::new();
    let rendement = catalogue.sante().map_or(0.0, |r| r.rendement_xp);
    for (u, m, o, sante) in &unites {
        positions.push(m.pos);
        if let Ordre::Batir { chantier: Some(n), .. } = *o
            && sante.is_none_or(|s| s.peut_travailler())
        {
            let bonus = sante.map_or(0.0, |s| s.experience * rendement);
            batisseurs.entry(n).or_default().push((u.genre, m.pos, bonus));
        }
    }
    let graine = catalogue.hash_court();
    let examen = tick.0.is_multiple_of(PERIODE);
    let mut liste: Vec<Mut<Construction>> = constructions.iter_mut().collect();
    liste.sort_unstable_by_key(|c| c.numero);
    // Éléments bâtis (pour l'empilement) : (type, cap, niveau, centre).
    let baties_avant: Vec<(IdConstruction, u8, u8, Pos)> =
        liste.iter().filter(|c| c.batie()).map(|c| (c.genre, c.cap, c.niveau, c.pos)).collect();
    let mut a_bloquer: BTreeMap<(TileId, bool), Vec<u32>> = BTreeMap::new();
    for c in liste.iter_mut() {
        if c.batie() {
            continue;
        }
        let Some(t) = catalogue.construction(c.genre) else { continue };
        let emprise = Emprise::de(t, c.pos, c.cap);
        if let Some(r) = recues.remove(&c.numero) {
            let manque = &mut c.manque;
            for (ressource, q) in r {
                if let Some(k) = manque.iter().position(|(m, _)| *m == ressource) {
                    manque[k].1 -= q;
                    if manque[k].1 <= 1e-3 {
                        manque.remove(k);
                    }
                }
            }
        }
        let a_pied: Vec<f32> = batisseurs
            .get(&c.numero)
            .map(|v| {
                v.iter()
                    .filter(|(g, p, _)| t.batisseurs.contains(g) && emprise.distance(*p) <= PORTEE_TRAVAIL)
                    .map(|x| x.2)
                    .collect()
            })
            .unwrap_or_default();
        let presents = a_pied.len().min(u16::MAX as usize) as u16;
        let bonus = a_pied.iter().sum::<f32>() / a_pied.len().max(1) as f32;
        if c.presents != presents {
            c.presents = presents;
        }
        let dessous = c.niveau == 0
            || baties_avant
                .iter()
                .any(|&(g, cap, n, p)| g == c.genre && cap == c.cap && n + 1 == c.niveau && p.distance(c.pos) < EMPILE);
        // Emprise occupée : examinée une fois par seconde quand le reste est prêt ; sans
        // l'élément du dessous, elle l'est à chaque tick (sinon l'état clignoterait entre deux examens).
        let mut occupee = c.drapeaux & C_OCCUPEE != 0 || !dessous;
        if examen {
            occupee = !dessous
                || (!par_dessus(t) && positions.iter().any(|p| emprise.contient(*p, MARGE_UNITE)))
                || emprise.cases().iter().any(|(id, k)| {
                    actives
                        .0
                        .get(id)
                        .and_then(|&e| zombies.get(e).ok())
                        .is_some_and(|z| z.occupation.get(*k).is_some_and(|n| *n > 0))
                        // Des corps : à évacuer avant de bâtir (A-16).
                        || corps.en(centre_de_case(*id, *k)) > 0
                });
        }
        let pret = presents >= t.batisseurs_min && c.manque.is_empty() && !occupee;
        if pret {
            // Rendement : un tick de travail en plus, avec la chance du bonus moyen.
            let x = beta1_common::rng::uniform(beta1_common::rng::hash3(graine, u64::from(c.numero), tick.0));
            c.travail = (c.travail + 1 + u32::from(x < bonus)).min(c.duree.max(c.travail + 1));
        }
        let drapeaux = if c.batie() {
            0
        } else {
            (if presents < t.batisseurs_min { C_BATISSEURS } else { 0 })
                | (if c.manque.is_empty() { 0 } else { C_MATERIAUX })
                | (if occupee { C_OCCUPEE } else { 0 })
        };
        if c.drapeaux != drapeaux {
            c.drapeaux = drapeaux;
        }
        if c.batie() {
            info!("construction {} bâtie : {} niveau {}", c.numero, t.id, c.niveau);
            if let Some((vue, cases)) = cases_fermees(c, t) {
                for (id, k) in cases {
                    baties.0.insert((id, k));
                    a_bloquer.entry((id, vue)).or_default().push(k as u32);
                }
            }
        }
    }
    bloquer.write_batch(a_bloquer.into_iter().map(|((tile, vue), cases)| Bloquer { tile, cases, vue }));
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
    if t.franchissable {
        return None;
    }
    let vue = t.hauteur * f32::from(c.niveau + 1) > HAUTEUR_OEIL;
    (c.niveau == 0 || vue).then(|| (vue, Emprise::de(t, c.pos, c.cap).cases()))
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
    for c in &constructions {
        par_tile.entry(c.pos.tile).or_default().push(ConstructionVue {
            numero: c.numero,
            genre: c.genre.0,
            local: c.pos.local,
            cap: c.cap,
            niveau: c.niveau,
            avancement: c.avancement(),
            drapeaux: c.drapeaux,
        });
    }
    let ancienne = vue.0.clone();
    let mut nouvelle: BTreeMap<TileId, (u64, Arc<ConstructionsTile>)> = BTreeMap::new();
    let mut change = false;
    for (tile, mut liste) in par_tile {
        liste.sort_unstable_by_key(|c| c.numero);
        match ancienne.get(&tile) {
            Some((v, t)) if t.liste == liste => {
                nouvelle.insert(tile, (*v, t.clone()));
            }
            _ => {
                change = true;
                nouvelle.insert(tile, (tick.0, Arc::new(ConstructionsTile { tile, liste })));
            }
        }
    }
    if change || nouvelle.len() != ancienne.len() {
        vue.0 = Arc::new(nouvelle);
    }
}

crate::sauvegarde::format::sauver_struct!(Construction {
    numero,
    genre,
    pos,
    cap,
    niveau,
    travail,
    duree,
    manque,
    presents,
    drapeaux,
    piste,
    commune
});
