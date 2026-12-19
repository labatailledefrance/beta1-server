//! Frappes (SYSTEMES, appuis-feux ; D-02) : bombes guidées en vol, puis explosions.
//!
//! Un avion largue une bombe ([`Largage`], phase Mouvement) ; guidée, elle vole
//! seule jusqu'à son point visé, à sa vitesse moyenne, et y explose au tick
//! calculé au largage, à sa précision près ([`Explosion`], phase Combat). Chaque
//! plugin y réagit pour ce qui le regarde : les zombies et les fantassins pris
//! dans le souffle, le bruit qui attire les zombies, le feu d'une bombe
//! incendiaire ([`crate::incendies`]).
//!
//! L'heure et le point d'impact ne dépendent que du largage : comme un message
//! programmé à une date fixe, il tombe au même tick quel que soit le nombre de threads.
//!
//! **Guidage** (JTAC) : une frappe dont le point visé est à portée de guidage d'un JTAC apte,
//! au sol, a la précision de sa bombe ; sans JTAC, son écart est plus grand
//! ([`crate::catalogue::TypeBombe::ecart_sans_guidage`]). Le JTAC ne déclenche rien : il rend
//! précises les frappes ordonnées par le joueur.
//!
//! Une arme **nucléaire** (ASMP-A, G-05) n'a pas d'explosion ordinaire : son tir fixe au
//! lancement celle de [`crate::explosions`] ([`crate::explosions::TirNucleaire`]), au tick de son
//! arrivée ; elle n'active pas les tiles de son point d'impact (le feu brûle dans les inertes).
//!
//! En vol, une bombe est une unité qu'on voit et qu'on suit : elle prend un numéro
//! dans la suite des unités, et sa position à chaque tick se déduit du largage
//! ([`BombeEnVol::position`]) : vol plané qui s'incline, puis piqué sur le point
//! d'impact. Elle ne reçoit pas d'ordre.

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::rng::{hash3, uniform};

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, IdBombe};
use crate::sante::Sante;
use crate::tiles::{ActiverTile, PERIODE_DEMANDE};
use crate::unites::{Mobile, ProchaineUnite, Unite};
use crate::zombies::DT;

/// Une bombe larguée par un aéronef (phase Mouvement), ou un obus tiré par une pièce
/// d'artillerie (phase Combat, avant [`Explosions`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Largage {
    /// Numéro de l'aéronef, ou de l'unité qui tire.
    pub aeronef: u32,
    /// Bombe.
    pub bombe: IdBombe,
    /// Point de largage, au sol sous l'aéronef.
    pub de: Pos,
    /// Hauteur de largage (m).
    pub hauteur: f32,
    /// Point visé.
    pub vise: Pos,
    /// Rang de la bombe sur l'axe de frappe, ou du coup de la pièce.
    pub rang: u16,
    /// Obus : trajectoire balistique depuis le sol ; sinon, bombe planante.
    pub balistique: bool,
}

/// Une bombe explose (phase Combat, dans [`Explosions`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Explosion {
    /// Point d'impact.
    pub pos: Pos,
    /// Bombe.
    pub bombe: IdBombe,
    /// Identifiant de l'explosion (hasard des effets).
    pub id: u64,
}

/// Une bombe en vol.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BombeEnVol {
    /// Tick de l'impact.
    pub impact: u64,
    /// Point d'impact.
    pub pos: Pos,
    /// Bombe.
    pub bombe: IdBombe,
    /// Identifiant : (tick du largage, aéronef, rang) mêlés.
    pub id: u64,
    /// Numéro, dans la suite des unités : le client la voit et la suit comme une unité.
    pub numero: u32,
    /// Numéro de l'aéronef qui l'a larguée.
    pub tireur: u32,
    /// Tick du largage.
    pub largage: u64,
    /// Point de largage, au sol sous l'aéronef.
    pub de: Pos,
    /// Hauteur de largage (m).
    pub hauteur: f32,
    /// Obus : trajectoire balistique depuis le sol.
    pub balistique: bool,
}

/// Vol au moins de cette durée d'une arme nucléaire (s) : une cible proche est atteinte en
/// cloche ; le précalcul de l'explosion s'y loge, sans que le tick l'attende.
const VOL_MIN_NUCLEAIRE: f32 = 30.0;

/// Pesanteur (m/s²), pour la flèche des obus.
const PESANTEUR: f32 = 9.81;

