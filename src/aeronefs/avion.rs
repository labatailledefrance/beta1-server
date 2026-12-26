//! Avions (voilure fixe) : emplacement, roulage au sol, piste, virages, attente, axe de
//! frappe, approche (bases aériennes, B-07).
//!
//! Un avion ne se pose pas n'importe où et ne tient pas en l'air sur place :
//!
//! - **au sol**, il stationne sur un **emplacement**, une construction rattachée à une
//!   piste ([`crate::constructions`]) ; il roule entre l'emplacement et la piste en ligne
//!   droite jusqu'au point le plus proche de l'axe, puis le long de l'axe ;
//! - **une piste, un avion à la fois**, comme un verrou : il la prend en quittant son
//!   emplacement, ou au point d'approche finale, et la rend à sa rotation, ou en la
//!   quittant vers un emplacement. Il l'attend à son emplacement, ou en cercle autour du
//!   point d'approche finale ; l'atterrissage passe avant le décollage, puis le premier
//!   arrivé, puis le plus petit numéro ([`controler`]) ;
//! - **décollage** : au seuil de la piste de son emplacement, **face au vent** réel
//!   (A-11), il roule en accélérant jusqu'à sa vitesse de décollage ;
//! - **en vol**, il vise un point et tourne vers lui à son taux de virage, à
//!   vitesse constante ; `Tenir` : il tourne en rond (attente) là où il est ;
//! - **axe de frappe** (D-02) : il rejoint un point d'entrée en amont de l'axe,
//!   le suit, et largue chaque bombe quand son point visé est à portée de largage ;
//!   la bombe, guidée, vole seule jusqu'au point ([`crate::frappes`]). Toutes
//!   larguées, il rentre se poser d'où il est parti ([`super::axe`]) ;
//! - **bombardier d'eau** (A-06) : le même axe, suivi bas ; celui qui écope refait son plein
//!   sur le plan d'eau le plus proche et recommence tant que ça brûle ([`super::ecopage`]) ;
//! - **largage de fret** (D-05) : comme un axe de frappe, à sa hauteur de largage ; il
//!   largue une plateforme quand il passe sur son point ([`crate::largages`]) ; tout
//!   largué, il rentre se poser d'où il est parti ;
//! - **se poser** : l'ordre désigne la piste assez longue la plus proche du point ; il
//!   n'est accepté que si elle a un emplacement libre, sans le réserver. Approche face
//!   au vent : point d'approche finale à [`FINALE`] dans l'axe, descente régulière
//!   jusqu'au seuil, roulage en freinant jusqu'à l'arrêt, puis roulage au sol jusqu'à
//!   l'emplacement libre le plus proche. Sans emplacement libre (pris entre-temps, ou
//!   retour automatique), il s'arrête sur la piste et la **bloque** jusqu'à son départ,
//!   ou jusqu'à ce qu'un emplacement y soit bâti. Une remise des gaz rend la piste ; il
//!   garde son rang d'arrivée ;
//! - **cratères** (B-05) : ils raccourcissent la piste ([`super::pistes`]). Trop courte pour lui, il
//!   ne l'obtient plus et l'attend comme une piste bloquée ; s'il était en finale, il remet les gaz.
//!
//! Panne sèche en vol, ou détruit par une explosion : il plane droit devant lui et s'écrase ; son équipage s'éjecte
//! avant ([`super::saut`]), s'il a des sièges éjectables ; à sec au sol, il s'arrête où il est (sur la piste, il la bloque).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId, cap_radians};
use beta1_common::piste::{self, RefPiste};
use beta1_common::protocol::{Largage as Quoi, Patrouille, PhaseVol};

use super::axe::{self, ALIGNE, ATTEINT, Frappe, Largue, VISEE, scalaire};
use super::epaves::Ecrase;
use super::pistes::{EtatPiste, Pistes};
use super::plafond;
use super::pont::{self, Appontage, SurPont};
use super::saut::{self, Sauteurs};
use super::soute::Soute;
use super::{Aeronef, BruitRotor, Emport, OrdreVol, Perdue, Reservoir, Vol, bombe_de, ecopage, vers};
use crate::app::{DT, Tick};
use crate::catalogue::{Catalogue, Gabarit, IdConstruction, TypeAeronef, VoilureFixe};
use crate::constructions::Construction;
use crate::frappes::Largage;
use crate::incendies::Incendies;
use crate::largages::{Ejecte, PlateformeLarguee, Saute};
use crate::lieux::Tenue;
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navires::{Nage, Navire};
use crate::tiles::{ActiverTile, Terrains, autour};

/// Distance du point d'approche finale au seuil de piste (m).
pub const FINALE: f32 = 10_000.0;
/// Hauteur au point d'approche finale (m) : pente d'environ 3°.
pub const HAUTEUR_FINALE: f32 = 520.0;
/// Appontage : distance du point d'approche, dans l'axe du porte-avions et derrière lui (m),
/// hauteur à ce point (m), et distance au milieu du navire sous laquelle il se pose (brins
/// d'arrêt).
const APPROCHE_PONT: f32 = 4000.0;
const HAUTEUR_APPROCHE_PONT: f32 = 300.0;
const ARRIVEE_PONT: f32 = 150.0;
/// Écart latéral à l'axe de la piste au-delà duquel l'approche est reprise (m).
const REMISE_DE_GAZ: f32 = 400.0;
/// Posé à moins de cela du point demandé quand l'ordre arrive, il ne redécolle pas (m).
pub(crate) const DEJA_LA: f32 = 3000.0;
/// Rayon minimal de l'attente (m).
const RAYON_ATTENTE: f32 = 3000.0;
/// Accélération en vol quand la vitesse voulue change (m/s²).
const ACCELERATION: f32 = 5.0;
/// Réserve de carburant (part du réservoir) : sous elle, il rentre.
const RESERVE: f32 = 0.25;
/// Au seuil à moins de cela, il s'aligne et décolle (m).
const AU_SEUIL: f32 = 5.0;

/// Sens du roulage sur la piste.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Roulage {
    /// Il accélère jusqu'à sa vitesse de décollage.
    Decollage,
    /// Il freine jusqu'à l'arrêt.
    Atterrissage,
}

/// Approche d'une piste : choisie une fois pour un point demandé.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Approche {
    /// Point demandé.
    pub but: Pos,
    /// Piste désignée.
    pub piste: RefPiste,
    /// Seuil de la piste, où il touche.
    pub seuil: Pos,
    /// Sens de l'atterrissage (vecteur unitaire).
    pub axe: [f32; 2],
    /// Il est en finale, aligné.
    pub finale: bool,
    /// Tick où il a demandé la piste la première fois : son rang, gardé après une remise des gaz.
    pub arrivee: Option<u64>,
}

/// Demande de piste : l'avion attend qu'elle se libère.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Demande {
    /// Piste demandée.
    pub piste: RefPiste,
    /// Tick de son arrivée : premier arrivé, premier servi.
    pub depuis: u64,
    /// Pour atterrir (sinon, décoller) : l'atterrissage passe avant.
    pub atterrissage: bool,
}

