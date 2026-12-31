//! Barre de vie des constructions bâties (CONSTRUCTIONS.md), en fin de phase Combat : le souffle
//! des explosions l'entame ([`souffler`]), selon les seuils de son type et la même loi que les
//! véhicules ; les zombies **en chasse** qu'elle arrête, ou qui passent dessus (A-05), la frappent
//! ([`frapper`]), sauf un fossé ou un talus ; le feu la vide ([`super::feu`]). Un zombie qui n'a ni vu d'humain ni reçu d'alerte n'y touche pas. À zéro, elle
//! est détruite avec ce qui est empilé dessus, et ses cases se rouvrent ([`detruire`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};

use super::{Construction, PERIODE, cases_fermees, rouvrir};
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::explosions::{Eclair, Effets, Explosion, Souffles, perte};
use crate::incendies::objets::Embrasement;
use crate::tiles::terrain::case;
use crate::tiles::{Bloquer, Debloquer, TileActive, TilesActives, autour};
use crate::zombies::{Etat, Zombies};

/// Une construction détruite, gardée le temps de son alerte ([`crate::alertes`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detruite {
    /// Numéro qu'elle avait.
    pub numero: u32,
    /// Où elle était.
    pub pos: Pos,
    /// Tick de sa destruction.
    pub tick: u64,
}

/// Constructions détruites depuis moins de [`crate::alertes::COMBAT`], dans l'ordre.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Detruites(pub Vec<Detruite>);

pub(super) fn inscrire(app: &mut App) {
    app.inscrire_ressource::<Detruites>("constructions.detruites")
        .inscrire_ressource::<super::feu::EnFeu>("constructions.en_feu");
    app.init_resource::<Detruites>()
        .init_resource::<super::feu::EnFeu>()
        .add_systems(FixedUpdate, souffler.in_set(Effets))
        .add_systems(FixedUpdate, super::feu::bruler.in_set(Embrasement::Constructions))
        .add_systems(
            FixedUpdate,
            (frapper, detruire)
                .chain()
                .in_set(Phase::Combat)
                .after(Embrasement::Constructions)
                .after(crate::zombies::chasse::Contacts),
        );
}

/// Le souffle des explosions de ce tick entame la barre de vie des constructions bâties.
fn souffler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    eclairs: MessageReader<Eclair>,
    mut constructions: Query<&mut Construction>,
) {
    let seuils = catalogue.constructions().iter().map(|t| 0.5 * t.solidite.seuils[0]);
    let Some(souffles) = Souffles::du_tick(eclairs, seuils) else { return };
    for mut c in constructions.iter_mut().filter(|c| c.batie() && souffles.atteignent(c.pos, 0.0)) {
        let Some(t) = catalogue.construction(c.genre) else { continue };
        let recue = |x| u32::from(perte(Explosion::effets_en(x, c.pos).1, t.solidite.seuils));
        let perdu: u32 = souffles.explosions.iter().map(recue).sum();
        if perdu > 0 {
            c.vie -= perdu as f32 / f32::from(u8::MAX);
            c.attaquee = tick.0;
        }
    }
}

