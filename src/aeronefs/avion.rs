//! Avions (voilure fixe) : piste, roulage, virages, attente, axe de frappe, approche.
//!
//! Un avion ne se pose pas n'importe où et ne tient pas en l'air sur place :
//!
//! - **décollage** : posé, un ordre qui le fait voler le place au seuil de la
//!   piste en dur la plus proche, **face au vent** réel (A-11), et il roule en
//!   accélérant jusqu'à sa vitesse de décollage (le roulage au parking n'est pas
//!   simulé) ;
//! - **en vol**, il vise un point et tourne vers lui à son taux de virage, à
//!   vitesse constante ; `Tenir` : il tourne en rond (attente) là où il est ;
//! - **axe de frappe** (D-02) : il rejoint un point d'entrée en amont de l'axe,
//!   le suit, et largue chaque bombe quand son point visé est à portée de largage ;
//!   la bombe, guidée, vole seule jusqu'au point ([`crate::frappes`]). Toutes
//!   larguées, il rentre se poser d'où il est parti ;
//! - **atterrissage** : sur la piste en dur la plus proche du point demandé, face
//!   au vent : point d'approche finale à [`FINALE`] dans l'axe, descente régulière
//!   jusqu'au seuil, puis roulage en freinant jusqu'à l'arrêt.
//!
//! Panne sèche : il plane droit devant lui et s'écrase (l'éjection du pilote
//! n'est pas simulée).

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::PhaseVol;

use super::{Aeronef, Emport, OrdreVol, Reservoir, Vol, autour, vers};
use crate::app::Tick;
use crate::catalogue::{Catalogue, IdBombe, TypeAeronef, VoilureFixe};
use crate::frappes::Largage;
use crate::meteo::{Horloge, Meteo};
use crate::tiles::terrain::Piste;
use crate::tiles::{ActiverTile, TileActive, TilesActives};
use crate::zombies::DT;

/// Distance du point d'approche finale au seuil de piste (m).
pub const FINALE: f32 = 10_000.0;
/// Hauteur au point d'approche finale (m) : pente d'environ 3°.
pub const HAUTEUR_FINALE: f32 = 520.0;
/// Le point d'approche finale (ou le point d'entrée de l'axe) est atteint à moins de cela (m).
const ATTEINT: f32 = 1500.0;
/// Écart latéral à l'axe de la piste au-delà duquel l'approche est reprise (m).
const REMISE_DE_GAZ: f32 = 400.0;
/// Visée en avant de l'avion sur un axe (piste ou frappe) (m).
const VISEE: f32 = 2500.0;
/// Le point d'entrée de l'axe de frappe est à cela en amont du premier point visé, en plus de la portée de largage (m).
const ENTREE: f32 = 6000.0;
/// Une piste à plus de cela d'un avion posé n'est pas la sienne (m).
const PISTE_PROCHE: f32 = 3000.0;
/// Posé à moins de cela du point demandé, il ne redécolle pas (m).
const DEJA_LA: f32 = 3000.0;
/// Rayon minimal de l'attente (m).
const RAYON_ATTENTE: f32 = 3000.0;
/// Accélération en vol quand la vitesse voulue change (m/s²).
const ACCELERATION: f32 = 5.0;
/// Réserve de carburant (part du réservoir) : sous elle, il rentre.
const RESERVE: f32 = 0.25;

/// Sens du roulage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// Seuil de la piste, où il touche.
    pub seuil: Pos,
    /// Sens de l'atterrissage (vecteur unitaire).
    pub axe: [f32; 2],
    /// Il est en finale, aligné.
    pub finale: bool,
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
    /// Milieu de la piste d'où il a décollé : il y rentre.
    pub base: Pos,
    /// Roulage en cours.
    pub roulage: Option<Roulage>,
    /// Approche en cours.
    pub approche: Option<Approche>,
    /// Axe de frappe en cours.
    pub frappe: Option<Frappe>,
    /// Centre de l'attente, quand il tient en vol.
    pub attente: Option<Pos>,
}

impl Avion {
    /// Avion posé en `pos`, sa base.
    pub fn pose(pos: Pos) -> Avion {
        Avion { vitesse: 0.0, base: pos, roulage: None, approche: None, frappe: None, attente: None }
    }
}