/// Roulage au sol : des étapes, en ligne droite de l'une à l'autre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Taxi {
    /// Étapes (les `nombre` premières comptent).
    pub etapes: [Pos; 2],
    /// Nombre d'étapes.
    pub nombre: u8,
    /// Étape visée.
    pub suivante: u8,
    /// Vers un emplacement : il rend la piste en atteignant la première étape, sur l'axe.
    pub vers_emplacement: bool,
    /// Cap à prendre à l'arrivée (radians, 0 vers l'est) : celui de l'emplacement.
    pub cap: Option<f32>,
}

impl Taxi {
    fn new(etapes: &[Pos], vers_emplacement: bool, cap: Option<f32>) -> Taxi {
        let mut e = [etapes[0]; 2];
        for (k, p) in etapes.iter().take(2).enumerate() {
            e[k] = *p;
        }
        Taxi { etapes: e, nombre: etapes.len().min(2) as u8, suivante: 0, vers_emplacement, cap }
    }
}

/// Ce qu'un avion a de plus qu'un hélicoptère ; mis à jour avec son [`Vol`].
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Avion {
    /// Vitesse réelle (m/s).
    pub vitesse: f32,
    /// Point où il rentre se poser (le milieu de la piste d'où il est parti), et cette piste.
    pub base: Pos,
    /// Piste d'où il est parti.
    pub base_piste: Option<RefPiste>,
    /// Roulage en cours sur la piste.
    pub roulage: Option<Roulage>,
    /// Approche en cours.
    pub approche: Option<Approche>,
    /// Axe de frappe en cours.
    pub frappe: Option<Frappe>,
    /// Centre de l'attente, quand il tient en vol.
    pub attente: Option<Pos>,
    /// Emplacement où il stationne, ou vers lequel il roule (numéro de la construction).
    pub emplacement: Option<u32>,
    /// Piste qu'il tient : aucun autre avion n'y roule, n'y décolle ni ne s'y pose.
    pub piste: Option<RefPiste>,
    /// Piste qu'il attend.
    pub demande: Option<Demande>,
    /// Roulage au sol en cours.
    pub taxi: Option<Taxi>,
    /// Ordre de se poser accepté : le point demandé et la piste désignée.
    pub destination: Option<(Pos, RefPiste)>,
    /// Il attend une piste bloquée par un avion posé dessus sans emplacement, ou coupée par des
    /// cratères (alerte, D-04).
    pub bloque: bool,
    /// Porte-avions d'où il a été catapulté, ou sur lequel il est posé (numéro du navire) : il y
    /// rentre se poser.
    pub porte_avions: Option<u32>,
    /// En finale d'appontage, dans l'axe du porte-avions.
    pub finale_pont: bool,
    /// Son équipage s'est éjecté.
    pub ejecte: bool,
}

impl Avion {
    /// Hors d'une approche, il ne tient ni n'attend de piste.
    fn quitter_la_piste(&mut self) {
        (self.approche, self.piste, self.demande) = (None, None, None);
    }

    /// Détruit au sol : il s'arrête où il est, et n'attend plus rien.
    pub(super) fn arreter(&mut self) {
        (self.vitesse, self.roulage, self.taxi) = (0.0, None, None);
    }

    /// Avion posé sur l'emplacement `numero`, en `pos`, rattaché à la piste `piste`.
    pub fn sur(numero: u32, pos: Pos, piste: RefPiste) -> Avion {
        Avion { emplacement: Some(numero), base_piste: Some(piste), ..Avion::hors_piste(pos) }
    }

    /// Avion posé en `pos`, sans emplacement ni piste (essais sans publication de tiles) :
    /// il ne peut pas décoller.
    pub fn hors_piste(pos: Pos) -> Avion {
        Avion {
            vitesse: 0.0,
            base: pos,
            base_piste: None,
            roulage: None,
            approche: None,
            frappe: None,
            attente: None,
            emplacement: None,
            piste: None,
            demande: None,
            taxi: None,
            destination: None,
            bloque: false,
            porte_avions: None,
            finale_pont: false,
            ejecte: false,
        }
    }
}

/// Un emplacement d'avion bâti, rattaché à sa piste.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Emplacement {
    /// Numéro de la construction.
    pub numero: u32,
    /// Type de la construction.
    pub genre: IdConstruction,
    /// Centre.
    pub pos: Pos,
    /// Cap de son axe (1/256 de tour depuis l'est).
    pub cap: u8,
    /// Piste.
    pub piste: RefPiste,
    /// Gabarit : il accueille les avions de ce gabarit et des plus petits (B-07).
    pub gabarit: Gabarit,
}

/// Emplacements bâtis (constructions rattachées à une piste), par numéro croissant.
pub fn emplacements<'a>(
    constructions: impl Iterator<Item = &'a Construction>,
    catalogue: &Catalogue,
) -> Vec<Emplacement> {
    let mut v: Vec<Emplacement> = constructions
        .filter(|c| c.batie() && c.niveau == 0)
        .filter_map(|c| {
            let gabarit = catalogue.construction(c.genre)?.emplacement?.gabarit;
            Some(Emplacement { numero: c.numero, genre: c.genre, pos: c.pos, cap: c.cap, piste: c.piste?, gabarit })
        })
        .collect();
    v.sort_unstable_by_key(|e| e.numero);
    v
}

