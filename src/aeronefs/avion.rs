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
//!   larguées, il rentre se poser d'où il est parti ;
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
//!   garde son rang d'arrivée.
//!
//! Panne sèche en vol : il plane droit devant lui et s'écrase (l'éjection du pilote
//! n'est pas simulée) ; à sec au sol, il s'arrête où il est (sur la piste, il la bloque).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::{self, RefPiste};
use beta1_common::protocol::PhaseVol;

use super::pont::{self, Appontage, SurPont};
use super::{Aeronef, BruitRotor, Emport, OrdreVol, Reservoir, Vol, autour, vers};
use crate::app::Tick;
use crate::catalogue::{Catalogue, Gabarit, IdBombe, IdConstruction, TypeAeronef, VoilureFixe};
use crate::constructions::Construction;
use crate::frappes::Largage;
use crate::meteo::{Horloge, Meteo};
use crate::navires::{Nage, Navire};
use crate::tiles::terrain::{Piste, Terrain, pistes_autour};
use crate::tiles::{ActiverTile, TileActive, TilesActives};
use crate::zombies::DT;

/// Distance du point d'approche finale au seuil de piste (m).
pub const FINALE: f32 = 10_000.0;
/// Hauteur au point d'approche finale (m) : pente d'environ 3°.
pub const HAUTEUR_FINALE: f32 = 520.0;
/// Le point d'approche finale (ou le point d'entrée de l'axe) est atteint à moins de cela (m).
const ATTEINT: f32 = 1500.0;
/// Appontage : distance du point d'approche, dans l'axe du porte-avions et derrière lui (m),
/// hauteur à ce point (m), et distance au milieu du navire sous laquelle il se pose (brins
/// d'arrêt).
const APPROCHE_PONT: f32 = 4000.0;
const HAUTEUR_APPROCHE_PONT: f32 = 300.0;
const ARRIVEE_PONT: f32 = 150.0;
/// Écart latéral à l'axe de la piste au-delà duquel l'approche est reprise (m).
const REMISE_DE_GAZ: f32 = 400.0;
/// Visée en avant de l'avion sur un axe (piste ou frappe) (m).
const VISEE: f32 = 2500.0;
/// Le point d'entrée de l'axe de frappe est à cela en amont du premier point visé, en plus de la portée de largage (m).
const ENTREE: f32 = 6000.0;
/// Cosinus de l'écart de cap au-delà duquel il n'est pas aligné sur un axe de frappe (45°) :
/// il ne le prend pas à contre-sens.
const ALIGNE: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// Fret : une plateforme ne part qu'avec l'avion à moins de cela de l'axe (m), cap sur l'axe
/// à 20° près, et à moins d'un intervalle après son point ; sinon il refait un passage.
const ECART_LARGAGE: f32 = 150.0;
/// Cosinus de 20°.
const ALIGNE_LARGAGE: f32 = 0.94;
/// Posé à moins de cela du point demandé, il ne redécolle pas (m).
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

/// Axe de frappe en cours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frappe {
    /// Premier point visé.
    pub de: Pos,
    /// Dernier point visé.
    pub a: Pos,
    /// Sens de l'axe (vecteur unitaire).
    pub axe: [f32; 2],
    /// Bombes à larguer sur l'axe, au début.
    pub total: u16,
    /// Bombes déjà larguées.
    pub larguees: u16,
    /// Il suit l'axe (sinon, il va au point d'entrée).
    pub sur_axe: bool,
}

