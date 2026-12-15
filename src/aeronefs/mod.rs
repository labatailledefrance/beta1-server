//! Aéronefs (UNITS.md, aérien ; SYSTEMES, véhicules) : vol, poser, carburant, transport.
//!
//! Le joueur ne pilote pas : il donne un ordre, l'aéronef le poursuit (D-02),
//! comme une unité. `Rejoindre` : il monte à sa hauteur de croisière, vole en
//! ligne droite jusqu'au-dessus du point, y cherche une case où se poser (ni
//! eau ni bâti, assez large pour le rotor, loin des autres aéronefs) et
//! descend s'y poser ; l'ordre est alors rempli : il tient. `Tenir` en vol :
//! vol stationnaire. `Debarquer`, posé : ses passagers descendent à côté de lui.
//!
//! Un aéronef est un **contenant** (SYSTEMES, véhicules) : une unité qui monte
//! à bord quitte le sol (le plugin des unités lui retire sa position), et
//! l'aéronef la compte dans sa [`Soute`] ; au débarquement, elle redescend sur
//! une case praticable à côté de lui. Les deux plugins s'échangent des
//! messages ([`DemandeEmbarquement`], [`Embarque`], [`Debarque`], [`Perdue`]),
//! chacun n'écrit que ses composants. La suite des numéros est commune aux
//! unités et aux aéronefs : un ordre les désigne de la même façon.
//!
//! **Carburant** : consommé en vol ; posé à portée d'un dépôt qui en a, il fait
//! le plein ([`crate::logistique`]). Réservoir vide en vol : **panne sèche**,
//! il descend se poser où il est (autorotation) et reste au sol, vide ; en
//! mer, il est perdu avec ses passagers.
//!
//! Il n'active une tile qu'à son point de poser (SYSTEMES, simulation par
//! tiles) : les tiles autour du point sont demandées dès qu'il y va. En vol,
//! le rotor s'entend : les zombies vont vers le bruit (ZOMBIES.md).
//!
//! Ce qui précède vaut pour les hélicoptères et les drones à voilure tournante.
//! Les **avions** (voilure fixe : piste, roulage, virages, axe de frappe) ont
//! leurs propres décisions et leur propre vol ([`avion`]) ; le reste (soute,
//! plein, bombes) est commun. Un aéronef qui emporte des bombes ([`Emport`]) les
//! reprend au dépôt, posé, comme son carburant.

pub mod avion;

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Destination, Patrouille, PhaseVol};
use beta1_common::tile::sections::GRID;

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::{AeronefInitial, Catalogue, Gabarit, IdAeronef};
use crate::constructions::{Construction, ConstructionsEnAttente};
use crate::logistique::{Demande, Depot, EtapeFinie, Livraison, Service};
use crate::tiles::terrain::{CASE, P_BATI, P_EAU, P_PIETON, Terrain, case};
use crate::tiles::{ActiverTile, MiseEnService, TileActive, TilesActives};
use crate::unites::{
    Deploiement, Etape, Mobile, OrdreJoueur, ProchaineUnite, ReceptionOrdres, Unite, anneau, places_a_pied,
};
use crate::zombies::DT;
use avion::Avion;

/// Période de l'activation des tiles par la reconnaissance d'un drone (ticks) : 1 s.
const RECONNAISSANCE: u64 = 20;
/// Rayon de recherche d'une case où se poser autour du point (cases de 2 m) : 100 m.
const RAYON_POSER: i32 = 50;
/// Demi-côté, en cases, du carré libre exigé autour du point de poser : 18 m de côté.
const DEGAGEMENT: i32 = 4;
/// Écart minimal entre deux aéronefs posés, ou entre un posé et un qui descend (m).
const ECART_POSER: f32 = 25.0;
/// Posé à moins de cela du point demandé, il ne redécolle pas (m).
const DEJA_LA: f32 = 30.0;
/// Distance horizontale sous laquelle le point est atteint (m).
const ARRIVEE: f32 = 0.5;
/// Au-delà de cette distance de l'aéronef, une unité ne peut pas monter à bord (m).
pub const PORTEE_EMBARQUEMENT: f32 = 15.0;
/// Écart des places de débarquement au centre de l'aéronef, sur son flanc gauche (m).
const FLANC: f32 = 14.0;
/// Période du bruit du rotor et des demandes de plein (ticks) : 1 s.
pub(crate) const PERIODE: u64 = 20;
/// Vitesse de descente en panne sèche, en multiple de la vitesse verticale (autorotation).
const AUTOROTATION: f32 = 1.5;
/// Réserve de carburant (part du réservoir) : sous elle, une patrouille s'arrête et
/// l'aéronef va se poser au dépôt le plus proche qui a son carburant.
const RESERVE: f32 = 0.25;
/// Sur le circuit à moins de cela du point courant (m), il avance sur le circuit.
const SUR_LE_CIRCUIT: f32 = 30.0;

/// Identité d'un aéronef ; changements rares.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aeronef {
    /// Numéro, dans la même suite que les unités.
    pub numero: u32,
    /// Type (catalogue).
    pub genre: IdAeronef,
}

