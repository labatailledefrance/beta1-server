//! Explosions (G-05, B-02 ; P-27) : une explosion est un seul événement physique, chaque domaine
//! en applique l'effet sur ce qu'il possède.
//!
//! Pour l'instant, les explosions nucléaires : un ASMP-A lâché par un avion ([`crate::frappes`]),
//! une tête de M51 ([`crate::dissuasion`]). Les bombes, obus, roquettes et missiles y viendront,
//! décrits par leur rendement (G-05).
//!
//! Un tir ([`TirNucleaire`]) fixe l'explosion dès qu'il part ([`ExplosionNucleaire`]) : point,
//! rendement, hauteur, tick de l'arrivée de l'arme, graine et météo, aux lois de
//! `beta1_common::nucleaire` (surpression de Brode, fluence). L'explosion est **annoncée**
//! ([`Annonce`]) : les domaines qui ont un long calcul à faire le lancent en tâche de fond, rendu
//! au tick de l'explosion (A-12) : l'allumage de la végétation par la fluence
//! ([`crate::incendies::eclair`]), l'état de chaque bâtiment sous le souffle
//! ([`crate::batiments::souffle`]). Au tick de l'explosion part l'**éclair** ([`Eclair`]), et
//! chaque domaine applique son effet dans [`Effets`] : le feu, les bâtiments, les humains
//! ([`crate::unites::explosions`]), les zombies ([`crate::zombies::feu`]).
//!
//! L'explosion reste dans l'état toute la partie ([`Nucleaires`]) et part vers les clients, qui
//! en tirent l'éclair, le souffle, le nuage et leur propre allumage (C-07). Un instantané repris
//! annonce de nouveau les explosions encore à venir : leurs calculs sont relancés.

use bevy::prelude::*;

use beta1_common::allumage;
use beta1_common::geo::Pos;
use beta1_common::nucleaire::{CAL_CM2, Explosion, PSI};
use beta1_common::protocol::{ExplosionNucleaire, NUCLEAIRES_MAX};

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::meteo::{Horloge, Meteo};
use crate::tiles::Donnees;

/// Les tirs de ce tick : les explosions sont fixées et annoncées.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tirs;

/// Les domaines lancent leurs calculs sur les explosions annoncées.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Annonces;

/// L'éclair des explosions de ce tick.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Eclairs;

/// Les domaines appliquent les effets des explosions de ce tick (après [`Eclairs`]).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Effets;

/// Un tir : l'explosion de `kt` kilotonnes à `hauteur` au-dessus de `pos`, au tick `tick`
/// (l'arrivée de l'arme, au moins le tick suivant).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct TirNucleaire {
    /// Point zéro.
    pub pos: Pos,
    /// Énergie (kt).
    pub kt: f32,
    /// Hauteur de l'explosion au-dessus du sol (m).
    pub hauteur: f32,
    /// Tick de l'explosion.
    pub tick: u64,
}

/// Une explosion est fixée, à un tick à venir (au tir, et de nouveau à la reprise d'un
/// instantané) : les calculs qu'elle demande se lancent.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Annonce(pub ExplosionNucleaire);

/// Une explosion a lieu à ce tick : ses effets s'en déduisent ([`Effets`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Eclair(pub ExplosionNucleaire);

/// Explosions de la partie, gardées toute la partie (G-05), envoyées aux clients.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Nucleaires(pub Vec<ExplosionNucleaire>);

/// Plugin des explosions.
pub struct ExplosionsPlugin;

impl Plugin for ExplosionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Nucleaires>()
            .add_message::<TirNucleaire>()
            .add_message::<Annonce>()
            .add_message::<Eclair>()
            .configure_sets(
                FixedUpdate,
                (Tirs, Annonces, Eclairs, Effets)
                    .chain()
                    .in_set(Phase::Combat)
                    .after(crate::frappes::Explosions)
                    .after(crate::dissuasion::Tirs),
            )
            .add_systems(FixedUpdate, (reprendre, tirer).chain().in_set(Tirs))
            .add_systems(FixedUpdate, exploser.in_set(Eclairs));
    }
}

