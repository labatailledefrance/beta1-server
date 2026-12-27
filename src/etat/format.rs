//! Format des instantanés : un trait [`Sauver`] pour chaque type sauvegardé,
//! écrit à la main sur le codec de `beta1-common`, comme le protocole.
//!
//! Les flottants sont gardés **au bit près** (P-06 : une reprise refait
//! exactement la partie continuée), les listes avec leur longueur, les
//! collections triées dans leur ordre. Chaque structure déclare ses champs une
//! fois, avec [`sauver_struct`], dans le module qui la définit (il voit ses
//! champs privés).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use beta1_common::catalogue::{
    AeronefInitial, Colis, ConstructionInitiale, Echelon, GroupeInitial, IdAeronef, IdArme, IdBombe, IdConstruction,
    IdFormation, IdItineraire, IdNavire, IdRegiment, IdRessource, IdTrain, IdUnite, IdZombie, NavireInitial,
};
use beta1_common::codec::{Invalid, Reader, Result, Writer};
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};
use beta1_common::piste::sommaire::Sommaire;
use beta1_common::piste::{Piste, Rang, RefPiste};
use beta1_common::protocol::{
    Assise, Consigne, Destination, EtapeConvoi, EtapeNavette, EtatFret, EtatPoche, EtatTrain, Forme, Liaison, Parcours,
    Patrouille, PhaseVol, Plages, ZonePose, ecrire_consigne, lire_consigne,
};

/// Un type qui s'écrit dans un instantané et s'y relit à l'identique.
pub trait Sauver: Sized {
    /// Écrit la valeur.
    fn ecrire(&self, w: &mut Writer);
    /// Relit une valeur écrite par [`Sauver::ecrire`].
    fn lire(r: &mut Reader) -> Result<Self>;
}

/// Déclare [`Sauver`] pour une structure, champ par champ, dans l'ordre donné.
macro_rules! sauver_struct {
    ($t:ty { $($champ:ident),* $(,)? }) => {
        impl $crate::etat::format::Sauver for $t {
            fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
                $( $crate::etat::format::Sauver::ecrire(&self.$champ, w); )*
            }
            fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
                Ok(Self { $( $champ: $crate::etat::format::Sauver::lire(r)?, )* })
            }
        }
    };
}
pub(crate) use sauver_struct;

/// Déclare [`Sauver`] pour une énumération sans données, par son rang. Une variante oubliée ne compile pas : relue, elle
/// rendrait l'instantané illisible, et la partie impossible à reprendre.
macro_rules! sauver_enum {
    ($t:ident { $($variante:ident),* $(,)? }) => {
        impl $crate::etat::format::Sauver for $t {
            fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
                w.u8(match self {
                    $( $t::$variante => $t::$variante as u8, )*
                });
            }
            fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
                let n = r.u8()?;
                [$( $t::$variante ),*].into_iter().find(|v| *v as u8 == n).ok_or(beta1_common::codec::Invalid)
            }
        }
    };
}
pub(crate) use sauver_enum;

/// Déclare [`Sauver`] pour un type à un seul champ public (`Type(pub T)`).
macro_rules! sauver_newtype {
    ($($t:ident),* $(,)?) => {
        $(
            impl $crate::etat::format::Sauver for $t {
                fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
                    $crate::etat::format::Sauver::ecrire(&self.0, w);
                }
                fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
                    Ok($t($crate::etat::format::Sauver::lire(r)?))
                }
            }
        )*
    };
}
pub(crate) use sauver_newtype;

macro_rules! entiers {
    ($($t:ty => $e:ident),* $(,)?) => {
        $(
            impl Sauver for $t {
                fn ecrire(&self, w: &mut Writer) {
                    w.$e(*self);
                }
                fn lire(r: &mut Reader) -> Result<Self> {
                    r.$e()
                }
            }
        )*
    };
}
entiers!(u8 => u8, u16 => u16, u32 => u32, u64 => u64, i32 => i32, i64 => i64);

impl Sauver for usize {
    fn ecrire(&self, w: &mut Writer) {
        w.varint(*self as u64);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        usize::try_from(r.varint()?).map_err(|_| Invalid)
    }
}

impl Sauver for f32 {
    fn ecrire(&self, w: &mut Writer) {
        w.u32(self.to_bits());
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(f32::from_bits(r.u32()?))
    }
}

impl Sauver for f64 {
    fn ecrire(&self, w: &mut Writer) {
        w.u64(self.to_bits());
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(f64::from_bits(r.u64()?))
    }
}

impl Sauver for bool {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(u8::from(*self));
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        match r.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Invalid),
        }
    }
}

impl Sauver for String {
    fn ecrire(&self, w: &mut Writer) {
        w.string(self);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        r.string()
    }
}

