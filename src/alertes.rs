//! Alertes communes (D-04) : les mêmes pour tous les joueurs, sans résumé du front.
//!
//! Une fois par seconde, le plugin relève les unités au sol dont une arme est sous le
//! seuil « munitions basses » de son type (part de la dotation, comparée arme par arme)
//! et les véhicules dont le réservoir est sous le seuil « carburant bas » de leur
//! motorisation, et les avions qui attendent une piste bloquée par un avion posé dessus
//! sans emplacement (bases aériennes). Une alerte garde sa position et son tick d'apparition tant qu'elle
//! dure ; elle disparaît quand l'unité est ravitaillée (ou n'est plus). Le réseau envoie
//! la liste entière à tous les clients quand elle change ([`Alertes::version`]).
//!
//! **Unité attaquée** : une alerte par groupe au combat (un membre a tiré ou a été mordu depuis
//! moins de [`COMBAT`]), sur son membre de plus petit rang ; elle tombe [`COMBAT`] après le
//! dernier coup.
//!
//! Santé (A-17, A-18) : blessé grave, blessé psychique, débandade, usure au seuil de la
//! relève, malade sans soin, faim ou soif pressante (pas de vivres à portée).
//!
//! **Chantier bloqué** (CONSTRUCTIONS.md, 2026-12-13) : un chantier qui n'avance plus depuis
//! 2 min, ses bâtisseurs à pied d'œuvre (`C_BLOQUE`, posé par [`crate::constructions`]) ; le
//! numéro de l'alerte est celui du chantier (même suite que les unités).
//!
//! **Construction attaquée, construction détruite** (CONSTRUCTIONS.md) : endommagée, ou détruite,
//! depuis moins de [`COMBAT`] ; une alerte par tile et par genre, sur le plus petit numéro : un mur
//! de cent éléments ne noie pas les autres alertes.
//!
//! Elles se déduisent de l'état : ni dans le hash d'état, ni dans l'instantané (après une
//! reprise, elles réapparaissent à la première seconde, avec ce tick d'apparition).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{AlerteVue, C_BLOQUE, GenreAlerte, MAX_ALERTES};

use crate::aeronefs::Aeronef;
use crate::aeronefs::Vol;
use crate::aeronefs::avion::Avion;
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::constructions::vie::Detruites;
use crate::unites::{Feu, Mobile, Mordue, Unite};
use crate::vehicules::Carburant;

/// Période du relevé (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);
/// Un groupe reste « attaqué » ce temps après le dernier coup ou la dernière morsure (ticks) :
/// 30 s, plus long que les pauses entre deux rafales et qu'un rechargement.
pub const COMBAT: u64 = crate::app::secondes(30);

/// Alertes en cours, (unité, genre) strictement croissants, [`MAX_ALERTES`] au plus.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Alertes {
    /// Alertes.
    pub liste: Vec<AlerteVue>,
    /// Change avec la liste.
    pub version: u64,
}

/// Plugin des alertes.
pub struct AlertesPlugin;

impl Plugin for AlertesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Alertes>().add_systems(
            FixedUpdate,
            relever.in_set(Phase::Nettoyage).after(crate::unites::Deceder).after(crate::unites::Embarquements),
        );
    }
}

/// Ce que le relevé lit d'une unité.
type EtatAlerte = (
    &'static Unite,
    &'static Mobile,
    Option<&'static Feu>,
    Option<&'static Carburant>,
    Option<&'static crate::sante::Sante>,
    Option<&'static Mordue>,
);

/// Alertes des constructions : chantiers bloqués, et par tile, la première construction attaquée et
/// la première détruite depuis moins de [`COMBAT`].
fn des_constructions<'a>(
    tick: u64,
    constructions: impl Iterator<Item = &'a Construction>,
    detruites: &Detruites,
) -> Vec<(u32, GenreAlerte, Pos)> {
    let mut v = Vec::new();
    let mut par_tile: BTreeMap<(TileId, GenreAlerte), (u32, Pos)> = BTreeMap::new();
    let mut premiere = |genre: GenreAlerte, numero: u32, pos: Pos| {
        let x = par_tile.entry((pos.tile, genre)).or_insert((numero, pos));
        if numero < x.0 {
            *x = (numero, pos);
        }
    };
    for c in constructions {
        if c.drapeaux & C_BLOQUE != 0 {
            v.push((c.numero, GenreAlerte::ChantierBloque, c.pos));
        }
        if c.attaquee > 0 && c.attaquee + COMBAT > tick {
            premiere(GenreAlerte::ConstructionAttaquee, c.numero, c.pos);
        }
    }
    for d in &detruites.0 {
        premiere(GenreAlerte::ConstructionDetruite, d.numero, d.pos);
    }
    v.extend(par_tile.into_iter().map(|((_, genre), (numero, pos))| (numero, genre, pos)));
    v
}

