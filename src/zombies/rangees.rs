//! Zombies des tiles désactivées (A-01, A-13, P-04) : chaque zombie garde sa place.
//!
//! Une tile qui se désactive **range** ses zombies ([`ranger`]) : position au 1/64 m, cap au
//! 1/256 de tour et type, sept octets chacun, tous redevenus errants (le format normalisé de
//! P-04, sans compression). Son compteur ([`super::Stocks`]) reprend leur nombre : c'est lui
//! qui fait foi pour le reste du monde (vue contrôle, densités, migration à venir). À la
//! prochaine activation, les zombies rangés reviennent à leur place ([`super::peupler`]).
//! Comme une page mémoire écrite dans le swap : on la relit telle quelle, au lieu de la
//! régénérer.
//!
//! Une rangée garde aussi le compte de ses zombies **par commune** (A-19) : la vue contrôle
//! ne les répartit pas au prorata des habitants, une commune reprise reste verte.
//!
//! Le hash d'état couvre les rangées par une empreinte d'ensemble tenue à jour, comme les
//! compteurs ; l'instantané les garde.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::TileId;
use beta1_common::rng::hash3;

use super::{Zombie, Zombies};
use crate::catalogue::IdZombie;
use crate::sauvegarde::format::Sauver;
use crate::tiles::{Donnees, TileActive, TileDesactivee};

/// Octets par zombie rangé : x et y (u16, 1/64 m depuis le coin sud-ouest), cap (u8, 1/256
/// de tour), type (u16), petit-boutiste.
pub const OCTETS: usize = 7;

/// Zombies d'une tile désactivée.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rangee {
    /// Zombies qui ont une place, [`OCTETS`] chacun, dans l'ordre de la tile.
    pub octets: Vec<u8>,
    /// Zombies sans place (case pleine, peuplement inachevé, sortis d'un bâtiment) : ils seront
    /// placés à la prochaine activation.
    pub a_placer: u32,
    /// Zombies par commune : (code INSEE numérique, nombre), codes croissants ; ceux sans
    /// place comptent dans la première commune de la tile, comme dans une tile active.
    pub communes: Vec<(u32, u32)>,
}

impl Rangee {
    /// Zombies placés.
    pub fn places(&self) -> u32 {
        (self.octets.len() / OCTETS) as u32
    }

    /// Tous ses zombies.
    pub fn total(&self) -> u32 {
        self.places() + self.a_placer
    }

    fn trace(&self, t: TileId) -> u64 {
        let mut h = hash3(t.ix as u32 as u64, t.iy as u32 as u64, u64::from(self.a_placer));
        for bloc in self.octets.chunks(8) {
            let mut b = [0u8; 8];
            b[..bloc.len()].copy_from_slice(bloc);
            h = hash3(h, u64::from_le_bytes(b), 0);
        }
        h
    }
}

/// Range un zombie à la fin de `octets`.
pub fn encoder(octets: &mut Vec<u8>, z: &Zombie) {
    let q = |v: f32| ((v + 500.0) * 64.0).clamp(0.0, 63_999.0) as u16;
    let tour = std::f32::consts::TAU;
    let cap = (z.cap.rem_euclid(tour) / tour * 256.0) as u32 as u8;
    octets.extend_from_slice(&q(z.local[0]).to_le_bytes());
    octets.extend_from_slice(&q(z.local[1]).to_le_bytes());
    octets.push(cap);
    octets.extend_from_slice(&z.genre.0.to_le_bytes());
}

/// Le zombie de rang `k` de `octets` : (position locale, cap, type).
pub fn decoder(octets: &[u8], k: usize) -> ([f32; 2], f32, IdZombie) {
    let b = &octets[k * OCTETS..(k + 1) * OCTETS];
    let x = f32::from(u16::from_le_bytes([b[0], b[1]])) / 64.0 - 500.0;
    let y = f32::from(u16::from_le_bytes([b[2], b[3]])) / 64.0 - 500.0;
    let cap = f32::from(b[4]) / 256.0 * std::f32::consts::TAU;
    ([x, y], cap, IdZombie(u16::from_le_bytes([b[5], b[6]])))
}

/// Rangées, par tile.
///
/// Chaque rangée est partagée ([`Arc`]) : l'instantané les copie sans recopier leurs octets.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Rangees {
    tiles: BTreeMap<TileId, Arc<Rangee>>,
    empreinte: u64,
}

impl Rangees {
    /// Range les zombies de `t` (remplace une rangée précédente).
    pub fn ranger(&mut self, t: TileId, r: Rangee) {
        self.retirer(t);
        self.empreinte = self.empreinte.wrapping_add(r.trace(t));
        self.tiles.insert(t, Arc::new(r));
    }

    /// Reprend la rangée de `t` (activation).
    pub fn retirer(&mut self, t: TileId) -> Option<Rangee> {
        let r = self.tiles.remove(&t)?;
        self.empreinte = self.empreinte.wrapping_sub(r.trace(t));
        Some(Arc::unwrap_or_clone(r))
    }

    /// Rangée de `t`.
    pub fn de(&self, t: TileId) -> Option<&Rangee> {
        self.tiles.get(&t).map(Arc::as_ref)
    }

    /// Toutes les rangées, dans l'ordre des tiles.
    pub fn toutes(&self) -> impl Iterator<Item = (&TileId, &Rangee)> {
        self.tiles.iter().map(|(t, r)| (t, r.as_ref()))
    }

