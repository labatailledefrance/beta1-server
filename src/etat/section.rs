//! Une section de l'état ([`super`]) : l'état d'une donnée à un tick, ses octets et leur empreinte.

use std::borrow::Cow;

use bevy::tasks::{ComputeTaskPool, TaskPool};

use beta1_common::codec::Writer;

use super::Sauver;

/// Octets à partir desquels un morceau s'écrit à part, sur un autre thread : une fraction de milliseconde de travail. Plus
/// gros, un seul retenait le tick pendant que les autres cœurs attendaient.
const MORCEAU: usize = 1 << 18;

/// Une valeur copiée, à encoder plus tard.
trait Encoder: Send + Sync {
    fn encoder(&self, w: &mut Writer);
}

impl<T: Sauver + Send + Sync> Encoder for T {
    fn encoder(&self, w: &mut Writer) {
        self.ecrire(w);
    }
}

enum Contenu {
    /// Octets, en morceaux à la suite.
    Octets(Vec<Vec<u8>>),
    Copie(Box<dyn Encoder>),
}

/// Section relevée : son contenu et l'empreinte que le hash d'état en garde.
pub struct Section {
    empreinte: u64,
    contenu: Contenu,
}

impl Section {
    /// Section écrite tout de suite par `ecrire` ; son empreinte est celle de ses octets.
    pub fn ecrite(ecrire: impl FnOnce(&mut Writer)) -> Section {
        let mut w = Writer::default();
        ecrire(&mut w);
        Section::from(w.buf)
    }

    /// Section d'une valeur.
    pub fn de<T: Sauver>(valeur: &T) -> Section {
        Section::ecrite(|w| valeur.ecrire(w))
    }

    /// Section d'une donnée volumineuse, qui tient son empreinte à jour elle-même : le tick n'en
    /// fait qu'une copie, encodée ensuite par le thread des instantanés.
    pub fn copie<T: Sauver + Send + Sync + 'static>(valeur: T, empreinte: u64) -> Section {
        Section { empreinte, contenu: Contenu::Copie(Box::new(valeur)) }
    }

    /// Ce que le hash d'état garde de la section.
    pub(super) fn empreinte(&self) -> u64 {
        self.empreinte
    }

    pub(super) fn octets(&self) -> Cow<'_, [u8]> {
        match &self.contenu {
            Contenu::Octets(m) if m.len() == 1 => Cow::Borrowed(&m[0]),
            Contenu::Octets(m) => Cow::Owned(m.concat()),
            Contenu::Copie(c) => {
                let mut w = Writer::default();
                c.encoder(&mut w);
                Cow::Owned(w.buf)
            }
        }
    }

    /// Écrit la longueur de la section, puis ses octets.
    pub(super) fn ecrire(&self, w: &mut Writer) {
        if let Contenu::Octets(m) = &self.contenu {
            w.u64(m.iter().map(Vec::len).sum::<usize>() as u64);
            m.iter().for_each(|o| w.bytes(o));
        } else {
            let octets = self.octets();
            w.u64(octets.len() as u64);
            w.bytes(&octets);
        }
    }
}

impl From<Vec<u8>> for Section {
    fn from(octets: Vec<u8>) -> Section {
        let empreinte = abreger(&blake3::hash(&octets));
        Section { empreinte, contenu: Contenu::Octets(vec![octets]) }
    }
}

fn abreger(h: &blake3::Hash) -> u64 {
    let mut e = [0u8; 8];
    e.copy_from_slice(&h.as_bytes()[..8]);
    u64::from_le_bytes(e)
}

type Ecrire<'a> = Box<dyn FnOnce(&mut Writer) + Send + 'a>;

/// Section très volumineuse, sans empreinte à elle (un grand incendie : plus d'un gigaoctet) :
/// écrite et hachée en morceaux, en parallèle. Les mêmes octets que [`Section::de`] ; ils se
/// relisent d'affilée. La coupe ne suit que les données : l'empreinte ne dépend pas des threads.
#[derive(Default)]
pub struct Morceaux<'a> {
    /// Chacun, avec sa taille estimée (octets).
    morceaux: Vec<(usize, Vec<Ecrire<'a>>)>,
}

