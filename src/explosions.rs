//! Explosions (G-05, B-02 ; P-27) : une explosion est un seul événement physique, quelle que soit
//! l'arme ; chaque domaine en applique l'effet sur ce qu'il possède.
//!
//! Un tir ([`Tir`]) vient d'une bombe larguée par un avion, d'un obus ou d'une roquette
//! ([`crate::frappes`]), ou d'une tête de M51 ([`crate::dissuasion`]). Il fixe l'explosion dès qu'il
//! part ([`Explosion`]) : point, tick de l'arrivée de l'arme, et sa **charge**, qui dit tout ce
//! qu'elle fait : le souffle toujours (rendement, hauteur, aux lois de `beta1_common::nucleaire` :
//! surpression de Brode à l'échelle W^⅓), et s'il y a lieu ses éclats, sa part incendiaire, son
//! éclair nucléaire (fluence). Une charge nucléaire y ajoute sa graine et la météo de son tick
//! ([`ExplosionNucleaire`]) : les clients en refont l'allumage. Chaque domaine lit sa partie.
//!
//! L'explosion est **annoncée** ([`Annonce`]) : les domaines qui ont un long calcul à faire le
//! lancent en tâche de fond, rendu au tick de l'explosion (A-12) : l'allumage de la végétation par
//! la fluence ([`crate::incendies::eclair`]), les dégâts et l'allumage des bâtiments
//! ([`crate::batiments::souffle`]). Au tick de l'explosion part l'**éclair** ([`Eclair`]), et chaque
//! domaine applique son effet dans [`Effets`] : le feu, les bâtiments, les humains
//! ([`crate::unites::explosions`] : souffle, éclats, éclair), les zombies
//! ([`crate::zombies::feu`] : souffle, éclair). Son bruit, à la portée de son arme, attire les
//! zombies ([`crate::zombies::chasse`]).
//!
//! Une explosion est **ponctuelle** : les explosions à venir sont gardées ([`AVenir`]), puis
//! oubliées. Seules restent dans l'état toute la partie celles qui marquent le sol : les
//! explosions nucléaires (sol roussi, ombres de l'éclair, [`Nucleaires`]), qui partent vers les
//! clients, qui en tirent l'éclair, le souffle, le nuage et leur propre allumage (C-07), et les
//! cratères des explosions au sol ([`Crateres`], B-05), qui coupent les chaussées
//! ([`crate::routes::coupures`]). Un instantané repris annonce de nouveau les explosions encore à
//! venir : leurs calculs sont relancés.
//!
//! Le souffle entame les barres de vie (véhicules, ponts) selon une même loi ([`perte`]).

use bevy::prelude::*;

use beta1_common::allumage;
use beta1_common::catalogue::{IMMOBILISE, Remise};
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};
use beta1_common::nucleaire::{CAL_CM2, PSI};
use beta1_common::protocol::{ExplosionNucleaire, NUCLEAIRES_MAX};
use beta1_common::rng::hash3;

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, Charge, Eclats, IdBombe};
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

/// Un tir : la bombe `bombe` (bombe, obus, roquette, missile, tête nucléaire) explose en `pos` au
/// tick `tick` (l'arrivée de l'arme, au moins le tick suivant).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Tir {
    /// Point d'impact, ou point zéro.
    pub pos: Pos,
    /// Arme, au catalogue des bombes.
    pub bombe: IdBombe,
    /// Tick de l'explosion.
    pub tick: u64,
    /// Identifiant du tir : le hasard de ses effets.
    pub id: u64,
}

/// Une explosion fixée (G-05) : un seul événement physique, quelle que soit l'arme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Explosion {
    /// Point d'impact, ou point zéro.
    pub pos: Pos,
    /// Tick de l'explosion.
    pub tick: u64,
    /// Identifiant : le hasard de ses effets.
    pub id: u64,
    /// Charge : ce que fait l'explosion (souffle, éclats, feu, éclair, bruit).
    pub charge: Charge,
    /// Loi du souffle et de l'éclair, tirée de la charge.
    pub loi: beta1_common::nucleaire::Explosion,
    /// Charge nucléaire : graine, météo et altitude de l'explosion, envoyées aux clients.
    pub nucleaire: Option<ExplosionNucleaire>,
}

impl Explosion {
    /// Fluence (cal/cm²) et surpression de crête (psi) en `p`, au sol.
    pub fn effets_en(&self, p: Pos) -> (f32, f32) {
        let d = self.pos.distance(p);
        let visibilite = self.nucleaire.map_or(20_000.0, |n| n.visibilite);
        (self.loi.fluence(self.loi.oblique(d), visibilite) / CAL_CM2, self.loi.surpression(d) / PSI)
    }

