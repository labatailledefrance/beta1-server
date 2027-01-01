//! Fichier d'une partie enregistrée : un en-tête ([`Entete`]), puis des blocs ([`Bloc`]) au fil des
//! ticks. Chaque bloc est précédé de sa longueur et suivi d'une somme : un arrêt brutal ne coûte que
//! le bloc qui s'écrivait, un octet abîmé se voit au lieu de donner un autre monde.

use std::io::Read;
use std::sync::Arc;

use beta1_common::catalogue::IdRessource;
use beta1_common::codec::{Invalid, Reader, Writer};
use beta1_common::meteo::Prevision;
use beta1_common::protocol::ClientMessage;

use crate::commandement::{Cible, OrdreRecu};
use crate::dissuasion::Requete;
use crate::logistique::AjustementStock;
use crate::logistique::ajustements::Geste;
use crate::sante::{EtatRestaure, Restauration};
use crate::sauvegarde::Entete;

/// Début de chaque fichier.
pub const MAGIQUE: [u8; 8] = *b"LBDFORDR";
/// Version du format ; une autre version ne se rejoue pas. Une entrée ajoutée à la suite des autres la garde : les
/// enregistrements d'avant se lisent toujours pareil.
pub const FORMAT: u32 = 2;

/// Une entrée de la simulation, venue du dehors.
#[derive(Debug, Clone, PartialEq)]
pub enum Entree {
    /// Ordre d'un joueur.
    Ordre(OrdreRecu),
    /// Demande soumise au vote, ou voix.
    Requete {
        /// Connexion de l'auteur.
        origine: u64,
        /// Votant : son numéro dans cet enregistrement, jamais son adresse.
        votant: u32,
        /// La requête.
        requete: Requete,
    },
    /// Votants connectés, quand ils changent.
    Connectes(Vec<u32>),
    /// Prévision météo ingérée à ce tick.
    Meteo(Arc<Prevision>),
    /// Stock changé par l'administrateur.
    Ajustement(AjustementStock),
    /// État de toutes les unités restauré par l'administrateur.
    Restauration(Restauration),
}

/// Un bloc du fichier.
#[derive(Debug, Clone, PartialEq)]
pub enum Bloc {
    /// Entrées d'un tick, dans l'ordre où la simulation les a prises.
    Entrees {
        /// Le tick.
        tick: u64,
        /// Les entrées.
        liste: Vec<Entree>,
    },
    /// Hash d'état à la fin d'un tick où la partie l'a calculé : ce que le rejeu doit retrouver.
    Repere {
        /// Le tick.
        tick: u64,
        /// Le hash d'état.
        hash: u64,
    },
}

const B_ENTREES: u8 = 0;
const B_REPERE: u8 = 1;
const E_ORDRE: u8 = 0;
const E_REQUETE: u8 = 1;
const E_CONNECTES: u8 = 2;
const E_METEO: u8 = 3;
const E_AJUSTEMENT: u8 = 4;
const E_RESTAURATION: u8 = 5;
const G_AJOUTER: u8 = 0;
const G_RETIRER: u8 = 1;
const G_FIXER: u8 = 2;

impl Bloc {
    /// Tick du bloc.
    pub fn tick(&self) -> u64 {
        match self {
            Bloc::Entrees { tick, .. } | Bloc::Repere { tick, .. } => *tick,
        }
    }

    /// Octets du bloc dans le fichier : longueur, contenu, somme.
    pub fn encoder(&self) -> Vec<u8> {
        let mut c = Writer::default();
        match self {
            Bloc::Entrees { tick, liste } => {
                c.u8(B_ENTREES);
                c.varint(*tick);
                for e in liste {
                    e.ecrire(&mut c);
                }
            }
            Bloc::Repere { tick, hash } => {
                c.u8(B_REPERE);
                c.varint(*tick);
                c.u64(*hash);
            }
        }
        encadrer(&c.buf)
    }

