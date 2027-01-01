//! HTTP du panneau, à la main comme celui du port du jeu : une requête par connexion, bornée en taille et en temps, et
//! quelques connexions à la fois. Ce qui a deux lectures possibles est refusé : un en-tête en double, une ligne repliée,
//! un corps sans longueur.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::priorite::{Retrait, en_retrait};

/// Octets de la première ligne et des en-têtes au plus : les cookies des autres outils de `localhost` y passent.
const MAX_TETE: usize = 32 * 1024;
/// Octets du corps au plus.
const MAX_CORPS: usize = 4 * 1024;
/// Une requête arrive en entier dans ce délai, et sa réponse se lit de même.
const DELAI: Duration = Duration::from_secs(5);
/// Connexions servies à la fois ; les autres sont fermées.
const CONNEXIONS: usize = 8;

/// Une requête.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Requete {
    pub(super) methode: String,
    pub(super) chemin: String,
    /// Noms en minuscules.
    entetes: BTreeMap<String, String>,
    pub(super) corps: Vec<u8>,
}

impl Requete {
    /// Lit la première ligne et les en-têtes, sans la ligne vide qui les finit ; rien s'ils sont mal formés.
    pub(super) fn de(tete: &str) -> Option<Requete> {
        let mut lignes = tete.split("\r\n");
        let mut mots = lignes.next()?.split(' ');
        let (methode, chemin, version) = (mots.next()?, mots.next()?, mots.next()?);
        if mots.next().is_some() || !version.starts_with("HTTP/1.") {
            return None;
        }
        let mut entetes = BTreeMap::new();
        for ligne in lignes {
            let (nom, valeur) = ligne.split_once(':')?;
            if nom.is_empty() || !nom.bytes().all(|o| o.is_ascii_graphic()) {
                return None;
            }
            if entetes.insert(nom.to_ascii_lowercase(), valeur.trim().to_owned()).is_some() {
                return None;
            }
        }
        if entetes.contains_key("transfer-encoding") {
            return None;
        }
        Some(Requete { methode: methode.to_owned(), chemin: chemin.to_owned(), entetes, corps: Vec::new() })
    }

    /// Valeur d'un en-tête, par son nom en minuscules.
    pub(super) fn entete(&self, nom: &str) -> Option<&str> {
        self.entetes.get(nom).map(String::as_str)
    }

    /// Octets du corps annoncé ; rien si leur nombre est illisible.
    fn taille(&self) -> Option<usize> {
        let Some(n) = self.entete("content-length") else { return Some(0) };
        n.parse().ok().filter(|_| n.bytes().all(|o| o.is_ascii_digit()))
    }
}

/// Une réponse.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Reponse {
    pub(super) statut: u16,
    genre: &'static str,
    /// Ce que le navigateur laisse faire à la page.
    politique: String,
    pub(super) corps: Vec<u8>,
}

impl Reponse {
    /// La page : ses seuls script et style sont ceux qui portent `nonce`, elle ne parle qu'à ce serveur, personne ne
    /// l'affiche dans la sienne, et aucun texte n'y devient du HTML.
    pub(super) fn page(html: String, nonce: &str) -> Reponse {
        let politique = format!(
            "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'; \
             require-trusted-types-for 'script'; trusted-types 'none'"
        );
        Reponse { statut: 200, genre: "text/html; charset=utf-8", politique, corps: html.into_bytes() }
    }

    /// Du JSON.
    pub(super) fn json(statut: u16, v: &Value) -> Reponse {
        let politique = "default-src 'none'; frame-ancestors 'none'".to_owned();
        Reponse { statut, genre: "application/json", politique, corps: v.to_string().into_bytes() }
    }

    /// Un refus, et sa raison.
    pub(super) fn erreur(statut: u16, raison: &str) -> Reponse {
        Reponse::json(statut, &json!({ "erreur": raison }))
    }

    fn envoyer(&self, mut flux: &TcpStream) -> std::io::Result<()> {
        let nom = match self.statut {
            200 => "OK",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            408 => "Request Timeout",
            409 => "Conflict",
            413 => "Content Too Large",
            415 => "Unsupported Media Type",
            431 => "Request Header Fields Too Large",
            _ => "Internal Server Error",
        };
        let Reponse { statut, genre, politique, corps } = self;
        let tete = format!(
            "HTTP/1.1 {statut} {nom}\r\nContent-Type: {genre}\r\nContent-Length: {}\r\nConnection: close\r\n\
             Cache-Control: no-store\r\nContent-Security-Policy: {politique}\r\nX-Frame-Options: DENY\r\n\
             X-Content-Type-Options: nosniff\r\nReferrer-Policy: same-origin\r\n\
             Cross-Origin-Resource-Policy: same-origin\r\nCross-Origin-Opener-Policy: same-origin\r\n\r\n",
            corps.len()
        );
        flux.write_all(tete.as_bytes())?;
        flux.write_all(corps)?;
        flux.flush()?;
        flux.shutdown(Shutdown::Write)
    }
}

