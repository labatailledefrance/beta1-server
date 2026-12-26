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
//! Des zombies en partent et y arrivent encore ([`super::migration`]). On ne la récrit pas pour
//! autant : son [`Journal`] note combien, par quel bord, et l'activation le rejoue, comme un journal
//! d'écriture anticipée au démarrage d'une base. Les partis sont les plus proches du bord de sortie ;
//! les arrivés se placent le long du bord d'entrée.
//!
//! Une rangée garde aussi le compte de ses zombies **par commune** (A-19) : la vue contrôle
//! ne les répartit pas au prorata des habitants, une commune reprise reste verte. Un zombie qui
//! arrive compte dans la commune de son bord d'entrée.
//!
//! Le hash d'état couvre les rangées par une empreinte d'ensemble tenue à jour, comme les
//! compteurs ; l'instantané les garde.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::TileId;
use beta1_common::rng::hash3;
use beta1_common::tile::sections::Communes;

use super::placement::{BORDS, point_du_bord};
use super::{Zombie, Zombies};
use crate::catalogue::IdZombie;
use crate::etat::format::Sauver;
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
    /// Commune de chaque bord ([`BORDS`]) : celle des zombies qui y arrivent ; 0 : aucune.
    pub bords: [u32; 4],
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

    /// Retire les partis : par chaque bord, les zombies placés qui en sont les plus proches, puis des
    /// zombies sans place.
    fn retirer_partis(&mut self, departs: [u32; 4]) {
        for (bord, n) in departs.into_iter().enumerate().filter(|x| x.1 > 0) {
            let places = self.places();
            let k = n.min(places) as usize;
            let mut rangs: Vec<(u16, u32)> = (0..places).map(|i| (self.ecart_au_bord(i, bord), i)).collect();
            if (1..rangs.len()).contains(&k) {
                rangs.select_nth_unstable(k - 1);
            }
            let mut partis: Vec<u32> = rangs[..k].iter().map(|x| x.1).collect();
            partis.sort_unstable();
            let mut partis = partis.into_iter().peekable();
            let mut gardes = Vec::with_capacity(self.octets.len() - k * OCTETS);
            for (i, z) in self.octets.as_chunks::<OCTETS>().0.iter().enumerate() {
                if partis.next_if_eq(&(i as u32)).is_none() {
                    gardes.extend_from_slice(z);
                }
            }
            self.octets = gardes;
            self.a_placer = self.a_placer.saturating_sub(n - k as u32);
        }
    }

    /// Du zombie placé de rang `k` au bord `bord` (1/64 m).
    fn ecart_au_bord(&self, k: u32, bord: usize) -> u16 {
        let b = &self.octets[k as usize * OCTETS..];
        let (x, y) = (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
        match BORDS[bord] {
            (-1, _) => x,
            (1, _) => COTE - x,
            (_, -1) => y,
            _ => COTE - y,
        }
    }
}

/// Dernière position rangée le long d'un côté de la tile (1/64 m).
const COTE: u16 = 63_999;

/// Zombies partis d'une tile rangée et arrivés dans elle depuis sa désactivation, par bord
/// ([`BORDS`]) : ce que l'activation rejoue (A-01, P-04). Huit nombres, quelle que soit la durée :
/// l'ordre des mouvements ne change rien à ce qu'on en voit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Journal {
    /// Arrivés, encore là.
    pub arrivees: [u32; 4],
    /// Partis, parmi ceux de la rangée.
    pub departs: [u32; 4],
}

crate::etat::format::sauver_struct!(Journal { arrivees, departs });

impl Journal {
    /// `n` zombies sortent par `bord` d'une tile qui en a rangé `ranges` : les derniers arrivés par là,
    /// puis ceux de la rangée, puis les arrivés par les autres bords.
    fn partir(&mut self, bord: usize, n: u32, ranges: u32) {
        let mut reste = n;
        let mut prendre = |x: &mut u32| {
            let pris = reste.min(*x);
            *x -= pris;
            reste -= pris;
            pris
        };
        prendre(&mut self.arrivees[bord]);
        let mut presents = ranges.saturating_sub(self.departs.iter().sum());
        self.departs[bord] += prendre(&mut presents);
        self.arrivees.iter_mut().for_each(|x| {
            prendre(x);
        });
    }

    /// Zombies de la tile, qui en a rangé `ranges`.
    fn total(&self, ranges: u32) -> u32 {
        ranges.saturating_sub(self.departs.iter().sum()) + self.arrivees.iter().sum::<u32>()
    }

    /// Zombies par commune de la tile rangée en `r` : les partis comptaient dans la commune de leur bord,
    /// puis dans les autres.
    fn communes(&self, r: &Rangee) -> Vec<(u32, u32)> {
        if *self == Journal::default() {
            return r.communes.clone();
        }
        let mut par_code: BTreeMap<u32, u32> = r.communes.iter().copied().collect();
        for (&code, &n) in r.bords.iter().zip(&self.departs) {
            let mut reste = n;
            let codes: Vec<u32> = std::iter::once(code).chain(par_code.keys().copied()).collect();
            for x in codes {
                if let Some(x) = par_code.get_mut(&x) {
                    let pris = reste.min(*x);
                    *x -= pris;
                    reste -= pris;
                }
            }
        }
        for (&code, &n) in r.bords.iter().zip(&self.arrivees).filter(|x| *x.0 != 0) {
            *par_code.entry(code).or_default() += n;
        }
        par_code.into_iter().filter(|x| x.1 > 0).collect()
    }