impl<T: Sauver> Sauver for Option<T> {
    fn ecrire(&self, w: &mut Writer) {
        match self {
            None => w.u8(0),
            Some(v) => {
                w.u8(1);
                v.ecrire(w);
            }
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        match r.u8()? {
            0 => Ok(None),
            1 => Ok(Some(T::lire(r)?)),
            _ => Err(Invalid),
        }
    }
}

/// Lit `n` éléments ; `n` est borné par les octets restants (un élément tient au moins en un octet).
fn lire_n<T: Sauver>(r: &mut Reader) -> Result<Vec<T>> {
    let n = r.count()?;
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(T::lire(r)?);
    }
    Ok(v)
}

impl<T: Sauver> Sauver for Vec<T> {
    fn ecrire(&self, w: &mut Writer) {
        w.varint(self.len() as u64);
        for x in self {
            x.ecrire(w);
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        lire_n(r)
    }
}

impl<T: Sauver> Sauver for VecDeque<T> {
    fn ecrire(&self, w: &mut Writer) {
        w.varint(self.len() as u64);
        for x in self {
            x.ecrire(w);
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(lire_n(r)?.into())
    }
}

impl<T: Sauver + Ord> Sauver for BTreeSet<T> {
    fn ecrire(&self, w: &mut Writer) {
        w.varint(self.len() as u64);
        for x in self {
            x.ecrire(w);
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(lire_n(r)?.into_iter().collect())
    }
}

impl<K: Sauver + Ord, V: Sauver> Sauver for BTreeMap<K, V> {
    fn ecrire(&self, w: &mut Writer) {
        w.varint(self.len() as u64);
        for (k, v) in self {
            k.ecrire(w);
            v.ecrire(w);
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(lire_n::<(K, V)>(r)?.into_iter().collect())
    }
}

impl<A: Sauver, B: Sauver> Sauver for (A, B) {
    fn ecrire(&self, w: &mut Writer) {
        self.0.ecrire(w);
        self.1.ecrire(w);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok((A::lire(r)?, B::lire(r)?))
    }
}

impl<A: Sauver, B: Sauver, C: Sauver> Sauver for (A, B, C) {
    fn ecrire(&self, w: &mut Writer) {
        self.0.ecrire(w);
        self.1.ecrire(w);
        self.2.ecrire(w);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok((A::lire(r)?, B::lire(r)?, C::lire(r)?))
    }
}

impl<T: Sauver, const N: usize> Sauver for [T; N] {
    fn ecrire(&self, w: &mut Writer) {
        for x in self {
            x.ecrire(w);
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        let v = (0..N).map(|_| T::lire(r)).collect::<Result<Vec<T>>>()?;
        v.try_into().map_err(|_| Invalid)
    }
}

sauver_struct!(TileId { ix, iy });
sauver_struct!(Pos { tile, local });
sauver_struct!(Emprise { centre, axe, demi });
sauver_struct!(RefPiste { tile, rang });
sauver_struct!(Piste { centre, axe, longueur, largeur });
sauver_struct!(Sommaire { reference, piste, troncons });

impl Sauver for Rang {
    fn ecrire(&self, w: &mut Writer) {
        match *self {
            Rang::Dur(k) => (0u8, k).ecrire(w),
            Rang::Sommaire(n) => (1u8, n).ecrire(w),
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        match r.u8()? {
            0 => Ok(Rang::Dur(r.u16()?)),
            1 => Ok(Rang::Sommaire(r.u32()?)),
            _ => Err(Invalid),
        }
    }
}

sauver_struct!(ZonePose { centre, rayon });
sauver_struct!(Patrouille { centre, rayon, axe, forme });
sauver_struct!(GroupeInitial { position, cap, membres, rayon_degage, regiment, navire });
sauver_struct!(NavireInitial { genre, position, cap, porteur, nom, stocks, aviation, colons, groupe });
sauver_struct!(AeronefInitial { genre, position, cap, carburant, cargaison, chargement, pont, groupe });
sauver_struct!(ConstructionInitiale { genre, position, cap, niveau });
sauver_newtype!(
    IdAeronef,
    IdArme,
    IdBombe,
    IdConstruction,
    IdFormation,
    IdItineraire,
    IdNavire,
    IdTrain,
    IdRegiment,
    IdRessource,
    IdUnite,
    IdZombie,
    Plages
);

impl Sauver for Destination {
    fn ecrire(&self, w: &mut Writer) {
        match self {
            Destination::Depot(n) => {
                w.u8(0);
                n.ecrire(w);
            }
            Destination::Point(p) => {
                w.u8(1);
                p.ecrire(w);
            }
            Destination::Unite(n) => {
                w.u8(2);
                n.ecrire(w);
            }
            Destination::ABord => w.u8(3),
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => Destination::Depot(Sauver::lire(r)?),
            1 => Destination::Point(Sauver::lire(r)?),
            2 => Destination::Unite(Sauver::lire(r)?),
            3 => Destination::ABord,
            _ => return Err(Invalid),
        })
    }
}

/// Consigne d'une formation (D-01) : l'encodage du protocole, qui arrondit les positions au 64e de mètre, comme les
/// joueurs les donnent ; puis, au bit près, celle que le serveur calcule lui-même : la place d'une subordonnée dans le
/// dispositif, le centre d'une pose. Sans elle, un monde repris n'enverrait plus tout à fait au même endroit.
impl Sauver for Consigne {
    fn ecrire(&self, w: &mut Writer) {
        ecrire_consigne(w, self);
        if let Consigne::Rejoindre { but: calculee } | Consigne::Batir { zone: calculee } = self {
            calculee.ecrire(w);
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        let mut consigne = lire_consigne(r)?;
        if let Consigne::Rejoindre { but: calculee } | Consigne::Batir { zone: calculee } = &mut consigne {
            *calculee = Sauver::lire(r)?;
        }
        Ok(consigne)
    }
}

sauver_struct!(Parcours { points, boucle });

/// Liaison de fret d'un navire (D-03) : l'encodage du protocole, celui de son ordre.
impl Sauver for Liaison {
    fn ecrire(&self, w: &mut Writer) {
        ecrire_consigne(w, &Consigne::Fret(self.clone()));
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        match lire_consigne(r)? {
            Consigne::Fret(liaison) => Ok(liaison),
            _ => Err(Invalid),
        }
    }
}

impl Sauver for EtatFret {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        EtatFret::TOUS.get(usize::from(r.u8()?)).copied().ok_or(Invalid)
    }
}

impl Sauver for Colis {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Colis::TOUTES.get(usize::from(r.u8()?)).copied().ok_or(Invalid)
    }
}

impl Sauver for Echelon {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Echelon::depuis(r.u8()?).ok_or(Invalid)
    }
}

impl Sauver for EtatTrain {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        EtatTrain::TOUS.get(usize::from(r.u8()?)).copied().ok_or(Invalid)
    }
}

impl Sauver for Assise {
    fn ecrire(&self, w: &mut Writer) {
        match *self {
            Assise::Sol => w.u8(0),
            Assise::Tunnel => w.u8(1),
            Assise::Tablier(z) => {
                w.u8(2);
                w.i16(z);
            }
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => Assise::Sol,
            1 => Assise::Tunnel,
            2 => Assise::Tablier(r.i16()?),
            _ => return Err(Invalid),
        })
    }
}

impl Sauver for EtapeNavette {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        EtapeNavette::depuis(r.u8()?).ok_or(Invalid)
    }
}

