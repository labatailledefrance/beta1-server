//! Frappes (SYSTEMES, appuis-feux ; D-02) : bombes guidées en vol, puis explosions.
//!
//! Un avion largue une bombe ([`Largage`], phase Mouvement), une pièce d'artillerie tire un obus
//! ou une roquette ; guidée, elle vole seule jusqu'à son point visé, à sa vitesse moyenne, et y
//! explose au tick calculé au largage, à sa précision près. Son explosion est fixée dès le
//! largage ([`crate::explosions::Tir`]) : chaque domaine en applique l'effet (G-05).
//!
//! L'heure et le point d'impact ne dépendent que du largage : comme un message
//! programmé à une date fixe, il tombe au même tick quel que soit le nombre de threads.
//!
//! **Guidage** (D-02) : une frappe dont le point visé est à portée de guidage d'un JTAC apte, au
//! sol, ou d'un aéronef en vol qui désigne au laser (drone MALE, nacelle, viseur ; celui qui tire
//! compris), a la précision de sa bombe ; sinon, son écart est plus grand
//! ([`crate::catalogue::TypeBombe::ecart_sans_guidage`]). Qui guide ne déclenche rien : il rend
//! précises les frappes ordonnées par le joueur.
//!
//! De l'**eau** ou du **retardant** (A-06) tombe de même, sans exploser : à l'impact, il mouille
//! ([`Arrosage`]). Un **obus éclairant** (A-11) s'ouvre en l'air : sa fusée brûle en descendant ([`crate::lumieres`]).
//!
//! Une arme **nucléaire** (ASMP-A, G-05) explose de même, en l'air ; elle n'active pas les tiles de
//! son point d'impact (le feu brûle dans les inertes).
//!
//! En vol, une bombe est une unité qu'on voit et qu'on suit : elle prend un numéro
//! dans la suite des unités, et sa position à chaque tick se déduit du largage
//! ([`BombeEnVol::position`]) : vol plané qui s'incline, puis piqué sur le point
//! d'impact. Elle ne reçoit pas d'ordre.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::Fusee;
use beta1_common::geo::Pos;
use beta1_common::rng::{hash3, uniform};

use crate::aeronefs::{Aeronef, Vol};
use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, IdBombe};
use crate::etat::Inscrire;
use crate::incendies::eau::Arrosage;
use crate::lumieres::{Eclaire, FuseeOuverte, Ouvrir};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::sante::Sante;
use crate::tiles::{ActiverTile, PERIODE_DEMANDE};
use crate::unites::{Mobile, ProchaineUnite, Unite};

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
    /// Hauteur de largage (m) ; d'un obus, celle où il arrive : 0 au sol, plus haut s'il s'ouvre en l'air.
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
    /// du vol), une flèche de g·T²/8 à mi-vol, sur la droite qui monte à la hauteur où il s'ouvre.
    pub fn position(&self, t: u64) -> (Pos, f32, f32) {
        let duree = self.impact.saturating_sub(self.largage).max(1) as f32;
        let s = (t.saturating_sub(self.largage) as f32 / duree).min(1.0);
        let v = self.de.vector_to(self.pos);
        let cap = if v == [0.0; 2] { 0.0 } else { v[1].atan2(v[0]) };
        let hauteur = if self.balistique {
            let (tau, total) = (s * duree * DT, duree * DT);
            PESANTEUR * tau * (total - tau) / 2.0 + self.hauteur * s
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

/// Lancement des bombes, et leur arrivée : les explosions viennent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Explosions;

/// Plugin des frappes.
pub struct FrappesPlugin;

impl Plugin for FrappesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<BombesEnVol>("frappes.bombes").inscrire_ressource::<Bilan>("frappes.bilan");
        app.add_message::<Largage>().init_resource::<BombesEnVol>().init_resource::<Bilan>().add_systems(
            FixedUpdate,
            (lancer, arriver).chain().in_set(Phase::Combat).in_set(Explosions).after(crate::unites::Tirs),
        );
    }
}

