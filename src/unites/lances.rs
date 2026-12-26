//! **Lances à incendie** (A-06, D-02) : une unité qui en a une combat le feu.
//!
//! - **Sans ordre**, à l'arrêt comme en marche, elle arrose les flammes les plus proches à portée de sa
//!   lance, végétation ou bâtiment, tant qu'il lui reste de l'eau. Une lance est une arme dont la
//!   munition est de l'eau : dotation, ravitaillement et alertes sont ceux des armes ([`super::combat`]).
//! - L'ordre [`Ordre::Eteindre`] l'envoie aux flammes les plus proches d'une zone, puis aux suivantes
//!   ([`combattre`]) ; plus rien n'y brûle, elle tient. À court d'eau, elle attend qu'on lui en apporte.
//!
//! Un coup est un litre ; une rafale part d'un jet, d'un seul [`Arrosage`].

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
/// Temps entre deux regards d'une lance qui n'a rien à arroser (s).
const REGARD: f32 = 0.5;

pub(super) fn brancher(app: &mut App) {
    app.add_systems(FixedUpdate, combattre.in_set(Phase::Decision).after(choisir_corps).before(ecarter))
        .add_systems(FixedUpdate, arroser.in_set(Phase::Combat).in_set(Tirs).after(combat::arriver));
}

/// La lance d'un type d'unité.
#[derive(Debug, Clone, Copy)]
pub(super) struct Lance<'a> {
    /// Son rang parmi les armes de l'unité.
    rang: usize,
    genre: IdArme,
    arme: &'a TypeArme,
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
        self.feux.en_feu == 0 && self.incendies.nb_en_feu() == 0
    }

    /// Les flammes les plus proches de `p`, parmi celles à `rayon` m au plus de `centre`.
    fn plus_proche(&self, p: Pos, centre: Pos, rayon: f32) -> Option<Pos> {
        let vegetation = self.incendies.plus_proche(p, centre, rayon);
        let mur = batiments::mur_en_feu(&self.feux, &self.degats, p, centre, rayon);
        vegetation.into_iter().chain(mur).min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
    }
}

/// Une fois par seconde, où vont les unités qui ont l'ordre d'éteindre : aux flammes de la zone les plus
/// proches d'elles, à portée de lance ; déjà à portée, elles s'arrêtent et arrosent.
fn combattre(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    brasiers: Brasiers,
    mut unites: Query<(&Unite, &Mobile, &Feu, &mut Ordre)>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    for (u, m, feu, mut ordre) in &mut unites {
        let Ordre::Eteindre { zone, but } = *ordre else { continue };
        let Some(l) = lance(&catalogue, u.genre) else { continue };
        let nouveau = match brasiers.plus_proche(m.pos, zone, f32::from(RAYON_INCENDIE)) {
            None => Ordre::Tenir,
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