/// Vol : position, hauteur, mouvement et phase, mis à jour ensemble.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Vol {
    /// Position au sol, sous l'aéronef.
    pub pos: Pos,
    /// Hauteur au-dessus du sol (m).
    pub hauteur: f32,
    /// Cap (radians, 0 vers l'est).
    pub cap: f32,
    /// Vitesse horizontale voulue à ce tick (m/s).
    pub vitesse: [f32; 2],
    /// Vitesse verticale voulue à ce tick (m/s).
    pub vz: f32,
    /// Phase.
    pub phase: PhaseVol,
    /// Case où se poser, une fois choisie, et le point demandé pour lequel elle l'a été.
    pub poser: Option<(Pos, Pos)>,
    /// Point courant sur le circuit de patrouille (paramètre de 0 à 1, sans borne : il
    /// compte les tours) ; sans objet hors patrouille.
    pub avance: f32,
    /// Circuit et point de départ pour lesquels `avance` vaut : un nouvel ordre de
    /// patrouille y fait entrer l'aéronef à son point de départ.
    pub circuit: Option<(Patrouille, f32)>,
}

/// Carburant à bord (L).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Reservoir(pub f32);

/// Passagers à bord, dans l'ordre d'embarquement.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Soute(pub Vec<u32>);

/// Bombes à bord (celles de son type : `TypeAeronef::emport`).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Emport(pub u16);

/// État désiré de l'aéronef (D-02).
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub enum OrdreVol {
    /// Rester posé, ou en vol stationnaire.
    #[default]
    Tenir,
    /// Aller se poser au plus près de ce point.
    Poser {
        /// Point demandé.
        but: Pos,
    },
    /// Posé : faire descendre les passagers.
    Debarquer,
    /// Patrouiller ce circuit, à partir de ce point (paramètre) : plusieurs aéronefs
    /// d'un même ordre s'y espacent.
    Patrouiller {
        /// Circuit.
        circuit: Patrouille,
        /// Point d'entrée sur le circuit.
        depart: f32,
    },
    /// Larguer toutes ses bombes le long de l'axe de `de` à `a`, puis rentrer (avions).
    Frapper {
        /// Premier point visé.
        de: Pos,
        /// Dernier point visé.
        a: Pos,
    },
    /// Larguer toute sa cargaison en plateformes sous voile le long de l'axe de `de` à `a`,
    /// puis rentrer (avions qui en sont capables, [`crate::largages`]).
    Larguer {
        /// Début de l'axe.
        de: Pos,
        /// Fin de l'axe.
        a: Pos,
    },
}

/// Mission de fret d'un avion de transport (ordre `Charger`, D-03) : se poser près du dépôt
/// A, y charger, se poser près de la destination, y décharger, puis tenir. Le vol passe par
/// [`OrdreVol::Poser`] ; la manutention est à la logistique, qui annonce la fin du
/// chargement et du déchargement ([`EtapeFinie`]). `None` : pas de mission.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct MissionFret(pub Option<Mission>);

/// Une mission de fret en cours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mission {
    /// Dépôt où charger.
    pub depot: u32,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité voulue ; 0 : autant qu'il peut.
    pub quantite: f32,
    /// Où décharger : un dépôt, un point ou une unité (auprès d'elle, comme en un point).
    pub vers: Destination,
    /// Étape.
    pub etape: Etape,
    /// Point où se poser pour l'étape en cours : le dépôt, puis la destination.
    pub but: Pos,
    /// Il a quitté le sol pendant ce vol : garé ensuite, il est arrivé.
    pub parti: bool,
    /// Tick de l'ordre : une étape finie d'un ordre remplacé depuis ne compte pas.
    pub depuis: u64,
}

crate::sauvegarde::format::sauver_struct!(Mission { depot, ressource, quantite, vers, etape, but, parti, depuis });

/// Une unité au sol, arrivée près d'un aéronef, demande à monter à bord (phase Decision).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct DemandeEmbarquement {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Numéro de l'aéronef.
    pub vehicule: u32,
    /// Position de l'unité.
    pub pos: Pos,
}

/// Une unité est montée à bord (phase Logistique) : elle quitte le sol.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Embarque {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Numéro de l'aéronef.
    pub vehicule: u32,
}

/// Une unité descend d'un aéronef, à cette place (phase Logistique).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Debarque {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Sa place au sol.
    pub pos: Pos,
}

/// Une unité est perdue avec son aéronef (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Perdue {
    /// Numéro de l'unité.
    pub unite: u32,
}

/// Bruit du rotor d'un aéronef en vol, une fois par seconde (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct BruitRotor {
    /// Où, au sol.
    pub de: Pos,
    /// Portée (m).
    pub portee: f32,
}

/// Décisions de vol (phase Decision).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pilotage;

/// Vol des aéronefs et largages (phase Mouvement).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Vols;

/// Embarquement, débarquement et demandes de plein des aéronefs (phase Logistique,
/// avant le service des dépôts) : les véhicules terrestres passent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SoutesAeronefs;

/// Aéronefs du scénario pas encore posés : (aéronef).
#[derive(Resource, Debug, Clone, Default)]
pub struct AeronefsEnAttente(pub Vec<AeronefInitial>);

/// Plugin des aéronefs.
pub struct AeronefsPlugin;