/// Ce que donne un ordre de se poser.
enum Validation {
    /// Terrain autour du point pas encore lu : il attend.
    Attente,
    /// Refusé : pourquoi.
    Refus(&'static str),
    /// Accepté : la piste désignée.
    Piste(RefPiste),
}

/// Ordre de se poser en `but` pour un avion de voilure `f` : la piste assez longue la plus proche du point où il sait se
/// poser, si elle a un emplacement libre qui l'accueille ([`piste::designee`]).
/// Les pistes se lisent sans activer leurs tiles : un ordre refusé n'a rien réveillé (A-01, H-02).
/// Seul compte ce que les cratères en laissent (B-05), et une base qui n'a pas sa garnison n'accueille
/// personne (LOCATIONS) ; une piste sommaire n'en demande pas.
fn valider(
    but: Pos,
    f: &VoilureFixe,
    terrains: &mut Terrains,
    (pistes, tenue): (&Pistes, &Tenue),
    emplacements: &[Emplacement],
    pris: &BTreeSet<u32>,
) -> Validation {
    if !terrains.autour_lus(but.tile) {
        return Validation::Attente;
    }
    let pistes = pistes.autour(but, |t| terrains.terrain(t));
    let Some(r) = piste::designee(pistes.iter().map(|(r, p)| (*r, p)), but, f) else {
        return Validation::Refus("aucune piste assez longue près du point");
    };
    let milieu = pistes.iter().find(|x| x.0 == r && !r.sommaire()).map(|(r, p)| p.milieu(r.tile));
    if milieu.and_then(|p| tenue.lieux.autour_de(p, "aerien")).is_some_and(|k| !tenue.tenu(k)) {
        return Validation::Refus("la base n'a pas sa garnison");
    }
    if emplacements.iter().any(|e| e.piste == r && !pris.contains(&e.numero) && e.gabarit.accueille(f.gabarit)) {
        Validation::Piste(r)
    } else {
        Validation::Refus("aucun emplacement libre à son gabarit sur la piste")
    }
}

/// Emplacement libre de la piste `r` qui accueille le gabarit, le plus proche de `p` ; à
/// égalité, le plus petit numéro.
fn emplacement_libre(
    emplacements: &[Emplacement],
    pris: &BTreeSet<u32>,
    r: RefPiste,
    gabarit: Gabarit,
    p: Pos,
) -> Option<Emplacement> {
    emplacements
        .iter()
        .filter(|e| e.piste == r && !pris.contains(&e.numero) && e.gabarit.accueille(gabarit))
        .min_by(|a, b| a.pos.distance(p).total_cmp(&b.pos.distance(p)).then(a.numero.cmp(&b.numero)))
        .copied()
}

/// Piste où il est posé : celle qu'il tient, sinon celle de son emplacement ; détruit sous lui, celle d'où il est parti.
fn piste_ici(av: &Avion, emplacements: &[Emplacement]) -> Option<RefPiste> {
    let sienne = emplacements.iter().find(|x| Some(x.numero) == av.emplacement).map(|x| x.piste);
    av.piste.or(sienne).or(av.base_piste)
}

/// Posé en `pos`, il doit décoller pour aller se poser en `but` : l'ordre est accepté, et le point est loin, ou sur une
/// autre piste que la sienne, si près soit-elle du seuil d'où il part.
fn va_se_poser(av: &Avion, pos: Pos, but: Pos, emplacements: &[Emplacement]) -> bool {
    let ailleurs = |r| pos.distance(but) > DEJA_LA || piste_ici(av, emplacements) != Some(r);
    av.destination.is_some_and(|(b, r)| b == but && ailleurs(r))
}

/// Point d'une attente en cercle autour de `centre`, de rayon `rayon`, pour un avion en `pos` :
/// la tangente, dans le sens trigonométrique, ramenée vers le rayon.
fn cercle(centre: Pos, pos: Pos, rayon: f32) -> Pos {
    let d = centre.vector_to(pos);
    let angle = d[1].atan2(d[0]) + 0.5;
    centre.offset([rayon * angle.cos(), rayon * angle.sin()])
}

/// Contrôle des pistes (phase Decision, avant les décisions des avions) : chaque piste
/// libre va à la première demande, l'atterrissage avant le décollage, puis le premier
/// arrivé, puis le plus petit numéro. Une piste est tenue par l'avion dont [`Avion::piste`]
/// la désigne : un avion détruit la rend. Coupée par des cratères pour celui qui la demande, elle
/// passe au suivant (B-05).
pub fn controler(catalogue: Res<Catalogue>, pistes: Pistes, mut avions: Query<(&Aeronef, &Vol, &mut Avion)>) {
    let mut liste: Vec<_> = avions.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    // Pistes tenues, et si l'avion qui la tient est posé dessus sans emplacement.
    let mut tenues: BTreeMap<RefPiste, bool> = BTreeMap::new();
    for (_, v, av) in &liste {
        if let Some(r) = av.piste {
            let bloque = v.phase == PhaseVol::Pose && av.emplacement.is_none() && av.taxi.is_none();
            tenues.insert(r, bloque);
        }
    }
    let mut demandes: Vec<(usize, Demande)> = liste
        .iter()
        .enumerate()
        .filter(|(_, (_, _, av))| av.piste.is_none())
        .filter_map(|(k, (_, _, av))| Some((k, av.demande?)))
        .collect();
    demandes.sort_unstable_by_key(|(k, d)| (!d.atterrissage, d.depuis, liste[*k].0.numero));
    let mut bloques: BTreeSet<usize> = BTreeSet::new();
    for (k, d) in demandes {
        let voilure = catalogue.aeronef(liste[k].0.genre).and_then(|t| t.voilure_fixe.as_ref());
        if voilure.and_then(|f| pistes.pour(d.piste, f.roulage)).is_some_and(|p| p.coupee) {
            bloques.insert(k);
            continue;
        }
        match tenues.get(&d.piste) {
            None => {
                tenues.insert(d.piste, false);
                let av = &mut liste[k].2;
                av.piste = Some(d.piste);
                av.demande = None;
                info!(numero = liste[k].0.numero, "avion : piste accordée");
            }
            Some(&bloque) => {
                if bloque {
                    bloques.insert(k);
                }
            }
        }
    }
    for (k, (_, _, av)) in liste.iter_mut().enumerate() {
        let b = bloques.contains(&k);
        if av.bloque != b {
            av.bloque = b;
        }
    }
}

/// Tiles que les avions gardent actives (vol, avion, ordre, sur un pont, chargé d'eau). Un ordre de
/// se poser pas encore accepté n'en demande aucune : ses pistes se lisent sans les activer
/// ([`valider`]) ; un largage d'eau non plus, le feu brûle sans elles.
fn tiles_voulues<'a>(avions: impl Iterator<Item = (&'a Vol, &'a Avion, OrdreVol, [bool; 2])>) -> BTreeSet<TileId> {
    let mut voulues = BTreeSet::new();
    for (vol, avion, ordre, [pont, eau]) in avions {
        let o = match ordre {
            OrdreVol::Frapper { .. } if eau => OrdreVol::Tenir,
            OrdreVol::Poser { but } if avion.destination.is_none_or(|(b, _)| b != but) => OrdreVol::Tenir,
            o => o,
        };
        super::tiles_demandees(vol, &o, pont, false, &mut voulues);
    }
    voulues
}

/// Ce qu'il reste à un avion pour suivre son ordre.
struct Reste {
    /// Il est à sa réserve de carburant.
    reserve: bool,
    /// Plus rien à tirer, ni d'eau à écoper.
    vide: bool,
    /// Plus rien à larguer.
    largue: bool,
}

/// Pourquoi un avion laisse là son ordre `o` et rentre, sans ordre à valider : sans emplacement libre, il bloquera sa piste.
fn fini(o: &OrdreVol, v: &Vol, reste: Reste) -> Option<&'static str> {
    match o {
        OrdreVol::Patrouiller { .. }
        | OrdreVol::Passer { .. }
        | OrdreVol::Frapper { .. }
        | OrdreVol::Larguer { .. }
        | OrdreVol::Tenir
            if v.en_l_air() && reste.reserve =>
        {
            Some("réserve de carburant")
        }
        OrdreVol::Frapper { .. } if v.phase != PhaseVol::Pose && reste.vide => Some("bombes larguées"),
        OrdreVol::Larguer { .. } if v.phase != PhaseVol::Pose && reste.largue => Some("largage fini"),
        _ => None,
    }
}

/// Vitesse voulue de `de` vers `cible` : [`vers`] ralentit près du but, un avion non.
fn sans_ralentir(de: Pos, cible: Pos, vitesse: f32) -> [f32; 2] {
    let v = vers(de, cible, vitesse);
    let n = v[0].hypot(v[1]);
    if n > 1e-3 && n < vitesse { [v[0] / n * vitesse, v[1] / n * vitesse] } else { v }
}

/// Rayon du cercle d'attente d'un avion (m).
fn rayon_attente(t: &TypeAeronef, f: &VoilureFixe) -> f32 {
    (t.vitesse / f.virage * 1.5).max(RAYON_ATTENTE)
}

/// Un avion posé du type `t` a-t-il de quoi faire ce que lui dit `o` ? `charge` : ses bombes, et ce qu'il a à larguer.
fn a_faire(o: &OrdreVol, t: &TypeAeronef, charge: (u16, u16)) -> bool {
    match o {
        OrdreVol::Patrouiller { .. } | OrdreVol::Passer { .. } => true,
        // Celui qui écope part vide : il fera son plein en route.
        OrdreVol::Frapper { .. } => charge.0 > 0 || t.ecopage.is_some(),
        OrdreVol::Larguer { .. } => charge.1 > 0,
        // Un avion embarqué posé à terre décolle pour rejoindre son porte-avions.
        OrdreVol::Apponter { .. } => t.voilure_fixe.as_ref().is_some_and(|f| f.embarque),
        OrdreVol::Poser { .. } | OrdreVol::Treuiller { .. } | OrdreVol::Tenir | OrdreVol::Debarquer => false,
    }
}