/// Ceux qui guident les frappes : JTAC au sol, aéronefs en vol, si les nuages ne leur cachent pas le point visé (A-11).
#[derive(SystemParam)]
struct Guides<'w, 's> {
    tick: Res<'w, Tick>,
    horloge: Res<'w, Horloge>,
    meteo: Res<'w, Meteo>,
    jtac: Query<'w, 's, (&'static Unite, &'static Mobile, Option<&'static Sante>)>,
    aeronefs: Query<'w, 's, (&'static Aeronef, &'static Vol)>,
}

impl Guides<'_, '_> {
    /// L'un d'eux, apte, a le point `vise` à sa portée de guidage.
    fn guident(&self, catalogue: &Catalogue, vise: Pos) -> bool {
        let a_portee = |guidage: f32, pos: Pos| guidage > 0.0 && pos.distance(vise) <= guidage;
        self.jtac.iter().any(|(u, m, sante)| {
            catalogue.unite(u.genre).is_some_and(|t| a_portee(t.guidage, m.pos)) && sante.is_none_or(Sante::peut_tirer)
        }) || {
            let ciel = Ciel::new(self.tick.0, &self.horloge, &self.meteo).meteo(vise);
            self.aeronefs.iter().filter(|(_, v)| v.en_l_air()).any(|(a, v)| {
                catalogue.aeronef(a.genre).is_some_and(|t| a_portee(t.guidage, v.pos) && !ciel.sol_cache(t.plafond))
            })
        }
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
    guides: Guides,
    mut tirs: MessageWriter<crate::explosions::Tir>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut nouvelles = false;
    for l in lus.read() {
        let Some(b) = catalogue.bombe(l.bombe) else { continue };
        let guidee = guides.guident(&catalogue, l.vise);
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
        if !b.inerte() {
            tirs.write(crate::explosions::Tir { pos, bombe: l.bombe, tick: tick.0 + ticks, id });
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
            hauteur: if l.balistique { b.fusee.map_or(0.0, |f| f.hauteur) } else { l.hauteur },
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
            if guidee { ", guidée" } else { "" }
        );
    }
    if nouvelles {
        en_vol.0.sort_unstable_by_key(|b| (b.impact, b.id));
    }
    // Les tiles des impacts restent demandées jusqu'à l'arrivée des bombes (A-01) ; le feu et l'eau n'en
    // réveillent pas.
    if tick.0.is_multiple_of(PERIODE_DEMANDE) {
        let au_sol =
            |b: &BombeEnVol| catalogue.bombe(b.bombe).is_some_and(|t| t.nucleaire.is_none() && t.eau.is_none());
        let voulues: std::collections::BTreeSet<_> =
            en_vol.0.iter().filter(|b| au_sol(b)).map(|b| b.pos.normalized().tile).collect();
        activer.write_batch(voulues.into_iter().map(ActiverTile));
    }
}

/// La fusée d'un obus éclairant arrivé au-dessus de son point visé.
fn ouvrir(b: &BombeEnVol, f: Fusee) -> Ouvrir {
    Ouvrir(FuseeOuverte {
        numero: b.numero,
        bombe: b.bombe,
        tireur: b.tireur,
        eclaire: Eclaire { pos: b.pos, rayon: f.rayon, attirance: f.attirance },
        hauteur: f.hauteur,
        ouverte: b.impact,
        eteinte: b.impact + (f.duree / DT) as u64,
    })
}

/// Les bombes arrivées quittent le vol : leur explosion a lieu ([`crate::explosions`]) ; l'eau mouille, une fusée
/// s'ouvre.
fn arriver(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut en_vol: ResMut<BombesEnVol>,
    mut bilan: ResMut<Bilan>,
    (mut arrosages, mut fusees): (MessageWriter<Arrosage>, MessageWriter<Ouvrir>),
) {
    let n = en_vol.0.iter().take_while(|b| b.impact <= tick.0).count();
    if n == 0 {
        return;
    }
    for b in en_vol.0.drain(..n) {
        let t = catalogue.bombe(b.bombe);
        if let Some(e) = t.and_then(|t| t.eau) {
            arrosages.write(Arrosage { pos: b.pos, litres: e.litres, extinction: e.extinction });
        } else if let Some(f) = t.and_then(|t| t.fusee) {
            fusees.write(ouvrir(&b, f));
        } else {
            bilan.explosions += 1;
        }
    }
}

crate::etat::format::sauver_newtype!(BombesEnVol);
crate::etat::format::sauver_struct!(Bilan { larguees, explosions });
crate::etat::format::sauver_struct!(BombeEnVol {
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
        // Éclairant, il monte à la hauteur où sa fusée s'ouvre.
        let eclairant = BombeEnVol { hauteur: 400.0, ..b };
        assert!((eclairant.position(3000).1 - 400.0).abs() < 0.01 && eclairant.position(1000).1.abs() < 0.01);
    }
}
