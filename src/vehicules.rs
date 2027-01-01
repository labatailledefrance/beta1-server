//! Véhicules terrestres (UNITS.md, véhicules ; SYSTEMES, véhicules) : carburant,
//! passagers, bruit du moteur.
//!
//! Un véhicule est une **unité** dont le type a une motorisation
//! (`TypeUnite::vehicule`) : le plugin des unités le déploie, lui applique les
//! ordres `Tenir` et `Rejoindre` et le déplace (par la route, à la vitesse de
//! sa classe d'itinéraire). Ce plugin n'écrit que ce qui est propre au
//! véhicule, dans ses composants :
//!
//! - [`Carburant`] : consommé en roulant, au mètre ; réservoir vide, le
//!   véhicule s'arrête (le plugin des unités lit le composant) ; à l'arrêt, à
//!   portée d'un dépôt qui en a, il fait le plein ([`crate::logistique`]).
//!   Tombé à sec, il attend le plein complet (ou que le dépôt n'ait plus rien à
//!   lui donner) avant de repartir : il ne repart pas avec le premier litre. Un engin du génie en
//!   brûle aussi à l'ouvrage ([`AuTravail`]) ;
//! - [`Passagers`] : comme un aéronef, c'est un **contenant**. Une unité à pied
//!   qui a l'ordre `Embarquer` vient à côté de lui et demande à monter
//!   ([`DemandeEmbarquement`]) ; il l'accepte s'il est à l'arrêt et a de la
//!   place. `Debarquer` : ses passagers descendent sur son flanc gauche.
//!
//! Un véhicule civil trouvé ([`Trouve`]) entre en jeu dans l'état où on l'a remis en route, le réservoir presque vide et la
//! barre de vie entamée.
//!
//! En marche, le moteur s'entend : les zombies vont vers le bruit (ZOMBIES.md).
//! L'équipage est à l'abri : un véhicule n'est pas mordu (encore simplifié :
//! ni équipage blessé, ni zombies écrasés).
//!
//! - [`Avaries`] : le souffle d'une explosion (G-05) enlève une part de sa barre de vie, selon la
//!   surpression contre les seuils de sa catégorie de blindage ; les pertes se cumulent.
//!   **Immobilisé** à la moitié (le plugin des unités le lit), **détruit** à la fin : une épave qui
//!   ne roule ni ne tire plus, dont les passagers descendent. Une épave exceptée, un véhicule se
//!   répare en atelier de maintenance, et là seulement ([`atelier`]) ; immobilisé, un dépanneur l'y
//!   remorque ([`crate::unites::depannage`]).

pub mod atelier;

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::Consigne;
use beta1_common::rng::{hash3, uniform};

use crate::aeronefs::{Debarque, DemandeEmbarquement, Embarque, PORTEE_EMBARQUEMENT, SoutesAeronefs};
use crate::app::{DT, Phase, Tick};
use crate::catalogue::{Catalogue, IdUnite};
use crate::etat::Inscrire;
use crate::existants::Existants;
use crate::explosions::{Eclair, Souffles, perte};
use crate::incendies::{Incendies, Propagation, objets};
use crate::logistique::{Demande, Demandeur, Livraison, Service};
use crate::tiles::terrain::places_a_pied;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{Deplacement, Deploiement, Intention, Mobile, OrdreJoueur, ReceptionOrdres, Unite};
use crate::zombies::chasse::Contacts;
use beta1_common::catalogue::IMMOBILISE;

/// Période du bruit du moteur et des demandes de plein (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);
/// Écart des places de débarquement au centre du véhicule, sur son flanc gauche (m).
const FLANC: f32 = 5.0;
/// Sous cette vitesse lissée, le véhicule est à l'arrêt (m/s).
const ARRET: f32 = 0.2;

/// Carburant à bord.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Carburant {
    /// Litres.
    pub litres: f32,
    /// Tombé à sec : il attend le plein avant de repartir.
    pub au_plein: bool,
}

impl Carburant {
    /// Réservoir plein.
    pub fn plein(litres: f32) -> Carburant {
        Carburant { litres, au_plein: false }
    }
    /// Le véhicule ne peut pas rouler : à sec, ou au plein.
    pub fn immobile(&self) -> bool {
        self.litres <= 0.0 || self.au_plein
    }
}