    fn decoder(b: &[u8]) -> Result<Bloc, Invalid> {
        let mut r = Reader::new(b);
        let (genre, tick) = (r.u8()?, r.varint()?);
        let bloc = match genre {
            B_ENTREES => {
                let mut liste = Vec::new();
                while r.remaining() > 0 {
                    liste.push(Entree::lire(&mut r)?);
                }
                Bloc::Entrees { tick, liste }
            }
            B_REPERE => Bloc::Repere { tick, hash: r.u64()? },
            _ => return Err(Invalid),
        };
        r.finish()?;
        Ok(bloc)
    }
}

impl Entree {
    fn ecrire(&self, w: &mut Writer) {
        match self {
            Entree::Ordre(o) => {
                w.u8(E_ORDRE);
                w.varint(o.origine);
                let consigne = o.consigne.clone();
                message(
                    w,
                    &match &o.cible {
                        Cible::Unites(unites) => ClientMessage::Ordre { unites: unites.clone(), consigne },
                        Cible::Formation(formation) => {
                            ClientMessage::OrdreFormation { formation: *formation, consigne }
                        }
                    },
                );
            }
            Entree::Requete { origine, votant, requete } => {
                w.u8(E_REQUETE);
                w.varint(*origine);
                w.varint(u64::from(*votant));
                message(
                    w,
                    &match requete {
                        Requete::Demander(d) => ClientMessage::Demander(d.clone()),
                        Requete::Voter { vote, pour } => ClientMessage::Voter { vote: *vote, pour: *pour },
                    },
                );
            }
            Entree::Connectes(votants) => {
                w.u8(E_CONNECTES);
                w.varint(votants.len() as u64);
                for v in votants {
                    w.varint(u64::from(*v));
                }
            }
            Entree::Meteo(p) => {
                w.u8(E_METEO);
                octets(w, &p.encode_body());
            }
            Entree::Ajustement(a) => {
                w.u8(E_AJUSTEMENT);
                w.varint(u64::from(a.depot));
                w.u16(a.ressource.0);
                w.u8(match a.geste {
                    Geste::Ajouter(_) => G_AJOUTER,
                    Geste::Retirer(_) => G_RETIRER,
                    Geste::Fixer(_) => G_FIXER,
                });
                w.f32(a.geste.quantite());
            }
            Entree::Restauration(x) => {
                w.u8(E_RESTAURATION);
                w.u8(x.0.numero());
            }
        }
    }

    fn lire(r: &mut Reader) -> Result<Entree, Invalid> {
        Ok(match r.u8()? {
            E_ORDRE => {
                let origine = r.varint()?;
                let (cible, consigne) = match lire_message(r)? {
                    ClientMessage::Ordre { unites, consigne } => (Cible::Unites(unites), consigne),
                    ClientMessage::OrdreFormation { formation, consigne } => (Cible::Formation(formation), consigne),
                    _ => return Err(Invalid),
                };
                Entree::Ordre(OrdreRecu { origine, cible, consigne })
            }
            E_REQUETE => {
                let (origine, votant) = (r.varint()?, entier(r)?);
                let requete = match lire_message(r)? {
                    ClientMessage::Demander(d) => Requete::Demander(d),
                    ClientMessage::Voter { vote, pour } => Requete::Voter { vote, pour },
                    _ => return Err(Invalid),
                };
                Entree::Requete { origine, votant, requete }
            }
            E_CONNECTES => {
                let n = r.varint()?;
                Entree::Connectes((0..n).map(|_| entier(r)).collect::<Result<_, _>>()?)
            }
            E_METEO => Entree::Meteo(Arc::new(Prevision::decode_body(lire_octets(r)?)?)),
            E_AJUSTEMENT => {
                let (depot, ressource) = (entier(r)?, IdRessource(r.u16()?));
                let geste: fn(f32) -> Geste = match r.u8()? {
                    G_AJOUTER => Geste::Ajouter,
                    G_RETIRER => Geste::Retirer,
                    G_FIXER => Geste::Fixer,
                    _ => return Err(Invalid),
                };
                Entree::Ajustement(AjustementStock { depot, ressource, geste: geste(r.f32()?) })
            }
            E_RESTAURATION => {
                let etat = EtatRestaure::TOUS.get(usize::from(r.u8()?)).ok_or(Invalid)?;
                Entree::Restauration(Restauration(*etat))
            }
            _ => return Err(Invalid),
        })
    }
}