/// Point que vise, à `vitesse`, un avion qui suit le circuit `circuit` depuis `depart` : un peu en avant de lui.
fn sur_circuit(v: &mut Vol, circuit: Patrouille, depart: f32, vitesse: f32) -> Pos {
    if v.circuit != Some((circuit, depart)) {
        v.circuit = Some((circuit, depart));
        v.avance = depart;
    }
    let visee = VISEE / circuit.longueur();
    if v.pos.distance(circuit.point(v.avance + visee)) < VISEE * 1.2 {
        v.avance += vitesse * DT / circuit.longueur();
    }
    circuit.point(v.avance + visee)
}

/// Décisions des avions (phase Decision, après le contrôle des pistes).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn decider(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    (pistes, tenue): (Pistes, Tenue),
    mut terrains: Terrains,
    constructions: Query<&Construction>,
    mut avions: Query<(
        &Aeronef,
        &mut Vol,
        &mut Avion,
        &Reservoir,
        &Emport,
        &mut OrdreVol,
        Option<&crate::logistique::Cargaison>,
        &mut SurPont,
    )>,
    (navires, autres_ponts): (Query<(&Navire, &Nage)>, Query<&SurPont, Without<Avion>>),
    (incendies, sauteurs): (Res<Incendies>, Res<Sauteurs>),
    mut activer: MessageWriter<ActiverTile>,
) {
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let emplacements = emplacements(constructions.iter(), &catalogue);
    let ponts = pont::ponts(&catalogue, navires.iter());
    let mut liste: Vec<_> = avions.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    // Spots pris ou réservés, hélicoptères compris.
    let mut spots_pris: BTreeSet<Appontage> = autres_ponts.iter().filter_map(|p| p.0).collect();
    spots_pris.extend(liste.iter().filter_map(|x| x.7.0));
    // Emplacements pris : ceux où un avion stationne ou vers lesquels il roule.
    let mut pris: BTreeSet<u32> = liste.iter().filter_map(|(_, _, av, ..)| av.emplacement).collect();
    if tick.0.is_multiple_of(crate::tiles::PERIODE_DEMANDE) {
        let eau = |a: &Aeronef, e: &Emport| bombe_de(&catalogue, a, e).is_some_and(|b| b.eau.is_some());
        let vols = liste.iter().map(|x| (&*x.1, &*x.2, *x.5, [x.7.0.is_some(), eau(x.0, x.4)]));
        activer.write_batch(tiles_voulues(vols).into_iter().map(ActiverTile));
    }
    for (a, vol, avion, reservoir, emport, ordre, cargaison, sur_pont) in &mut liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let Some(f) = &t.voilure_fixe else { continue };
        if f.embarque
            && porte_avions(
                (&ciel, &catalogue),
                (a, t, f),
                (vol, avion, ordre, sur_pont),
                (reservoir.0, emport),
                (&ponts, &mut spots_pris),
            )
        {
            continue;
        }
        let a_larguer = axe::reste(&catalogue, (a, t), ordre, *cargaison, &sauteurs);
        let (mut v, mut av, mut o) = (**vol, **avion, **ordre);
        v.vitesse = [0.0; 2];
        v.vz = 0.0;
        let en_l_air = v.en_l_air();
        // Vide, il peut encore aller écoper.
        let vide = emport.nombre == 0 && !ecopage::reprend(tick.0, t, av.frappe.as_ref(), &incendies);
        let reste = Reste { reserve: reservoir.0 <= t.reservoir * RESERVE, vide, largue: a_larguer == 0 };
        if let Some(raison) = fini(&o, &v, reste) {
            info!(numero = a.numero, "avion : {raison}, il rentre");
            av.frappe = None;
            o = rentrer(&mut av);
        }
        if reservoir.0 <= 0.0 && en_l_air {
            info!(numero = a.numero, "avion : panne sèche");
            v.phase = PhaseVol::Panne;
        }
        // Les nuages lui cachent le sol : posé, il garde son ordre ; en vol, il attend à l'entrée de l'axe.
        let attend = plafond::attend(&ciel, &catalogue, (a, t), &o, emport);
        // Ordre de se poser : accepté une fois, s'il reste un emplacement libre sur la piste.
        let mut attend_les_tiles = false;
        if let OrdreVol::Poser { but } = o
            && av.destination.is_none_or(|(b, _)| b != but)
            && !(v.phase == PhaseVol::Pose && v.pos.distance(but) <= DEJA_LA)
        {
            av.approche = None;
            av.destination = None;
            match valider(but, f, &mut terrains, (&pistes, &tenue), &emplacements, &pris) {
                Validation::Attente => attend_les_tiles = true,
                Validation::Refus(r) => {
                    info!(numero = a.numero, "avion : ordre de se poser refusé, {r}");
                    o = OrdreVol::Tenir;
                }
                Validation::Piste(r) => av.destination = Some((but, r)),
            }
        }
        match v.phase {
            PhaseVol::Pose => {
                let veut_voler = !attend
                    && match o {
                        OrdreVol::Poser { but } => reservoir.0 > 0.0 && va_se_poser(&av, v.pos, but, &emplacements),
                        _ => reservoir.0 > t.reservoir * RESERVE && a_faire(&o, t, (emport.nombre, a_larguer)),
                    };
                if !veut_voler && !attend && !attend_les_tiles && o != OrdreVol::Debarquer {
                    o = OrdreVol::Tenir;
                }
                au_sol(
                    a.numero,
                    &mut v,
                    &mut av,
                    veut_voler,
                    reservoir.0 > 0.0,
                    tick.0,
                    f.gabarit,
                    &emplacements,
                    &mut pris,
                    |r| pistes.pour(r, f.roulage),
                    |p| ciel.meteo(p).vent_ms(),
                    &mut activer,
                );
            }
            PhaseVol::Roulage | PhaseVol::Taxi => {}
            PhaseVol::Panne => {
                v.vz = -t.vitesse_verticale;
                v.vitesse = [v.cap.cos() * f.vitesse_min, v.cap.sin() * f.vitesse_min];
            }
            PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente | PhaseVol::Treuil => {
                if o != OrdreVol::Tenir {
                    av.attente = None;
                }
                if !matches!(o, OrdreVol::Poser { .. }) {
                    av.quitter_la_piste();
                }
                let croisiere = |cible| (cible, t.vitesse, t.hauteur_croisiere);
                let (cible, vitesse, hauteur) = match o {
                    OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Apponter { .. } | OrdreVol::Treuiller { .. } => {
                        let centre = *av.attente.get_or_insert(v.pos);
                        croisiere(cercle(centre, v.pos, rayon_attente(t, f)))
                    }
                    OrdreVol::Patrouiller { circuit, depart } => {
                        croisiere(sur_circuit(&mut v, circuit, depart, t.vitesse))
                    }
                    OrdreVol::Passer { but, .. } => croisiere(but),
                    OrdreVol::Frapper { de, .. } | OrdreVol::Larguer { de, .. } if attend => {
                        // Il reprendra son axe à l'entrée.
                        if let Some(fr) = &mut av.frappe {
                            fr.sur_axe = false;
                        }
                        croisiere(cercle(de, v.pos, rayon_attente(t, f)))
                    }
                    OrdreVol::Frapper { de, a: fin } | OrdreVol::Larguer { de, a: fin, .. } => {
                        let fret = matches!(o, OrdreVol::Larguer { .. });
                        let total = if fret { a_larguer } else { emport.nombre };
                        let largue = Largue::de(&catalogue, t, &o, emport.chargement);
                        let voulu = axe::piloter(&mut av.frappe, largue, [de, fin], total, &v, t);
                        if let Some(fr) = av.frappe.filter(|_| largue.is_some_and(|l| l.touche_le_sol())) {
                            activer.write_batch(fr.tiles_manquantes(&pistes.actives).into_iter().map(ActiverTile));
                        }
                        voulu
                    }
                    OrdreVol::Poser { but } => match av.destination.filter(|(b, _)| *b == but) {
                        // Ordre pas encore accepté (tiles à lire) : il va vers le point.
                        None => croisiere(but),
                        Some((_, r)) => {
                            let vent = ciel.meteo(but).vent_ms();
                            preparer_approche(a.numero, &mut av, (but, r), pistes.pour(r, f.roulage), vent, tick.0);
                            match av.approche {
                                None => {
                                    activer.write_batch(autour(r.tile).map(ActiverTile));
                                    croisiere(but)
                                }
                                Some(mut ap) => {
                                    let x = approcher(a.numero, &mut v, &mut av, &mut ap, t, f, tick.0);
                                    av.approche = Some(ap);
                                    x
                                }
                            }
                        }
                    },
                };
                v.vitesse = sans_ralentir(v.pos, cible, vitesse);
                v.vz = ((hauteur - v.hauteur) / DT).clamp(-t.vitesse_verticale, t.vitesse_verticale);
                if matches!(v.phase, PhaseVol::Montee | PhaseVol::Croisiere) {
                    v.phase = if v.hauteur < hauteur - 1.0 { PhaseVol::Montee } else { PhaseVol::Croisiere };
                }
            }
        }
        if **vol != v {
            **vol = v;
        }
        if **avion != av {
            **avion = av;
        }
        if **ordre != o {
            **ordre = o;
        }
    }
}

