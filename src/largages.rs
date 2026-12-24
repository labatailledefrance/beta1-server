//! Largage de fret (D-05) : plateformes de largage lourd sous voile.
//!
//! Un avion qui en est capable (`largage` au catalogue) suit l'axe de l'ordre `Larguer` et y
//! largue sa cargaison en plateformes ([`PlateformeLarguee`], phase Mouvement), une ressource
//! par plateforme, jusqu'à la charge d'une plateforme. Sous voile, elle descend à la verticale
//! à sa vitesse de descente, dérivée par le vent réel au point de largage (A-11), avec un
//! écart propre à chacune : son point et son tick d'arrivée sont fixés au largage, comme
//! l'impact d'une bombe ([`crate::frappes`]). La tile d'arrivée s'active à temps.
//!
//! À l'arrivée (phase Logistique) : sur la terre où l'on marche, hors du bâti, elle devient
//! un dépôt au sol qui porte sa cargaison ([`crate::logistique`]) et une construction bâtie,
//! la plateforme ([`crate::constructions`]), qui ferme le passage de son emprise sans couper
//! la vue (elle est plus basse que l'œil) ; vidée, le dépôt disparaît et la plateforme reste,
//! un décor. En mer, sur l'estran couvert ou sur un bâtiment : perdue.

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::PlateformeVue;
use beta1_common::rng::{hash3, uniform};

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::{IdConstruction, IdRessource};
use crate::etat::Inscrire;
use crate::meteo::{Horloge, Meteo};
use crate::tiles::terrain::{P_BATI, P_EAU, P_PIETON};
use crate::tiles::{ActiverTile, PERIODE_DEMANDE, TileActive, TilesActives};
use crate::unites::ProchaineUnite;
use crate::zombies::DT;

/// Écart au plus d'une plateforme à son point de chute sans vent (m) : voile, largage.
pub const DISPERSION: f32 = 40.0;

/// Une plateforme larguée par un avion (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct PlateformeLarguee {
    /// Numéro de l'avion.
    pub aeronef: u32,
    /// Point de largage, au sol sous l'avion.
    pub de: Pos,
    /// Hauteur de largage (m).
    pub hauteur: f32,
    /// Cap de l'avion (rad) : celui de la plateforme au sol.
    pub cap: f32,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité, dans l'unité de compte de la ressource.
    pub quantite: f32,
    /// Plateforme posée au sol.
    pub plateforme: IdConstruction,
    /// Vitesse de descente (m/s).
    pub descente: f32,
    /// Rang de la plateforme dans le largage.
    pub rang: u16,
}

/// Une plateforme arrivée au sol, à poser (phase Logistique) : dépôt et construction.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct PlateformeAuSol {
    /// Point d'arrivée.
    pub pos: Pos,
    /// Cap de la plateforme, en 1/256 de tour depuis l'est.
    pub cap: u8,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité.
    pub quantite: f32,
    /// Construction posée.
    pub plateforme: IdConstruction,
}

/// Une plateforme sous voile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlateformeEnVol {
    /// Numéro, dans la suite des unités : le client la voit.
    pub numero: u32,
    /// Tick du largage.
    pub largage: u64,
    /// Tick d'arrivée au sol.
    pub arrivee: u64,
    /// Point de largage.
    pub de: Pos,
    /// Point d'arrivée.
    pub pos: Pos,
    /// Hauteur de largage (m).
    pub hauteur: f32,
    /// Cap au sol, en 1/256 de tour.
    pub cap: u8,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité.
    pub quantite: f32,
    /// Construction posée à l'arrivée.
    pub plateforme: IdConstruction,
}

impl PlateformeEnVol {
    /// Position au sol et hauteur (m) au tick `t` : elle glisse du point de largage à son
    /// point d'arrivée en descendant à vitesse constante.
    pub fn position(&self, t: u64) -> (Pos, f32) {
        let duree = self.arrivee.saturating_sub(self.largage).max(1) as f32;
        let s = (t.saturating_sub(self.largage) as f32 / duree).min(1.0);
        let v = self.de.vector_to(self.pos);
        (self.de.offset([v[0] * s, v[1] * s]), self.hauteur * (1.0 - s))
    }

    /// Vue du client au tick `t`.
    pub fn vue(&self, t: u64) -> PlateformeVue {
        let (pos, h) = self.position(t);
        PlateformeVue {
            numero: self.numero,
            pos,
            hauteur: (h * 10.0).round().clamp(0.0, f32::from(u16::MAX)) as u16,
            cap: self.cap,
            ressource: self.ressource.0,
        }
    }
}

/// Plateformes sous voile, triées par (tick d'arrivée, numéro).
#[derive(Resource, Debug, Clone, Default)]
pub struct PlateformesEnVol(pub Vec<PlateformeEnVol>);

/// Arrivée des plateformes au sol : la logistique et les constructions les posent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Arrivees;

/// Plugin des largages.
pub struct LargagesPlugin;

impl Plugin for LargagesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<PlateformesEnVol>("largages");
        app.add_message::<PlateformeLarguee>()
            .add_message::<PlateformeAuSol>()
            .init_resource::<PlateformesEnVol>()
            .add_systems(
                FixedUpdate,
                (ouvrir, arriver)
                    .chain()
                    .in_set(Phase::Combat)
                    .in_set(Arrivees)
                    .after(crate::frappes::Explosions)
                    .before(crate::incendies::Propagation),
            );
    }
}