    /// Sa part de l'empreinte ; nulle s'il est vide.
    fn trace(&self, t: TileId) -> u64 {
        if *self == Journal::default() {
            return 0;
        }
        let h = hash3(0x4a4f_5552, t.ix as u32 as u64, t.iy as u32 as u64);
        self.arrivees.iter().chain(&self.departs).fold(h, |h, &n| hash3(h, u64::from(n), 0))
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
    /// Journaux des tiles rangées ; une tile sans mouvement n'en a pas.
    journaux: BTreeMap<TileId, Journal>,
    empreinte: u64,
}

impl Rangees {
    /// Range les zombies de `t` (remplace une rangée précédente).
    pub fn ranger(&mut self, t: TileId, r: Rangee) {
        self.retirer(t);
        self.empreinte = self.empreinte.wrapping_add(r.trace(t));
        self.tiles.insert(t, Arc::new(r));
    }

    /// Reprend la rangée de `t` (activation), sans les zombies qui en sont partis ; et ceux qui y sont
    /// arrivés, par bord : ils n'ont pas encore de place, mais ses communes les comptent.
    pub fn retirer(&mut self, t: TileId) -> Option<(Rangee, [u32; 4])> {
        let r = self.tiles.remove(&t)?;
        self.empreinte = self.empreinte.wrapping_sub(r.trace(t));
        let mut r = Arc::unwrap_or_clone(r);
        let j = self.journal(t);
        self.noter(t, Journal::default());
        r.communes = j.communes(&r);
        r.retirer_partis(j.departs);
        Some((r, j.arrivees))
    }

    /// Journal de `t` ; vide si rien n'y a bougé.
    pub fn journal(&self, t: TileId) -> Journal {
        self.journaux.get(&t).copied().unwrap_or_default()
    }

    fn noter(&mut self, t: TileId, j: Journal) {
        self.empreinte = self.empreinte.wrapping_sub(self.journal(t).trace(t)).wrapping_add(j.trace(t));
        if j == Journal::default() {
            self.journaux.remove(&t);
        } else {
            self.journaux.insert(t, j);
        }
    }

    /// `n` zombies entrent par `bord` dans `t` ; sans effet si elle n'est pas rangée.
    pub fn arriver(&mut self, t: TileId, bord: usize, n: u32) {
        if self.tiles.contains_key(&t) {
            let mut j = self.journal(t);
            j.arrivees[bord] += n;
            self.noter(t, j);
        }
    }

    /// `n` zombies sortent de `t` par `bord` ; sans effet si elle n'est pas rangée.
    pub fn partir(&mut self, t: TileId, bord: usize, n: u32) {
        if let Some(r) = self.tiles.get(&t) {
            let mut j = self.journal(t);
            j.partir(bord, n, r.total());
            self.noter(t, j);
        }
    }

    /// Zombies de chaque tile rangée, en tout et par commune, dans l'ordre des tiles.
    pub fn par_commune(&self) -> impl Iterator<Item = (TileId, u32, Vec<(u32, u32)>)> {
        self.tiles.iter().map(|(t, r)| {
            let j = self.journal(*t);
            (*t, j.total(r.total()), j.communes(r))
        })
    }

    /// Zombies de la tile rangée `t`, en tout et dans la commune de code `code`.
    pub fn de_la_commune(&self, t: TileId, code: u32) -> Option<(u32, u32)> {
        let r = self.tiles.get(&t)?;
        let j = self.journal(t);
        let siens = j.communes(r).into_iter().filter(|x| x.0 == code).map(|x| x.1).sum();
        Some((j.total(r.total()), siens))
    }

    /// Rangée de `t`, sans son journal.
    pub fn de(&self, t: TileId) -> Option<&Rangee> {
        self.tiles.get(&t).map(Arc::as_ref)
    }