/// Un avion embarqué sur un porte-avions, ou qui y va (ce qui ne passe pas par une piste) :
/// posé sur le pont, il est **catapulté** dès qu'un ordre le fait voler (en l'air dans l'axe du
/// navire, à sa vitesse minimale) ; en vol vers le pont (ordre `Apponter`), il réserve un spot,
/// gagne un point dans l'axe derrière le navire, puis descend en finale et se pose aux brins
/// d'arrêt ; tant que la mer est trop forte, il n'en réserve pas, sauf à sa réserve de carburant (A-11). Rend vrai s'il a
/// décidé de ce tick, faux s'il suit la règle des pistes.
#[allow(clippy::type_complexity)]
fn porte_avions(
    (ciel, catalogue): (&Ciel, &Catalogue),
    (a, t, f): (&Aeronef, &TypeAeronef, &VoilureFixe),
    (vol, avion, ordre, sur_pont): (&mut Mut<Vol>, &mut Mut<Avion>, &mut Mut<OrdreVol>, &mut Mut<SurPont>),
    (reservoir, emport): (f32, &Emport),
    (ponts, spots_pris): (&BTreeMap<u32, pont::Pont>, &mut BTreeSet<Appontage>),
) -> bool {
    let numero = a.numero;
    let (mut v, mut av, mut o, mut sp) = (**vol, **avion, **ordre, **sur_pont);
    let en_l_air = v.en_l_air();
    // À sec en l'air : la règle commune (panne sèche).
    if en_l_air && reservoir <= 0.0 {
        return false;
    }
    let decide = match (v.phase, sp.0) {
        // Posé sur le pont.
        (PhaseVol::Pose, Some(place)) => {
            av.porte_avions = Some(place.navire);
            let attend = plafond::attend(ciel, catalogue, (a, t), &o, emport);
            let veut_voler = match o {
                _ if attend => false,
                OrdreVol::Patrouiller { .. } | OrdreVol::Passer { .. } | OrdreVol::Poser { .. } => {
                    reservoir > t.reservoir * RESERVE
                }
                OrdreVol::Frapper { .. } => emport.nombre > 0 && reservoir > t.reservoir * RESERVE,
                OrdreVol::Apponter { navire } => navire != place.navire && reservoir > t.reservoir * RESERVE,
                OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Treuiller { .. } | OrdreVol::Larguer { .. } => false,
            };
            match ponts.get(&place.navire) {
                Some(p) if veut_voler => {
                    // Catapulté : dans l'axe du navire, à sa vitesse minimale.
                    v.phase = PhaseVol::Montee;
                    v.cap = p.cap;
                    v.hauteur = p.hauteur;
                    av.vitesse = f.vitesse_min;
                    av.finale_pont = false;
                    spots_pris.remove(&place);
                    sp.0 = None;
                    info!(numero, "avion catapulté du navire {}", place.navire);
                }
                // Les nuages lui cachent le sol : il garde son ordre.
                Some(_) if attend => {}
                // Sans rien pour voler, ou en haute mer avec son navire (G-01).
                _ => o = OrdreVol::Tenir,
            }
            true
        }
        // En vol vers un pont.
        (_, _) if en_l_air && matches!(o, OrdreVol::Apponter { .. }) => {
            let OrdreVol::Apponter { navire } = o else { return false };
            let Some(p) = ponts.get(&navire) else {
                // Le navire n'est plus : il tient en l'air.
                o = OrdreVol::Tenir;
                sp.0 = None;
                write(vol, avion, ordre, sur_pont, v, av, o, sp);
                return false;
            };
            if sp.0.is_none_or(|x| x.navire != navire) {
                if let Some(x) = sp.0 {
                    spots_pris.remove(&x);
                }
                let peut = reservoir <= t.reservoir * RESERVE || !p.agite(ciel);
                sp.0 = p.libre(navire, spots_pris).filter(|_| peut);
                if let Some(x) = sp.0 {
                    spots_pris.insert(x);
                }
            }
            av.porte_avions = Some(navire);
            let axe = [p.cap.cos(), p.cap.sin()];
            let porte = p.centre.offset([-axe[0] * APPROCHE_PONT, -axe[1] * APPROCHE_PONT]);
            let d_centre = v.pos.distance(p.centre);
            let aligne = axe[0] * v.cap.cos() + axe[1] * v.cap.sin() >= ALIGNE;
            if !av.finale_pont && sp.0.is_some() && v.pos.distance(porte) < ATTEINT / 2.0 && aligne {
                av.finale_pont = true;
            }
            // Finale manquée (trop loin, désaligné) : il reprend le circuit.
            if av.finale_pont && (d_centre > APPROCHE_PONT * 1.5 || sp.0.is_none()) {
                av.finale_pont = false;
            }
            let (cible, vitesse, hauteur) = if av.finale_pont {
                let k = (d_centre / APPROCHE_PONT).clamp(0.0, 1.0);
                (
                    p.centre.offset([axe[0] * VISEE, axe[1] * VISEE]),
                    f.vitesse_min,
                    p.hauteur + (HAUTEUR_APPROCHE_PONT - p.hauteur) * k,
                )
            } else if v.pos.distance(porte) < 3.0 * t.vitesse / f.virage.max(1e-3) && !aligne {
                // Près du point mais pas dans l'axe : il va plus en amont pour y revenir aligné.
                (porte.offset([-axe[0] * APPROCHE_PONT, -axe[1] * APPROCHE_PONT]), t.vitesse, HAUTEUR_APPROCHE_PONT)
            } else {
                (porte, t.vitesse, HAUTEUR_APPROCHE_PONT.max(v.hauteur.min(t.hauteur_croisiere)))
            };
            if av.finale_pont && d_centre <= ARRIVEE_PONT {
                // Brins d'arrêt : posé sur son spot, que le pont tient ensuite à jour.
                let place = sp.0.unwrap_or(Appontage { navire, spot: 0 });
                v.phase = PhaseVol::Pose;
                v.pos = p.spots.get(usize::from(place.spot)).copied().unwrap_or(p.centre);
                v.hauteur = p.hauteur;
                v.cap = p.cap;
                v.vitesse = [0.0; 2];
                v.vz = 0.0;
                av.vitesse = 0.0;
                av.finale_pont = false;
                av.frappe = None;
                av.attente = None;
                o = OrdreVol::Tenir;
                info!(numero, "avion posé sur le pont du navire {navire}");
            } else {
                v.vitesse = sans_ralentir(v.pos, cible, vitesse);
                v.vz = ((hauteur - v.hauteur) / DT).clamp(-t.vitesse_verticale, t.vitesse_verticale);
                v.phase = if v.hauteur > hauteur + 1.0 { PhaseVol::Descente } else { PhaseVol::Croisiere };
            }
            true
        }
        // Un autre ordre en vol : le spot réservé est rendu.
        (_, Some(x)) if en_l_air => {
            spots_pris.remove(&x);
            sp.0 = None;
            av.finale_pont = false;
            false
        }
        // Posé ailleurs que sur un pont : il n'a plus de porte-avions.
        (PhaseVol::Pose, None) => {
            av.porte_avions = None;
            false
        }
        _ => false,
    };
    write(vol, avion, ordre, sur_pont, v, av, o, sp);
    decide
}

