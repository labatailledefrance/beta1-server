//! **Lances à incendie** (A-06, D-02) : une unité qui en a une combat le feu.
//!
//! - **Sans ordre**, à l'arrêt comme en marche, elle arrose les flammes les plus proches à portée de sa
//!   lance, végétation, bâtiment, construction ou dépôt, tant qu'il lui reste de l'eau. Une lance est une arme dont la
//!   munition est de l'eau : dotation, ravitaillement et alertes sont ceux des armes ([`super::combat`]).
//! - L'ordre [`Ordre::Eteindre`] l'envoie aux flammes les plus proches d'une zone, puis aux suivantes
//!   ([`combattre`]) ; plus rien n'y brûle, elle tient. À court d'eau, elle attend qu'on lui en apporte.
//! - Une équipe à pied, une échelle n'ont pas de citerne : leur lance, au bout de ses **tuyaux**, prend l'eau
//!   de l'engin arrêté le plus proche ([`alimenter`]). Envoyées éteindre, elles se placent entre lui et les
//!   flammes, à longueur de tuyaux ; il va plus loin, elles le suivent.
//!
//! Un coup est un litre ; une rafale part d'un jet, d'un seul [`Arrosage`].

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::RAYON_INCENDIE;

use super::combat::{self, EtatArme};
use super::{Dedans, Feu, Mobile, Ordre, TirEffectue, Tirs, Unite, choisir_corps, ecarter};
use crate::app::{DT, Phase, Tick, secondes};
use crate::batiments::{self, Degats, FeuxBatiments};
use crate::catalogue::{Catalogue, IdArme, IdUnite, TypeArme};
use crate::incendies::Incendies;
use crate::incendies::eau::Arrosage;
use crate::sante::Sante;
use crate::vehicules::Avaries;

/// Période du choix des flammes (ticks).
const PERIODE: u64 = secondes(1);
/// Où se placer, en part de la portée de la lance : assez près pour ne pas avoir à bouger sans cesse.
const PLACE: f32 = 0.7;
/// Une équipe qui suit son engin s'arrête à cette distance de lui, et ne bouge plus tant qu'il est à moins du
/// double (m).
const AUPRES: f32 = 12.0;
/// Part des tuyaux qu'on déroule pour se placer : le reste est du mou.
const DEROULES: f32 = 0.9;
/// À moins de cela de sa place (m), une équipe y est.
const ARRIVEE: f32 = 3.0;
/// Angle entre deux places voisines, vu des flammes (radians) : des équipes du même engin ne se gênent pas.
const EVENTAIL: f32 = 0.2;
/// Temps entre deux regards d'une lance qui n'a rien à arroser (s).
const REGARD: f32 = 0.5;

pub(super) fn brancher(app: &mut App) {
    app.add_systems(FixedUpdate, combattre.in_set(Phase::Decision).after(choisir_corps).before(ecarter)).add_systems(
        FixedUpdate,
        (alimenter, arroser).chain().in_set(Phase::Combat).in_set(Tirs).after(combat::arriver),
    );
}

/// La lance d'un type d'unité.
#[derive(Debug, Clone, Copy)]
pub(super) struct Lance<'a> {
    /// Son rang parmi les armes de l'unité.
    rang: usize,
    genre: IdArme,
    arme: &'a TypeArme,
}

impl Lance<'_> {
    /// Elle a sa propre citerne.
    fn citerne(&self) -> bool {
        self.arme.tuyaux == 0.0
    }

    /// Où va au bout de ses tuyaux l'équipe `numero`, qui est en `p`, pour les flammes d'une zone : `None`, elle y est.
    /// `engin` : le plus proche qui a de l'eau ; `flammes` : celles de la zone les plus proches de lui.
    fn place(&self, (numero, p): (u32, Pos), engin: Pos, flammes: Pos) -> Option<Pos> {
        let v = flammes.vector_to(engin);
        let (d, place) = (v[0].hypot(v[1]).max(1e-3), PLACE * self.arme.portee);
        if d - place > DEROULES * self.arme.tuyaux {
            // Trop loin du feu : elle suit son engin.
            let v = engin.vector_to(p);
            let d = v[0].hypot(v[1]);
            return (d > 2.0 * AUPRES).then(|| engin.offset(v.map(|x| x / d * AUPRES)).normalized());
        }
        let (s, c) = (((numero % 5) as f32 - 2.0) * EVENTAIL).sin_cos();
        let but = flammes.offset([(v[0] * c - v[1] * s) / d * place, (v[0] * s + v[1] * c) / d * place]);
        let y_est = p.distance(but) < ARRIVEE
            || p.distance(engin) <= self.arme.tuyaux && p.distance(flammes) <= self.arme.portee;
        (!y_est).then(|| but.normalized())
    }
}

