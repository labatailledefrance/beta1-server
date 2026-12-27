//! Ceux qui attendent à terre qu'on vienne les chercher (G-06, ordre [`Ordre::Rembarquer`]). Les engins de débarquement
//! ([`crate::navires::navettes::retour`]) et les hélicoptères ([`crate::aeronefs::heliportage`]) les prennent de la même façon :
//!
//! - ils ne prennent que des **formations entières**, une fois tous les leurs arrivés ([`Attente::arrives`]) ;
//! - ils n'**appellent** que ceux que le navire pourra prendre, ceux qui sont déjà en route vers lui comptés
//!   ([`Attente::libres`]) : rien ne quitte la terre sans une place réservée à l'arrivée.
//!
//! Appelée, une unité reçoit l'ordre d'embarquer, comme si un joueur le lui donnait.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::geo::Pos;

use crate::app::secondes;
use crate::catalogue::Catalogue;
use crate::colonisation::ColonsABord;
use crate::navires::Navire;
use crate::passagers::{Charges, Passager, Places, charges};
use crate::sante::Sante;
use crate::unites::{ABord, Mobile, Ordre, Trajet, Unite};

/// À moins de cela de sa place (m), une unité y est : une file de véhicules s'arrête derrière sa tête.
const RASSEMBLEMENT: f32 = 300.0;

/// Personne n'attend depuis ce temps (ticks) : le rembarquement est fini. Ceux qui descendent d'un véhicule pour venir
/// ont le temps de le faire.
pub const PLUS_PERSONNE: u64 = secondes(60);

/// Les engins de débarquement appellent (phase Entrees) ; les hélicoptères, après eux.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppelsDesEngins;

/// Une unité au sol, telle qu'un rembarquement la lit.
pub type AuSol = (&'static Unite, &'static Mobile, &'static Ordre, &'static Trajet, Option<&'static Sante>);

/// Les colons d'un navire : ils y tiennent des places.
pub type AvecColons = (&'static Navire, &'static ColonsABord);

/// Ce qui vient les chercher : les engins et les hélicoptères de chaque navire, par numéro.
pub type Moyens = BTreeMap<u32, Vec<u32>>;

/// Qui attend, qui est appelé, qui est à bord, à un instant donné.
pub struct Attente<'a> {
    catalogue: &'a Catalogue,
    moyens: Moyens,
    /// Ceux qui attendent, par navire, rangés par formation ; et s'ils sont arrivés.
    attendent: BTreeMap<u32, Vec<(Passager, bool)>>,
    /// Ceux qu'un engin ou un hélicoptère a appelés, par son numéro, et où ils vont.
    appeles: BTreeMap<u32, Vec<(Passager, Pos)>>,
    /// Ce que porte chacun.
    charges: Charges,
}