impl Sauver for EtapeConvoi {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        EtapeConvoi::TOUTES.get(usize::from(r.u8()?)).copied().ok_or(Invalid)
    }
}

impl Sauver for EtatPoche {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        EtatPoche::TOUS.get(usize::from(r.u8()?)).copied().ok_or(Invalid)
    }
}

sauver_enum!(Forme { Cercle, Huit });
sauver_enum!(PhaseVol { Pose, Montee, Croisiere, Descente, Panne, Roulage, Taxi, Treuil });

#[cfg(test)]
mod tests {
    use super::*;

    fn aller_retour<T: Sauver + PartialEq + std::fmt::Debug>(v: T) {
        let mut w = Writer::default();
        v.ecrire(&mut w);
        let mut r = Reader::new(&w.buf);
        assert_eq!(T::lire(&mut r), Ok(v));
        assert_eq!(r.finish(), Ok(()));
    }

    #[test]
    fn types_de_base() {
        // Flottants au bit près, NaN et zéro négatif compris.
        for bits in [0x7fc0_1234u32, (-0.0f32).to_bits(), 1.0f32.to_bits()] {
            let mut w = Writer::default();
            f32::from_bits(bits).ecrire(&mut w);
            assert_eq!(f32::lire(&mut Reader::new(&w.buf)).map(f32::to_bits), Ok(bits));
        }
        aller_retour(Some(Pos { tile: TileId { ix: 145, iy: 6838 }, local: [1.0 / 3.0, -499.99] }));
        aller_retour(vec![(IdRessource(3), 12.5f32)]);
        aller_retour(BTreeMap::from([(3u32, 9u64), (1, 2)]));
        aller_retour(VecDeque::from([[1.5f32, 2.0], [0.0, -1.0]]));
        aller_retour(Patrouille {
            centre: Pos { tile: TileId { ix: 1, iy: 2 }, local: [3.0, 4.0] },
            rayon: 900,
            axe: 12,
            forme: Forme::Huit,
        });
        aller_retour(PhaseVol::Roulage);
        // Une place du dispositif n'est pas ronde : elle se relit pourtant au bit près.
        let place = Pos { tile: TileId { ix: 145, iy: 6838 }, local: [5.2e-6, 1.0 / 3.0] };
        aller_retour(Consigne::Rejoindre { but: place });
        aller_retour(Consigne::Batir { zone: place });
        aller_retour(Consigne::Tenir);
        let mut r = Reader::new(&[2]);
        assert!(bool::lire(&mut r).is_err());
    }
}