/// La lance des unités du type `genre`, si elles en ont une.
pub(super) fn lance(catalogue: &Catalogue, genre: IdUnite) -> Option<Lance<'_>> {
    let armes = catalogue.unite(genre)?.armes.iter().enumerate();
    armes
        .filter_map(|(rang, d)| Some(Lance { rang, genre: d.arme, arme: catalogue.arme(d.arme)? }))
        .find(|l| l.arme.lance())
}

/// Il reste de l'eau à la lance d'une unité du type `genre`.
pub(super) fn a_de_l_eau(catalogue: &Catalogue, genre: IdUnite, feu: &Feu) -> bool {
    lance(catalogue, genre).and_then(|l| feu.armes.get(l.rang)).is_some_and(|e| e.restant() > 0)
}

/// Tout ce qui brûle.
#[derive(SystemParam)]
pub(super) struct Brasiers<'w> {
    incendies: Res<'w, Incendies>,
    feux: Res<'w, FeuxBatiments>,
    degats: Res<'w, Degats>,
}

impl Brasiers<'_> {
    /// Rien ne brûle nulle part.
    fn aucun(&self) -> bool {
        self.feux.en_feu == 0 && self.incendies.aucun()
    }

    /// Les flammes les plus proches de `p`, parmi celles à `rayon` m au plus de `centre`.
    fn plus_proche(&self, p: Pos, centre: Pos, rayon: f32) -> Option<Pos> {
        let flammes = self.incendies.plus_proche(p, centre, rayon);
        let mur = batiments::mur_en_feu(&self.feux, &self.degats, p, centre, rayon);
        flammes.into_iter().chain(mur).min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
    }
}

/// Une fois par seconde, où vont les unités qui ont l'ordre d'éteindre : aux flammes de la zone les plus
/// proches d'elles, à portée de lance ; déjà à portée, elles s'arrêtent et arrosent.
fn combattre(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    brasiers: Brasiers,
    mut unites: Query<(&Unite, &Mobile, &Feu, &mut Ordre)>,
) {
    if !tick.0.is_multiple_of(PERIODE) || !unites.iter().any(|(.., o)| matches!(o, Ordre::Eteindre { .. })) {
        return;
    }
    let mut engins: Vec<(u32, Pos)> = unites
        .iter()
        .filter(|(u, _, f, _)| {
            lance(&catalogue, u.genre).is_some_and(|l| l.citerne()) && a_de_l_eau(&catalogue, u.genre, f)
        })
        .map(|(u, m, ..)| (u.numero, m.pos))
        .collect();
    engins.sort_unstable_by_key(|x| x.0);
    let rayon = f32::from(RAYON_INCENDIE);
    for (u, m, feu, mut ordre) in &mut unites {
        let Ordre::Eteindre { zone, but } = *ordre else { continue };
        let Some(l) = lance(&catalogue, u.genre) else { continue };
        let nouveau = match brasiers.plus_proche(m.pos, zone, rayon) {
            None => Ordre::Tenir,
            Some(_) if !l.citerne() => {
                // Sans engin, elle attend.
                let engin = engins.iter().map(|x| x.1).filter(|e| e.distance(m.pos) <= rayon);
                let engin = engin.min_by(|a, b| a.distance(m.pos).total_cmp(&b.distance(m.pos)));
                let flammes = engin.and_then(|e| Some((e, brasiers.plus_proche(e, zone, rayon)?)));
                Ordre::Eteindre { zone, but: flammes.and_then(|(e, q)| l.place((u.numero, m.pos), e, q)) }
            }
            Some(_) if !a_de_l_eau(&catalogue, u.genre, feu) => Ordre::Eteindre { zone, but: None },
            Some(q) => {
                let v = q.vector_to(m.pos);
                let (d, place) = (v[0].hypot(v[1]), PLACE * l.arme.portee);
                // En route, elle va jusqu'à sa place ; arrêtée, elle ne repart que si rien n'est à portée.
                let arrivee = d <= if but.is_some() { place } else { l.arme.portee };
                let place = q.offset([v[0] / d.max(1e-3) * place, v[1] / d.max(1e-3) * place]);
                Ordre::Eteindre { zone, but: (!arrivee).then(|| place.normalized()) }
            }
        };
        if nouveau == Ordre::Tenir {
            info!(numero = u.numero, "unité : plus rien ne brûle dans sa zone");
        }
        if *ordre != nouveau {
            *ordre = nouveau;
        }
    }
}