impl<'a> Morceaux<'a> {
    /// Ajoute `ecrire`, qui écrit environ `taille` octets.
    pub fn ajouter(&mut self, taille: usize, ecrire: impl FnOnce(&mut Writer) + Send + 'a) {
        if self.morceaux.last().is_none_or(|m| m.0 >= MORCEAU) {
            self.morceaux.push((0, Vec::new()));
        }
        if let Some(m) = self.morceaux.last_mut() {
            m.0 += taille;
            m.1.push(Box::new(ecrire));
        }
    }

    /// Ajoute une valeur, courte.
    pub fn valeur<T: Sauver + Sync>(&mut self, valeur: &'a T) {
        self.ajouter(0, |w| valeur.ecrire(w));
    }

    /// Ajoute une liste d'`elements`, chacun d'environ `taille` octets, comme un `Vec` ou une
    /// `BTreeMap` les écrivent.
    pub fn liste<E: Send + 'a>(
        &mut self,
        elements: impl ExactSizeIterator<Item = E>,
        taille: impl Fn(&E) -> usize,
        ecrire: fn(&E, &mut Writer),
    ) {
        let n = elements.len() as u64;
        self.ajouter(0, move |w| w.varint(n));
        let (mut paquet, mut octets) = (Vec::new(), 0);
        for e in elements {
            octets += taille(&e);
            paquet.push(e);
            if octets >= MORCEAU {
                let p = std::mem::take(&mut paquet);
                self.ajouter(octets, move |w| p.iter().for_each(|e| ecrire(e, w)));
                octets = 0;
            }
        }
        self.ajouter(octets, move |w| paquet.iter().for_each(|e| ecrire(e, w)));
    }

    /// La section : ses morceaux écrits sur les threads de la simulation.
    pub fn section(self) -> Section {
        // Un seul : sur place.
        if self.morceaux.len() < 2 {
            return Section::ecrite(|w| self.morceaux.into_iter().flat_map(|m| m.1).for_each(|ecrire| ecrire(w)));
        }
        let ecrits: Vec<(Vec<u8>, blake3::Hash)> = ComputeTaskPool::get_or_init(TaskPool::default).scope(|s| {
            for (taille, m) in self.morceaux {
                s.spawn(async move {
                    let mut w = Writer::default();
                    // D'avance : agrandi au fil de l'écriture, le tampon serait recopié plusieurs fois.
                    w.buf.reserve(taille);
                    m.into_iter().for_each(|ecrire| ecrire(&mut w));
                    let h = blake3::hash(&w.buf);
                    (w.buf, h)
                });
            }
        });
        let empreintes: Vec<u8> = ecrits.iter().flat_map(|(_, h)| *h.as_bytes()).collect();
        let empreinte = abreger(&blake3::hash(&empreintes));
        Section { empreinte, contenu: Contenu::Octets(ecrits.into_iter().map(|x| x.0).collect()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// En morceaux, les octets sont ceux de la valeur entière, et l'empreinte ne tient qu'à eux.
    #[test]
    fn des_morceaux_comme_d_un_seul_tenant() {
        let v: Vec<Vec<u64>> = (0..40).map(|k| (0..k * 5000).collect()).collect();
        let en_morceaux = |v: &Vec<Vec<u64>>| {
            let mut m = Morceaux::default();
            m.liste(v.iter(), |x| x.len() * 8, |x, w| x.ecrire(w));
            m.valeur(&7u32);
            assert!(m.morceaux.len() > 5, "{} morceaux", m.morceaux.len());
            m.section()
        };
        let s = en_morceaux(&v);
        let entier = Section::ecrite(|w| (v.clone(), 7u32).ecrire(w));
        assert!(s.octets() == entier.octets());
        let ecrit = |s: &Section| {
            let mut w = Writer::default();
            s.ecrire(&mut w);
            w.buf
        };
        assert!(ecrit(&s) == ecrit(&entier));
        assert_eq!(s.empreinte(), en_morceaux(&v).empreinte());
        let mut autre = v.clone();
        autre[39][100_000] ^= 1;
        assert_ne!(s.empreinte(), en_morceaux(&autre).empreinte());
        // Rien à écrire : une section vide.
        assert!(Morceaux::default().section().octets().is_empty());
    }
}