/// Passagers à bord, dans l'ordre d'embarquement, et débarquement demandé.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Passagers {
    /// Numéros des unités à bord.
    pub liste: Vec<u32>,
    /// Un ordre `Debarquer` attend que le véhicule soit à l'arrêt.
    pub debarquer: bool,
    /// Passagers qui ont reçu `Debarquer` eux-mêmes : ils descendent seuls, à l'arrêt.
    pub sortants: Vec<u32>,
}

/// Barre de vie perdue des véhicules endommagés (G-05), sur 255, par numéro ; les autres sont
/// intacts.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Avaries(pub BTreeMap<u32, u8>);

impl Avaries {
    /// Barre de vie perdue du véhicule `numero`, sur 255.
    pub fn perte(&self, numero: u32) -> u8 {
        self.0.get(&numero).copied().unwrap_or(0)
    }
    /// Immobilisé : il ne roule plus (la moitié de sa barre de vie perdue).
    pub fn immobilise(&self, numero: u32) -> bool {
        self.perte(numero) >= IMMOBILISE
    }
    /// Détruit : une épave, qui ne tire plus.
    pub fn detruit(&self, numero: u32) -> bool {
        self.perte(numero) == u8::MAX
    }
}

/// Un véhicule pris par la mer au-delà de son gué (A-11) : son moteur est noyé.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Noye {
    /// Numéro.
    pub unite: u32,
}

/// Une épave remise en route est devenue un véhicule (phase Tiles), dans l'état où on l'a trouvée.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Trouve {
    /// Numéro du véhicule.
    pub unite: u32,
    /// Son type.
    pub genre: IdUnite,
    /// Où était l'épave : son centre.
    pub pos: Pos,
    /// Son rang dans sa tile.
    pub epave: u32,
    /// Ce qui reste dans son réservoir, en part du plein.
    pub reservoir: f32,
    /// Barre de vie perdue, sur 255.
    pub perte: u8,
}

/// Moteurs noyés : le véhicule est immobilisé pour de bon, comme par le souffle, et ses passagers
/// descendent.
fn noyer(mut lus: MessageReader<Noye>, mut avaries: ResMut<Avaries>, mut vehicules: Query<(&Unite, &mut Passagers)>) {
    let noyes: BTreeSet<u32> = lus.read().map(|n| n.unite).filter(|&n| !avaries.immobilise(n)).collect();
    if noyes.is_empty() {
        return;
    }
    for (u, mut passagers) in vehicules.iter_mut().filter(|(u, _)| noyes.contains(&u.numero)) {
        info!(numero = u.numero, "véhicule : moteur noyé par la marée");
        passagers.debarquer |= !passagers.liste.is_empty();
    }
    avaries.0.extend(noyes.into_iter().map(|n| (n, IMMOBILISE)));
}

/// Écart type (log) des seuils de souffle d'un véhicule à l'autre.
const SIGMA_SOUFFLE: f32 = 0.2;
/// Aucun n'est plus fragile que cela, en écarts types : `phi_inverse` ne descend pas plus bas.
const ECARTS_SOUFFLE: f32 = 7.1;

/// Les véhicules dans le souffle des explosions de ce tick (G-05) : chacun perd une part de sa
/// barre de vie, selon la surpression à sa place contre les seuils de sa catégorie de blindage,
/// avec un écart propre ; les pertes se cumulent. Détruit, ses passagers descendent.
pub fn souffler(
    catalogue: Res<Catalogue>,
    eclairs: MessageReader<Eclair>,
    mut avaries: ResMut<Avaries>,
    mut vehicules: Query<(&Unite, &Mobile, &mut Passagers)>,
) {
    let du_type = catalogue.unites().iter().filter_map(|t| t.vehicule.as_ref());
    let seuils = du_type.map(|v| 0.5 * v.souffle[0] * (-ECARTS_SOUFFLE * SIGMA_SOUFFLE).exp());
    let Some(souffles) = Souffles::du_tick(eclairs, seuils) else { return };
    for (u, m, mut passagers) in vehicules.iter_mut().filter(|(_, m, _)| souffles.atteignent(m.pos, 0.0)) {
        let Some(v) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()) else { continue };
        let tirage = uniform(hash3(u64::from(u.numero), 0x6176_6172, 0));
        let z = beta1_common::allumage::phi_inverse(f64::from(tirage)) as f32;
        let seuils = v.souffle.map(|s| s * (SIGMA_SOUFFLE * z).exp());
        let avant = avaries.perte(u.numero);
        let explosions = souffles.explosions.iter();
        let apres = explosions.fold(avant, |p, x| p.saturating_add(perte(x.effets_en(m.pos).1, seuils)));
        if apres > avant {
            avaries.0.insert(u.numero, apres);
            if apres == u8::MAX && !passagers.liste.is_empty() {
                passagers.debarquer = true;
            }
            info!(numero = u.numero, "véhicule touché par le souffle : {apres}/255 de sa barre de vie perdue");
        }
    }
}

