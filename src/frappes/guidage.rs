//! Guidage des frappes (D-02) : qui rend précise une frappe ordonnée par le joueur. Il ne déclenche rien.
//!
//! - Un **JTAC** au sol, apte, à portée de guidage du point visé, qui le **voit** : ni le relief ni un bâtiment ne le lui
//!   cachent. Posté sur une tour ou entré dans un bâtiment, il regarde de là-haut.
//! - De même, l'équipage d'un **véhicule d'observation** d'artillerie (Griffon VOA), sauf d'une épave ou d'un véhicule
//!   que plus personne ne conduit.
//! - Un **aéronef** en vol qui désigne au laser (drone MALE, nacelle, viseur ; celui qui tire compris), si les nuages ne
//!   lui cachent pas le point visé (A-11).
//!
//! Le terrain n'est connu que dans les tiles actives : hors d'elles, rien ne cache.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::Pos;

use crate::aeronefs::{Aeronef, Vol};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::routes::grille::Grille;
use crate::sante::Sante;
use crate::tiles::terrain::CASE;
use crate::tiles::toits::HAUTEUR_BATI;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{Dedans, Mobile, Postee, SansConducteur, Unite};
use crate::vehicules::Avaries;

/// Un soldat ou un véhicule d'observation qui pourrait guider, et d'où il regarde.
type Guetteur =
    (&'static Unite, &'static Mobile, Option<&'static Sante>, Option<&'static Postee>, Option<&'static Dedans>);

/// Ceux qui guident les frappes : JTAC et véhicules d'observation au sol, aéronefs en vol.
#[derive(SystemParam)]
pub(super) struct Guides<'w, 's> {
    tick: Res<'w, Tick>,
    horloge: Res<'w, Horloge>,
    meteo: Res<'w, Meteo>,
    actives: Res<'w, TilesActives>,
    tiles: Query<'w, 's, &'static TileActive>,
    avaries: Res<'w, Avaries>,
    sans_conducteur: Res<'w, SansConducteur>,
    jtac: Query<'w, 's, Guetteur>,
    aeronefs: Query<'w, 's, (&'static Aeronef, &'static Vol)>,
}

impl Guides<'_, '_> {
    /// Terrain des tiles actives, pour les lignes de vue de ce tick.
    pub(super) fn grille(&self) -> Grille {
        Grille::active(&self.actives, |e| self.tiles.get(e).ok().map(|t| t.terrain.clone()))
    }

    /// L'un d'eux, apte, a le point `vise` à sa portée de guidage, et le voit sur la `grille`.
    pub(super) fn guident(&self, catalogue: &Catalogue, grille: &Grille, vise: Pos) -> bool {
        let a_portee = |guidage: f32, pos: Pos| guidage > 0.0 && pos.distance(vise) <= guidage;
        let jtac = self.jtac.iter().any(|(u, m, sante, postee, dedans)| {
            catalogue.unite(u.genre).is_some_and(|t| a_portee(t.guidage, m.pos))
                && sante.is_none_or(Sante::peut_tirer)
                && !self.avaries.detruit(u.numero)
                && !self.sans_conducteur.0.contains(&u.numero)
                && grille.vue_dominante((m.pos, hauteur(grille, postee, dedans)), vise, CASE)
        });
        jtac || {
            let ciel = Ciel::new(self.tick.0, &self.horloge, &self.meteo).meteo(vise);
            self.aeronefs.iter().filter(|(_, v)| v.en_l_air()).any(|(a, v)| {
                catalogue.aeronef(a.genre).is_some_and(|t| a_portee(t.guidage, v.pos) && !ciel.sol_cache(t.plafond))
            })
        }
    }
}

/// À quelle hauteur (m) il se tient : celle de sa tour, ou du toit du bâtiment où il est entré ; 0 au sol.
fn hauteur(grille: &Grille, postee: Option<&Postee>, dedans: Option<&Dedans>) -> f32 {
    let toit = |d: &Dedans| grille.terrains().get(&d.tile)?.batiment(d.batiment).map(|b| b.hauteur.max(HAUTEUR_BATI));
    postee.map(|p| p.hauteur).or_else(|| dedans.and_then(toit)).unwrap_or(0.0)
}