impl<'a> Attente<'a> {
    /// Relève ceux qui attendent et ceux qui sont appelés, dans l'ordre de l'organigramme. Une unité sans chemin, à terre
    /// ou en fuite ne retient pas les siens.
    pub fn relever<'b>(
        catalogue: &'a Catalogue,
        moyens: Moyens,
        a_bord: impl Iterator<Item = (&'b Unite, &'b ABord)>,
        colons: &Query<AvecColons>,
        au_sol: &Query<AuSol>,
    ) -> Attente<'a> {
        let (attendent, appeles) = (BTreeMap::new(), BTreeMap::new());
        let mut charges = charges(catalogue, a_bord);
        for (n, c) in colons {
            charges.entry(n.numero).or_default().0 += c.nombre as usize;
        }
        let mut x = Attente { catalogue, moyens, attendent, appeles, charges };
        let tous: BTreeSet<u32> = x.moyens.values().flatten().copied().collect();
        for (u, m, ordre, trajet, sante) in au_sol {
            match *ordre {
                Ordre::Rembarquer { navire, but } => {
                    let vient = sante.is_none_or(|s| s.vitesse > 0.0 && s.debandade.is_none());
                    let sans_chemin = trajet.echec && trajet.pour == Some(but);
                    let la = m.pos.distance(but) <= RASSEMBLEMENT;
                    if vient && (la || !sans_chemin) {
                        let p = x.passager(u, sante);
                        x.attendent.entry(navire).or_default().push((p, la));
                    }
                }
                Ordre::Embarquer { vehicule, but } if tous.contains(&vehicule) => {
                    let p = x.passager(u, sante);
                    x.appeles.entry(vehicule).or_default().push((p, but));
                }
                _ => {}
            }
        }
        x.attendent.values_mut().for_each(|v| v.sort_unstable());
        x.appeles.values_mut().for_each(|v| v.sort_unstable_by_key(|x| x.0));
        x
    }

    /// Des moyens vont chercher du monde pour le navire `navire`.
    pub fn sert(&self, navire: u32) -> bool {
        self.moyens.contains_key(&navire)
    }

    /// L'unité `u`, avec ceux qu'elle porte.
    pub fn passager(&self, u: &Unite, sante: Option<&Sante>) -> Passager {
        let dedans = self.charges.get(&u.numero).map_or(0, |c| c.0 as u16);
        Passager { dedans, ..Passager::de(self.catalogue, u, sante) }
    }

    /// Il a du monde à bord.
    pub fn charge(&self, numero: u32) -> bool {
        self.charges.get(&numero).is_some_and(|c| c.0 + c.1 > 0)
    }

    /// Places du navire `numero`, une fois à leur place ceux qui y sont déjà.
    pub fn a_bord_de(&self, numero: u32, t: &TypeNavire) -> Places {
        let (a_pied, vehicules) = self.charges.get(&numero).copied().unwrap_or_default();
        Places {
            a_pied: usize::from(t.passagers).saturating_sub(a_pied),
            vehicules: usize::from(t.vehicules).saturating_sub(vehicules),
            masse: u32::MAX,
        }
    }

    /// Ce que le navire `numero` peut encore prendre, une fois à bord tous ceux qui vont à lui.
    pub fn libres(&self, numero: u32, t: &TypeNavire) -> Places {
        let mut places = self.a_bord_de(numero, t);
        for m in self.moyens.get(&numero).into_iter().flatten() {
            let (a_pied, vehicules) = self.charges.get(m).copied().unwrap_or_default();
            places.a_pied = places.a_pied.saturating_sub(a_pied);
            places.vehicules = places.vehicules.saturating_sub(vehicules);
            for (p, _) in self.appeles(*m) {
                places.prendre(p);
            }
        }
        places
    }

    /// Ceux que l'engin ou l'hélicoptère `numero` a appelés, et où ils vont.
    pub fn appeles(&self, numero: u32) -> &[(Passager, Pos)] {
        self.appeles.get(&numero).map_or(&[], Vec::as_slice)
    }

    /// Ceux qui attendent le navire `navire`, arrivés ou en chemin.
    pub fn attendent(&self, navire: u32) -> impl Iterator<Item = &Passager> {
        self.attendent.get(&navire).into_iter().flatten().map(|x| &x.0)
    }

    /// Des gens l'attendent, et aucun n'a de place à bord du navire `numero`.
    pub fn comble(&self, numero: u32, t: &TypeNavire) -> bool {
        let libres = self.libres(numero, t);
        let tient = |p: &Passager| {
            let mut places = libres;
            places.prendre(p)
        };
        self.attendent(numero).next().is_some() && !self.attendent(numero).any(tient)
    }

    /// Ceux des formations dont tous ceux qui attendent le navire `navire` sont arrivés.
    pub fn arrives(&self, navire: u32) -> Vec<Passager> {
        let Some(v) = self.attendent.get(&navire) else { return Vec::new() };
        let la = |f: &&[(Passager, bool)]| f.iter().all(|x| x.1);
        v.chunk_by(|a, b| a.0.formation == b.0.formation).filter(la).flatten().map(|x| x.0).collect()
    }

    /// Ces unités n'attendent plus : l'engin ou l'hélicoptère `numero` les appelle en `ou`.
    pub fn appeler(&mut self, (numero, navire): (u32, u32), unites: &[u32], ou: Pos) {
        let Some(v) = self.attendent.get_mut(&navire) else { return };
        let siens = self.appeles.entry(numero).or_default();
        siens.extend(v.iter().filter(|(p, _)| unites.contains(&p.numero)).map(|(p, _)| (*p, ou)));
        v.retain(|(p, _)| !unites.contains(&p.numero));
    }
}