impl Plugin for AeronefsPlugin {
    fn build(&self, app: &mut App) {
        let attente =
            app.world().resource::<ScenarioEnCours>().0.as_ref().map(|s| s.aeronefs.clone()).unwrap_or_default();
        app.insert_resource(AeronefsEnAttente(attente))
            .add_message::<DemandeEmbarquement>()
            .add_message::<Embarque>()
            .add_message::<Debarque>()
            .add_message::<Perdue>()
            .add_message::<BruitRotor>()
            .add_systems(FixedUpdate, appliquer_ordres.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(FixedUpdate, deployer.in_set(Phase::Tiles).after(MiseEnService).after(Deploiement))
            .add_systems(
                FixedUpdate,
                (avancer_fret, decider, avion::controler, avion::decider)
                    .chain()
                    .in_set(Phase::Decision)
                    .in_set(Pilotage),
            )
            .add_systems(FixedUpdate, (voler, avion::voler).chain().in_set(Phase::Mouvement).in_set(Vols))
            .add_systems(
                FixedUpdate,
                (embarquer, debarquer, demander_plein, demander_bombes)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(SoutesAeronefs)
                    .before(Service),
            )
            .add_systems(FixedUpdate, recevoir_plein.in_set(Phase::Logistique).after(Service));
    }
}

/// Tiles où le scénario pose des aéronefs : à activer dès le départ.
pub fn tiles_des_aeronefs(aeronefs: &[AeronefInitial]) -> Vec<TileId> {
    aeronefs.iter().map(|a| a.position.tile).collect()
}

/// Les 9 tiles autour de `t`, elle comprise.
pub(crate) fn autour(t: TileId) -> impl Iterator<Item = TileId> {
    (-1..=1).flat_map(move |dy| (-1..=1).map(move |dx| TileId { ix: t.ix + dx, iy: t.iy + dy }))
}

/// Tiles qu'un aéronef demande chaque seconde ([`crate::tiles::PERIODE_DEMANDE`], A-01) :
/// autour de lui quand il est au sol ou y descend, autour du point où il va se poser, et le
/// long de l'axe d'une frappe ou d'un largage ; jamais celles qu'il survole.
pub(crate) fn tiles_demandees(v: &Vol, o: &OrdreVol, voulues: &mut BTreeSet<TileId>) {
    if matches!(v.phase, PhaseVol::Pose | PhaseVol::Roulage | PhaseVol::Taxi | PhaseVol::Descente | PhaseVol::Panne) {
        voulues.extend(autour(v.pos.tile));
    }
    match *o {
        OrdreVol::Poser { but } => voulues.extend(autour(but.tile)),
        OrdreVol::Frapper { de, a } | OrdreVol::Larguer { de, a } => {
            let d = de.vector_to(a);
            let n = (de.distance(a) / 500.0).ceil().max(1.0) as u32;
            for k in 0..=n {
                let f = k as f32 / n as f32;
                voulues.extend(autour(de.offset([d[0] * f, d[1] * f]).normalized().tile));
            }
        }
        OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Patrouiller { .. } => {}
    }
}

/// Case où se poser la plus proche de `centre` (spirale carrée, ordre fixe) : un
/// carré de 18 m praticable à pied, sans eau ni bâti, dans la tile, à
/// [`ECART_POSER`] au moins des places `prises`.
pub fn case_libre(terrain: &Terrain, centre: Pos, prises: &[Pos]) -> Option<Pos> {
    let k = case(centre.local)?;
    let (i0, j0) = ((k % GRID) as i32, (k / GRID) as i32);
    let g = GRID as i32;
    let libre = |i: i32, j: i32| {
        if i < DEGAGEMENT || j < DEGAGEMENT || i + DEGAGEMENT >= g || j + DEGAGEMENT >= g {
            return false;
        }
        (-DEGAGEMENT..=DEGAGEMENT).all(|dj| {
            (-DEGAGEMENT..=DEGAGEMENT).all(|di| {
                let p = terrain.passage((i + di) as usize, (j + dj) as usize);
                p & P_PIETON != 0 && p & (P_EAU | P_BATI) == 0
            })
        })
    };
    for r in 0..=RAYON_POSER {
        for (di, dj) in anneau(r) {
            let (i, j) = (i0 + di, j0 + dj);
            if !libre(i, j) {
                continue;
            }
            let local = [(i as f32 + 0.5) * CASE - 500.0, (j as f32 + 0.5) * CASE - 500.0];
            let p = Pos { tile: centre.tile, local };
            if prises.iter().all(|q| q.distance(p) >= ECART_POSER) {
                return Some(p);
            }
        }
    }
    None
}

/// Pose les aéronefs du scénario dont la tile vient d'entrer en service, dans l'ordre du
/// scénario. Un avion prend l'emplacement libre le plus proche de sa position, à moins de
/// la portée de l'emplacement, avec son cap ([`beta1_common::piste::affecter`], comme
/// l'éditeur) ; il attend que les emplacements du scénario à sa portée soient posés, et
/// les avions suivants l'attendent. Sans emplacement libre, le serveur s'arrête avec un
/// message qui le désigne : le scénario est refusé (bases aériennes).
#[allow(clippy::too_many_arguments)]
fn deployer(
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    catalogue: Res<Catalogue>,
    deja: Query<(&Vol, Option<&Avion>)>,
    constructions: Query<&Construction>,
    constructions_en_attente: Res<ConstructionsEnAttente>,
    donnees: Res<crate::tiles::Donnees>,
    mut attente: ResMut<AeronefsEnAttente>,
    mut prochain: ResMut<ProchaineUnite>,
    mut commands: Commands,
    mut sortie: MessageWriter<AppExit>,
) {
    if attente.0.is_empty() {
        return;
    }
    let mut prises: Vec<Pos> = deja.iter().map(|(v, _)| v.pos).collect();
    let mut pris: BTreeSet<u32> = deja.iter().filter_map(|(_, a)| a.and_then(|a| a.emplacement)).collect();
    let emplacements = avion::emplacements(constructions.iter(), &catalogue);
    let mut un_avion_attend = false;
    let mut restants = Vec::new();
    for a in std::mem::take(&mut attente.0) {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let avion = t.voilure_fixe.is_some();
        // Ses emplacements pas encore posés : il attend, et les avions suivants avec lui.
        let emplacement_attendu = constructions_en_attente.0.iter().any(|(_, c)| {
            catalogue
                .construction(c.genre)
                .and_then(|x| x.emplacement)
                .is_some_and(|e| c.position.distance(a.position) <= e.portee)
        });
        let Some(tile) = actives.0.get(&a.position.tile).and_then(|&e| tiles.get(e).ok()) else {
            un_avion_attend |= avion;
            restants.push(a);
            continue;
        };
        if avion && (un_avion_attend || emplacement_attendu) {
            un_avion_attend = true;
            restants.push(a);
            continue;
        }
        // Un avion sur l'emplacement libre le plus proche ; un hélicoptère, sur une case libre.
        let (pos, cap, sur) = if avion {
            let libres: Vec<&avion::Emplacement> = emplacements.iter().filter(|e| !pris.contains(&e.numero)).collect();
            let portees: Vec<(Pos, f32, Gabarit)> = libres
                .iter()
                .map(|e| {
                    let portee = catalogue.construction(e.genre).and_then(|x| x.emplacement).map_or(0.0, |x| x.portee);
                    (e.pos, portee, e.gabarit)
                })
                .collect();
            let gabarit = t.voilure_fixe.as_ref().map_or(Gabarit::GrosPorteur, |f| f.gabarit);
            match beta1_common::piste::affecter(&[(a.position, gabarit)], &portees)[0] {
                Some(k) => {
                    let e = libres[k];
                    pris.insert(e.numero);
                    (e.pos, avion::cap_radians(e.cap), Some(*e))
                }
                // Sans publication (essais), ni piste ni emplacement : il reste où il est.
                None if donnees.0.is_none() => (a.position, avion::cap_radians(a.cap), None),
                None => {
                    let l = crate::catalogue::lieu_de(a.position);
                    error!(
                        "scénario : aéronef {} en {} x {:.1} y {:.1} refusé : aucun emplacement d'avion libre à portée et à son gabarit",
                        t.id,
                        beta1_common::geo::ZONES.get(usize::from(l.0)).copied().unwrap_or("?"),
                        l.1,
                        l.2
                    );
                    sortie.write(AppExit::error());
                    return;
                }
            }
        } else {
            // Cap du scénario, en radians depuis l'est.
            (case_libre(&tile.terrain, a.position, &prises).unwrap_or(a.position), avion::cap_radians(a.cap), None)
        };
        prises.push(pos);
        let numero = prochain.0;
        prochain.0 += 1;
        let vol = Vol {
            pos,
            hauteur: 0.0,
            cap,
            vitesse: [0.0; 2],
            vz: 0.0,
            phase: PhaseVol::Pose,
            poser: None,
            avance: 0.0,
            circuit: None,
        };
        let mut e = commands.spawn((
            Aeronef { numero, genre: a.genre },
            vol,
            Reservoir(t.reservoir * a.carburant),
            Soute::default(),
            Emport(t.emport.map_or(0, |(_, n)| n)),
            OrdreVol::Tenir,
            MissionFret::default(),
        ));
        // Fret au départ, dans la limite de son fret ; les autres sont équipés par la logistique.
        if let Some(f) = t.fret {
            let mut c = crate::logistique::Cargaison::default();
            for &(r, q) in &a.cargaison {
                let q = q.min(c.place(&catalogue, &f, r));
                c.ajouter(&catalogue, &f, r, q);
            }
            e.insert(c);
        }
        if avion {
            e.insert(sur.map_or_else(|| Avion::hors_piste(pos), |x| Avion::sur(x.numero, pos, x.piste)));
        }
        info!("aéronef {numero} ({}) posé en ({}, {})", t.id, pos.tile.ix, pos.tile.iy);
    }
    attente.0 = restants;
}

/// Applique les ordres reçus aux aéronefs, dans l'ordre de réception ; le reste est aux unités.
fn appliquer_ordres(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    depots: Query<&Depot>,
    mut aeronefs: Query<(&Aeronef, &Vol, &mut OrdreVol, &mut MissionFret)>,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (a, ..))| (a.numero, k)).collect();
    for o in ordres {
        // Aéronefs de l'ordre, par numéro : leur rang les espace sur un circuit.
        let concernes: Vec<usize> = o.unites.iter().filter_map(|n| index.get(n).copied()).collect();
        let n = concernes.len().max(1) as f32;
        for (rang, k) in concernes.into_iter().enumerate() {
            let (a, vol, ordre, mission) = &mut liste[k];
            let bombardier = catalogue.aeronef(a.genre).is_some_and(|t| t.emport.is_some());
            // Largage : un avion qui en est capable.
            let largueur = catalogue.aeronef(a.genre).is_some_and(|t| t.largage.is_some() && t.voilure_fixe.is_some());
            let transport = catalogue.aeronef(a.genre).is_some_and(|t| t.fret.is_some());
            // Fret (avion de transport) : se poser au dépôt, puis le reste par étapes ([`avancer_fret`]).
            if let Consigne::Charger { depot, ressource, quantite, vers, .. } = o.consigne
                && transport
            {
                let ressource = IdRessource(ressource);
                let (Some(d), Some(_)) = (depots.iter().find(|d| d.numero == depot), catalogue.ressource(ressource))
                else {
                    continue;
                };
                let m = Mission {
                    depot,
                    ressource,
                    quantite,
                    vers,
                    etape: Etape::VersA,
                    but: d.pos,
                    parti: false,
                    depuis: tick.0,
                };
                mission.0 = Some(m);
                **ordre = OrdreVol::Poser { but: d.pos };
                continue;
            }
            let nouveau = match o.consigne {
                Consigne::Tenir => OrdreVol::Tenir,
                Consigne::Rejoindre { but } => OrdreVol::Poser { but },
                Consigne::Debarquer if vol.phase == PhaseVol::Pose => OrdreVol::Debarquer,
                Consigne::Patrouiller(circuit) => OrdreVol::Patrouiller { circuit, depart: rang as f32 / n },
                Consigne::Frapper { de, a } if bombardier => OrdreVol::Frapper { de, a },
                Consigne::Larguer { de, a } if largueur => OrdreVol::Larguer { de, a },
                Consigne::Debarquer
                | Consigne::Embarquer { .. }
                | Consigne::Charger { .. }
                | Consigne::Ravitailler { .. }
                | Consigne::Frapper { .. }
                | Consigne::Construire { .. }
                | Consigne::Batir { .. }
                | Consigne::Approvisionner { .. }
                | Consigne::Decontaminer { .. }
                | Consigne::Incinerer { .. }
                | Consigne::MissionDeFeu { .. }
                | Consigne::Larguer { .. }
                | Consigne::Entrer { .. }
                | Consigne::Detacher
                | Consigne::Rattacher { .. }
                | Consigne::Transborder { .. } => continue,
            };
            if mission.0.is_some() {
                mission.0 = None;
            }
            if **ordre != nouveau {
                **ordre = nouveau;
            }
        }
    }
}