impl Frappe {
    /// Point visé par la bombe `k` : réparties régulièrement de `de` à `a`.
    pub fn vise(&self, k: u16) -> Pos {
        if self.total <= 1 {
            return self.de;
        }
        let f = f32::from(k) / f32::from(self.total - 1);
        let v = self.de.vector_to(self.a);
        self.de.offset([v[0] * f, v[1] * f])
    }
    /// Point d'entrée, en amont du premier point visé.
    pub fn entree(&self, portee_largage: f32) -> Pos {
        let d = portee_largage + ENTREE;
        self.de.offset([-self.axe[0] * d, -self.axe[1] * d])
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
    /// Il attend une piste bloquée par un avion posé dessus sans emplacement (alerte, D-04).
    pub bloque: bool,
    /// Porte-avions d'où il a été catapulté, ou sur lequel il est posé (numéro du navire) : il y
    /// rentre se poser.
    pub porte_avions: Option<u32>,
    /// En finale d'appontage, dans l'axe du porte-avions.
    pub finale_pont: bool,
}

impl Avion {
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

/// Cap d'un emplacement en radians depuis l'est.
pub fn cap_radians(cap: u8) -> f32 {
    f32::from(cap) / 256.0 * std::f32::consts::TAU
}

fn unitaire(v: [f32; 2]) -> [f32; 2] {
    let n = v[0].hypot(v[1]);
    if n < 1e-6 { [1.0, 0.0] } else { [v[0] / n, v[1] / n] }
}

fn scalaire(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// Terrain d'une tile active.
fn terrain<'a>(actives: &TilesActives, tiles: &'a Query<&TileActive>, t: TileId) -> Option<&'a Terrain> {
    actives.0.get(&t).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain)
}

/// Une piste, si sa tile est lue.
fn piste_de(actives: &TilesActives, tiles: &Query<&TileActive>, r: RefPiste) -> Option<Piste> {
    terrain(actives, tiles, r.tile).and_then(|x| x.pistes.get(usize::from(r.rang)).copied())
}

