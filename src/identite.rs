//! Identité d'un joueur (H-02, H-04) : sans compte, son adresse IP, qui porte sa voix aux votes.
//!
//! Derrière un reverse proxy, le serveur ne voit que l'adresse du proxy : celle du joueur arrive
//! dans un en-tête (Traefik : `x-real-ip`). Un en-tête s'écrit librement : quiconque joint le
//! port du serveur sans passer par le proxy (la machine elle-même, un pod né avant ses network
//! policies) se ferait autant de voix qu'il invente d'adresses. Le proxy joint donc une
//! **preuve**, un secret partagé, dans [`ENTETE_PREUVE`] ; sans elle, la connexion n'est connue
//! que par l'adresse de son pair TCP : une voix pour tout ce qui en vient.
//!
//! Une voix par adresse IPv4, et par réseau **/64** en IPv6 : un abonné y reçoit au moins un /64
//! entier et change d'adresse à volonté.
//!
//! Au journal, une adresse n'apparaît jamais : seulement son **pseudonyme** du jour ([`pseudonyme`],
//! H-08), qui permet de suivre un abus dans la journée sans savoir de qui il vient.

use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Mutex, PoisonError};

/// En-tête où le proxy de confiance met sa preuve.
pub const ENTETE_PREUVE: &str = "x-lbdf-preuve";
/// Caractères d'une preuve au moins.
pub const PREUVE_MIN: usize = 32;

/// Le reverse proxy de confiance, devant le serveur.
#[derive(Debug, Clone)]
pub struct Proxy {
    /// En-tête de l'adresse du client, en minuscules.
    entete_ip: String,
    /// Condensé de la preuve attendue : le secret n'est pas gardé, et deux condensés se comparent
    /// en temps constant. Sans preuve, tout pair est cru.
    preuve: Option<blake3::Hash>,
}

/// Ce que les en-têtes d'une connexion disent de son adresse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lecture {
    /// L'adresse du client, donnée par le proxy.
    Client(IpAddr),
    /// Ni en-tête ni preuve attendue, ou en-tête illisible : l'adresse du pair.
    Pair,
    /// Preuve absente ou fausse : l'adresse du pair, quoi que dise l'en-tête.
    SansPreuve,
}

impl Proxy {
    /// Proxy qui donne l'adresse du client dans `entete_ip` et se prouve par `preuve`.
    pub fn new(entete_ip: &str, preuve: Option<&str>) -> Result<Proxy, String> {
        if let Some(p) = preuve
            && (p.len() < PREUVE_MIN || !p.bytes().all(|o| o.is_ascii_graphic()))
        {
            return Err(format!("preuve du proxy : au moins {PREUVE_MIN} caractères ASCII visibles, sans espace"));
        }
        Ok(Proxy { entete_ip: entete_ip.to_ascii_lowercase(), preuve: preuve.map(|p| blake3::hash(p.as_bytes())) })
    }
    /// L'adresse que disent les en-têtes ; `lire` rend la valeur d'un en-tête par son nom.
    pub fn lire<'a>(&self, lire: impl Fn(&str) -> Option<&'a [u8]>) -> Lecture {
        if let Some(attendue) = self.preuve
            && lire(ENTETE_PREUVE).is_none_or(|p| blake3::hash(p) != attendue)
        {
            return Lecture::SansPreuve;
        }
        // Une liste (`X-Forwarded-For`) : la dernière adresse, celle que le proxy a ajoutée.
        lire(&self.entete_ip)
            .and_then(|v| std::str::from_utf8(v).ok())
            .and_then(|v| v.split(',').next_back())
            .and_then(|v| v.trim().parse().ok())
            .map_or(Lecture::Pair, Lecture::Client)
    }
}

