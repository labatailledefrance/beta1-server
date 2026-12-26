//! Plafond nuageux (A-11) : un aéronef qui doit voir le sol pour suivre son ordre attend que les nuages s'en lèvent.
//!
//! Chaque type dit le plafond qu'il lui faut ([`TypeAeronef::plafond`]). Sous des nuages plus bas, il ne frappe ni ne
//! largue : au sol, il garde son ordre et ne décolle pas ; en vol, il attend à l'entrée de l'axe, jusqu'à sa réserve de
//! carburant. Une bombe qui vise des coordonnées ([`tous_temps`](beta1_common::catalogue::TypeBombe::tous_temps)) passe au
//! travers. Un drone ou une nacelle ne désignent plus rien ([`crate::frappes`]), et la reconnaissance n'observe plus.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::GenreAlerte;

use super::pont::{SurPont, ponts};
use super::{Aeronef, Emport, OrdreVol, Vol, bombe_de};
use crate::app::Tick;
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navires::{Nage, Navire};

/// L'aéronef `a`, du type `t`, attend-il que les nuages se lèvent au-dessus de l'axe que son ordre `o` lui donne ?
pub(super) fn attend(
    ciel: &Ciel,
    catalogue: &Catalogue,
    (a, t): (&Aeronef, &TypeAeronef),
    o: &OrdreVol,
    emport: &Emport,
) -> bool {
    let de = match *o {
        // À vide, il ne vise rien : il va écoper, ou rentre.
        OrdreVol::Frapper { .. } if emport.nombre == 0 => return false,
        OrdreVol::Frapper { de, .. } if bombe_de(catalogue, a, emport).is_none_or(|b| !b.tous_temps) => de,
        OrdreVol::Larguer { de, .. } => de,
        _ => return false,
    };
    ciel.meteo(de).sol_cache(t.plafond)
}

/// Les aéronefs que le temps retient (D-04).
#[derive(SystemParam)]
pub struct Retenus<'w, 's> {
    tick: Res<'w, Tick>,
    catalogue: Res<'w, Catalogue>,
    horloge: Res<'w, Horloge>,
    meteo: Res<'w, Meteo>,
    aeronefs: Query<'w, 's, (&'static Aeronef, &'static Vol, &'static OrdreVol, &'static Emport, &'static SurPont)>,
    navires: Query<'w, 's, (&'static Navire, &'static Nage)>,
}

impl Retenus<'_, '_> {
    /// Un plafond trop bas pour frapper, larguer ou observer ; une mer trop forte pour apponter : l'aéronef, l'alerte à en
    /// donner, où il est.
    pub fn alertes(&self) -> Vec<(u32, GenreAlerte, Pos)> {
        let ciel = Ciel::new(self.tick.0, &self.horloge, &self.meteo);
        let ponts = ponts(&self.catalogue, self.navires.iter());
        let retenu = |(a, v, o, emport, pont): (&Aeronef, &Vol, &OrdreVol, &Emport, &SurPont)| {
            let t = self.catalogue.aeronef(a.genre)?;
            let genre = match *o {
                OrdreVol::Apponter { navire } if v.en_l_air() && pont.0.is_none() => {
                    ponts.get(&navire).filter(|p| p.agite(&ciel)).map(|_| GenreAlerte::MerForte)
                }
                // En patrouille, seul celui qui observe y perd.
                OrdreVol::Patrouiller { .. } | OrdreVol::Passer { boucle: true, .. } => {
                    (v.en_l_air() && t.reconnaissance > 0.0 && ciel.meteo(v.pos).sol_cache(t.plafond))
                        .then_some(GenreAlerte::PlafondBas)
                }
                _ => attend(&ciel, &self.catalogue, (a, t), o, emport).then_some(GenreAlerte::PlafondBas),
            };
            genre.map(|g| (a.numero, g, v.pos))
        };
        self.aeronefs.iter().filter_map(retenu).collect()
    }
}