/// Ce que donne un ordre de se poser.
enum Validation {
    /// Tiles autour du point pas encore lues : il attend.
    Attente,
    /// Refusé : pourquoi.
    Refus(&'static str),
    /// Accepté : la piste désignée.
    Piste(RefPiste),
}

/// Ordre de se poser en `but` pour un avion qui roule `roulage` m : la piste assez longue la
/// plus proche du point, si elle a un emplacement libre qui l'accueille ([`piste::designee`]).
#[allow(clippy::too_many_arguments)]
fn valider(
    but: Pos,
    roulage: f32,
    gabarit: Gabarit,
    actives: &TilesActives,
    tiles: &Query<&TileActive>,
    emplacements: &[Emplacement],
    pris: &BTreeSet<u32>,
    activer: &mut MessageWriter<ActiverTile>,
) -> Validation {
    if !autour(but.tile).all(|x| actives.0.contains_key(&x)) {
        activer.write_batch(autour(but.tile).filter(|x| !actives.0.contains_key(x)).map(ActiverTile));
        return Validation::Attente;
    }
    let pistes = pistes_autour(but, |t| terrain(actives, tiles, t));
    let designee =
        piste::designee(pistes.iter().map(|(r, p)| (*r, p)), but, piste::RAYON_DESIGNATION, roulage * piste::MARGE);
    let Some(r) = designee else { return Validation::Refus("aucune piste en dur assez longue près du point") };
    if emplacements.iter().any(|e| e.piste == r && !pris.contains(&e.numero) && e.gabarit.accueille(gabarit)) {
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
/// la désigne : un avion détruit la rend.
pub fn controler(mut avions: Query<(&Aeronef, &Vol, &mut Avion)>) {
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
        match tenues.get(&d.piste) {
            None => {
                tenues.insert(d.piste, false);
                let av = &mut liste[k].2;
                av.piste = Some(d.piste);
                av.demande = None;
                info!("avion {} : piste accordée", liste[k].0.numero);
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

/// Décisions des avions (phase Decision, après le contrôle des pistes).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn decider(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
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
    mut activer: MessageWriter<ActiverTile>,
) {
    let heure = horloge.heure(tick.0);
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
        let mut voulues = BTreeSet::new();
        for (_, vol, _, _, _, ordre, _, sur_pont) in &liste {
            super::tiles_demandees(vol, ordre, sur_pont.0.is_some(), false, &mut voulues);
        }
        activer.write_batch(voulues.into_iter().map(ActiverTile));
    }
    for (a, vol, avion, reservoir, emport, ordre, cargaison, sur_pont) in &mut liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let Some(f) = &t.voilure_fixe else { continue };
        if f.embarque
            && porte_avions(a.numero, vol, avion, reservoir.0, emport, ordre, sur_pont, t, f, &ponts, &mut spots_pris)
        {
            continue;
        }
        // Plateformes à larguer : sa cargaison, en charges de plateforme.
        let a_larguer = match (t.largage, cargaison) {
            (Some(l), Some(c)) => plateformes(&catalogue, c, l.charge),
            _ => 0,
        };
        let (mut v, mut av, mut o) = (**vol, **avion, **ordre);
        v.vitesse = [0.0; 2];
        v.vz = 0.0;
        // Réserve : la patrouille ou la frappe s'arrête, il rentre (sans ordre à valider :
        // sans emplacement libre, il bloquera sa piste).
        let en_l_air = matches!(v.phase, PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente);
        if en_l_air
            && matches!(o, OrdreVol::Patrouiller { .. } | OrdreVol::Frapper { .. } | OrdreVol::Larguer { .. })
            && reservoir.0 <= t.reservoir * RESERVE
        {
            info!("avion {} : réserve de carburant, il rentre", a.numero);
            o = rentrer(&mut av);
        }
        // Frappe finie : il rentre.
        if let OrdreVol::Frapper { .. } = o
            && emport.nombre == 0
            && v.phase != PhaseVol::Pose
        {
            info!("avion {} : bombes larguées, il rentre", a.numero);
            av.frappe = None;
            o = rentrer(&mut av);
        }
        // Largage fini : il rentre.
        if let OrdreVol::Larguer { .. } = o
            && a_larguer == 0
            && v.phase != PhaseVol::Pose
        {
            info!("avion {} : fret largué, il rentre", a.numero);
            av.frappe = None;
            o = rentrer(&mut av);
        }
        if reservoir.0 <= 0.0 && en_l_air {
            info!("avion {} : panne sèche", a.numero);
            v.phase = PhaseVol::Panne;
        }
        // Ordre de se poser : accepté une fois, s'il reste un emplacement libre sur la piste.
        let mut attend_les_tiles = false;
        if let OrdreVol::Poser { but } = o
            && av.destination.is_none_or(|(b, _)| b != but)
            && !(v.phase == PhaseVol::Pose && v.pos.distance(but) <= DEJA_LA)
        {
            av.approche = None;
            av.destination = None;
            match valider(but, f.roulage, f.gabarit, &actives, &tiles, &emplacements, &pris, &mut activer) {
                Validation::Attente => attend_les_tiles = true,
                Validation::Refus(r) => {
                    info!("avion {} : ordre de se poser refusé, {r}", a.numero);
                    o = OrdreVol::Tenir;
                }
                Validation::Piste(r) => av.destination = Some((but, r)),
            }
        }
        match v.phase {
            PhaseVol::Pose => {
                let veut_voler = match o {
                    OrdreVol::Poser { but } => {
                        v.pos.distance(but) > DEJA_LA && av.destination.is_some_and(|(b, _)| b == but)
                    }
                    OrdreVol::Patrouiller { .. } => reservoir.0 > t.reservoir * RESERVE,
                    OrdreVol::Frapper { .. } => emport.nombre > 0 && reservoir.0 > t.reservoir * RESERVE,
                    OrdreVol::Larguer { .. } => a_larguer > 0 && reservoir.0 > t.reservoir * RESERVE,
                    // Un avion embarqué posé à terre décolle pour rejoindre son porte-avions.
                    OrdreVol::Apponter { .. } => f.embarque && reservoir.0 > t.reservoir * RESERVE,
                    OrdreVol::Tenir | OrdreVol::Debarquer => false,
                } && reservoir.0 > 0.0;
                if !veut_voler && !attend_les_tiles && o != OrdreVol::Debarquer {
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
                    |r| piste_de(&actives, &tiles, r),
                    |p| meteo.au_point(p, heure).vent_ms(),
                    &mut activer,
                );
            }
            PhaseVol::Roulage | PhaseVol::Taxi => {}
            PhaseVol::Panne => {
                v.vz = -t.vitesse_verticale;
                v.vitesse = [v.cap.cos() * f.vitesse_min, v.cap.sin() * f.vitesse_min];
            }
            PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente => {
                if o != OrdreVol::Tenir {
                    av.attente = None;
                }
                // Hors d'une approche, il ne tient ni n'attend de piste.
                if !matches!(o, OrdreVol::Poser { .. }) {
                    av.approche = None;
                    av.piste = None;
                    av.demande = None;
                }
                let (cible, vitesse, hauteur) = match o {
                    OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Apponter { .. } => {
                        let centre = *av.attente.get_or_insert(v.pos);
                        let r = (t.vitesse / f.virage * 1.5).max(RAYON_ATTENTE);
                        (cercle(centre, v.pos, r), t.vitesse, t.hauteur_croisiere)
                    }
                    OrdreVol::Patrouiller { circuit, depart } => {
                        if v.circuit != Some((circuit, depart)) {
                            v.circuit = Some((circuit, depart));
                            v.avance = depart;
                        }
                        let pas = t.vitesse * DT / circuit.longueur();
                        let visee = VISEE / circuit.longueur();
                        if v.pos.distance(circuit.point(v.avance + visee)) < VISEE * 1.2 {
                            v.avance += pas;
                        }
                        (circuit.point(v.avance + visee), t.vitesse, t.hauteur_croisiere)
                    }
                    OrdreVol::Frapper { de, a: fin } | OrdreVol::Larguer { de, a: fin } => {
                        // Fret : largué à l'aplomb de chaque point, à sa hauteur de largage.
                        let fret = matches!(o, OrdreVol::Larguer { .. });
                        let bombe = t.emport(emport.chargement).and_then(|(b, _)| catalogue.bombe(b));
                        let portee = if fret { 0.0 } else { bombe.map_or(5000.0, |b| b.portee_largage) };
                        // Missile à longue portée (ASMP-A) : il vole vers le point et tire dès
                        // qu'il est à portée, sans prendre d'axe.
                        let a_distance = !fret && bombe.is_some_and(|b| b.nucleaire.is_some());
                        let total = if fret { a_larguer } else { emport.nombre };
                        let hauteur = match t.largage {
                            Some(l) if fret => l.hauteur.min(t.hauteur_croisiere),
                            _ => t.hauteur_croisiere,
                        };
                        let fr = match av.frappe {
                            Some(x) if x.de == de && x.a == fin => x,
                            _ => {
                                // Axe dégénéré (un seul point) : dans le sens où il arrive.
                                let axe = if de.distance(fin) > 1.0 {
                                    unitaire(de.vector_to(fin))
                                } else {
                                    unitaire(v.pos.vector_to(de))
                                };
                                Frappe { de, a: fin, axe, total, larguees: 0, sur_axe: false }
                            }
                        };
                        let mut fr = fr;
                        if a_distance {
                            fr.sur_axe = v.pos.distance(de) <= portee;
                            fr.axe = unitaire(v.pos.vector_to(de));
                            av.frappe = Some(fr);
                            (de, t.vitesse, t.hauteur_croisiere)
                        } else {
                            let entree = fr.entree(portee);
                            let rel = fr.de.vector_to(v.pos);
                            let s = scalaire(rel, fr.axe);
                            // Il prend l'axe aligné dessus, dans le couloir d'entrée (en amont du
                            // premier point, près de l'axe) ; jamais à contre-sens.
                            let aligne = scalaire([v.cap.cos(), v.cap.sin()], fr.axe) >= ALIGNE;
                            let ecart = (rel[0] * fr.axe[1] - rel[1] * fr.axe[0]).abs();
                            if !fr.sur_axe && aligne && ecart < ATTEINT && s <= 0.0 && s >= -(portee + ENTREE + ATTEINT)
                            {
                                fr.sur_axe = true;
                            }
                            // Au-delà du dernier point sans avoir tout largué : il refait un passage.
                            if fr.sur_axe && s > fr.de.distance(fr.a) + portee + ATTEINT {
                                fr.sur_axe = false;
                            }
                            av.frappe = Some(fr);
                            // Les tiles des points visés : lues avant l'arrivée des bombes.
                            let manquantes: BTreeSet<TileId> = (fr.larguees..fr.total)
                                .flat_map(|k| autour(fr.vise(k).tile))
                                .filter(|x| !actives.0.contains_key(x))
                                .collect();
                            activer.write_batch(manquantes.into_iter().map(ActiverTile));
                            // À contre-sens près du point d'entrée : il va plus en amont, assez loin
                            // pour y faire demi-tour, puis revient vers le point d'entrée, aligné.
                            let rayon = t.vitesse / f.virage.max(1e-3);
                            let cible = if fr.sur_axe {
                                fr.de.offset([fr.axe[0] * (s + VISEE), fr.axe[1] * (s + VISEE)])
                            } else if !aligne && v.pos.distance(entree) < 3.0 * rayon {
                                entree.offset([-fr.axe[0] * 4.0 * rayon, -fr.axe[1] * 4.0 * rayon])
                            } else {
                                entree
                            };
                            (cible, t.vitesse, hauteur)
                        }
                    }
                    OrdreVol::Poser { but } => match av.destination.filter(|(b, _)| *b == but) {
                        // Ordre pas encore accepté (tiles à lire) : il va vers le point.
                        None => (but, t.vitesse, t.hauteur_croisiere),
                        Some((_, r)) => {
                            // Approche : choisie une fois par point demandé, sur une tile lue.
                            if av.approche.is_none_or(|x| x.but != but || x.piste != r) {
                                av.approche = None;
                                match piste_de(&actives, &tiles, r) {
                                    Some(p) => {
                                        let axe = p.face_au_vent(meteo.au_point(but, heure).vent_ms());
                                        av.approche = Some(Approche {
                                            but,
                                            piste: r,
                                            seuil: p.seuil(r.tile, axe),
                                            axe,
                                            finale: false,
                                            arrivee: None,
                                        });
                                    }
                                    None => {
                                        activer.write_batch(autour(r.tile).map(ActiverTile));
                                    }
                                }
                            }
                            match av.approche {
                                None => (but, t.vitesse, t.hauteur_croisiere),
                                Some(mut ap) => {
                                    let x = approcher(a.numero, &mut v, &mut av, &mut ap, t, f, tick.0);
                                    av.approche = Some(ap);
                                    x
                                }
                            }
                        }
                    },
                };
                v.vitesse = vers(v.pos, cible, vitesse);
                let n = v.vitesse[0].hypot(v.vitesse[1]);
                if n > 1e-3 && n < vitesse {
                    // `vers` ralentit près du but : un avion ne ralentit pas.
                    v.vitesse = [v.vitesse[0] / n * vitesse, v.vitesse[1] / n * vitesse];
                }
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
/// d'arrêt. Rend vrai s'il a décidé de ce tick, faux s'il suit la règle des pistes.
#[allow(clippy::too_many_arguments)]
fn porte_avions(
    numero: u32,
    vol: &mut Mut<Vol>,
    avion: &mut Mut<Avion>,
    reservoir: f32,
    emport: &Emport,
    ordre: &mut Mut<OrdreVol>,
    sur_pont: &mut Mut<SurPont>,
    t: &TypeAeronef,
    f: &VoilureFixe,
    ponts: &BTreeMap<u32, pont::Pont>,
    spots_pris: &mut BTreeSet<Appontage>,
) -> bool {
    let (mut v, mut av, mut o, mut sp) = (**vol, **avion, **ordre, **sur_pont);
    let en_l_air = matches!(v.phase, PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente);
    // À sec en l'air : la règle commune (panne sèche).
    if en_l_air && reservoir <= 0.0 {
        return false;
    }
    let decide = match (v.phase, sp.0) {
        // Posé sur le pont.
        (PhaseVol::Pose, Some(place)) => {
            av.porte_avions = Some(place.navire);
            let veut_voler = match o {
                OrdreVol::Patrouiller { .. } | OrdreVol::Poser { .. } => reservoir > t.reservoir * RESERVE,
                OrdreVol::Frapper { .. } => emport.nombre > 0 && reservoir > t.reservoir * RESERVE,
                OrdreVol::Apponter { navire } => navire != place.navire && reservoir > t.reservoir * RESERVE,
                OrdreVol::Tenir | OrdreVol::Debarquer | OrdreVol::Larguer { .. } => false,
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
                    info!("avion {numero} catapulté du navire {}", place.navire);
                }
                _ => {
                    if !veut_voler && o != OrdreVol::Tenir {
                        o = OrdreVol::Tenir;
                    }
                }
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
                sp.0 = p.libre(navire, spots_pris);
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
                info!("avion {numero} posé sur le pont du navire {navire}");
            } else {
                v.vitesse = vers(v.pos, cible, vitesse);
                let n = v.vitesse[0].hypot(v.vitesse[1]);
                if n > 1e-3 && n < vitesse {
                    v.vitesse = [v.vitesse[0] / n * vitesse, v.vitesse[1] / n * vitesse];
                }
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
    piste_de: impl Fn(RefPiste) -> Option<Piste>,
    vent: impl Fn(Pos) -> [f32; 2],
    activer: &mut MessageWriter<ActiverTile>,
) {
    match (av.emplacement, av.piste) {
        // Sur son emplacement : il demande la piste pour partir. Arrêté en chemin (à sec),
        // il le rejoint quand il a de nouveau du carburant.
        (Some(e), None) => {
            let x = emplacements.iter().find(|x| x.numero == e);
            av.demande = match x {
                Some(x) if veut_voler => {
                    Some(Demande { piste: x.piste, depuis: av.demande.map_or(tick, |d| d.depuis), atterrissage: false })
                }
                _ => None,
            };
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
            let sens = p.face_au_vent(vent(v.pos));
            let seuil = p.seuil(r.tile, sens);
            av.taxi = Some(Taxi::new(&[p.entree(r.tile, v.pos), seuil], false, None));
            av.emplacement = None;
            pris.remove(&e);
            av.base = p.milieu(r.tile);
            av.base_piste = Some(r);
            v.phase = PhaseVol::Taxi;
            info!("avion {numero} : quitte son emplacement {e} pour la piste");
        }
        // Sur la piste qu'il tient, sans emplacement.
        (None, Some(r)) => {
            let Some(p) = piste_de(r) else {
                activer.write_batch(autour(r.tile).map(ActiverTile));
                return;
            };
            if veut_voler {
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
                        "avion {numero} : décollage face au vent, cap {:.0}°",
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
                info!("avion {numero} : roule vers l'emplacement {}", x.numero);
            }
            // Sinon : il bloque la piste.
        }
        (None, None) => {}
    }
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
        info!("avion {numero} : approche manquée, remise des gaz");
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
        Option<&mut crate::logistique::Cargaison>,
    )>,
    mut bruits: MessageWriter<BruitRotor>,
    mut largages: MessageWriter<Largage>,
    mut plateformes: MessageWriter<crate::largages::PlateformeLarguee>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> = avions.iter_mut().collect();
    liste.sort_unstable_by_key(|(_, a, ..)| a.numero);
    for (e, a, vol, avion, reservoir, emport, ordre, cargaison) in &mut liste {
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
                info!("avion {} : à sec au décollage, arrêté sur la piste", a.numero);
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
                    info!("avion {} : rotation au tick {}", a.numero, tick.0);
                }
                Roulage::Atterrissage if av.vitesse <= 0.0 => {
                    // Arrêté sur la piste qu'il tient : il roulera vers un emplacement libre.
                    v.phase = PhaseVol::Pose;
                    av.roulage = None;
                    av.approche = None;
                    av.frappe = None;
                    av.destination = None;
                    **ordre = OrdreVol::Tenir;
                    info!("avion {} posé au tick {}", a.numero, tick.0);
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
        if let (OrdreVol::Frapper { .. }, Some(fr), Some((b, _))) =
            (**ordre, &mut av.frappe, t.emport(emport.chargement))
            && fr.sur_axe
        {
            largage(a.numero, b, &catalogue, v, fr, &mut emport.nombre, &mut largages);
        }
        // Fret : une plateforme à l'aplomb de chaque point passé.
        if let (OrdreVol::Larguer { .. }, Some(fr), Some(l), Some(c)) =
            (**ordre, &mut av.frappe, t.largage, cargaison.as_deref_mut())
            && fr.sur_axe
        {
            larguer_fret(a.numero, &catalogue, v, fr, l, c, &mut plateformes);
        }
        if v.phase == PhaseVol::Panne && v.hauteur <= 0.0 {
            info!("avion {} écrasé en panne sèche au tick {}", a.numero, tick.0);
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
        info!("avion {numero} : à sec au roulage, arrêté");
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

/// Part d'une plateforme qui ne compte pas : l'arrondi des chargements successifs (moins de
/// cent grammes) n'en ouvre pas une de plus.
pub const ARRONDI: f32 = 1e-5;

/// Plateformes qu'il faut pour larguer la cargaison `c`, une ressource par plateforme, au
/// plus `charge` kg chacune.
pub fn plateformes(catalogue: &Catalogue, c: &crate::logistique::Cargaison, charge: f32) -> u16 {
    let n: f32 = c
        .lots
        .iter()
        .filter(|(_, q)| *q > crate::logistique::VIDE)
        .map(|&(r, q)| {
            let masse = catalogue.ressource(r).map_or(0.0, |t| t.masse * q);
            (masse / charge.max(1.0) - ARRONDI).ceil().max(1.0)
        })
        .sum();
    n.min(f32::from(u16::MAX)) as u16
}

/// Largue une plateforme pour chaque point de l'axe que l'avion a passé, un tous les
/// `intervalle` mètres depuis le début de l'axe : la première ressource de sa cargaison,
/// jusqu'à la charge d'une plateforme.
fn larguer_fret(
    numero: u32,
    catalogue: &Catalogue,
    v: &Vol,
    fr: &mut Frappe,
    l: crate::catalogue::LargageFret,
    c: &mut crate::logistique::Cargaison,
    plateformes: &mut MessageWriter<crate::largages::PlateformeLarguee>,
) {
    while fr.larguees < fr.total {
        let d = f32::from(fr.larguees) * l.intervalle;
        let rel = fr.de.offset([fr.axe[0] * d, fr.axe[1] * d]).vector_to(v.pos);
        let passe = scalaire(rel, fr.axe);
        if passe < 0.0 {
            break;
        }
        // À l'aplomb du point seulement : trop loin de l'axe, mal aligné ou point dépassé, il
        // le manque et refera un passage.
        let ecart = (rel[0] * fr.axe[1] - rel[1] * fr.axe[0]).abs();
        let aligne = scalaire([v.cap.cos(), v.cap.sin()], fr.axe) >= ALIGNE_LARGAGE;
        if passe > l.intervalle || ecart > ECART_LARGAGE || !aligne {
            break;
        }
        let Some(&(r, q)) = c.lots.iter().find(|(_, q)| *q > crate::logistique::VIDE) else {
            fr.larguees = fr.total;
            break;
        };
        let masse = catalogue.ressource(r).map_or(0.0, |t| t.masse);
        let par_plateforme = if masse > 0.0 { l.charge / masse } else { q };
        let pris = c.retirer(r, if q <= par_plateforme * (1.0 + ARRONDI) { q } else { par_plateforme });
        plateformes.write(crate::largages::PlateformeLarguee {
            aeronef: numero,
            de: v.pos,
            hauteur: v.hauteur,
            cap: v.cap,
            ressource: r,
            quantite: pris,
            plateforme: l.plateforme,
            descente: l.descente,
            rang: fr.larguees,
        });
        fr.larguees += 1;
    }
}

/// Largue les bombes dont le point visé est à portée de largage, devant ou à côté de l'avion.
fn largage(
    numero: u32,
    bombe: IdBombe,
    catalogue: &Catalogue,
    v: &Vol,
    fr: &mut Frappe,
    emport: &mut u16,
    largages: &mut MessageWriter<Largage>,
) {
    let Some(tb) = catalogue.bombe(bombe) else { return };
    while *emport > 0 && fr.larguees < fr.total {
        let vise = fr.vise(fr.larguees);
        let rel = v.pos.vector_to(vise);
        if rel[0].hypot(rel[1]) > tb.portee_largage || scalaire(rel, fr.axe) < -tb.portee_largage / 2.0 {
            break;
        }
        largages.write(Largage {
            aeronef: numero,
            bombe,
            de: v.pos,
            hauteur: v.hauteur,
            vise,
            rang: fr.larguees,
            balistique: false,
        });
        fr.larguees += 1;
        *emport -= 1;
    }
}

crate::sauvegarde::format::sauver_struct!(Avion {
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
    finale_pont
});
crate::sauvegarde::format::sauver_struct!(Approche { but, piste, seuil, axe, finale, arrivee });
crate::sauvegarde::format::sauver_struct!(Demande { piste, depuis, atterrissage });
crate::sauvegarde::format::sauver_struct!(Taxi { etapes, nombre, suivante, vers_emplacement, cap });
crate::sauvegarde::format::sauver_struct!(Frappe { de, a, axe, total, larguees, sur_axe });

impl crate::sauvegarde::format::Sauver for Roulage {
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