/// Distance des flammes qui touchent un véhicule, depuis son centre (m).
const LECHE: f32 = 2.5;

/// Une fois par seconde, les flammes qui touchent un véhicule lui enlèvent une part de sa barre de vie (A-06) : qui y
/// reste est immobilisé, puis détruit, au bout du temps que dit le catalogue. Détruit, ses passagers descendent.
fn bruler(
    (tick, catalogue, incendies): (Res<Tick>, Res<Catalogue>, Res<Incendies>),
    mut avaries: ResMut<Avaries>,
    mut vehicules: Query<(&Unite, &Mobile, &mut Passagers)>,
) {
    let minutes = catalogue.feu().map_or(0.0, |r| r.vehicule);
    if !tick.0.is_multiple_of(objets::PERIODE) || minutes <= 0.0 || incendies.aucun() {
        return;
    }
    for (u, m, mut passagers) in &mut vehicules {
        let avant = avaries.perte(u.numero);
        let blinde = catalogue.unite(u.genre).is_some_and(|t| t.vehicule.is_some());
        if !blinde || avant == u8::MAX || !incendies.proche(m.pos, LECHE) {
            continue;
        }
        let apres = objets::ronger(avant, minutes, (u.numero, tick.0));
        if apres == avant {
            continue;
        }
        avaries.0.insert(u.numero, apres);
        if apres == u8::MAX {
            info!(numero = u.numero, "véhicule détruit par le feu");
            passagers.debarquer |= !passagers.liste.is_empty();
        }
    }
}

/// Bruit du moteur d'un véhicule en marche, une fois par seconde (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct BruitMoteur {
    /// Où.
    pub de: Pos,
    /// Portée (m).
    pub portee: f32,
}

/// Un engin du génie a travaillé à ce tick (phase Logistique) : au suivant, il brûle le carburant de l'ouvrage, et son
/// moteur s'entend. Le domaine des constructions l'annonce, quand l'ouvrage avance.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuTravail {
    /// Numéro.
    pub unite: u32,
}

/// Plugin des véhicules terrestres.
pub struct VehiculesPlugin;

/// Demandes de carburant des véhicules aux dépôts : qui demande aussi se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PleinsVehicules;

impl Plugin for VehiculesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_composant::<Unite, Carburant>("vehicules.carburant")
            .inscrire_composant::<Unite, Passagers>("vehicules.passagers")
            .inscrire_ressource::<Avaries>("vehicules.avaries")
            .inscrire_ressource::<atelier::Reparations>("vehicules.reparations");
        app.inscrire_messages::<AuTravail>("vehicules.au_travail");
        app.add_message::<BruitMoteur>()
            .add_message::<Noye>()
            .add_message::<Trouve>()
            .init_resource::<Avaries>()
            .init_resource::<atelier::Reparations>()
            .add_systems(FixedUpdate, souffler.in_set(crate::explosions::Effets))
            .add_systems(FixedUpdate, bruler.in_set(Phase::Combat).after(Propagation).before(Contacts))
            .add_systems(FixedUpdate, appliquer_ordres.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(Deploiement))
            .add_systems(
                FixedUpdate,
                (rouler, noyer)
                    .chain()
                    .in_set(Phase::Mouvement)
                    .after(Deplacement)
                    .after(crate::unites::maree::Submersion),
            )
            .add_systems(
                FixedUpdate,
                (rayer_disparus, embarquer, debarquer, demander_plein, atelier::demander_pieces)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(PleinsVehicules)
                    .after(SoutesAeronefs)
                    .before(Service),
            )
            .add_systems(FixedUpdate, (recevoir_plein, atelier::reparer).in_set(Phase::Logistique).after(Service));
    }
}

/// Une mort ou un rapatriement à bord libère la place.
fn rayer_disparus(existants: Existants, mut vehicules: Query<&mut Passagers>) {
    let Some(existe) = existants.releve() else { return };
    for mut p in vehicules.iter_mut().filter(|p| p.liste.iter().any(|n| !existe.contains(n))) {
        p.liste.retain(|n| existe.contains(n));
        p.sortants.retain(|n| existe.contains(n));
    }
}