/// Fait avancer les missions de fret (D-03) : posé et garé au bout de son vol (ou déjà
/// là), l'avion charge (au dépôt A) ou décharge (à destination) ; la logistique annonce la
/// fin de chaque manutention. Ordre de se poser refusé (garé sans être parti, loin du but,
/// ou en l'air sans ordre), rien chargé, un dépôt ou une unité disparus : la mission
/// s'arrête là, il tient.
#[allow(clippy::type_complexity)]
fn avancer_fret(
    mut finies: MessageReader<EtapeFinie>,
    depots: Query<&Depot>,
    unites: Query<(&Unite, &Mobile)>,
    mut aeronefs: Query<(
        &Aeronef,
        &Vol,
        Option<&Avion>,
        Option<&crate::logistique::Cargaison>,
        &mut OrdreVol,
        &mut MissionFret,
    )>,
) {
    let finies: BTreeSet<(u32, u64)> = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let mut liste: Vec<_> = aeronefs.iter_mut().filter(|(.., m)| m.0.is_some()).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, vol, avion, cargaison, ordre, mission) in &mut liste {
        let Some(mut m) = mission.0 else { continue };
        let garde = m;
        // Posé et garé : ni roulage, ni piste tenue (un avion), l'ordre de se poser accompli.
        let gare = vol.phase == PhaseVol::Pose
            && avion.is_none_or(|av| av.roulage.is_none() && av.taxi.is_none() && av.piste.is_none());
        let en_l_air = matches!(vol.phase, PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente);
        let mut fin = false;
        if matches!(m.etape, Etape::VersA | Etape::VersB) && vol.phase != PhaseVol::Pose {
            m.parti = true;
        }
        match m.etape {
            Etape::VersA | Etape::VersB if **ordre == OrdreVol::Tenir => {
                if gare && !m.parti && vol.pos.distance(m.but) > avion::DEJA_LA {
                    info!("aéronef {} : fret abandonné (ordre de se poser refusé)", a.numero);
                    fin = true;
                } else if gare {
                    m.etape = if m.etape == Etape::VersA { Etape::Chargement } else { Etape::Dechargement };
                    info!(
                        "aéronef {} : posé, {}",
                        a.numero,
                        if m.etape == Etape::Chargement { "charge" } else { "décharge" }
                    );
                } else if en_l_air {
                    info!("aéronef {} : fret abandonné (pas d'ordre de se poser)", a.numero);
                    fin = true;
                }
            }
            Etape::VersA | Etape::VersB => {}
            Etape::Chargement
                if finies.contains(&(a.numero, m.depuis))
                    && cargaison.is_none_or(|c| c.quantite(m.ressource) <= 1e-4) =>
            {
                info!("aéronef {} : rien chargé au dépôt {}, il tient", a.numero, m.depot);
                fin = true;
            }
            Etape::Chargement if finies.contains(&(a.numero, m.depuis)) => {
                let but = match m.vers {
                    Destination::Depot(n) => depots.iter().find(|d| d.numero == n).map(|d| d.pos),
                    Destination::Point(p) => Some(p),
                    Destination::Unite(n) => unites.iter().find(|(u, _)| u.numero == n).map(|(_, x)| x.pos),
                };
                match but {
                    Some(but) => {
                        m.etape = Etape::VersB;
                        m.but = but;
                        m.parti = false;
                        **ordre = OrdreVol::Poser { but };
                    }
                    None => {
                        info!("aéronef {} : destination disparue, il tient", a.numero);
                        fin = true;
                    }
                }
            }
            Etape::Dechargement if finies.contains(&(a.numero, m.depuis)) => {
                info!("aéronef {} : fret livré", a.numero);
                fin = true;
            }
            Etape::Chargement | Etape::Dechargement => {}
        }
        if fin {
            mission.0 = None;
        } else if m != garde {
            mission.0 = Some(m);
        }
    }
}