    /// Distance au sol (m) jusqu'où sa surpression atteint encore `psi`.
    pub fn portee(&self, psi: f32) -> f32 {
        self.loi.portee_surpression(psi * PSI)
    }

    /// Rayon du cratère qu'elle laisse (m) : gardé s'il couvre au moins une case de 2 m (B-05).
    pub fn cratere(&self) -> Option<f32> {
        self.charge.cratere.filter(|&r| r >= crate::tiles::terrain::CASE / 2.0)
    }

    /// Tiles que touche le disque de rayon `r` (m) autour d'elle.
    pub fn tiles(&self, r: f32) -> Vec<TileId> {
        let n = ((r + 500.0) / 1000.0).ceil() as i32;
        let mut v = Vec::new();
        for dj in -n..=n {
            for di in -n..=n {
                let t = TileId { ix: self.pos.tile.ix + di, iy: self.pos.tile.iy + dj };
                // Le point de la tile le plus proche (tile de 1 km centrée en local 0).
                let c = Pos { tile: t, local: [0.0; 2] }.vector_to(self.pos);
                if (c[0] - c[0].clamp(-500.0, 500.0)).hypot(c[1] - c[1].clamp(-500.0, 500.0)) <= r {
                    v.push(t);
                }
            }
        }
        v
    }
}

/// Une explosion est fixée, à un tick à venir (au tir, et de nouveau à la reprise d'un
/// instantané) : les calculs qu'elle demande se lancent.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Annonce(pub Explosion);

/// Une explosion a lieu à ce tick : ses effets s'en déduisent ([`Effets`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Eclair(pub Explosion);

/// Explosions à venir, par (tick, identifiant) ; oubliées une fois l'éclair parti.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct AVenir(pub Vec<Explosion>);

/// Explosions nucléaires de la partie, gardées toute la partie (G-05), envoyées aux clients.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Nucleaires(pub Vec<ExplosionNucleaire>);

/// Cratère d'une explosion au sol (B-05) : il reste jusqu'à ce que le génie le comble.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cratere {
    /// Centre.
    pub pos: Pos,
    /// Rayon (m).
    pub rayon: f32,
    /// Tick de l'explosion.
    pub tick: u64,
    /// Identifiant de l'explosion.
    pub id: u64,
}

/// Cratères de la partie, dans l'ordre des explosions.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Crateres(pub Vec<Cratere>);

impl Crateres {
    /// Un cratère a-t-il son centre sous `emprise` ?
    pub fn sous(&self, emprise: &Emprise) -> bool {
        self.0.iter().any(|c| emprise.contient(c.pos, 0.0))
    }
}

/// Une remise en état est bâtie (B-05) : ce qu'elle remet en état sous son emprise. Les cratères
/// sont comblés ici, les ponts réparés par le domaine des routes.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct RemiseFaite {
    /// Ce qu'elle remet en état.
    pub quoi: Remise,
    /// Son emprise.
    pub emprise: Emprise,
}

/// Un cratère comblé (B-05) : l'identifiant de son explosion.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Comble(pub u64);

/// Les comblements bâtis comblent les cratères dont le centre est sous leur emprise.
pub fn combler(
    mut lues: MessageReader<RemiseFaite>,
    mut crateres: ResMut<Crateres>,
    mut combles: MessageWriter<Comble>,
) {
    for r in lues.read().filter(|r| r.quoi == Remise::Cratere) {
        crateres.0.retain(|c| {
            let dedans = r.emprise.contient(c.pos, 0.0);
            if dedans {
                info!("cratère {} comblé", c.id);
                combles.write(Comble(c.id));
            }
            !dedans
        });
    }
}

/// Barre de vie (sur 255) qu'enlève une surpression de crête `psi` à ce qui a pour seuils
/// `[endommagé, détruit]` (véhicule immobilisé, pont endommagé) : rien sous la moitié du premier,
/// jusqu'à la moitié de la barre au premier, puis jusqu'au tout au second (en échelle
/// logarithmique).
pub fn perte(psi: f32, [s1, s2]: [f32; 2]) -> u8 {
    let entre = |a: f32, b: f32| (psi / a).ln() / (b / a).ln().max(1e-6);
    if psi < 0.5 * s1 {
        0
    } else if psi < s1 {
        (f32::from(IMMOBILISE) * entre(0.5 * s1, s1)).clamp(1.0, f32::from(IMMOBILISE - 1)) as u8
    } else if psi < s2 {
        (f32::from(IMMOBILISE) + 127.0 * entre(s1, s2)).clamp(f32::from(IMMOBILISE), 254.0) as u8
    } else {
        u8::MAX
    }
}