/// Relève les alertes, une fois par seconde.
fn relever(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: Query<EtatAlerte>,
    avions: Query<(&Aeronef, &Vol, &Avion)>,
    (constructions, detruites): (Query<&Construction>, Res<Detruites>),
    mut alertes: ResMut<Alertes>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> = unites.iter().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let avant = &alertes.liste;
    let deja = |numero: u32, genre: GenreAlerte| {
        avant.binary_search_by_key(&(numero, genre), |a| (a.unite, a.genre)).ok().map(|k| avant[k])
    };
    // Relevées par unité puis par avion (même suite de numéros), triées ensuite.
    let mut toutes = Vec::new();
    let regles = catalogue.sante().copied();
    // Groupes au combat : groupe → (rang, numéro, position) de son membre de plus petit rang.
    let mut combats: BTreeMap<u32, (u16, u32, Pos)> = Default::default();
    let t = tick.0;
    let recent = |dernier: u64| dernier + COMBAT > t;
    let mut ancres: BTreeMap<u32, (u16, u32, Pos)> = Default::default();
    for &(u, m, feu, _, _, mordue) in &liste {
        let a = ancres.entry(u.formation).or_insert((u.rang, u.numero, m.pos));
        if (u.rang, u.numero) < (a.0, a.1) {
            *a = (u.rang, u.numero, m.pos);
        }
        // Un tir indirect (mission de feu, à des kilomètres) ne met pas le groupe au combat.
        let dotations = catalogue.unite(u.genre).map(|t| t.armes.as_slice()).unwrap_or_default();
        let direct =
            |k: usize| dotations.get(k).and_then(|d| catalogue.arme(d.arme)).is_none_or(|a| a.indirect.is_none());
        let tire =
            feu.is_some_and(|f| f.armes.iter().enumerate().any(|(k, a)| a.total > 0 && recent(a.dernier) && direct(k)));
        if tire || mordue.is_some_and(|x| recent(x.depuis)) {
            combats.insert(u.formation, (0, 0, m.pos));
        }
    }
    for (g, c) in combats.iter_mut() {
        *c = ancres[g];
    }
    for (_, numero, pos) in combats.into_values() {
        let genre = GenreAlerte::Attaquee;
        toutes.push(deja(numero, genre).unwrap_or(AlerteVue { unite: numero, genre, pos, depuis: t }));
    }
    for (u, m, feu, carburant, sante, _) in liste {
        let Some(t) = catalogue.unite(u.genre) else { continue };
        let munitions = feu.is_some_and(|f| {
            t.armes.iter().zip(&f.armes).any(|(d, e)| (e.restant() as f32) < t.seuil_alerte * d.total() as f32)
        });
        let carburant = match (carburant, t.vehicule.as_ref()) {
            (Some(c), Some(v)) => c.litres < v.seuil_alerte * v.reservoir,
            _ => false,
        };
        let s = sante.zip(regles);
        let grave = sante.is_some_and(|s| matches!(s.blessure, crate::sante::Blessure::Grave { .. }));
        let psychique = sante.is_some_and(|s| s.psychique > 0.0);
        let debandade = sante.is_some_and(|s| s.debandade.is_some());
        let releve = s.is_some_and(|(s, r)| s.usure >= r.seuil_releve && s.psychique == 0.0);
        let malade = sante.is_some_and(|s| s.malade == Some(0));
        let vivres = s.is_some_and(|(s, r)| s.faim > r.seuil_besoins || s.soif > r.seuil_besoins);
        for (vrai, genre) in [
            (munitions, GenreAlerte::MunitionsBasses),
            (carburant, GenreAlerte::CarburantBas),
            (grave, GenreAlerte::BlesseGrave),
            (psychique, GenreAlerte::BlessePsychique),
            (debandade, GenreAlerte::Debandade),
            (releve, GenreAlerte::Releve),
            (malade, GenreAlerte::Malade),
            (vivres, GenreAlerte::Vivres),
        ] {
            if vrai {
                toutes.push(deja(u.numero, genre).unwrap_or(AlerteVue {
                    unite: u.numero,
                    genre,
                    pos: m.pos,
                    depuis: tick.0,
                }));
            }
        }
    }
    for (a, v, av) in &avions {
        if av.bloque {
            let genre = GenreAlerte::PisteBloquee;
            toutes.push(deja(a.numero, genre).unwrap_or(AlerteVue {
                unite: a.numero,
                genre,
                pos: v.pos,
                depuis: tick.0,
            }));
        }
    }
    for (unite, genre, pos) in des_constructions(tick.0, constructions.iter(), &detruites) {
        toutes.push(deja(unite, genre).unwrap_or(AlerteVue { unite, genre, pos, depuis: tick.0 }));
    }
    toutes.sort_unstable_by_key(|a| (a.unite, a.genre));
    toutes.truncate(MAX_ALERTES);
    let nouvelles = toutes;
    if nouvelles != alertes.liste {
        alertes.liste = nouvelles;
        alertes.version += 1;
    }
}