/// Vitesse horizontale pour aller de `de` à `a`, sans le dépasser en un tick.
pub(crate) fn vers(de: Pos, a: Pos, vitesse: f32) -> [f32; 2] {
    let v = de.vector_to(a);
    let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if d < 1e-3 {
        return [0.0; 2];
    }
    let s = vitesse.min(d / DT) / d;
    [v[0] * s, v[1] * s]
}

/// Boucle de réconciliation du vol : de l'ordre et de la phase à la vitesse voulue.
fn decider(
    tick: Res<crate::app::Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut aeronefs: Query<(&Aeronef, &mut Vol, &Reservoir, &mut OrdreVol), Without<Avion>>,
    depots: Query<&Depot>,
    mut activer: MessageWriter<ActiverTile>,
) {
    let mut depots: Vec<&Depot> = depots.iter().collect();
    depots.sort_unstable_by_key(|d| d.numero);
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    // Places prises : les posés, et les cases où d'autres descendent.
    let mut prises: Vec<Pos> = liste
        .iter()
        .filter_map(|(_, v, ..)| if v.phase == PhaseVol::Pose { Some(v.pos) } else { v.poser.map(|(c, _)| c) })
        .collect();
    let terrain = |t: TileId| actives.0.get(&t).and_then(|&e| tiles.get(e).ok()).map(|x| x.terrain.clone());
    if tick.0.is_multiple_of(crate::tiles::PERIODE_DEMANDE) {
        let mut voulues = BTreeSet::new();
        for (_, vol, _, ordre) in &liste {
            tiles_demandees(vol, ordre, &mut voulues);
        }
        activer.write_batch(voulues.into_iter().map(ActiverTile));
    }
    for (a, vol, reservoir, ordre) in &mut liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let (mut v, mut o) = (**vol, **ordre);
        v.vitesse = [0.0; 2];
        v.vz = 0.0;
        if reservoir.0 <= 0.0 && matches!(v.phase, PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente) {
            info!("aéronef {} : panne sèche", a.numero);
            v.phase = PhaseVol::Panne;
            v.poser = None;
            activer.write_batch(autour(v.pos.tile).map(ActiverTile));
        }
        // Patrouille à la réserve : au dépôt le plus proche qui a son carburant, sinon sur place.
        if let OrdreVol::Patrouiller { .. } = o
            && reservoir.0 <= t.reservoir * RESERVE
            && v.phase != PhaseVol::Pose
        {
            let depot = depots
                .iter()
                .filter(|d| d.stocks.iter().any(|(r, q)| *r == t.carburant && *q > 0.0))
                .min_by(|x, y| x.pos.distance(v.pos).total_cmp(&y.pos.distance(v.pos)).then(x.numero.cmp(&y.numero)));
            let but = depot.map_or(v.pos, |d| d.pos);
            info!(
                "aéronef {} : réserve de carburant, fin de patrouille, se pose en ({}, {})",
                a.numero, but.tile.ix, but.tile.iy
            );
            o = OrdreVol::Poser { but };
        }
        // Le point demandé : ses tiles, dès qu'il y va.
        if let OrdreVol::Poser { but } = o
            && !actives.0.contains_key(&but.tile)
        {
            activer.write_batch(autour(but.tile).map(ActiverTile));
        }
        // Reconnaissance (drone) : en vol, une fois par seconde, les tiles autour de son point
        // d'observation, comme les drones du télépilote ; actives ou non (bail renouvelé).
        if t.reconnaissance > 0.0 && v.phase != PhaseVol::Pose && tick.0.is_multiple_of(RECONNAISSANCE) {
            activer.write_batch(crate::unites::tiles_autour(v.pos, t.reconnaissance).into_iter().map(ActiverTile));
        }
        match v.phase {
            PhaseVol::Pose => {
                if let OrdreVol::Patrouiller { .. } = o {
                    if reservoir.0 > t.reservoir * RESERVE {
                        v.phase = PhaseVol::Montee;
                        v.poser = None;
                    } else {
                        // Pas assez de carburant pour partir en patrouille.
                        o = OrdreVol::Tenir;
                    }
                }
                if let OrdreVol::Poser { but } = o {
                    if v.pos.distance(but) > DEJA_LA && reservoir.0 > 0.0 {
                        v.phase = PhaseVol::Montee;
                        v.poser = None;
                    } else {
                        // Déjà là, ou à sec : l'ordre est sans objet.
                        o = OrdreVol::Tenir;
                    }
                }
            }
            PhaseVol::Montee => v.vz = t.vitesse_verticale,
            PhaseVol::Croisiere => {
                if let OrdreVol::Patrouiller { circuit, depart } = o {
                    if v.circuit != Some((circuit, depart)) {
                        v.circuit = Some((circuit, depart));
                        v.avance = depart;
                    }
                    if v.hauteur < t.hauteur_croisiere {
                        v.phase = PhaseVol::Montee;
                        v.vz = t.vitesse_verticale;
                    } else {
                        let pas = t.vitesse * DT / circuit.longueur();
                        if v.pos.distance(circuit.point(v.avance)) < SUR_LE_CIRCUIT {
                            v.avance += pas;
                        }
                        v.vitesse = vers(v.pos, circuit.point(v.avance), t.vitesse);
                    }
                }
                if let OrdreVol::Poser { but } = o {
                    if v.hauteur < t.hauteur_croisiere {
                        v.phase = PhaseVol::Montee;
                        v.vz = t.vitesse_verticale;
                    } else {
                        // Case déjà choisie pour ce point, sinon le point lui-même.
                        let cible = match v.poser {
                            Some((c, b)) if b == but => Some(c),
                            _ => {
                                v.poser = None;
                                None
                            }
                        };
                        match cible {
                            Some(c) if v.pos.distance(c) > ARRIVEE => v.vitesse = vers(v.pos, c, t.vitesse),
                            Some(_) => {
                                v.phase = PhaseVol::Descente;
                                v.vz = -t.vitesse_verticale;
                            }
                            None if v.pos.distance(but) > ARRIVEE => v.vitesse = vers(v.pos, but, t.vitesse),
                            // Au-dessus du point : choisir la case (vol stationnaire en attendant la tile).
                            None => match terrain(but.tile) {
                                None => {}
                                Some(terr) => match case_libre(&terr, but, &prises) {
                                    Some(c) => {
                                        v.poser = Some((c, but));
                                        prises.push(c);
                                        v.vitesse = vers(v.pos, c, t.vitesse);
                                    }
                                    None => {
                                        info!("aéronef {} : aucune case où se poser, vol stationnaire", a.numero);
                                        o = OrdreVol::Tenir;
                                    }
                                },
                            },
                        }
                    }
                }
            }
            PhaseVol::Descente => match o {
                // Patrouille : il remonte.
                OrdreVol::Patrouiller { .. } => {
                    v.phase = PhaseVol::Montee;
                    v.poser = None;
                    v.vz = t.vitesse_verticale;
                }
                OrdreVol::Poser { but } if v.poser.is_some_and(|(_, b)| b == but) => v.vz = -t.vitesse_verticale,
                // Nouveau point : il remonte.
                OrdreVol::Poser { .. } => {
                    v.phase = PhaseVol::Montee;
                    v.poser = None;
                    v.vz = t.vitesse_verticale;
                }
                // Tenir : vol stationnaire, là où il est.
                OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Frapper { .. } | OrdreVol::Larguer { .. } => {
                    v.phase = PhaseVol::Croisiere;
                    v.poser = None;
                }
            },
            PhaseVol::Panne => v.vz = -t.vitesse_verticale * AUTOROTATION,
            // Un hélicoptère ne roule pas.
            PhaseVol::Roulage | PhaseVol::Taxi => v.phase = PhaseVol::Pose,
        }
        if **vol != v {
            **vol = v;
        }
        if **ordre != o {
            **ordre = o;
        }
    }
}