/// Une fois par seconde, chaque zombie en chasse qui n'avance plus, une construction devant lui à
/// portée de bras, la frappe, et celui qui la franchit l'écrase : elle perd ses `coups`.
fn frapper(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<(&TileActive, &Zombies)>,
    mut constructions: Query<&mut Construction>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    // Case fermée frappée → les zombies qui la frappent : (position, coups).
    let mut frappees: BTreeMap<(TileId, usize), Vec<(Pos, f32)>> = BTreeMap::new();
    for &e in actives.0.values() {
        let Ok((tile, z)) = tiles.get(e) else { continue };
        for x in z.liste.iter().filter(|x| x.etat == Etat::Chasse) {
            let Some(tz) = catalogue.zombies().get(usize::from(x.genre.0)) else { continue };
            // Dessus, ou dans des barbelés.
            let sous = case(x.local).filter(|k| tile.terrain.fermees.contains_key(&(*k as u32)));
            if let Some(k) = sous {
                frappees.entry((tile.id, k)).or_default().push((Pos { tile: tile.id, local: x.local }, tz.coups));
                continue;
            }
            // Bloqué : moins vite qu'en errance.
            if x.vitesse[0].hypot(x.vitesse[1]) >= tz.vitesse_errance {
                continue;
            }
            let pos = Pos { tile: tile.id, local: x.local };
            let v = pos.vector_to(x.but);
            let d = v[0].hypot(v[1]);
            if d <= tz.rayon_contact {
                continue;
            }
            let devant = pos.offset([v[0] / d * tz.rayon_contact, v[1] / d * tz.rayon_contact]).normalized();
            let Some(k) = case(devant.local) else { continue };
            let fermee = |t: &TileActive| t.terrain.fermees.contains_key(&(k as u32));
            if actives.0.get(&devant.tile).and_then(|&e| tiles.get(e).ok()).is_some_and(|(t, _)| fermee(t)) {
                frappees.entry((devant.tile, k)).or_default().push((pos, tz.coups));
            }
        }
    }
    if frappees.is_empty() {
        return;
    }
    // Éléments au sol qui ferment chaque case frappée, par numéro croissant ; aucun ne déborde au-delà des tiles voisines de
    // la sienne : les milliers d'autres, dans des bases où personne ne frappe, ne se mesurent pas.
    let touchees: BTreeSet<TileId> = frappees.keys().flat_map(|k| autour(k.0)).collect();
    let au_sol = |c: &Mut<Construction>| c.batie() && c.niveau == 0 && touchees.contains(&c.pos.tile);
    let mut liste: Vec<Mut<Construction>> = constructions.iter_mut().filter(au_sol).collect();
    liste.sort_unstable_by_key(|c| c.numero);
    let mut murs: BTreeMap<(TileId, usize), Vec<(usize, Emprise)>> = BTreeMap::new();
    for (rang, c) in liste.iter().enumerate() {
        // Des poings n'entament pas la terre d'un fossé ou d'un talus.
        let Some(t) = catalogue.construction(c.genre).filter(|t| t.terrassement.is_none()) else { continue };
        for cle in cases_fermees(c, t).map(|x| x.1).unwrap_or_default() {
            if frappees.contains_key(&cle) {
                murs.entry(cle).or_default().push((rang, Emprise::de(t, c.pos, c.cap)));
            }
        }
    }
    for (cle, zombies) in &frappees {
        let Some(murs) = murs.get(cle) else { continue };
        for (pos, coups) in zombies {
            // Le plus proche d'eux ; à égalité, le premier numéro.
            let proche = murs.iter().min_by(|a, b| a.1.distance(*pos).total_cmp(&b.1.distance(*pos)));
            let Some(c) = proche.and_then(|m| liste.get_mut(m.0)) else { continue };
            let points = catalogue.construction(c.genre).map_or(1.0, |t| t.solidite.points);
            c.vie -= coups / points;
            c.attaquee = tick.0;
        }
    }
}

/// Les constructions dont la barre de vie est vide disparaissent, avec ce qui est empilé dessus ;
/// leurs cases se rouvrent. Les destructions trop anciennes pour une alerte sont oubliées.
fn detruire(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    constructions: Query<(Entity, &Construction)>,
    mut detruites: ResMut<Detruites>,
    (mut debloquer, mut bloquer): (MessageWriter<Debloquer>, MessageWriter<Bloquer>),
    mut commands: Commands,
) {
    let recente = |d: &Detruite| d.tick + crate::alertes::COMBAT > tick.0;
    if !detruites.0.iter().all(recente) {
        detruites.0.retain(recente);
    }
    let vides: Vec<&Construction> = constructions.iter().map(|x| x.1).filter(|c| c.batie() && c.vie <= 0.0).collect();
    if vides.is_empty() {
        return;
    }
    let tombe = |c: &Construction| vides.iter().any(|v| c.niveau >= v.niveau && c.empilee_avec(v));
    let (mut tombees, restent): (Vec<_>, Vec<_>) = constructions.iter().partition(|(_, c)| tombe(c));
    tombees.sort_unstable_by_key(|(_, c)| c.numero);
    for &(e, c) in &tombees {
        info!(numero = c.numero, "construction détruite, niveau {}", c.niveau);
        detruites.0.push(Detruite { numero: c.numero, pos: c.pos, tick: tick.0 });
        commands.entity(e).despawn();
    }
    let parties: Vec<Construction> = tombees.iter().filter(|(_, c)| c.batie()).map(|(_, c)| (*c).clone()).collect();
    rouvrir(&catalogue, &parties, restent.iter().map(|x| x.1), &mut debloquer, &mut bloquer);
}

crate::etat::format::sauver_struct!(Detruite { numero, pos, tick });
crate::etat::format::sauver_newtype!(Detruites);