fn unitaire(v: [f32; 2]) -> [f32; 2] {
    let n = v[0].hypot(v[1]);
    if n < 1e-6 { [1.0, 0.0] } else { [v[0] / n, v[1] / n] }
}

fn scalaire(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// Marge sur la longueur de roulage : une piste doit faire au moins le roulage, plus 20 %.
pub const MARGE_PISTE: f32 = 1.2;

/// Piste en dur la plus proche de `p` dans les tiles actives autour de lui, longue d'au
/// moins `longueur` : (tile, piste).
pub fn piste_proche(
    actives: &TilesActives,
    tiles: &Query<&TileActive>,
    p: Pos,
    rayon: f32,
    longueur: f32,
) -> Option<(TileId, Piste)> {
    let mut meilleure: Option<(f32, TileId, Piste)> = None;
    for t in autour(p.tile) {
        let Some(tile) = actives.0.get(&t).and_then(|&e| tiles.get(e).ok()) else { continue };
        for piste in &tile.terrain.pistes {
            let d = p.distance(Pos { tile: t, local: piste.centre });
            if d <= rayon && piste.longueur >= longueur && meilleure.is_none_or(|(m, ..)| d < m) {
                meilleure = Some((d, t, *piste));
            }
        }
    }
    meilleure.map(|(_, t, piste)| (t, piste))
}

/// Sens de la piste face au vent (vecteur vers où va l'air) ; vent nul : le sens de son axe.
fn face_au_vent(piste: &Piste, vent: [f32; 2]) -> [f32; 2] {
    if scalaire(vent, piste.axe) > 0.0 { [-piste.axe[0], -piste.axe[1]] } else { piste.axe }
}

/// Seuil d'une piste parcourue dans le sens `axe` : son bout amont.
fn seuil(t: TileId, piste: &Piste, axe: [f32; 2]) -> Pos {
    let centre = Pos { tile: t, local: piste.centre };
    let d = piste.longueur / 2.0;
    centre.offset([-axe[0] * d, -axe[1] * d])
}

/// Décisions de vol des avions (phase Decision, après les hélicoptères).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn decider(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut avions: Query<(&Aeronef, &mut Vol, &mut Avion, &Reservoir, &Emport, &mut OrdreVol)>,
    mut activer: MessageWriter<ActiverTile>,
) {
    let heure = horloge.heure(tick.0);
    let mut liste: Vec<_> = avions.iter_mut().collect();
    liste.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, vol, avion, reservoir, emport, ordre) in &mut liste {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let Some(f) = &t.voilure_fixe else { continue };
        let (mut v, mut av, mut o) = (**vol, **avion, **ordre);
        v.vitesse = [0.0; 2];
        v.vz = 0.0;
        // Réserve : la patrouille ou la frappe s'arrête, il rentre.
        let en_l_air = matches!(v.phase, PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente);
        if en_l_air
            && matches!(o, OrdreVol::Patrouiller { .. } | OrdreVol::Frapper { .. })
            && reservoir.0 <= t.reservoir * RESERVE
        {
            info!("avion {} : réserve de carburant, il rentre", a.numero);
            o = OrdreVol::Poser { but: av.base };
        }
        // Frappe finie : il rentre.
        if let OrdreVol::Frapper { .. } = o
            && emport.0 == 0
            && v.phase != PhaseVol::Pose
        {
            info!("avion {} : bombes larguées, il rentre", a.numero);
            av.frappe = None;
            o = OrdreVol::Poser { but: av.base };
        }
        if reservoir.0 <= 0.0 && en_l_air {
            info!("avion {} : panne sèche", a.numero);
            v.phase = PhaseVol::Panne;
        }
        match v.phase {
            PhaseVol::Pose => {
                let veut_voler = match o {
                    OrdreVol::Poser { but } => v.pos.distance(but) > DEJA_LA,
                    OrdreVol::Patrouiller { .. } => reservoir.0 > t.reservoir * RESERVE,
                    OrdreVol::Frapper { .. } => emport.0 > 0 && reservoir.0 > t.reservoir * RESERVE,
                    OrdreVol::Tenir | OrdreVol::Debarquer => false,
                };
                if !veut_voler {
                    if o != OrdreVol::Debarquer {
                        o = OrdreVol::Tenir;
                    }
                } else if reservoir.0 <= 0.0 {
                    o = OrdreVol::Tenir;
                } else {
                    match piste_proche(&actives, &tiles, v.pos, PISTE_PROCHE, f.roulage * MARGE_PISTE) {
                        None => {
                            info!("avion {} : aucune piste en dur assez longue où décoller", a.numero);
                            o = OrdreVol::Tenir;
                        }
                        Some((tp, piste)) => {
                            let axe = face_au_vent(&piste, meteo.au_point(v.pos, heure).vent_ms());
                            v.pos = seuil(tp, &piste, axe);
                            v.cap = axe[1].atan2(axe[0]);
                            v.phase = PhaseVol::Roulage;
                            v.poser = None;
                            av = Avion {
                                roulage: Some(Roulage::Decollage),
                                base: Pos { tile: tp, local: piste.centre },
                                ..Avion::pose(v.pos)
                            };
                            info!(
                                "avion {} : décollage face au vent, cap {:.0}°",
                                a.numero,
                                (90.0 - v.cap.to_degrees()).rem_euclid(360.0)
                            );
                        }
                    }
                }
            }
            PhaseVol::Roulage => {}
            PhaseVol::Panne => {
                v.vz = -t.vitesse_verticale;
                v.vitesse = [v.cap.cos() * f.vitesse_min, v.cap.sin() * f.vitesse_min];
            }
            PhaseVol::Montee | PhaseVol::Croisiere | PhaseVol::Descente => {
                if o != OrdreVol::Tenir {
                    av.attente = None;
                }
                let (cible, vitesse, hauteur) = match o {
                    OrdreVol::Tenir | OrdreVol::Debarquer => {
                        let centre = *av.attente.get_or_insert(v.pos);
                        let r = (t.vitesse / f.virage * 1.5).max(RAYON_ATTENTE);
                        // Tangente au cercle, sens trigonométrique, ramenée vers le rayon.
                        let d = centre.vector_to(v.pos);
                        let angle = d[1].atan2(d[0]) + 0.5;
                        (centre.offset([r * angle.cos(), r * angle.sin()]), t.vitesse, t.hauteur_croisiere)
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
                    OrdreVol::Frapper { de, a: fin } => {
                        let portee =
                            t.emport.and_then(|(b, _)| catalogue.bombe(b)).map_or(5000.0, |b| b.portee_largage);
                        let fr = match av.frappe {
                            Some(x) if x.de == de && x.a == fin => x,
                            _ => {
                                // Axe dégénéré (un seul point) : dans le sens où il arrive.
                                let axe = if de.distance(fin) > 1.0 {
                                    unitaire(de.vector_to(fin))
                                } else {
                                    unitaire(v.pos.vector_to(de))
                                };
                                Frappe { de, a: fin, axe, total: emport.0, larguees: 0, sur_axe: false }
                            }
                        };
                        let mut fr = fr;
                        let entree = fr.entree(portee);
                        if !fr.sur_axe && v.pos.distance(entree) < ATTEINT {
                            fr.sur_axe = true;
                        }
                        let s = scalaire(fr.de.vector_to(v.pos), fr.axe);
                        // Au-delà du dernier point sans avoir tout largué : il refait un passage.
                        if fr.sur_axe && s > fr.de.distance(fr.a) + portee + ATTEINT {
                            fr.sur_axe = false;
                        }
                        av.frappe = Some(fr);
                        // Les tiles des points visés : lues avant l'arrivée des bombes.
                        let manquantes: std::collections::BTreeSet<TileId> = (fr.larguees..fr.total)
                            .flat_map(|k| autour(fr.vise(k).tile))
                            .filter(|x| !actives.0.contains_key(x))
                            .collect();
                        activer.write_batch(manquantes.into_iter().map(ActiverTile));
                        let cible = if fr.sur_axe {
                            fr.de.offset([fr.axe[0] * (s + VISEE), fr.axe[1] * (s + VISEE)])
                        } else {
                            entree
                        };
                        (cible, t.vitesse, t.hauteur_croisiere)
                    }
                    OrdreVol::Poser { but } => {
                        // Approche : choisie une fois par point demandé, sur une tile lue.
                        if av.approche.is_none_or(|x| x.but != but) {
                            av.approche = None;
                            match piste_proche(&actives, &tiles, but, PISTE_PROCHE * 3.0, f.roulage * MARGE_PISTE) {
                                Some((tp, piste)) => {
                                    let axe = face_au_vent(&piste, meteo.au_point(but, heure).vent_ms());
                                    av.approche =
                                        Some(Approche { but, seuil: seuil(tp, &piste, axe), axe, finale: false });
                                }
                                None if autour(but.tile).all(|x| actives.0.contains_key(&x)) => {
                                    info!(
                                        "avion {} : aucune piste en dur assez longue près du point, attente",
                                        a.numero
                                    );
                                    o = OrdreVol::Tenir;
                                }
                                None => {
                                    activer.write_batch(autour(but.tile).map(ActiverTile));
                                }
                            }
                        }
                        match &mut av.approche {
                            None => (but, t.vitesse, t.hauteur_croisiere),
                            Some(ap) => approcher(&mut v, ap, t, f),
                        }
                    }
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

/// Approche d'une piste : (point visé, vitesse, hauteur voulue) ; passe en finale, en
/// descente, et touche la piste au seuil.
fn approcher(v: &mut Vol, ap: &mut Approche, t: &TypeAeronef, f: &VoilureFixe) -> (Pos, f32, f32) {
    let faf = ap.seuil.offset([-ap.axe[0] * FINALE, -ap.axe[1] * FINALE]);
    let rel = ap.seuil.vector_to(v.pos);
    // s < 0 avant le seuil ; lateral : écart à l'axe.
    let s = scalaire(rel, ap.axe);
    let lateral = (rel[0] * ap.axe[1] - rel[1] * ap.axe[0]).abs();
    if !ap.finale && v.pos.distance(faf) < ATTEINT {
        ap.finale = true;
    }
    if ap.finale && lateral > REMISE_DE_GAZ && s > -FINALE / 2.0 {
        info!("approche manquée : remise des gaz");
        ap.finale = false;
    }
    if !ap.finale {
        v.phase = if v.phase == PhaseVol::Descente { PhaseVol::Croisiere } else { v.phase };
        // Descente vers la hauteur de finale dans les 30 derniers kilomètres.
        let h = if v.pos.distance(faf) < 30_000.0 { HAUTEUR_FINALE } else { t.hauteur_croisiere };
        return (faf, t.vitesse.min(f.vitesse_min * 2.0).max(f.vitesse_min), h);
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

/// Le vol des avions pendant un tick : roulage, virage, déplacement, carburant, largages.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn voler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut avions: Query<(Entity, &Aeronef, &mut Vol, &mut Avion, &mut Reservoir, &mut Emport, &mut OrdreVol)>,
    mut bruits: MessageWriter<super::BruitRotor>,
    mut largages: MessageWriter<Largage>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> = avions.iter_mut().collect();
    liste.sort_unstable_by_key(|(_, a, ..)| a.numero);
    for (e, a, vol, avion, reservoir, emport, ordre) in &mut liste {
        if vol.phase == PhaseVol::Pose {
            continue;
        }
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        let Some(f) = &t.voilure_fixe else { continue };
        let (v, av): (&mut Vol, &mut Avion) = (vol, avion);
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
                    info!("avion {} : rotation au tick {}", a.numero, tick.0);
                }
                Roulage::Atterrissage if av.vitesse <= 0.0 => {
                    v.phase = PhaseVol::Pose;
                    av.roulage = None;
                    av.approche = None;
                    av.frappe = None;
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
        if tick.0.is_multiple_of(super::PERIODE) && t.portee_bruit > 0.0 {
            bruits.write(super::BruitRotor { de: v.pos, portee: t.portee_bruit });
        }
        // Largages : chaque bombe dont le point visé est à portée.
        if let (OrdreVol::Frapper { .. }, Some(fr), Some((b, _))) = (**ordre, &mut av.frappe, t.emport)
            && fr.sur_axe
        {
            largage(a.numero, b, &catalogue, v, fr, &mut emport.0, &mut largages);
        }
        if v.phase == PhaseVol::Panne && v.hauteur <= 0.0 {
            info!("avion {} écrasé en panne sèche au tick {}", a.numero, tick.0);
            commands.entity(*e).despawn();
        }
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
        largages.write(Largage { aeronef: numero, bombe, de: v.pos, hauteur: v.hauteur, vise, rang: fr.larguees });
        fr.larguees += 1;
        *emport -= 1;
    }
}

crate::sauvegarde::format::sauver_struct!(Avion { vitesse, base, roulage, approche, frappe, attente });
crate::sauvegarde::format::sauver_struct!(Approche { but, seuil, axe, finale });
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