/// Le vol appliqué pendant un tick : déplacement, carburant, bruit, fin de montée et poser.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn voler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut aeronefs: Query<(Entity, &Aeronef, &mut Vol, &mut Reservoir, &mut OrdreVol, &Soute), Without<Avion>>,
    mut bruits: MessageWriter<BruitRotor>,
    mut perdues: MessageWriter<Perdue>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    liste.sort_unstable_by_key(|(_, a, ..)| a.numero);
    for (e, a, vol, reservoir, ordre, soute) in &mut liste {
        if vol.phase == PhaseVol::Pose {
            continue;
        }
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let v: &mut Vol = vol;
        if v.vitesse != [0.0; 2] {
            v.pos = v.pos.offset([v.vitesse[0] * DT, v.vitesse[1] * DT]);
            v.cap = v.vitesse[1].atan2(v.vitesse[0]);
        }
        v.hauteur = (v.hauteur + v.vz * DT).clamp(0.0, t.hauteur_croisiere);
        if v.phase != PhaseVol::Panne {
            reservoir.0 = (reservoir.0 - t.consommation * DT).max(0.0);
        }
        if tick.0.is_multiple_of(PERIODE) && t.portee_bruit > 0.0 {
            bruits.write(BruitRotor { de: v.pos, portee: t.portee_bruit });
        }
        match v.phase {
            PhaseVol::Montee if v.hauteur >= t.hauteur_croisiere => v.phase = PhaseVol::Croisiere,
            PhaseVol::Descente if v.hauteur <= 0.0 => {
                if let Some((c, _)) = v.poser {
                    v.pos = c;
                }
                v.phase = PhaseVol::Pose;
                v.poser = None;
                **ordre = OrdreVol::Tenir;
                info!("aéronef {} posé en ({}, {}) au tick {}", a.numero, v.pos.tile.ix, v.pos.tile.iy, tick.0);
            }
            PhaseVol::Panne if v.hauteur <= 0.0 => {
                let terrain = actives.0.get(&v.pos.tile).and_then(|&x| tiles.get(x).ok()).map(|x| x.terrain.clone());
                let dans_l_eau = match (terrain, case(v.pos.local)) {
                    (Some(terr), Some(k)) => terr.passage[k] & P_EAU != 0,
                    // Tile pas encore lue : il touche le sol quand elle l'est.
                    (None, _) => {
                        v.hauteur = 0.0;
                        continue;
                    }
                    (Some(_), None) => true,
                };
                if dans_l_eau {
                    info!("aéronef {} perdu en mer avec {} passagers", a.numero, soute.0.len());
                    perdues.write_batch(soute.0.iter().map(|&u| Perdue { unite: u }));
                    commands.entity(*e).despawn();
                } else {
                    info!("aéronef {} posé en panne sèche", a.numero);
                    v.phase = PhaseVol::Pose;
                    **ordre = OrdreVol::Tenir;
                }
            }
            _ => {}
        }
    }
}