/// Met sous voile les plateformes larguées : point et tick d'arrivée fixés au largage.
#[allow(clippy::too_many_arguments)]
fn ouvrir(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    horloge: Res<Horloge>,
    meteo: Res<Meteo>,
    mut lues: MessageReader<PlateformeLarguee>,
    mut en_vol: ResMut<PlateformesEnVol>,
    mut prochain: ResMut<ProchaineUnite>,
    mut activer: MessageWriter<ActiverTile>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let heure = horloge.heure(tick.0);
    let mut nouvelles = false;
    for l in lues.read() {
        let duree = (l.hauteur / l.descente.max(0.1)).max(DT);
        let vent = meteo.au_point(l.de, heure).vent_ms();
        let id = hash3(graine ^ tick.0, u64::from(l.aeronef), u64::from(l.rang));
        let angle = uniform(id) * std::f32::consts::TAU;
        let ecart = DISPERSION * uniform(hash3(id, 1, 0)).sqrt();
        let pos = l.de.offset([vent[0] * duree + ecart * angle.cos(), vent[1] * duree + ecart * angle.sin()]);
        let ticks = (duree / DT).ceil().max(1.0) as u64;
        activer.write(ActiverTile(pos.normalized().tile));
        let numero = prochain.0;
        prochain.0 += 1;
        info!(
            "plateforme {numero} larguée par l'avion {} : {:.0} de la ressource {}, au sol dans {:.0} s",
            l.aeronef, l.quantite, l.ressource.0, duree
        );
        en_vol.0.push(PlateformeEnVol {
            numero,
            largage: tick.0,
            arrivee: tick.0 + ticks,
            de: l.de,
            pos: pos.normalized(),
            hauteur: l.hauteur,
            cap: beta1_common::protocol::cap_octet(l.cap),
            ressource: l.ressource,
            quantite: l.quantite,
            plateforme: l.plateforme,
        });
        nouvelles = true;
    }
    if nouvelles {
        en_vol.0.sort_unstable_by_key(|p| (p.arrivee, p.numero));
    }
    // Les tiles où les plateformes descendent restent demandées jusqu'à leur arrivée (A-01).
    if tick.0.is_multiple_of(PERIODE_DEMANDE) {
        let voulues: std::collections::BTreeSet<_> = en_vol.0.iter().map(|p| p.pos.tile).collect();
        activer.write_batch(voulues.into_iter().map(ActiverTile));
    }
}

/// Plateformes arrivées : posées sur la terre où l'on marche, perdues en mer ou sur un bâtiment.
fn arriver(
    tick: Res<Tick>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut en_vol: ResMut<PlateformesEnVol>,
    mut au_sol: MessageWriter<PlateformeAuSol>,
) {
    let n = en_vol.0.iter().take_while(|p| p.arrivee <= tick.0).count();
    if n == 0 {
        return;
    }
    for p in en_vol.0.drain(..n) {
        let passage = actives
            .0
            .get(&p.pos.tile)
            .and_then(|&e| tiles.get(e).ok())
            .and_then(|t| crate::tiles::terrain::case(p.pos.local).and_then(|k| t.terrain.passage.get(k).copied()));
        match passage {
            Some(x) if x & P_PIETON != 0 && x & (P_EAU | P_BATI) == 0 => {
                info!("plateforme {} au sol", p.numero);
                au_sol.write(PlateformeAuSol {
                    pos: p.pos,
                    cap: p.cap,
                    ressource: p.ressource,
                    quantite: p.quantite,
                    plateforme: p.plateforme,
                });
            }
            Some(_) => info!("plateforme {} perdue (mer, estran couvert ou bâtiment)", p.numero),
            None => info!("plateforme {} perdue (hors des tiles actives)", p.numero),
        }
    }
}

crate::etat::format::sauver_newtype!(PlateformesEnVol);
crate::etat::format::sauver_struct!(PlateformeEnVol {
    numero,
    largage,
    arrivee,
    de,
    pos,
    hauteur,
    cap,
    ressource,
    quantite,
    plateforme
});

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    #[test]
    fn descente_reguliere() {
        let de = Pos { tile: TileId { ix: 140, iy: 6828 }, local: [0.0, 0.0] };
        let p = PlateformeEnVol {
            numero: 9,
            largage: 100,
            arrivee: 1100,
            de,
            pos: de.offset([30.0, -40.0]),
            hauteur: 300.0,
            cap: 0,
            ressource: IdRessource(1),
            quantite: 800.0,
            plateforme: IdConstruction(0),
        };
        let (q, h) = p.position(100);
        assert!(q.distance(de) < 0.01 && (h - 300.0).abs() < 0.01);
        let (q, h) = p.position(600);
        assert!((q.distance(de) - 25.0).abs() < 0.01 && (h - 150.0).abs() < 0.01);
        let (q, h) = p.position(5000);
        assert!(q.distance(p.pos) < 0.01 && h == 0.0);
        assert_eq!(p.vue(600).hauteur, 1500);
    }
}