    /// Toutes les rangées, sans leur journal, dans l'ordre des tiles.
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
        self.journaux.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let mut x = Rangees::default();
        for _ in 0..r.count()? {
            let t = r.tile()?;
            x.ranger(t, Rangee::lire(r)?);
        }
        for (t, j) in BTreeMap::<TileId, Journal>::lire(r)? {
            x.noter(t, j);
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
        self.bords.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let n = r.count()?;
        if !n.is_multiple_of(OCTETS) {
            return Err(beta1_common::codec::Invalid);
        }
        let octets = r.slice(n)?.to_vec();
        Ok(Rangee { octets, a_placer: u32::lire(r)?, communes: Vec::lire(r)?, bords: Sauver::lire(r)? })
    }
}

/// Commune de chaque bord ([`BORDS`]) : celle qui le longe le plus, sinon la première de la tile.
fn communes_des_bords(com: &Communes) -> [u32; 4] {
    let premiere = com.fragments.first().map_or(0, |f| f.code);
    std::array::from_fn(|bord| {
        let mut parts: BTreeMap<u32, u32> = BTreeMap::new();
        for k in 0..40 {
            if let Some(code) = com.code_en(point_du_bord(bord, k as f32 * 25.0 - 487.5, 490.0)) {
                *parts.entry(code).or_default() += 1;
            }
        }
        parts.into_iter().max_by_key(|&(code, n)| (n, Reverse(code))).map_or(premiere, |x| x.0)
    })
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
            Rangee { octets: Vec::with_capacity(z.liste.len() * OCTETS), a_placer: z.sans_place, ..Rangee::default() };
        for zombie in &z.liste {
            encoder(&mut r.octets, zombie);
        }
        if let Some(p) = &z.peuplement {
            r.octets.extend_from_slice(&p.ranges[p.lus as usize * OCTETS..]);
            r.a_placer += p.a_placer - p.place + p.arrivees.iter().sum::<u32>();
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
            r.bords = communes_des_bords(com);
        }
        if let Some(k) = donnees.0.as_ref().and_then(|p| p.national.rank(d.tile)) {
            let n = stocks.n(k) + r.total();
            stocks.poser(k, n);
        }
        debug!(ix = d.tile.ix, iy = d.tile.iy, "tile : {} zombies rangés, {} sans place", r.places(), r.a_placer);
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
        let r = Rangee { octets: vec![1; 3 * OCTETS], a_placer: 2, communes: vec![(29155, 5)], bords: [29155; 4] };
        assert_eq!(r.total(), 5);
        a.ranger(t, r.clone());
        let pleine = a.empreinte();
        assert_ne!(pleine, 0);
        a.ranger(t, r.clone());
        assert_eq!(a.empreinte(), pleine, "ranger deux fois la même chose");
        assert_eq!(a.retirer(t), Some((r, [0; 4])));
        assert_eq!(a.empreinte(), 0);
        assert_eq!(a.retirer(t), None);
    }

    /// Trois zombies d'ouest en est, un sans place ; Brest à l'ouest, Guipavas à l'est.
    fn rangee() -> Rangee {
        let mut octets = Vec::new();
        for x in [-400.0, 0.0, 400.0] {
            encoder(&mut octets, &Zombie::new(0, IdZombie(0), [x, 0.0], 0.0));
        }
        Rangee { octets, a_placer: 1, communes: vec![(29019, 2), (29075, 2)], bords: [29019, 29075, 29019, 29019] }
    }

    fn abscisses(r: &Rangee) -> Vec<f32> {
        (0..r.places() as usize).map(|k| decoder(&r.octets, k).0[0]).collect()
    }

    #[test]
    fn le_journal_rejoue_departs_et_arrivees() {
        let t = TileId { ix: 3, iy: -2 };
        let mut a = Rangees::default();
        a.ranger(t, rangee());
        let sans = a.empreinte();
        a.partir(t, 1, 1);
        a.arriver(t, 0, 5);
        assert_ne!(a.empreinte(), sans, "l'empreinte couvre le journal");
        assert_eq!(a.de(t), Some(&rangee()), "la rangée n'est pas récrite");
        assert_eq!(a.par_commune().collect::<Vec<_>>(), [(t, 8, vec![(29019, 7), (29075, 1)])]);
        // Relu d'un instantané, le même.
        let mut w = beta1_common::codec::Writer::default();
        a.ecrire(&mut w);
        assert_eq!(Rangees::lire(&mut beta1_common::codec::Reader::new(&w.buf)), Ok(a.clone()));
        let (r, arrivees) = a.retirer(t).unwrap();
        assert_eq!(
            (abscisses(&r), r.a_placer, arrivees),
            (vec![-400.0, 0.0], 1, [5, 0, 0, 0]),
            "le plus à l'est parti"
        );
        assert_eq!((a.empreinte(), a.journal(t)), (0, Journal::default()));
        // Une tile jamais active n'a pas de journal : son compteur suffit.
        a.arriver(t, 0, 5);
        a.partir(t, 0, 1);
        assert_eq!(a, Rangees::default());
    }

    #[test]
    fn partent_les_arrives_du_bord_puis_les_ranges_puis_les_autres() {
        let t = TileId { ix: 0, iy: 0 };
        let mut a = Rangees::default();
        a.ranger(t, rangee());
        a.arriver(t, 0, 2);
        a.arriver(t, 2, 3);
        a.partir(t, 0, 3);
        assert_eq!(a.journal(t), Journal { arrivees: [0, 0, 3, 0], departs: [1, 0, 0, 0] });
        a.partir(t, 3, 5);
        assert_eq!(a.journal(t), Journal { arrivees: [0, 0, 1, 0], departs: [1, 0, 0, 3] });
        assert_eq!(a.par_commune().collect::<Vec<_>>(), [(t, 1, vec![(29019, 1)])]);
        let (r, arrivees) = a.retirer(t).unwrap();
        assert_eq!((r.total(), arrivees.iter().sum::<u32>()), (0, 1));
    }
}