/// Réservoir plein et soute vide aux véhicules qui viennent d'être déployés ; ceux qu'on a trouvés, dans leur état.
fn equiper(
    catalogue: Res<Catalogue>,
    nouveaux: Query<(Entity, &Unite), Without<Carburant>>,
    mut trouves: MessageReader<Trouve>,
    mut avaries: ResMut<Avaries>,
    mut commands: Commands,
) {
    let trouves: BTreeMap<u32, Trouve> = trouves.read().map(|t| (t.unite, *t)).collect();
    for (e, u) in &nouveaux {
        let Some(m) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()) else { continue };
        let carburant = match trouves.get(&u.numero) {
            None => Carburant::plein(m.reservoir),
            Some(t) => Carburant { litres: m.reservoir * t.reservoir, au_plein: t.reservoir == 0.0 },
        };
        commands.entity(e).insert((carburant, Passagers::default()));
    }
    let abimes = trouves.values().filter(|t| t.perte > 0).map(|t| (t.unite, t.perte));
    if trouves.values().any(|t| t.perte > 0) {
        avaries.0.extend(abimes);
    }
}

/// `Debarquer` donné à des véhicules, ou à leurs passagers (chacun descendra seul) ; le reste
/// est aux unités.
fn appliquer_ordres(mut lus: MessageReader<OrdreJoueur>, mut vehicules: Query<(&Unite, &mut Passagers)>) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<_> = vehicules.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (u, _))| (u.numero, k)).collect();
    for o in ordres {
        let debarquer = o.consigne == Consigne::Debarquer;
        let mut seuls = Vec::new();
        for n in &o.unites {
            let Some(&k) = index.get(n) else {
                if debarquer {
                    seuls.push(*n);
                }
                continue;
            };
            let p = &mut liste[k].1;
            // Un autre ordre annule un débarquement qui attendait l'arrêt.
            if p.debarquer != debarquer {
                p.debarquer = debarquer;
            }
        }
        for n in seuls {
            if let Some((_, p)) = liste.iter_mut().find(|(_, p)| p.liste.contains(&n))
                && !p.sortants.contains(&n)
            {
                p.sortants.push(n);
            }
        }
    }
}

/// Consommation en roulant (au mètre parcouru) ou à l'ouvrage, et bruit du moteur, par numéro croissant.
fn rouler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut au_travail: MessageReader<AuTravail>,
    mut vehicules: Query<(&Unite, &Mobile, &Intention, &mut Carburant)>,
    mut bruits: MessageWriter<BruitMoteur>,
) {
    let au_travail: BTreeSet<u32> = au_travail.read().map(|x| x.unite).collect();
    let mut liste: Vec<_> = vehicules.iter_mut().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let seconde = tick.0.is_multiple_of(PERIODE);
    for (u, m, i, carburant) in &mut liste {
        let Some(t) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()) else { continue };
        let v = (i.vitesse[0] * i.vitesse[0] + i.vitesse[1] * i.vitesse[1]).sqrt();
        let ouvrage = t.travaux.filter(|_| au_travail.contains(&u.numero));
        if v == 0.0 && ouvrage.is_none() {
            continue;
        }
        let par_seconde = v * t.consommation + ouvrage.map_or(0.0, |x| x.consommation);
        carburant.litres = (carburant.litres - par_seconde * DT).max(0.0);
        if carburant.litres == 0.0 {
            carburant.au_plein = true;
            info!(numero = u.numero, "véhicule : à sec");
        }
        if seconde && t.portee_bruit > 0.0 {
            bruits.write(BruitMoteur { de: m.pos, portee: t.portee_bruit });
        }
    }
}

/// Le véhicule est à l'arrêt.
pub fn a_l_arret(m: &Mobile) -> bool {
    m.vitesse[0].hypot(m.vitesse[1]) < ARRET
}