#[allow(clippy::too_many_arguments)]
fn write(
    vol: &mut Mut<Vol>,
    avion: &mut Mut<Avion>,
    ordre: &mut Mut<OrdreVol>,
    sur_pont: &mut Mut<SurPont>,
    v: Vol,
    av: Avion,
    o: OrdreVol,
    sp: SurPont,
) {
    if **vol != v {
        **vol = v;
    }
    if **avion != av {
        **avion = av;
    }
    if **ordre != o {
        **ordre = o;
    }
    if **sur_pont != sp {
        **sur_pont = sp;
    }
}

/// Retour automatique (frappe finie, réserve) : il rentre se poser à sa base, sans ordre
/// à valider ; sans emplacement libre, il bloquera sa piste.
fn rentrer(av: &mut Avion) -> OrdreVol {
    if let Some(navire) = av.porte_avions {
        return OrdreVol::Apponter { navire };
    }
    av.destination = av.base_piste.map(|r| (av.base, r));
    OrdreVol::Poser { but: av.base }
}

/// Un avion posé : sur son emplacement, il demande la piste pour partir, puis roule
/// jusqu'au seuil ; sur la piste qu'il tient, il décolle, ou roule jusqu'à l'emplacement
/// libre le plus proche, ou la bloque.
#[allow(clippy::too_many_arguments)]
fn au_sol(
    numero: u32,
    v: &mut Vol,
    av: &mut Avion,
    veut_voler: bool,
    carburant: bool,
    tick: u64,
    gabarit: Gabarit,
    emplacements: &[Emplacement],
    pris: &mut BTreeSet<u32>,
    piste_de: impl Fn(RefPiste) -> Option<EtatPiste>,
    vent: impl Fn(Pos) -> [f32; 2],
    activer: &mut MessageWriter<ActiverTile>,
) {
    match (av.emplacement, av.piste) {
        // Sur son emplacement : il demande la piste pour partir. Arrêté en chemin (à sec),
        // il le rejoint quand il a de nouveau du carburant. L'emplacement détruit ou démonté sous
        // lui, il part quand même vers sa piste.
        (Some(e), None) => {
            let x = emplacements.iter().find(|x| x.numero == e);
            av.demande = piste_ici(av, emplacements).filter(|_| veut_voler).map(|piste| Demande {
                piste,
                depuis: av.demande.map_or(tick, |d| d.depuis),
                atterrissage: false,
            });
            if let Some(x) = x
                && !veut_voler
                && carburant
                && v.pos.distance(x.pos) > 1.0
            {
                av.taxi = Some(Taxi::new(&[x.pos], false, Some(cap_radians(x.cap))));
                v.phase = PhaseVol::Taxi;
            }
        }
        // Piste accordée : il quitte son emplacement et roule jusqu'au seuil face au vent.
        (Some(e), Some(r)) => {
            if !veut_voler {
                av.piste = None;
                return;
            }
            let Some(p) = piste_de(r) else {
                activer.write_batch(autour(r.tile).map(ActiverTile));
                return;
            };
            if p.coupee {
                av.piste = None;
                return;
            }
            let p = p.piste;
            let sens = p.face_au_vent(vent(v.pos));
            let seuil = p.seuil(r.tile, sens);
            av.taxi = Some(Taxi::new(&[p.entree(r.tile, v.pos), seuil], false, None));
            av.emplacement = None;
            pris.remove(&e);
            av.base = p.milieu(r.tile);
            av.base_piste = Some(r);
            v.phase = PhaseVol::Taxi;
            info!(numero, "avion : quitte son emplacement {e} pour la piste");
        }
        // Sur la piste qu'il tient, sans emplacement.
        (None, Some(r)) => {
            let Some(p) = piste_de(r) else {
                activer.write_batch(autour(r.tile).map(ActiverTile));
                return;
            };
            let EtatPiste { piste: p, coupee } = p;
            if veut_voler && !coupee {
                let sens = p.face_au_vent(vent(v.pos));
                let seuil = p.seuil(r.tile, sens);
                if v.pos.distance(seuil) <= AU_SEUIL {
                    v.pos = seuil;
                    v.cap = sens[1].atan2(sens[0]);
                    v.phase = PhaseVol::Roulage;
                    v.poser = None;
                    av.roulage = Some(Roulage::Decollage);
                    av.vitesse = 0.0;
                    av.base = p.milieu(r.tile);
                    av.base_piste = Some(r);
                    info!(
                        numero,
                        "avion : décollage face au vent, cap {:.0}°",
                        (90.0 - v.cap.to_degrees()).rem_euclid(360.0)
                    );
                } else {
                    av.taxi = Some(Taxi::new(&[seuil], false, None));
                    v.phase = PhaseVol::Taxi;
                }
            } else if carburant && let Some(x) = emplacement_libre(emplacements, pris, r, gabarit, v.pos) {
                pris.insert(x.numero);
                av.emplacement = Some(x.numero);
                av.taxi = Some(Taxi::new(&[p.entree(r.tile, x.pos), x.pos], true, Some(cap_radians(x.cap))));
                v.phase = PhaseVol::Taxi;
                info!(numero, "avion : roule vers l'emplacement {}", x.numero);
            }
            // Sinon : il bloque la piste.
        }
        (None, None) => {}
    }
}