/// Une fois par seconde, tant que quelque chose brûle, les lances sans citerne remplissent leurs tuyaux à l'engin
/// arrêté le plus proche, s'il est à leur longueur et s'il lui reste de l'eau ; par numéro croissant.
#[allow(clippy::type_complexity)]
fn alimenter(
    (tick, catalogue, avaries): (Res<Tick>, Res<Catalogue>, Res<Avaries>),
    brasiers: Brasiers,
    mut unites: Query<(&Unite, &Mobile, &mut Feu), Without<Dedans>>,
) {
    if !tick.0.is_multiple_of(PERIODE) || brasiers.aucun() {
        return;
    }
    // Lances arrêtées : numéro, place, litres (ceux d'un engin, ceux qui manquent à une équipe), arme.
    let (mut engins, mut equipes) = (Vec::new(), Vec::new());
    for (u, m, feu) in unites.iter().filter(|(u, m, _)| m.vitesse == [0.0; 2] && !avaries.detruit(u.numero)) {
        let Some(l) = lance(&catalogue, u.genre) else { continue };
        let Some(reste) = feu.armes.get(l.rang).map(|e| e.munitions[0]) else { continue };
        if l.citerne() {
            engins.push((u.numero, m.pos, reste, l.arme));
        } else {
            let plein = catalogue.unite(u.genre).map_or(0, |t| t.armes[l.rang].coups[0]);
            equipes.push((u.numero, m.pos, plein.saturating_sub(reste), l.arme));
        }
    }
    equipes.retain(|x| x.2 > 0);
    engins.sort_unstable_by_key(|x| x.0);
    equipes.sort_unstable_by_key(|x| x.0);
    let mut reglages: BTreeMap<u32, i64> = BTreeMap::new();
    for (numero, p, manque, arme) in equipes {
        let meme_eau = |x: &TypeArme| x.munitions[0].ressource == arme.munitions[0].ressource;
        let a_portee = engins.iter_mut().filter(|x| x.2 > 0 && meme_eau(x.3) && x.1.distance(p) <= arme.tuyaux);
        let Some(engin) = a_portee.min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p))) else { continue };
        let litres = manque.min(engin.2);
        engin.2 -= litres;
        *reglages.entry(engin.0).or_default() -= i64::from(litres);
        *reglages.entry(numero).or_default() += i64::from(litres);
    }
    if reglages.is_empty() {
        return;
    }
    for (u, _, mut feu) in &mut unites {
        let (Some(&n), Some(l)) = (reglages.get(&u.numero), lance(&catalogue, u.genre)) else { continue };
        if let Some(e) = feu.armes.get_mut(l.rang) {
            e.munitions[0] = (i64::from(e.munitions[0]) + n).max(0) as u32;
        }
    }
}

/// Un jet de la lance `l`, d'état `e`, depuis `de` : l'eau versée, si des flammes sont à portée.
fn jet(l: &Lance, e: &mut EtatArme, de: Pos, brasiers: &Brasiers) -> Option<(usize, Arrosage)> {
    let k = e.chargee()?;
    let extinction = l.arme.munitions.get(k)?.extinction?;
    let Some(pos) = brasiers.plus_proche(de, de, l.arme.portee) else {
        e.attente = REGARD;
        return None;
    };
    let litres = u32::from(l.arme.rafale[0]).min(e.munitions[k]);
    e.munitions[k] -= litres;
    e.total += u64::from(litres);
    e.attente += litres as f32 * l.arme.intervalle + l.arme.pause[0];
    Some((k, Arrosage { pos, litres: litres as f32, extinction }))
}

/// Les lances de ce tick, par numéro croissant ; une unité inapte ou entrée dans un bâtiment n'arrose pas.
#[allow(clippy::type_complexity)]
fn arroser(
    (catalogue, avaries): (Res<Catalogue>, Res<Avaries>),
    brasiers: Brasiers,
    mut unites: Query<(&Unite, &Mobile, &mut Feu, Option<&Sante>), Without<Dedans>>,
    mut arrosages: MessageWriter<Arrosage>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    if brasiers.aucun() {
        return;
    }
    let porteuses = unites.iter_mut().filter_map(|(u, m, feu, sante)| {
        let l = lance(&catalogue, u.genre).filter(|_| sante.is_none_or(Sante::peut_tirer))?;
        (!avaries.detruit(u.numero)).then_some((u.numero, l, m.pos, feu))
    });
    let mut porteuses: Vec<_> = porteuses.collect();
    porteuses.sort_unstable_by_key(|x| x.0);
    for (_, l, de, mut feu) in porteuses {
        let Some(mut e) = feu.armes.get(l.rang).copied() else { continue };
        e.attente = (e.attente - DT).max(-DT);
        let verse = if e.attente <= 0.0 { jet(&l, &mut e, de, &brasiers) } else { None };
        let Some((k, a)) = verse else {
            // Sa seule attente a avancé : rien à voir.
            feu.bypass_change_detection().armes[l.rang] = e;
            continue;
        };
        feu.armes[l.rang] = e;
        arrosages.write(a);
        tirs.write(TirEffectue {
            de,
            bruit: l.arme.portee_bruit,
            vers: a.pos,
            abat: false,
            arme: l.genre,
            munition: k as u8,
            hauteur: 0.0,
        });
    }
}