/// Fait monter à bord les unités qui le demandent, par véhicule puis par unité croissants.
fn embarquer(
    catalogue: Res<Catalogue>,
    mut lues: MessageReader<DemandeEmbarquement>,
    mut vehicules: Query<(&Unite, &Mobile, &mut Passagers)>,
    mut embarques: MessageWriter<Embarque>,
) {
    let mut demandes: Vec<DemandeEmbarquement> = lues.read().copied().collect();
    if demandes.is_empty() {
        return;
    }
    demandes.sort_unstable_by_key(|d| (d.vehicule, d.unite));
    demandes.dedup_by_key(|d| (d.vehicule, d.unite));
    let mut liste: Vec<_> = vehicules.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (u, ..))| (u.numero, k)).collect();
    for d in demandes {
        let Some(&k) = index.get(&d.vehicule) else { continue };
        let (u, m, passagers) = &mut liste[k];
        let places = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).map_or(0, |v| usize::from(v.places));
        if !a_l_arret(m)
            || passagers.liste.len() >= places
            || m.pos.distance(d.pos) > PORTEE_EMBARQUEMENT
            || passagers.liste.contains(&d.unite)
            || d.unite == u.numero
        {
            continue;
        }
        passagers.liste.push(d.unite);
        embarques.write(Embarque { unite: d.unite, vehicule: d.vehicule });
    }
}

/// Fait descendre les passagers des véhicules à l'arrêt à qui on l'a ordonné, sur leur flanc gauche.
fn debarquer(
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut vehicules: Query<(&Unite, &Mobile, &mut Passagers)>,
    mut debarques: MessageWriter<Debarque>,
) {
    let mut liste: Vec<_> =
        vehicules.iter_mut().filter(|(_, m, p)| (p.debarquer || !p.sortants.is_empty()) && a_l_arret(m)).collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    for (u, m, passagers) in &mut liste {
        // Tous, ou ceux qui l'ont reçu eux-mêmes (encore à bord).
        let partants: Vec<u32> = match passagers.debarquer {
            true => passagers.liste.clone(),
            false => passagers.liste.iter().copied().filter(|n| passagers.sortants.contains(n)).collect(),
        };
        if !partants.is_empty() {
            let flanc = m.pos.offset([-m.cap.sin() * FLANC, m.cap.cos() * FLANC]);
            let Some(terrain) = actives.0.get(&flanc.tile).and_then(|&e| tiles.get(e).ok()) else { continue };
            let places = places_a_pied(&terrain.terrain, flanc, partants.len());
            let sorties: Vec<Debarque> =
                partants.iter().zip(places).map(|(&unite, pos)| Debarque { unite, pos }).collect();
            passagers.liste.retain(|n| !sorties.iter().any(|d| d.unite == *n));
            info!(numero = u.numero, "véhicule : {} passagers débarqués", sorties.len());
            debarques.write_batch(sorties);
        }
        passagers.debarquer = false;
        passagers.sortants.clear();
    }
}

/// Une fois par seconde, les véhicules à l'arrêt pas pleins demandent leur carburant aux dépôts.
fn demander_plein(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    vehicules: Query<(&Unite, &Mobile, &Carburant)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = vehicules.iter().filter(|(_, m, _)| a_l_arret(m)).collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    for (u, m, c) in liste {
        let Some(t) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()) else { continue };
        let manque = (t.reservoir - c.litres).min(t.debit_plein * PERIODE as f32 * DT);
        if manque > 0.0 {
            demandes.write(Demande {
                demandeur: Demandeur::Unite(u.numero),
                portee: 0.0,
                pos: m.pos,
                ressource: t.carburant,
                secours: t.secours,
                quantite: manque,
            });
        }
    }
}

/// Verse au réservoir ce que les dépôts ont livré. Un véhicule au plein repart
/// plein, ou quand une demande reste sans livraison (plus rien à portée).
fn recevoir_plein(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<Livraison>,
    mut vehicules: Query<(&Unite, &Mobile, &mut Carburant)>,
) {
    let recues = crate::logistique::livrees(livraisons.read());
    let demande = tick.0.is_multiple_of(PERIODE);
    if recues.is_empty() && !demande {
        return;
    }
    for (u, m, mut c) in &mut vehicules {
        let Some(t) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()) else { continue };
        let sien = std::iter::once(t.carburant).chain(t.secours);
        let recu = sien.filter_map(|x| recues.get(&(u.numero, x)).copied()).reduce(|a, b| a + b);
        if let Some(q) = recu {
            c.litres = (c.litres + q).min(t.reservoir);
        }
        let fini = c.litres >= t.reservoir || (demande && a_l_arret(m) && recu.is_none());
        if c.au_plein && fini {
            c.au_plein = false;
        }
    }
}

crate::etat::format::sauver_struct!(Carburant { litres, au_plein });
crate::etat::format::sauver_struct!(Passagers { liste, debarquer, sortants });
crate::etat::format::sauver_newtype!(Avaries);
crate::etat::format::sauver_struct!(AuTravail { unite });