/// Fait monter à bord les unités qui le demandent, par aéronef puis par unité croissants.
fn embarquer(
    catalogue: Res<Catalogue>,
    mut lues: MessageReader<DemandeEmbarquement>,
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Soute)>,
    mut embarques: MessageWriter<Embarque>,
) {
    let mut demandes: Vec<DemandeEmbarquement> = lues.read().copied().collect();
    if demandes.is_empty() {
        return;
    }
    demandes.sort_unstable_by_key(|d| (d.vehicule, d.unite));
    demandes.dedup_by_key(|d| (d.vehicule, d.unite));
    let mut liste: Vec<_> = aeronefs.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (a, ..))| (a.numero, k)).collect();
    for d in demandes {
        let Some(&k) = index.get(&d.vehicule) else { continue };
        let (a, vol, soute) = &mut liste[k];
        let places = catalogue.aeronef(a.genre).map_or(0, |t| usize::from(t.places));
        if vol.phase != PhaseVol::Pose
            || soute.0.len() >= places
            || vol.pos.distance(d.pos) > PORTEE_EMBARQUEMENT
            || soute.0.contains(&d.unite)
        {
            continue;
        }
        soute.0.push(d.unite);
        embarques.write(Embarque { unite: d.unite, vehicule: d.vehicule });
    }
}