/// Le votant d'une adresse : l'IPv4 elle-même (même écrite en IPv6), le /64 d'une IPv6.
pub fn votant(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(a) => a.to_string(),
        IpAddr::V6(a) => {
            let [a, b, c, d, ..] = a.segments();
            format!("{}/64", Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}

/// Octets d'un pseudonyme : assez pour distinguer les joueurs d'une journée.
const PSEUDONYME: usize = 6;

/// Clé des pseudonymes d'un jour, tirée au hasard : en mémoire seulement, jamais écrite. Le
/// lendemain ou après un redémarrage, plus personne ne peut relier un pseudonyme à une adresse, même
/// en essayant toutes les adresses.
struct Cle {
    jour: u64,
    cle: [u8; blake3::KEY_LEN],
}

/// Pseudonyme au journal du votant `votant`, le `jour` (jours UTC depuis 1970) : le même toute la
/// journée. `inconnu` si le système ne donne pas de hasard : jamais une adresse en clair, ni un
/// condensé qu'on pourrait retrouver.
pub fn pseudonyme(votant: &str, jour: u64) -> String {
    static CLE: Mutex<Option<Cle>> = Mutex::new(None);
    let mut du_jour = CLE.lock().unwrap_or_else(PoisonError::into_inner);
    if du_jour.as_ref().is_none_or(|c| c.jour != jour) {
        let mut cle = [0; blake3::KEY_LEN];
        *du_jour = getrandom::fill(&mut cle).is_ok().then_some(Cle { jour, cle });
    }
    let Some(c) = du_jour.as_ref() else { return "inconnu".into() };
    let condense = blake3::keyed_hash(&c.cle, votant.as_bytes());
    condense.as_bytes()[..PSEUDONYME].iter().map(|o| format!("{o:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_pseudonyme_tient_une_journee() {
        let (a, b) = ("203.0.113.7", "203.0.113.8");
        let premier = pseudonyme(a, 20_000);
        assert_eq!(premier.len(), 2 * PSEUDONYME);
        assert_eq!(pseudonyme(a, 20_000), premier);
        assert_ne!(pseudonyme(b, 20_000), premier);
        // Le lendemain, une autre clé ; l'ancienne est perdue, même en revenant au même jour.
        assert_ne!(pseudonyme(a, 20_001), premier);
        assert_ne!(pseudonyme(a, 20_000), premier);
    }

    const PREUVE: &str = "0123456789abcdef0123456789abcdef";

    fn lire(p: &Proxy, entetes: &[(&str, &str)]) -> Lecture {
        p.lire(|nom| entetes.iter().find(|(n, _)| *n == nom).map(|(_, v)| v.as_bytes()))
    }

    #[test]
    fn sans_la_preuve_l_en_tete_n_est_pas_cru() {
        let p = Proxy::new("X-Real-Ip", Some(PREUVE)).unwrap();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let adresse = ("x-real-ip", "203.0.113.7");
        assert_eq!(lire(&p, &[adresse, (ENTETE_PREUVE, PREUVE)]), Lecture::Client(ip));
        assert_eq!(lire(&p, &[adresse]), Lecture::SansPreuve);
        assert_eq!(lire(&p, &[adresse, (ENTETE_PREUVE, "")]), Lecture::SansPreuve);
        assert_eq!(lire(&p, &[adresse, (ENTETE_PREUVE, &PREUVE[1..])]), Lecture::SansPreuve);
        // La preuve seule ne donne pas d'adresse, un en-tête illisible non plus.
        assert_eq!(lire(&p, &[(ENTETE_PREUVE, PREUVE)]), Lecture::Pair);
        assert_eq!(lire(&p, &[("x-real-ip", "joueur"), (ENTETE_PREUVE, PREUVE)]), Lecture::Pair);
    }

    #[test]
    fn sans_preuve_configuree_la_derniere_adresse_de_l_en_tete() {
        let p = Proxy::new("x-forwarded-for", None).unwrap();
        let ip: IpAddr = "198.51.100.4".parse().unwrap();
        assert_eq!(lire(&p, &[("x-forwarded-for", "203.0.113.7, 198.51.100.4")]), Lecture::Client(ip));
        assert_eq!(lire(&p, &[]), Lecture::Pair);
    }

    #[test]
    fn preuve_trop_courte_ou_illisible_refusee() {
        assert!(Proxy::new("x-real-ip", Some("")).is_err());
        assert!(Proxy::new("x-real-ip", Some(&PREUVE[1..])).is_err());
        assert!(Proxy::new("x-real-ip", Some("0123456789abcdef 0123456789abcdef")).is_err());
        assert!(!format!("{:?}", Proxy::new("x-real-ip", Some(PREUVE)).unwrap()).contains(PREUVE));
    }

    #[test]
    fn une_voix_par_ipv4_et_par_reseau_64_en_ipv6() {
        let v = |ip: &str| votant(ip.parse().unwrap());
        assert_eq!(v("203.0.113.7"), "203.0.113.7");
        assert_eq!(v("::ffff:203.0.113.7"), "203.0.113.7");
        assert_eq!(v("2001:db8:1:2:3:4:5:6"), "2001:db8:1:2::/64");
        assert_eq!(v("2001:db8:1:2::1"), v("2001:db8:1:2:ffff::9"));
        assert_ne!(v("2001:db8:1:2::1"), v("2001:db8:1:3::1"));
    }
}
