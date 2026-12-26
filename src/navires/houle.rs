//! Mer trop forte (A-11) : un engin de débarquement ne met rien à terre dans des vagues plus hautes que ce que dit son type
//! ([`TypeNavire::mer`]).
//!
//! En navette, il attend bord à bord du navire que la mer se calme à la grève, qu'il soit déjà chargé ou non ; parti, il va
//! au bout. Échoué, il garde son ordre de débarquer. L'abri d'une baie ou d'une rade se lit dans les vagues : on débarque
//! à l'abri quand la côte ouverte ne le permet pas.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::geo::Pos;
use beta1_common::protocol::{EtapeNavette, GenreAlerte};

use super::{Nage, Navire, OrdreNavire};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::meteo::{Ciel, Horloge, Meteo};

/// La mer est-elle trop forte pour l'engin de débarquement du type `t`, là où son ordre `o` lui fait mettre à terre ?
pub fn retient(ciel: &Ciel, t: &TypeNavire, nage: &Nage, o: &OrdreNavire) -> bool {
    let greve = match *o {
        OrdreNavire::Debarquer if nage.echoue => nage.pos,
        // Celui qui rembarque n'a rien à attendre tant qu'il n'est pas au navire.
        OrdreNavire::Navette(x) if x.etape == EtapeNavette::AuNavire => x.plage,
        OrdreNavire::Navette(x) if x.etape == EtapeNavette::VersNavire && !x.retour => x.plage,
        _ => return false,
    };
    t.embarcation && ciel.meteo(greve).mer_forte(t.mer)
}

/// Les engins de débarquement que la mer retient (D-04).
#[derive(SystemParam)]
pub struct Retenus<'w, 's> {
    tick: Res<'w, Tick>,
    catalogue: Res<'w, Catalogue>,
    horloge: Res<'w, Horloge>,
    meteo: Res<'w, Meteo>,
    navires: Query<'w, 's, (&'static Navire, &'static Nage, &'static OrdreNavire)>,
}

impl Retenus<'_, '_> {
    /// Chacun d'eux, l'alerte à en donner, où il est.
    pub fn alertes(&self) -> impl Iterator<Item = (u32, GenreAlerte, Pos)> + '_ {
        let ciel = Ciel::new(self.tick.0, &self.horloge, &self.meteo);
        let retenus = self
            .navires
            .iter()
            .filter(move |(n, nage, o)| self.catalogue.navire(n.genre).is_some_and(|t| retient(&ciel, t, nage, o)));
        retenus.map(|(n, nage, _)| (n.numero, GenreAlerte::MerForte, nage.pos))
    }
}