/// Ce qui arrive d'une connexion, jusqu'à son échéance.
struct Arrivee<'a> {
    flux: &'a TcpStream,
    fin: Instant,
    lu: Vec<u8>,
}

impl Arrivee<'_> {
    /// Attend la suite ; `false` : elle ne viendra plus, ou trop tard.
    fn suite(&mut self) -> bool {
        let reste = self.fin.saturating_duration_since(Instant::now());
        if reste.is_zero() || self.flux.set_read_timeout(Some(reste)).is_err() {
            return false;
        }
        let mut octets = [0; 2048];
        let n = self.flux.read(&mut octets).unwrap_or(0);
        self.lu.extend_from_slice(&octets[..n]);
        n > 0
    }
}

/// Lit une requête entière ; sinon, ce qu'il faut répondre.
fn lire(flux: &TcpStream) -> Result<Requete, Reponse> {
    let incomplete = || Reponse::erreur(408, "requête incomplète");
    let mut a = Arrivee { flux, fin: Instant::now() + DELAI, lu: Vec::new() };
    let tete = loop {
        if let Some(k) = a.lu.windows(4).position(|w| w == b"\r\n\r\n") {
            break k;
        }
        if a.lu.len() > MAX_TETE {
            return Err(Reponse::erreur(431, "en-têtes trop longs"));
        }
        if !a.suite() {
            return Err(incomplete());
        }
    };
    let lue = std::str::from_utf8(&a.lu[..tete]).ok().and_then(Requete::de);
    let Some((mut r, taille)) = lue.and_then(|r| r.taille().map(|n| (r, n))) else {
        return Err(Reponse::erreur(400, "requête illisible"));
    };
    if taille > MAX_CORPS {
        return Err(Reponse::erreur(413, "requête trop longue"));
    }
    let debut = tete + 4;
    while a.lu.len() < debut + taille {
        if !a.suite() {
            return Err(incomplete());
        }
    }
    r.corps = a.lu[debut..debut + taille].to_vec();
    Ok(r)
}

/// Sert chaque connexion de `ecoute` par `repondre`, en tâche de fond.
pub(super) fn servir(ecoute: TcpListener, repondre: impl Fn(&Requete) -> Reponse + Send + Sync + 'static) {
    let repondre = Arc::new(repondre);
    thread::spawn(move || {
        // Les threads qu'il lance en héritent.
        en_retrait(Retrait::Joueur);
        // Chaque connexion en tient une copie jusqu'à sa fin.
        let places = Arc::new(());
        for flux in ecoute.incoming().flatten() {
            if Arc::strong_count(&places) > CONNEXIONS {
                continue;
            }
            let (place, repondre) = (places.clone(), repondre.clone());
            thread::spawn(move || {
                let _place = place;
                let reponse = match lire(&flux) {
                    Ok(r) => repondre(&r),
                    Err(refus) => refus,
                };
                // Un navigateur parti sans attendre n'est pas une faute.
                let _ = flux.set_write_timeout(Some(DELAI)).and_then(|()| reponse.envoyer(&flux));
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_requete_se_lit() {
        let r = Requete::de("POST /api/stock HTTP/1.1\r\nHost: localhost:7426\r\ncontent-LENGTH:  12 \r\nX-A: b: c")
            .unwrap();
        assert_eq!((r.methode.as_str(), r.chemin.as_str(), r.taille()), ("POST", "/api/stock", Some(12)));
        assert_eq!(
            (r.entete("host"), r.entete("x-a"), r.entete("origin")),
            (Some("localhost:7426"), Some("b: c"), None)
        );
        assert_eq!(Requete::de("GET / HTTP/1.1").map(|r| r.taille()), Some(Some(0)));
        for n in ["-1", "+1", "1 2", "", "99999999999999999999999"] {
            let r = Requete::de(&format!("GET / HTTP/1.1\r\nContent-Length: {n}")).unwrap();
            assert_eq!(r.taille(), None, "{n}");
        }
    }

    #[test]
    fn ce_qui_a_deux_lectures_est_refuse() {
        for tete in [
            "",
            "GET /",
            "GET / HTTP/1.1 x",
            "GET / HTTP/2",
            "GET / HTTP/1.1\r\nHost",
            "GET / HTTP/1.1\r\nHost : localhost",
            "GET / HTTP/1.1\r\nHost: localhost\r\n suite: x",
            "GET / HTTP/1.1\r\nHost: localhost\r\nhost: exemple.fr",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked",
        ] {
            assert_eq!(Requete::de(tete), None, "{tete:?}");
        }
    }
}