/// Empreinte des explosions à venir, des explosions nucléaires et des cratères, pour le hash d'état.
pub fn empreinte(mut h: u64, a_venir: &AVenir, nucleaires: &Nucleaires, crateres: &Crateres) -> u64 {
    use crate::determinisme::pos_bits;
    for x in &nucleaires.0 {
        h = hash3(h ^ pos_bits(x.pos), x.tick, x.graine);
        h = hash3(h, u64::from(x.kt.to_bits()) | u64::from(x.hauteur.to_bits()) << 32, u64::from(x.z.to_bits()));
    }
    for x in &a_venir.0 {
        h = hash3(h ^ pos_bits(x.pos), x.tick, x.id ^ u64::from(x.charge.rendement.to_bits()) << 32);
    }
    for c in &crateres.0 {
        h = hash3(h ^ pos_bits(c.pos), c.tick, c.id ^ u64::from(c.rayon.to_bits()) << 32);
    }
    h
}

/// Plugin des explosions.
pub struct ExplosionsPlugin;

impl Plugin for ExplosionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Nucleaires>()
            .init_resource::<AVenir>()
            .init_resource::<Crateres>()
            .add_message::<RemiseFaite>()
            .add_message::<Comble>()
            .add_message::<Tir>()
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
            .add_systems(FixedUpdate, exploser.in_set(Eclairs))
            .add_systems(FixedUpdate, combler.in_set(Phase::Nettoyage));
    }
}

/// Les tirs de ce tick : l'explosion est fixée et annoncée.
#[allow(clippy::too_many_arguments)]
fn tirer(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    catalogue: Res<Catalogue>,
    (horloge, meteo, donnees): (Res<Horloge>, Res<Meteo>, Res<Donnees>),
    mut lus: MessageReader<Tir>,
    mut a_venir: ResMut<AVenir>,
    mut nucleaires: ResMut<Nucleaires>,
    mut annonces: MessageWriter<Annonce>,
) {
    let graine_monde = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut tirs: Vec<Tir> = lus.read().copied().collect();
    if tirs.is_empty() {
        return;
    }
    // Dans l'ordre de leur explosion : rien ne dépend de l'ordre des messages.
    let cle = |t: &Tir| (t.tick, t.pos.tile, t.pos.local[0].to_bits(), t.pos.local[1].to_bits(), t.id);
    tirs.sort_by_key(cle);
    for tir in tirs {
        let Some(b) = catalogue.bombe(tir.bombe) else { continue };
        let quand = tir.tick.max(tick.0 + 1);
        let pied = tir.pos.normalized();
        let (charge, loi) = (b.charge, b.charge.loi());
        let nucleaire = match charge.nucleaire {
            false => None,
            true if nucleaires.0.len() >= NUCLEAIRES_MAX => {
                warn!("tir nucléaire refusé : {NUCLEAIRES_MAX} explosions déjà");
                continue;
            }
            true => {
                let m0 = meteo.au_point(pied, horloge.heure(quand));
                let (visibilite, humidite) = (m0.visibilite(), f32::from(m0.humidite));
                // Altitude de l'explosion : relief grossier au point zéro (celui du précalcul),
                // envoyée aux clients avec la graine et la météo : ils refont l'allumage à l'identique.
                let sol = crate::tiles::charger(donnees.0.as_deref(), pied.tile)
                    .ok()
                    .and_then(|t| t.altitude(allumage::point_grossier(pied.local)))
                    .unwrap_or(0.0);
                // Deux têtes au même tick : graines distinctes.
                let rang = nucleaires.0.iter().filter(|x| x.tick == quand).count() as u64;
                let x = ExplosionNucleaire {
                    pos: pied,
                    kt: loi.kt,
                    hauteur: loi.hauteur,
                    tick: quand,
                    graine: allumage::graine(graine_monde ^ rang, quand),
                    humide: allumage::humide(humidite),
                    visibilite,
                    z: sol + loi.hauteur,
                };
                info!(
                    "tir nucléaire : {} kt à {} m, explosion au tick {quand} ; visibilité {visibilite:.0} m",
                    loi.kt, loi.hauteur
                );
                nucleaires.0.push(x);
                Some(x)
            }
        };
        let x = Explosion { pos: pied, tick: quand, id: tir.id, charge, loi, nucleaire };
        let i = a_venir.0.partition_point(|y| (y.tick, y.id) <= (x.tick, x.id));
        a_venir.0.insert(i, x);
        annonces.write(Annonce(x));
    }
}