/// Fait descendre les passagers des aéronefs posés à qui on l'a ordonné, sur leur flanc gauche.
fn debarquer(
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Soute, &mut OrdreVol)>,
    mut debarques: MessageWriter<Debarque>,
) {
    let mut liste: Vec<_> =
        aeronefs.iter_mut().filter(|(_, v, _, o)| **o == OrdreVol::Debarquer && v.phase == PhaseVol::Pose).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, vol, soute, ordre) in &mut liste {
        if !soute.0.is_empty() {
            let flanc = vol.pos.offset([-vol.cap.sin() * FLANC, vol.cap.cos() * FLANC]);
            let Some(terrain) = actives.0.get(&flanc.tile).and_then(|&e| tiles.get(e).ok()) else { continue };
            let places = places_a_pied(&terrain.terrain, flanc, soute.0.len());
            debarques.write_batch(soute.0.iter().zip(places).map(|(&unite, pos)| Debarque { unite, pos }));
            info!("aéronef {} : {} passagers débarqués", a.numero, soute.0.len());
            soute.0.clear();
        }
        **ordre = OrdreVol::Tenir;
    }
}

/// Une fois par seconde, les aéronefs posés pas pleins demandent leur carburant aux dépôts.
fn demander_plein(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    aeronefs: Query<(&Aeronef, &Vol, &Reservoir)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter().filter(|(_, v, _)| v.phase == PhaseVol::Pose).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, r) in liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let manque = (t.reservoir - r.0).min(t.debit_plein * PERIODE as f32 * DT);
        if manque > 0.0 {
            demandes.write(Demande {
                demandeur: a.numero,
                chantier: false,
                portee: 0.0,
                pos: v.pos,
                ressource: t.carburant,
                quantite: manque,
            });
        }
    }
}

/// Une fois par seconde, les aéronefs posés à qui il manque des bombes les demandent aux dépôts.
fn demander_bombes(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    aeronefs: Query<(&Aeronef, &Vol, &Emport)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = aeronefs.iter().filter(|(_, v, _)| v.phase == PhaseVol::Pose).collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, e) in liste {
        let Some((b, n)) = catalogue.aeronef(a.genre).and_then(|t| t.emport) else { continue };
        let Some(tb) = catalogue.bombe(b) else { continue };
        // Une bombe à la fois : le temps de l'armement.
        if e.0 < n {
            demandes.write(Demande {
                demandeur: a.numero,
                chantier: false,
                portee: 0.0,
                pos: v.pos,
                ressource: tb.munition,
                quantite: 1.0,
            });
        }
    }
}

/// Verse au réservoir et en soute ce que les dépôts ont livré.
fn recevoir_plein(
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<Livraison>,
    mut aeronefs: Query<(&Aeronef, &mut Reservoir, &mut Emport)>,
) {
    let recues = crate::logistique::livrees(livraisons.read());
    if recues.is_empty() {
        return;
    }
    for (a, mut r, mut e) in &mut aeronefs {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        if let Some(q) = recues.get(&(a.numero, t.carburant)) {
            r.0 = (r.0 + q).min(t.reservoir);
        }
        if let Some((b, n)) = t.emport
            && let Some(tb) = catalogue.bombe(b)
            && let Some(q) = recues.get(&(a.numero, tb.munition))
        {
            let nouveau = (u32::from(e.0) + q.round() as u32).min(u32::from(n)) as u16;
            if nouveau != e.0 {
                e.0 = nouveau;
            }
        }
    }
}

crate::sauvegarde::format::sauver_struct!(Aeronef { numero, genre });
crate::sauvegarde::format::sauver_struct!(Vol { pos, hauteur, cap, vitesse, vz, phase, poser, avance, circuit });
crate::sauvegarde::format::sauver_newtype!(Reservoir, Soute, Emport, MissionFret);

impl crate::sauvegarde::format::Sauver for OrdreVol {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match self {
            OrdreVol::Tenir => w.u8(0),
            OrdreVol::Poser { but } => {
                w.u8(1);
                but.ecrire(w);
            }
            OrdreVol::Debarquer => w.u8(2),
            OrdreVol::Patrouiller { circuit, depart } => {
                w.u8(3);
                circuit.ecrire(w);
                depart.ecrire(w);
            }
            OrdreVol::Frapper { de, a } => {
                w.u8(4);
                de.ecrire(w);
                a.ecrire(w);
            }
            OrdreVol::Larguer { de, a } => {
                w.u8(5);
                de.ecrire(w);
                a.ecrire(w);
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        use crate::sauvegarde::format::Sauver;
        Ok(match r.u8()? {
            0 => OrdreVol::Tenir,
            1 => OrdreVol::Poser { but: Sauver::lire(r)? },
            2 => OrdreVol::Debarquer,
            3 => OrdreVol::Patrouiller { circuit: Sauver::lire(r)?, depart: Sauver::lire(r)? },
            4 => OrdreVol::Frapper { de: Sauver::lire(r)?, a: Sauver::lire(r)? },
            5 => OrdreVol::Larguer { de: Sauver::lire(r)?, a: Sauver::lire(r)? },
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}