impl BombeEnVol {
    /// Position au sol, hauteur (m) et cap (radians) au tick `t` : elle glisse en
    /// ligne droite du point de largage au point d'impact, et sa hauteur suit
    /// h · (1 − s²) (s : part du vol écoulée), d'un vol presque à plat à un
    /// piqué final, comme une bombe planante guidée.
    ///
    /// Un obus suit une parabole : sa hauteur est g·τ·(T − τ)/2 (τ : temps écoulé, T : durée
    /// du vol), une flèche de g·T²/8 à mi-vol.
    pub fn position(&self, t: u64) -> (Pos, f32, f32) {
        let duree = self.impact.saturating_sub(self.largage).max(1) as f32;
        let s = (t.saturating_sub(self.largage) as f32 / duree).min(1.0);
        let v = self.de.vector_to(self.pos);
        let cap = if v == [0.0; 2] { 0.0 } else { v[1].atan2(v[0]) };
        let hauteur = if self.balistique {
            let (tau, total) = (s * duree * DT, duree * DT);
            PESANTEUR * tau * (total - tau) / 2.0
        } else {
            self.hauteur * (1.0 - s * s)
        };
        (self.de.offset([v[0] * s, v[1] * s]), hauteur, cap)
    }
}

/// Bombes en vol, triées par (tick d'impact, identifiant).
#[derive(Resource, Debug, Clone, Default)]
pub struct BombesEnVol(pub Vec<BombeEnVol>);

/// Bombes larguées et explosions depuis le démarrage.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bilan {
    /// Bombes larguées.
    pub larguees: u64,
    /// Explosions.
    pub explosions: u64,
}

/// Lancement des bombes et explosions : les effets se rangent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Explosions;

/// Plugin des frappes.
pub struct FrappesPlugin;

impl Plugin for FrappesPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<Largage>()
            .add_message::<Explosion>()
            .init_resource::<BombesEnVol>()
            .init_resource::<Bilan>()
            .add_systems(
                FixedUpdate,
                (lancer, exploser).chain().in_set(Phase::Combat).in_set(Explosions).after(crate::unites::Tirs),
            );
    }
}

/// Met en vol les bombes larguées : tick et point d'impact fixés dès le largage.
#[allow(clippy::too_many_arguments)]
fn lancer(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<Largage>,
    mut en_vol: ResMut<BombesEnVol>,
    mut bilan: ResMut<Bilan>,
    mut prochain: ResMut<ProchaineUnite>,
    mut activer: MessageWriter<ActiverTile>,
    guides: Query<(&Unite, &Mobile, Option<&Sante>)>,
    mut nucleaires: MessageWriter<crate::explosions::TirNucleaire>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut nouvelles = false;
    for l in lus.read() {
        let Some(b) = catalogue.bombe(l.bombe) else { continue };
        // Un JTAC apte, au sol, à portée de guidage du point visé.
        let guidee = guides.iter().any(|(u, m, sante)| {
            catalogue.unite(u.genre).is_some_and(|t| t.guidage > 0.0 && m.pos.distance(l.vise) <= t.guidage)
                && sante.is_none_or(Sante::peut_tirer)
        });
        let id = hash3(graine ^ tick.0, u64::from(l.aeronef), u64::from(l.rang));
        // Vol : distance oblique à la vitesse moyenne ; impact à la précision près.
        let d = l.de.distance(l.vise).hypot(l.hauteur);
        // Obus : la tile de l'impact s'active, à temps (le vol dure plus que l'activation).
        if l.balistique {
            activer.write(ActiverTile(l.vise.tile));
        }
        let mut ticks = (d / b.vitesse / DT).ceil().max(1.0) as u64;
        if b.nucleaire.is_some() {
            ticks = ticks.max((VOL_MIN_NUCLEAIRE / DT) as u64);
        }
        let angle = uniform(id) * std::f32::consts::TAU;
        let ecart = if guidee { b.precision } else { b.ecart_sans_guidage } * uniform(hash3(id, 1, 0)).sqrt();
        let pos = l.vise.offset([ecart * angle.cos(), ecart * angle.sin()]);
        let numero = prochain.0;
        prochain.0 += 1;
        if let Some(n) = &b.nucleaire {
            nucleaires.write(crate::explosions::TirNucleaire {
                pos,
                kt: n.kt,
                hauteur: n.hauteur,
                tick: tick.0 + ticks,
            });
        }
        en_vol.0.push(BombeEnVol {
            impact: tick.0 + ticks,
            pos,
            bombe: l.bombe,
            id,
            numero,
            tireur: l.aeronef,
            largage: tick.0,
            de: l.de,
            hauteur: l.hauteur,
            balistique: l.balistique,
        });
        bilan.larguees += 1;
        nouvelles = true;
        info!(
            "{} {} {} {} au tick {} : impact dans {:.1} s à {:.0} m du point visé{}",
            if l.balistique { "obus" } else { "bombe" },
            b.id,
            if l.balistique { "tiré par l'unité" } else { "larguée par l'aéronef" },
            l.aeronef,
            tick.0,
            ticks as f32 * DT,
            ecart,
            if guidee { ", guidée par un JTAC" } else { "" }
        );
    }
    if nouvelles {
        en_vol.0.sort_unstable_by_key(|b| (b.impact, b.id));
    }
    // Les tiles des impacts restent demandées jusqu'à l'arrivée des bombes (A-01).
    if tick.0.is_multiple_of(PERIODE_DEMANDE) {
        let nucleaire = |b: &BombeEnVol| catalogue.bombe(b.bombe).is_some_and(|t| t.nucleaire.is_some());
        let voulues: std::collections::BTreeSet<_> =
            en_vol.0.iter().filter(|b| !nucleaire(b)).map(|b| b.pos.normalized().tile).collect();
        activer.write_batch(voulues.into_iter().map(ActiverTile));
    }
}