/// Approche de la piste `r` pour le point `but` : choisie une fois, face au vent `vent` ; aucune tant que
/// la piste (`etat`) n'est pas lue. Un cratère en déplace le seuil, ou la coupe (B-05) : il la rend,
/// remet les gaz s'il était en finale, et la redemande à son rang d'arrivée.
fn preparer_approche(
    numero: u32,
    av: &mut Avion,
    (but, r): (Pos, RefPiste),
    etat: Option<EtatPiste>,
    vent: [f32; 2],
    tick: u64,
) {
    let choisie = av.approche.filter(|x| x.but == but && x.piste == r);
    let Some(EtatPiste { piste, coupee }) = etat else {
        av.approche = choisie;
        return;
    };
    let axe = choisie.map_or_else(|| piste.face_au_vent(vent), |x| x.axe);
    let seuil = piste.seuil(r.tile, axe);
    let mut ap = choisie.unwrap_or(Approche { but, piste: r, seuil, axe, finale: false, arrivee: None });
    let tenue = av.piste == Some(r);
    if ap.seuil != seuil || (tenue && coupee) {
        if tenue {
            info!(numero, "avion : piste entamée par un cratère, il l'attend de nouveau");
            av.piste = None;
            av.demande = Some(Demande { piste: r, depuis: ap.arrivee.unwrap_or(tick), atterrissage: true });
        }
        (ap.seuil, ap.finale) = (seuil, false);
    }
    av.approche = Some(ap);
}

/// Approche d'une piste : (point visé, vitesse, hauteur voulue). Il demande la piste au point
/// d'approche finale et l'attend en cercle autour de lui ; la piste accordée, il passe en
/// finale, en descente, et touche la piste au seuil.
fn approcher(
    numero: u32,
    v: &mut Vol,
    av: &mut Avion,
    ap: &mut Approche,
    t: &TypeAeronef,
    f: &VoilureFixe,
    tick: u64,
) -> (Pos, f32, f32) {
    let faf = ap.seuil.offset([-ap.axe[0] * FINALE, -ap.axe[1] * FINALE]);
    let rel = ap.seuil.vector_to(v.pos);
    // s < 0 avant le seuil ; lateral : écart à l'axe.
    let s = scalaire(rel, ap.axe);
    let lateral = (rel[0] * ap.axe[1] - rel[1] * ap.axe[0]).abs();
    if ap.finale && lateral > REMISE_DE_GAZ && s > -FINALE / 2.0 {
        // Remise des gaz : il rend la piste et l'attend de nouveau, à son rang d'arrivée.
        info!(numero, "avion : approche manquée, remise des gaz");
        ap.finale = false;
        av.piste = None;
        av.demande = Some(Demande { piste: ap.piste, depuis: ap.arrivee.unwrap_or(tick), atterrissage: true });
    }
    let vitesse_approche = t.vitesse.min(f.vitesse_min * 2.0).max(f.vitesse_min);
    if !ap.finale {
        v.phase = if v.phase == PhaseVol::Descente { PhaseVol::Croisiere } else { v.phase };
        // Descente vers la hauteur de finale dans les 30 derniers kilomètres.
        let h = if v.pos.distance(faf) < 30_000.0 { HAUTEUR_FINALE } else { t.hauteur_croisiere };
        let au_faf = v.pos.distance(faf) < ATTEINT;
        if av.piste == Some(ap.piste) {
            if !au_faf {
                return (faf, vitesse_approche, h);
            }
            ap.finale = true;
        } else {
            if au_faf || av.demande.is_some() {
                let depuis = *ap.arrivee.get_or_insert(tick);
                av.demande = Some(Demande { piste: ap.piste, depuis, atterrissage: true });
            }
            if av.demande.is_some() {
                // Attente en cercle autour du point d'approche finale.
                let r = (vitesse_approche / f.virage * 1.5).max(RAYON_ATTENTE);
                return (cercle(faf, v.pos, r), vitesse_approche, HAUTEUR_FINALE);
            }
            return (faf, vitesse_approche, h);
        }
    }
    v.phase = PhaseVol::Descente;
    if s >= 0.0 {
        // Toucher : sur l'axe, au seuil ou un peu après.
        v.pos = ap.seuil.offset([ap.axe[0] * s, ap.axe[1] * s]);
        v.cap = ap.axe[1].atan2(ap.axe[0]);
        v.hauteur = 0.0;
        v.phase = PhaseVol::Roulage;
        return (ap.seuil.offset([ap.axe[0] * VISEE, ap.axe[1] * VISEE]), f.vitesse_min, 0.0);
    }
    let h = HAUTEUR_FINALE * (-s / FINALE).clamp(0.0, 1.0);
    (ap.seuil.offset([ap.axe[0] * (s + VISEE), ap.axe[1] * (s + VISEE)]), f.vitesse_min, h)
}

