//! Cratères des explosions au sol (B-05) : ils restent jusqu'à ce que le génie les comble.
//!
//! On n'en garde que la **recette**, centre et rayon ([`beta1_common::crateres`]), rangée par tile :
//! chaque domaine en tire ce qui le regarde, sans copie à tenir à jour. Les routes coupent les chaussées
//! ([`crate::routes::coupures`]), les avions raccourcissent leurs pistes ([`crate::aeronefs::pistes`]),
//! les engins à roues les contournent ([`crate::unites::evitement`]), et l'on n'y bâtit rien
//! ([`crate::constructions`]). Les piétons, les chenillés et les zombies les traversent : la grille de
//! 2 m ne change pas.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{Remise, TypeConstruction};
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};

/// Rayon d'un cratère, au plus (m).
const RAYON_MAX: f32 = 500.0;

/// Cratère d'une explosion au sol.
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

/// Cratères de la partie, par tile de leur centre, dans l'ordre des explosions.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Crateres(BTreeMap<TileId, Vec<Cratere>>);

impl Crateres {
    /// Un cratère de plus.
    pub fn creuser(&mut self, c: Cratere) {
        let pos = c.pos.normalized();
        self.0.entry(pos.tile).or_default().push(Cratere { pos, ..c });
    }

    /// Tous les cratères, tile par tile.
    pub fn iter(&self) -> impl Iterator<Item = &Cratere> {
        self.0.values().flatten()
    }

    /// Aucun cratère.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Les cratères des tiles alentour : tous ceux qui touchent le disque de rayon `rayon` (m) autour de
    /// `p`, et d'autres un peu plus loin.
    pub fn autour(&self, p: Pos, rayon: f32) -> impl Iterator<Item = &Cratere> {
        let t = p.normalized().tile;
        let n = ((rayon + RAYON_MAX) / 1000.0).ceil().max(1.0) as i32;
        (t.ix - n..=t.ix + n)
            .flat_map(move |ix| self.0.range(TileId { ix, iy: t.iy - n }..=TileId { ix, iy: t.iy + n }))
            .flat_map(|(_, v)| v)
    }

    /// Un cratère a-t-il son centre sous `emprise` ?
    pub fn sous(&self, emprise: &Emprise) -> bool {
        self.pres_de(emprise).any(|c| emprise.contient(c.pos, 0.0))
    }

    /// Un cratère empêche-t-il de bâtir un élément du type `t` sur `emprise` ?
    pub fn genent(&self, t: &TypeConstruction, emprise: &Emprise) -> bool {
        self.pres_de(emprise).any(|c| beta1_common::crateres::gene(t, emprise, c.pos, c.rayon))
    }

    fn pres_de(&self, e: &Emprise) -> impl Iterator<Item = &Cratere> {
        self.autour(e.centre, e.demi[0] + e.demi[1])
    }

    /// Comble les cratères dont le centre est sous `emprise` ; rend leurs identifiants.
    fn combler(&mut self, emprise: &Emprise) -> Vec<u64> {
        let dedans = |c: &Cratere| emprise.contient(c.pos, 0.0);
        let combles: Vec<u64> = self.pres_de(emprise).filter(|&c| dedans(c)).map(|c| c.id).collect();
        if !combles.is_empty() {
            self.0.values_mut().for_each(|v| v.retain(|c| !dedans(c)));
            self.0.retain(|_, v| !v.is_empty());
        }
        combles
    }
}

/// Une remise en état est bâtie (B-05) : ce qu'elle remet en état sous son emprise. Les cratères
/// sont comblés ici, les ponts réparés par le domaine des routes, les voies ferrées par le leur, les gravats
/// dégagés par celui des tiles ([`crate::tiles::Debloquer`]).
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

/// Les comblements et les réparations de voie bâtis comblent les cratères dont le centre est sous leur emprise.
pub fn combler(
    mut lues: MessageReader<RemiseFaite>,
    mut crateres: ResMut<Crateres>,
    mut combles: MessageWriter<Comble>,
) {
    for r in lues.read().filter(|r| matches!(r.quoi, Remise::Cratere | Remise::Voie)) {
        for id in crateres.combler(&r.emprise) {
            info!("cratère {id} comblé");
            combles.write(Comble(id));
        }
    }
}

crate::etat::format::sauver_struct!(Cratere { pos, rayon, tick, id });
crate::etat::format::sauver_newtype!(Crateres);

#[cfg(test)]
mod tests {
    use super::*;

    const T: TileId = TileId { ix: 146, iy: 6837 };

    fn en(x: f32, y: f32, id: u64) -> Cratere {
        Cratere { pos: Pos { tile: T, local: [x, y] }, rayon: 3.7, tick: 1, id }
    }

    #[test]
    fn ranges_par_tile_et_retrouves_autour_d_un_point() {
        let mut c = Crateres::default();
        assert!(c.is_empty());
        // Au-delà du bord de la tile : rangé dans la voisine.
        for x in [en(0.0, 0.0, 1), en(501.0, 0.0, 2), en(4200.0, 0.0, 3)] {
            c.creuser(x);
        }
        assert_eq!(c.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2, 3]);
        let autour = |x: f32, r: f32| c.autour(en(x, 0.0, 0).pos, r).map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(autour(0.0, 100.0), [1, 2]);
        assert_eq!(autour(4000.0, 100.0), [3]);
        assert_eq!(autour(499.0, 5000.0), [1, 2, 3]);
    }

    #[test]
    fn un_comblement_ne_comble_que_ce_qu_il_couvre() {
        let mut c = Crateres::default();
        for x in [en(10.0, 10.0, 1), en(12.0, 10.0, 2), en(20.0, 10.0, 3)] {
            c.creuser(x);
        }
        let e = Emprise::new(en(11.0, 10.0, 0).pos, 0, 8.0, 8.0);
        assert!(c.sous(&e));
        assert_eq!(c.combler(&e), [1, 2]);
        assert!(!c.sous(&e));
        assert_eq!(c.combler(&e), [0u64; 0]);
        assert_eq!(c.iter().map(|c| c.id).collect::<Vec<_>>(), [3]);
    }
}