/// Fait exploser les bombes arrivées, dans l'ordre (une arme nucléaire a la sienne).
fn exploser(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut en_vol: ResMut<BombesEnVol>,
    mut explosions: MessageWriter<Explosion>,
    mut bilan: ResMut<Bilan>,
) {
    let n = en_vol.0.iter().take_while(|b| b.impact <= tick.0).count();
    if n == 0 {
        return;
    }
    for b in en_vol.0.drain(..n) {
        if catalogue.bombe(b.bombe).is_none_or(|t| t.nucleaire.is_none()) {
            explosions.write(Explosion { pos: b.pos, bombe: b.bombe, id: b.id });
        }
        bilan.explosions += 1;
    }
}

crate::sauvegarde::format::sauver_struct!(BombeEnVol {
    impact,
    pos,
    bombe,
    id,
    numero,
    tireur,
    largage,
    de,
    hauteur,
    balistique
});

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    #[test]
    fn trajectoire_planee_puis_piquee() {
        let de = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let b = BombeEnVol {
            impact: 1200,
            pos: de.offset([3000.0, 0.0]),
            bombe: IdBombe(0),
            id: 1,
            numero: 40,
            tireur: 7,
            largage: 1000,
            de,
            hauteur: 3000.0,
            balistique: false,
        };
        // Au largage : sous l'avion, à sa hauteur, cap vers l'est.
        let (p, h, cap) = b.position(1000);
        assert!(p.distance(de) < 0.01 && (h - 3000.0).abs() < 0.01 && cap.abs() < 1e-6);
        // À mi-vol : à mi-chemin, encore aux trois quarts de sa hauteur (vol plané).
        let (p, h, _) = b.position(1100);
        assert!((p.distance(de) - 1500.0).abs() < 0.5 && (h - 2250.0).abs() < 0.5);
        // Le piqué : elle perd plus de hauteur dans le dernier dixième que dans le premier.
        let perte = |a, z| b.position(a).1 - b.position(z).1;
        assert!(perte(1180, 1200) > 5.0 * perte(1000, 1020));
        // À l'impact et après : au point d'impact, au sol.
        for t in [1200, 1300] {
            let (p, h, _) = b.position(t);
            assert!(p.distance(b.pos) < 0.01 && h == 0.0);
        }
    }

    #[test]
    fn obus_en_parabole() {
        let de = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        // 40 km en 100 s : flèche de g·T²/8, environ 12,3 km, à mi-vol.
        let b = BombeEnVol {
            impact: 3000,
            pos: de.offset([40_000.0, 0.0]),
            bombe: IdBombe(0),
            id: 1,
            numero: 40,
            tireur: 7,
            largage: 1000,
            de,
            hauteur: 0.0,
            balistique: true,
        };
        let (_, h, _) = b.position(1000);
        assert!(h.abs() < 0.01);
        let (p, h, _) = b.position(2000);
        assert!((p.distance(de) - 20_000.0).abs() < 5.0 && (h - PESANTEUR * 100.0 * 100.0 / 8.0).abs() < 1.0);
        // Symétrique, et au sol à l'impact.
        assert!((b.position(1500).1 - b.position(2500).1).abs() < 1.0);
        assert!(b.position(3000).1.abs() < 0.01);
    }
}