/// Le vol des avions pendant un tick : roulage au sol, roulage sur la piste, virage,
/// déplacement, carburant, bruit, largages.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn voler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut avions: Query<(
        Entity,
        &Aeronef,
        &mut Vol,
        &mut Avion,
        &mut Reservoir,
        &mut Emport,
        &mut OrdreVol,
        (Option<&mut crate::logistique::Cargaison>, &mut Soute),
    )>,
    mut sauteurs: ResMut<Sauteurs>,
    (mut bruits, mut largages): (MessageWriter<BruitRotor>, MessageWriter<Largage>),
    (mut plateformes, mut sauts, mut ejections): (
        MessageWriter<PlateformeLarguee>,
        MessageWriter<Saute>,
        MessageWriter<Ejecte>,
    ),
    (mut perdues, mut ecrases): (MessageWriter<Perdue>, MessageWriter<Ecrase>),
    mut commands: Commands,
) {
    let mut liste: Vec<_> = avions.iter_mut().collect();
    liste.sort_unstable_by_key(|(_, a, ..)| a.numero);
    for (e, a, vol, avion, reservoir, emport, ordre, (cargaison, soute)) in &mut liste {
        if vol.phase == PhaseVol::Pose {
            continue;
        }
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let Some(f) = &t.voilure_fixe else { continue };
        let (v, av): (&mut Vol, &mut Avion) = (vol, avion);
        // Réacteurs : ils s'entendent en vol et au sol, une fois par seconde.
        let bruit = tick.0.is_multiple_of(super::PERIODE) && t.portee_bruit > 0.0;
        if bruit && matches!(v.phase, PhaseVol::Taxi | PhaseVol::Roulage) {
            bruits.write(BruitRotor { de: v.pos, portee: t.portee_bruit });
        }
        if v.phase == PhaseVol::Taxi {
            rouler_au_sol(a.numero, v, av, reservoir, t, f);
            continue;
        }
        // Roulage : accélération constante, de 0 à la vitesse de décollage sur la longueur de roulage.
        let acc = f.vitesse_min * f.vitesse_min / (2.0 * f.roulage);
        if v.phase == PhaseVol::Roulage {
            let sens = match av.roulage {
                Some(r) => r,
                None => {
                    // Il vient de toucher la piste.
                    av.roulage = Some(Roulage::Atterrissage);
                    av.vitesse = f.vitesse_min;
                    Roulage::Atterrissage
                }
            };
            // À sec au décollage : il s'arrête là, sur la piste.
            if sens == Roulage::Decollage && reservoir.0 <= 0.0 {
                info!(numero = a.numero, "avion : à sec au décollage, arrêté sur la piste");
                v.phase = PhaseVol::Pose;
                av.roulage = None;
                av.vitesse = 0.0;
                **ordre = OrdreVol::Tenir;
                continue;
            }
            av.vitesse = match sens {
                Roulage::Decollage => av.vitesse + acc * DT,
                Roulage::Atterrissage => (av.vitesse - acc * DT).max(0.0),
            };
            v.pos = v.pos.offset([v.cap.cos() * av.vitesse * DT, v.cap.sin() * av.vitesse * DT]);
            reservoir.0 = (reservoir.0 - t.consommation * DT).max(0.0);
            match sens {
                Roulage::Decollage if av.vitesse >= f.vitesse_min => {
                    v.phase = PhaseVol::Montee;
                    av.roulage = None;
                    // En l'air : il rend la piste.
                    av.piste = None;
                    info!(numero = a.numero, "avion : rotation");
                }
                Roulage::Atterrissage if av.vitesse <= 0.0 => {
                    // Arrêté sur la piste qu'il tient : il roulera vers un emplacement libre.
                    v.phase = PhaseVol::Pose;
                    av.roulage = None;
                    av.approche = None;
                    av.frappe = None;
                    av.destination = None;
                    **ordre = OrdreVol::Tenir;
                    info!(numero = a.numero, "avion posé");
                }
                _ => {}
            }
            continue;
        }
        // En vol : virage limité vers la direction voulue, vitesse vers la vitesse voulue.
        let voulue = v.vitesse[0].hypot(v.vitesse[1]);
        if voulue > 1e-3 {
            let cap_voulu = v.vitesse[1].atan2(v.vitesse[0]);
            let ecart =
                (cap_voulu - v.cap + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            v.cap += ecart.clamp(-f.virage * DT, f.virage * DT);
            let dv = (voulue - av.vitesse).clamp(-ACCELERATION * DT, ACCELERATION * DT);
            av.vitesse = (av.vitesse + dv).max(f.vitesse_min);
        }
        v.pos = v.pos.offset([v.cap.cos() * av.vitesse * DT, v.cap.sin() * av.vitesse * DT]);
        v.hauteur = (v.hauteur + v.vz * DT).clamp(0.0, t.hauteur_croisiere);
        if v.phase != PhaseVol::Panne {
            reservoir.0 = (reservoir.0 - t.consommation * DT).max(0.0);
        }
        if bruit {
            bruits.write(BruitRotor { de: v.pos, portee: t.portee_bruit });
        }
        // Largages : chaque bombe dont le point visé est à portée.
        if let (OrdreVol::Frapper { .. }, Some(fr), Some((b, n))) =
            (**ordre, &mut av.frappe, t.emport(emport.chargement))
            && let Some(tb) = catalogue.bombe(b)
        {
            if fr.sur_axe {
                axe::larguer(a.numero, (b, tb), v, fr, &mut emport.nombre, &mut largages);
            } else if emport.nombre == 0 && ecopage::ecoper(v, fr, n, tb) {
                emport.nombre = n;
                info!(numero = a.numero, "avion : écopage fait");
            }
        }
        // Une plateforme, ou un parachutiste, à l'aplomb de chaque point passé.
        if let (OrdreVol::Larguer { quoi, .. }, Some(fr)) = (**ordre, av.frappe.as_mut().filter(|fr| fr.sur_axe)) {
            match (quoi, t.largage, t.saut, cargaison.as_deref_mut()) {
                (Quoi::Fret, Some(l), _, Some(c)) => {
                    axe::larguer_fret(a.numero, &catalogue, v, fr, l, c, &mut plateformes);
                }
                (Quoi::Passagers, _, Some(s), _) => {
                    saut::larguer(a.numero, v, fr, s, (soute, &mut sauteurs), &mut sauts);
                }
                _ => {}
            }
        }
        if v.phase == PhaseVol::Panne {
            saut::ejecter(a.numero, t, v, &mut av.ejecte, &mut ejections);
        }
        if v.phase == PhaseVol::Panne && v.hauteur <= 0.0 {
            info!(numero = a.numero, "avion écrasé, {} à bord", soute.nombre());
            perdues.write_batch(soute.tous().map(|unite| Perdue { unite }));
            ecrases.write(Ecrase { numero: a.numero, genre: a.genre, pos: v.pos, cap: v.cap });
            commands.entity(*e).despawn();
        }
    }
}

/// Roulage au sol pendant un tick : vers l'étape visée, en ligne droite, à sa vitesse de
/// roulage ; il rend la piste en la quittant vers un emplacement ; arrivé, il s'arrête
/// (sur l'emplacement, à son cap). À sec, il s'arrête où il est.
fn rouler_au_sol(
    numero: u32,
    v: &mut Vol,
    av: &mut Avion,
    reservoir: &mut Reservoir,
    t: &TypeAeronef,
    f: &VoilureFixe,
) {
    let Some(mut tx) = av.taxi else {
        v.phase = PhaseVol::Pose;
        return;
    };
    if reservoir.0 <= 0.0 {
        info!(numero, "avion : à sec au roulage, arrêté");
        v.phase = PhaseVol::Pose;
        av.taxi = None;
        av.vitesse = 0.0;
        return;
    }
    reservoir.0 = (reservoir.0 - t.consommation * DT).max(0.0);
    let mut pas = f.vitesse_roulage * DT;
    av.vitesse = f.vitesse_roulage;
    while pas > 0.0 {
        let cible = tx.etapes[usize::from(tx.suivante)];
        let d = v.pos.vector_to(cible);
        let n = d[0].hypot(d[1]);
        if n > 1e-3 {
            v.cap = d[1].atan2(d[0]);
        }
        if n > pas {
            v.pos = v.pos.offset([d[0] / n * pas, d[1] / n * pas]);
            break;
        }
        v.pos = cible;
        pas -= n;
        tx.suivante += 1;
        if tx.suivante == 1 && tx.vers_emplacement {
            // Sorti sur l'axe vers son emplacement : il rend la piste.
            av.piste = None;
        }
        if tx.suivante >= tx.nombre {
            v.phase = PhaseVol::Pose;
            av.taxi = None;
            av.vitesse = 0.0;
            if let Some(c) = tx.cap {
                v.cap = c;
            }
            return;
        }
    }
    av.taxi = Some(tx);
}

crate::etat::format::sauver_struct!(Avion {
    vitesse,
    base,
    base_piste,
    roulage,
    approche,
    frappe,
    attente,
    emplacement,
    piste,
    demande,
    taxi,
    destination,
    bloque,
    porte_avions,
    finale_pont,
    ejecte
});
crate::etat::format::sauver_struct!(Approche { but, piste, seuil, axe, finale, arrivee });
crate::etat::format::sauver_struct!(Demande { piste, depuis, atterrissage });
crate::etat::format::sauver_struct!(Taxi { etapes, nombre, suivante, vers_emplacement, cap });

impl crate::etat::format::Sauver for Roulage {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.u8(match self {
            Roulage::Decollage => 0,
            Roulage::Atterrissage => 1,
        });
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        Ok(match r.u8()? {
            0 => Roulage::Decollage,
            1 => Roulage::Atterrissage,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}