/// Les tirs de ce tick : l'explosion est fixée et annoncée.
#[allow(clippy::too_many_arguments)]
fn tirer(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    donnees: Res<Donnees>,
    mut lus: MessageReader<TirNucleaire>,
    mut nucleaires: ResMut<Nucleaires>,
    mut annonces: MessageWriter<Annonce>,
) {
    let graine_monde = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut tirs: Vec<TirNucleaire> = lus.read().copied().collect();
    // Dans l'ordre de leur explosion : rien ne dépend de l'ordre des messages.
    tirs.sort_by(|a, b| {
        (a.tick, a.pos.tile, a.pos.local[0].to_bits(), a.pos.local[1].to_bits()).cmp(&(
            b.tick,
            b.pos.tile,
            b.pos.local[0].to_bits(),
            b.pos.local[1].to_bits(),
        ))
    });
    for tir in tirs {
        if nucleaires.0.len() >= NUCLEAIRES_MAX {
            warn!("tir nucléaire refusé : {NUCLEAIRES_MAX} explosions déjà");
            continue;
        }
        let quand = tir.tick.max(tick.0 + 1);
        let pied = tir.pos.normalized();
        let m0 = meteo.au_point(pied, horloge.heure(quand));
        let (visibilite, humidite) = (m0.visibilite(), f32::from(m0.humidite));
        // Altitude de l'explosion : relief grossier au point zéro (celui du précalcul), envoyée
        // aux clients avec la graine et la météo : ils refont l'allumage à l'identique.
        let sol = crate::tiles::charger(donnees.0.as_deref(), pied.tile)
            .ok()
            .and_then(|t| t.altitude(allumage::point_grossier(pied.local)))
            .unwrap_or(0.0);
        // Deux têtes au même tick : graines distinctes.
        let rang = nucleaires.0.iter().filter(|x| x.tick == quand).count() as u64;
        let explosion = ExplosionNucleaire {
            pos: pied,
            kt: tir.kt,
            hauteur: tir.hauteur,
            tick: quand,
            graine: allumage::graine(graine_monde ^ rang, quand),
            humide: allumage::humide(humidite),
            visibilite,
            z: sol + tir.hauteur,
        };
        info!(
            "tir nucléaire : {} kt à {} m, explosion au tick {quand} ; visibilité {visibilite:.0} m",
            tir.kt, tir.hauteur
        );
        nucleaires.0.push(explosion);
        annonces.write(Annonce(explosion));
    }
}

/// Instantané repris : les explosions encore à venir sont annoncées de nouveau (mêmes calculs :
/// ils ne dépendent que de l'explosion, du catalogue et des tiles). Le premier tick repris est
/// celui qui suit l'instantané : une explosion à ce tick-là est encore à venir.
fn reprendre(
    tick: Res<Tick>,
    nucleaires: Res<Nucleaires>,
    mut annonces: MessageWriter<Annonce>,
    mut fait: Local<bool>,
) {
    if std::mem::replace(&mut *fait, true) {
        return;
    }
    for x in nucleaires.0.iter().filter(|x| x.tick >= tick.0) {
        annonces.write(Annonce(*x));
    }
}

/// L'éclair des explosions de ce tick, dans l'ordre des tirs ; leur bruit porte loin : les zombies
/// des tiles actives qui l'entendent y vont.
fn exploser(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    nucleaires: Res<Nucleaires>,
    mut eclairs: MessageWriter<Eclair>,
    mut bruits: MessageWriter<crate::aeronefs::BruitRotor>,
) {
    for x in nucleaires.0.iter().filter(|x| x.tick == tick.0) {
        eclairs.write(Eclair(*x));
        let portee =
            catalogue.bombes().iter().filter_map(|b| b.nucleaire.as_ref().map(|_| b.portee_bruit)).fold(0.0, f32::max);
        bruits.write(crate::aeronefs::BruitRotor { de: x.pos, portee });
        info!("explosion nucléaire au tick {} : {} kt à {} m", tick.0, x.kt, x.hauteur);
    }
}

/// Fluence (cal/cm²) et surpression de crête (psi) d'une explosion en `p`, au sol.
pub fn effets_en(x: &ExplosionNucleaire, e: &Explosion, p: Pos) -> (f32, f32) {
    let d = x.pos.distance(p);
    (e.fluence(e.oblique(d), x.visibilite) / CAL_CM2, e.surpression(d) / PSI)
}

/// Seuils par défaut des victimes, sans règles de santé au catalogue : (brûlure mortelle,
/// brûlure, souffle mortel, souffle, zombie enflammé) ; ordres de grandeur de Glasstone et
/// Dolan (chapitres VII et XII), à vérifier.
const SEUILS_VICTIMES: [f32; 5] = [10.0, 4.0, 15.0, 4.0, 6.0];

/// Seuils des victimes : (brûlure mortelle, brûlure, souffle mortel, souffle, zombie enflammé),
/// en cal/cm² et en psi, ceux des règles de santé du catalogue.
pub fn seuils_victimes(catalogue: &Catalogue) -> [f32; 5] {
    catalogue.sante().map_or(SEUILS_VICTIMES, |r| {
        [r.brulure_mortelle, r.brulure_blessure, r.souffle_mortel, r.souffle_blessure, r.brulure_zombie]
    })
}

// Instantané : les explosions, toutes, même à venir.
impl crate::sauvegarde::format::Sauver for ExplosionNucleaire {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        self.pos.ecrire(w);
        for v in [self.kt, self.hauteur, self.humide, self.visibilite, self.z] {
            v.ecrire(w);
        }
        self.tick.ecrire(w);
        self.graine.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let pos = Pos::lire(r)?;
        let [kt, hauteur, humide, visibilite, z] =
            [f32::lire(r)?, f32::lire(r)?, f32::lire(r)?, f32::lire(r)?, f32::lire(r)?];
        Ok(ExplosionNucleaire { pos, kt, hauteur, humide, visibilite, z, tick: u64::lire(r)?, graine: u64::lire(r)? })
    }
}
crate::sauvegarde::format::sauver_newtype!(Nucleaires);