/// Les ordres et les requêtes s'écrivent comme le joueur les a envoyés : un seul encodage à tenir.
fn message(w: &mut Writer, m: &ClientMessage) {
    octets(w, &m.encode());
}

fn lire_message(r: &mut Reader) -> Result<ClientMessage, Invalid> {
    ClientMessage::decode(lire_octets(r)?)
}

fn octets(w: &mut Writer, b: &[u8]) {
    w.varint(b.len() as u64);
    w.bytes(b);
}

fn lire_octets<'a>(r: &mut Reader<'a>) -> Result<&'a [u8], Invalid> {
    let n = usize::try_from(r.varint()?).map_err(|_| Invalid)?;
    r.slice(n)
}

fn entier(r: &mut Reader) -> Result<u32, Invalid> {
    u32::try_from(r.varint()?).map_err(|_| Invalid)
}

/// `contenu`, précédé de sa longueur et suivi de sa somme.
fn encadrer(contenu: &[u8]) -> Vec<u8> {
    let mut w = Writer::default();
    w.u32(contenu.len() as u32);
    w.bytes(contenu);
    w.bytes(&somme(contenu));
    w.buf
}

fn somme(contenu: &[u8]) -> [u8; 8] {
    let mut s = [0; 8];
    s.copy_from_slice(&blake3::hash(contenu).as_bytes()[..8]);
    s
}

/// Début du fichier : magique, format, en-tête : le monde au départ (catalogue, tiles, scénario, serveur, tick et hash
/// d'état du départ, heure du tick 0).
pub fn debut(e: &Entete) -> Vec<u8> {
    let mut c = Writer::default();
    e.ecrire(&mut c);
    let mut w = Writer::default();
    w.bytes(&MAGIQUE);
    w.u32(FORMAT);
    w.bytes(&encadrer(&c.buf));
    w.buf
}

/// Lit un enregistrement au fil de l'eau : une longue partie ne tient pas forcément en mémoire.
pub struct Lecteur<R> {
    source: R,
}

impl<R: Read> Lecteur<R> {
    /// Ouvre un enregistrement ; rend son en-tête.
    pub fn ouvrir(mut source: R) -> Result<(Entete, Lecteur<R>), String> {
        let mut tete = [0; 12];
        source.read_exact(&mut tete).map_err(|_| "pas un enregistrement".to_owned())?;
        let mut r = Reader::new(&tete);
        if r.bytes::<8>().ok() != Some(MAGIQUE) {
            return Err("pas un enregistrement".into());
        }
        match r.u32() {
            Ok(FORMAT) => {}
            Ok(f) => return Err(format!("format {f} (attendu : {FORMAT})")),
            Err(_) => return Err("en-tête illisible".into()),
        }
        let mut l = Lecteur { source };
        let c = l.contenu()?.ok_or("en-tête illisible")?;
        let mut r = Reader::new(&c);
        let mut lire = || -> Result<Entete, Invalid> {
            let e = Entete::lire(&mut r)?;
            r.finish()?;
            Ok(e)
        };
        Ok((lire().map_err(|_| "en-tête illisible".to_owned())?, l))
    }

    /// Bloc suivant ; `None` à la fin du fichier, ou au bloc qu'un arrêt brutal a coupé.
    pub fn suivant(&mut self) -> Result<Option<Bloc>, String> {
        match self.contenu()? {
            Some(c) => Bloc::decoder(&c).map(Some).map_err(|_| "bloc illisible".into()),
            None => Ok(None),
        }
    }