    /// Tiles rangées.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Aucune tile rangée.
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Empreinte de toutes les rangées, pour le hash d'état.
    pub fn empreinte(&self) -> u64 {
        self.empreinte
    }

    /// Octets rangés en tout.
    pub fn octets(&self) -> usize {
        self.tiles.values().map(|r| r.octets.len()).sum()
    }
}

impl Sauver for Rangees {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.varint(self.tiles.len() as u64);
        for (t, r) in &self.tiles {
            w.tile(*t);
            r.ecrire(w);
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let mut x = Rangees::default();
        for _ in 0..r.count()? {
            let t = r.tile()?;
            x.ranger(t, Rangee::lire(r)?);
        }
        Ok(x)
    }
}

/// Les octets d'un bloc, sans passer par un appel par octet.
impl Sauver for Rangee {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        w.varint(self.octets.len() as u64);
        w.bytes(&self.octets);
        self.a_placer.ecrire(w);
        self.communes.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let n = r.count()?;
        if !n.is_multiple_of(OCTETS) {
            return Err(beta1_common::codec::Invalid);
        }
        let octets = r.slice(n)?.to_vec();
        Ok(Rangee { octets, a_placer: u32::lire(r)?, communes: Vec::lire(r)? })
    }
}

/// Range les zombies des tiles qui se désactivent (phase Tiles, [`crate::tiles::Rangement`]) :
/// ceux qui ont une place, ceux qui attendent la leur, et ceux entrés dans ses bâtiments.
pub fn ranger(
    donnees: Res<Donnees>,
    mut desactivees: MessageReader<TileDesactivee>,
    tiles: Query<(&TileActive, &Zombies)>,
    mut stocks: ResMut<super::Stocks>,
    mut rangees: ResMut<Rangees>,
    mut dedans: ResMut<super::batiments::ZombiesDedans>,
) {
    for d in desactivees.read() {
        let Ok((tile, z)) = tiles.get(d.entite) else { continue };
        let mut r =
            Rangee { octets: Vec::with_capacity(z.liste.len() * OCTETS), a_placer: z.sans_place, communes: Vec::new() };
        for zombie in &z.liste {
            encoder(&mut r.octets, zombie);
        }
        if let Some(p) = &z.peuplement {
            r.octets.extend_from_slice(&p.ranges[p.lus as usize * OCTETS..]);
            r.a_placer += p.a_placer - p.place;
        }
        let entres: Vec<(TileId, u64)> = dedans.0.range((d.tile, 0)..=(d.tile, u64::MAX)).map(|(k, _)| *k).collect();
        for k in entres {
            r.a_placer += dedans.0.remove(&k).map_or(0, |v| v.len() as u32);
        }
        if let Some(com) = tile.terrain.communes.as_ref() {
            let mut par_code: BTreeMap<u32, u32> = BTreeMap::new();
            for k in 0..r.places() as usize {
                if let Some(code) = com.code_en(decoder(&r.octets, k).0) {
                    *par_code.entry(code).or_default() += 1;
                }
            }
            if let Some(f) = com.fragments.first()
                && r.a_placer > 0
            {
                *par_code.entry(f.code).or_default() += r.a_placer;
            }
            r.communes = par_code.into_iter().collect();
        }
        if let Some(k) = donnees.0.as_ref().and_then(|p| p.national.rank(d.tile)) {
            let n = stocks.n(k) + r.total();
            stocks.poser(k, n);
        }
        info!("tile ({}, {}) : {} zombies rangés, {} sans place", d.tile.ix, d.tile.iy, r.places(), r.a_placer);
        rangees.ranger(d.tile, r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_zombie_range_revient_au_64e_de_metre() {
        let mut z = Zombie::new(4, IdZombie(3), [-499.99, 312.345], -1.0);
        z.etat = super::super::Etat::Chasse;
        let mut o = Vec::new();
        encoder(&mut o, &z);
        z.local = [499.999, -500.0];
        z.cap = 7.0;
        encoder(&mut o, &z);
        assert_eq!(o.len(), 2 * OCTETS);
        let (l, cap, g) = decoder(&o, 0);
        assert_eq!(g, IdZombie(3));
        assert!((l[0] + 499.99).abs() <= 1.0 / 64.0 && (l[1] - 312.345).abs() <= 1.0 / 64.0, "{l:?}");
        let tour = std::f32::consts::TAU;
        assert!(((cap - (-1.0f32).rem_euclid(tour)).abs()) <= tour / 256.0, "{cap}");
        let (l, cap, _) = decoder(&o, 1);
        // Toujours dans la tile, même au bord.
        assert!(l[0] < 500.0 && l[1] >= -500.0, "{l:?}");
        assert!((cap - 7.0f32.rem_euclid(tour)).abs() <= tour / 256.0);
    }

    #[test]
    fn empreinte_tenue_a_jour() {
        let t = TileId { ix: 3, iy: -2 };
        let mut a = Rangees::default();
        let r = Rangee { octets: vec![1; 3 * OCTETS], a_placer: 2, communes: vec![(29155, 5)] };
        assert_eq!(r.total(), 5);
        a.ranger(t, r.clone());
        let pleine = a.empreinte();
        assert_ne!(pleine, 0);
        a.ranger(t, r.clone());
        assert_eq!(a.empreinte(), pleine, "ranger deux fois la même chose");
        assert_eq!(a.retirer(t), Some(r));
        assert_eq!(a.empreinte(), 0);
        assert_eq!(a.retirer(t), None);
    }
}