/// Instantané repris : les explosions encore à venir sont annoncées de nouveau (mêmes calculs :
/// ils ne dépendent que de l'explosion, du catalogue et des tiles). Le premier tick repris est
/// celui qui suit l'instantané : une explosion à ce tick-là est encore à venir.
fn reprendre(tick: Res<Tick>, a_venir: Res<AVenir>, mut annonces: MessageWriter<Annonce>, mut fait: Local<bool>) {
    if std::mem::replace(&mut *fait, true) {
        return;
    }
    for x in a_venir.0.iter().filter(|x| x.tick >= tick.0) {
        annonces.write(Annonce(*x));
    }
}

/// L'éclair des explosions de ce tick, dans l'ordre de leurs tirs ; elles sont oubliées, sauf
/// leur cratère.
fn exploser(
    tick: Res<Tick>,
    mut a_venir: ResMut<AVenir>,
    mut crateres: ResMut<Crateres>,
    mut eclairs: MessageWriter<Eclair>,
) {
    let n = a_venir.0.iter().take_while(|x| x.tick <= tick.0).count();
    for x in a_venir.0.drain(..n) {
        if let Some(n) = x.nucleaire {
            info!("explosion nucléaire au tick {} : {} kt à {} m", tick.0, n.kt, n.hauteur);
        }
        if let Some(rayon) = x.cratere() {
            crateres.0.push(Cratere { pos: x.pos, rayon, tick: tick.0, id: x.id });
        }
        eclairs.write(Eclair(x));
    }
}

/// Seuils par défaut des victimes, sans règles de santé au catalogue : (brûlure mortelle,
/// brûlure, souffle mortel, souffle grave, souffle léger, zombie enflammé) ; ordres de grandeur
/// de Glasstone et Dolan (chapitres VII et XII), à vérifier.
const SEUILS_VICTIMES: Seuils = Seuils {
    brulure_mortelle: 10.0,
    brulure: 4.0,
    souffle_mortel: 15.0,
    souffle_grave: 4.0,
    souffle_leger: 1.5,
    brulure_zombie: 6.0,
};

/// Seuils des victimes humaines (cal/cm², psi) et de l'enflammement des zombies (cal/cm²).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seuils {
    /// Fluence qui tue un humain exposé.
    pub brulure_mortelle: f32,
    /// Fluence qui le blesse gravement.
    pub brulure: f32,
    /// Surpression qui tue un humain.
    pub souffle_mortel: f32,
    /// Surpression qui le blesse gravement.
    pub souffle_grave: f32,
    /// Surpression qui le blesse légèrement : la distance de sécurité des tirs.
    pub souffle_leger: f32,
    /// Fluence qui enflamme un zombie exposé.
    pub brulure_zombie: f32,
}

/// Seuils des victimes : ceux des règles de santé du catalogue.
pub fn seuils_victimes(catalogue: &Catalogue) -> Seuils {
    catalogue.sante().map_or(SEUILS_VICTIMES, |r| Seuils {
        brulure_mortelle: r.brulure_mortelle,
        brulure: r.brulure_blessure,
        souffle_mortel: r.souffle_mortel,
        souffle_grave: r.souffle_blessure,
        souffle_leger: r.souffle_leger,
        brulure_zombie: r.brulure_zombie,
    })
}

// Instantané : les explosions à venir, et les explosions nucléaires, toutes, même à venir.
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
impl crate::sauvegarde::format::Sauver for beta1_common::nucleaire::Explosion {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        self.kt.ecrire(w);
        self.hauteur.ecrire(w);
        self.thermique.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let (kt, hauteur) = (f32::lire(r)?, f32::lire(r)?);
        Ok(beta1_common::nucleaire::Explosion { kt, hauteur, thermique: bool::lire(r)? })
    }
}
crate::sauvegarde::format::sauver_struct!(Explosion { pos, tick, id, charge, loi, nucleaire });
crate::sauvegarde::format::sauver_struct!(Charge {
    rendement,
    hauteur,
    bruit,
    eclats,
    incendiaire,
    cratere,
    nucleaire
});
crate::sauvegarde::format::sauver_struct!(Cratere { pos, rayon, tick, id });
crate::sauvegarde::format::sauver_newtype!(Crateres);
crate::sauvegarde::format::sauver_struct!(Eclats { rayon, tete });
crate::sauvegarde::format::sauver_newtype!(AVenir);
crate::sauvegarde::format::sauver_newtype!(Nucleaires);