    fn contenu(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(l) = self.octets(4)? else { return Ok(None) };
        let n = Reader::new(&l).u32().map_err(|_| "longueur illisible".to_owned())?;
        let (Some(c), Some(s)) = (self.octets(u64::from(n))?, self.octets(8)?) else { return Ok(None) };
        if somme(&c)[..] != s[..] {
            return Err("somme d'un bloc fausse : fichier abîmé".into());
        }
        Ok(Some(c))
    }

    /// `n` octets, ou rien si le fichier finit avant.
    fn octets(&mut self, n: u64) -> Result<Option<Vec<u8>>, String> {
        let mut v = Vec::new();
        self.source.by_ref().take(n).read_to_end(&mut v).map_err(|e| e.to_string())?;
        Ok((v.len() as u64 == n).then_some(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::{Pos, TileId};
    use beta1_common::protocol::{Consigne, Demande};

    fn entete() -> Entete {
        Entete {
            catalogue: [3; 32],
            affichage: [4; 32],
            publication: "abcd".into(),
            scenario: "officiel".into(),
            saison: "2".into(),
            serveur: "0.1.0+essai".into(),
            tick: 6_000,
            hash: 7,
            depart: 1_900_000_000_000,
            numerotation: Arc::default(),
        }
    }

    fn blocs() -> Vec<Bloc> {
        let but = Pos { tile: TileId { ix: 146, iy: 6839 }, local: [12.5, -3.25] };
        let ordre = |cible, consigne| Entree::Ordre(OrdreRecu { origine: 9, cible, consigne });
        let voix = |votant, requete| Entree::Requete { origine: 300, votant, requete };
        let stock = |geste| Entree::Ajustement(AjustementStock { depot: 40_000, ressource: IdRessource(300), geste });
        vec![
            Bloc::Entrees {
                tick: 6_001,
                liste: vec![
                    ordre(Cible::Unites(vec![2, 5, 70_000]), Consigne::Rejoindre { but }),
                    ordre(Cible::Formation(12), Consigne::Tenir),
                    voix(1, Requete::Demander(Demande::FrappeNucleaire { avion: 4, cible: but })),
                    voix(2, Requete::Voter { vote: 1, pour: false }),
                    Entree::Connectes(vec![1, 2]),
                    stock(Geste::Ajouter(1.5)),
                    stock(Geste::Retirer(0.0)),
                    stock(Geste::Fixer(1e6)),
                    Entree::Restauration(Restauration(EtatRestaure::Faim)),
                    Entree::Restauration(Restauration(EtatRestaure::Maladies)),
                ],
            },
            Bloc::Repere { tick: 12_000, hash: u64::MAX },
        ]
    }

    fn fichier() -> Vec<u8> {
        let mut f = debut(&entete());
        blocs().iter().for_each(|b| f.extend(b.encoder()));
        f
    }

    fn lire(f: &[u8]) -> Result<Vec<Bloc>, String> {
        let (_, mut l) = Lecteur::ouvrir(f)?;
        let mut lus = Vec::new();
        while let Some(b) = l.suivant()? {
            lus.push(b);
        }
        Ok(lus)
    }

    #[test]
    fn relu_a_l_identique() {
        let f = fichier();
        assert_eq!(Lecteur::ouvrir(&f[..]).map(|(e, _)| e), Ok(entete()));
        assert_eq!(lire(&f), Ok(blocs()));
    }

    #[test]
    fn un_arret_brutal_ne_coute_que_le_dernier_bloc() {
        let f = fichier();
        for coupe in 1..blocs()[1].encoder().len() {
            assert_eq!(lire(&f[..f.len() - coupe]), Ok(blocs()[..1].to_vec()), "{coupe} octets de moins");
        }
    }

    #[test]
    fn un_fichier_abime_ou_etranger_est_refuse() {
        let mut f = fichier();
        let k = f.len() - 12;
        f[k] ^= 1;
        assert!(lire(&f).is_err_and(|e| e.contains("abîmé")));
        assert!(lire(b"LBDFMOND et la suite").is_err());
        let mut f = fichier();
        f[8] = 99;
        assert!(lire(&f).is_err_and(|e| e.contains("format 99")));
    }
}
