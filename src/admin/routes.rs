//! Ce que le panneau répond, et à qui.
//!
//! Le `port-forward` ouvre le panneau sur la machine de l'administrateur, où n'importe quelle page de son navigateur peut
//! tenter de l'atteindre. Trois verrous l'en empêchent :
//!
//! - l'en-tête `Host` nomme la machine elle-même : un nom de domaine d'ailleurs, que son DNS ferait pointer ici, est refusé
//!   (DNS rebinding) ;
//! - `Origin`, quand il est là, est celui du panneau ;
//! - une action est un POST en JSON, avec le **jeton** de la page, tiré au hasard à chaque démarrage : une autre page ne
//!   peut ni le lire, ni l'envoyer.

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::Administration;
use super::depots::{Ajuster, Recherche};
use super::http::{Reponse, Requete};
use super::joueurs::{Annonce, Exclure, Lever, Liberer};
use super::unites::Restaurer;

/// En-tête où la page joint le jeton.
pub const ENTETE_JETON: &str = "x-lbdf-jeton";
/// La page, d'un seul fichier : le nonce et le jeton y prennent leur place.
const PAGE: &str = include_str!("page.html");

/// Le panneau ouvert, et son jeton.
pub(super) struct Poste {
    admin: Arc<Administration>,
    jeton: String,
}

impl Poste {
    /// Le panneau, avec un jeton neuf ; rien si le système ne donne pas de hasard.
    pub(super) fn new(admin: Arc<Administration>) -> Option<Poste> {
        Some(Poste { admin, jeton: hasard()? })
    }

    /// Répond à une requête.
    pub(super) fn repondre(&self, r: &Requete) -> Reponse {
        if !d_ici(r) {
            return Reponse::erreur(403, "adresse refusée");
        }
        match (r.methode.as_str(), r.chemin.as_str()) {
            ("GET", "/") => self.page(),
            ("GET", "/api/etat") => Reponse::json(200, &self.admin.etat()),
            ("GET", "/api/ressources") => Reponse::json(200, &self.admin.ressources()),
            ("POST", chemin) => match self.refus(r) {
                Some(refus) => refus,
                None => self.agir(chemin, &r.corps),
            },
            (_, "/" | "/api/etat" | "/api/ressources") => Reponse::erreur(405, "méthode refusée"),
            _ => inconnue(),
        }
    }

    fn page(&self) -> Reponse {
        let Some(nonce) = hasard() else { return Reponse::erreur(500, "le système ne donne pas de hasard") };
        Reponse::page(PAGE.replace("{{NONCE}}", &nonce).replace("{{JETON}}", &self.jeton), &nonce)
    }

    /// Pourquoi cette action ne vient pas de la page.
    fn refus(&self, r: &Requete) -> Option<Reponse> {
        let genre = r.entete("content-type").and_then(|t| t.split(';').next()).map(str::trim);
        if !genre.is_some_and(|t| t.eq_ignore_ascii_case("application/json")) {
            return Some(Reponse::erreur(415, "du JSON est attendu"));
        }
        // Deux condensés se comparent en temps constant.
        let joint = r.entete(ENTETE_JETON).map(|j| blake3::hash(j.as_bytes()));
        let bon = joint == Some(blake3::hash(self.jeton.as_bytes()));
        (!bon).then(|| Reponse::erreur(403, "Page périmée. Rechargez-la."))
    }

    fn agir(&self, chemin: &str, corps: &[u8]) -> Reponse {
        let a = &self.admin;
        match chemin {
            "/api/depots" => faire(corps, |x: Recherche| a.chercher(&x)),
            "/api/stock" => faire(corps, |x: Ajuster| a.ajuster(&x)),
            "/api/restaurer" => faire(corps, |x: Restaurer| a.restaurer(&x)),
            "/api/exclure" => faire(corps, |x: Exclure| a.exclure(&x)),
            "/api/lever" => faire(corps, |x: Lever| a.lever(&x)),
            "/api/liberer" => faire(corps, |x: Liberer| a.liberer(&x)),
            "/api/annonce" => faire(corps, |x: Annonce| a.annoncer(&x)),
            _ => inconnue(),
        }
    }
}

fn inconnue() -> Reponse {
    Reponse::erreur(404, "page inconnue")
}

/// Fait l'action que décrit `corps` ; ce qu'elle refuse est une erreur 409, avec sa raison.
fn faire<T: DeserializeOwned>(corps: &[u8], action: impl FnOnce(T) -> Result<Value, String>) -> Reponse {
    match serde_json::from_slice(corps).map(action) {
        Ok(Ok(v)) => Reponse::json(200, &v),
        Ok(Err(raison)) => Reponse::erreur(409, &raison),
        Err(e) => Reponse::erreur(400, &format!("demande illisible : {e}")),
    }
}

/// La requête s'adresse à cette machine par son propre nom, et ne vient pas d'une autre page.
fn d_ici(r: &Requete) -> bool {
    let Some(hote) = r.entete("host").filter(|h| hote_local(h)) else { return false };
    r.entete("origin").is_none_or(|o| o.strip_prefix("http://").is_some_and(|o| o.eq_ignore_ascii_case(hote)))
}

/// `127.0.0.1`, `localhost` ou `[::1]`, sur un port quelconque : celui que l'administrateur a choisi au `port-forward`.
fn hote_local(hote: &str) -> bool {
    let hote = hote.to_ascii_lowercase();
    ["127.0.0.1", "localhost", "[::1]"].iter().filter_map(|nom| hote.strip_prefix(nom)).any(|reste| {
        let port = |p: &str| p.bytes().all(|o| o.is_ascii_digit()) && p.parse::<u16>().is_ok();
        reste.is_empty() || reste.strip_prefix(':').is_some_and(port)
    })
}

/// 24 octets au hasard, en hexadécimal ; rien si le système n'en donne pas.
fn hasard() -> Option<String> {
    let mut octets = [0; 24];
    getrandom::fill(&mut octets).ok()?;
    Some(octets.iter().map(|o| format!("{o:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn requete(entetes: &str) -> Requete {
        Requete::de(&format!("GET / HTTP/1.1{entetes}")).unwrap()
    }

    #[test]
    fn seule_la_machine_elle_meme_se_nomme_ici() {
        for h in ["127.0.0.1", "127.0.0.1:7426", "localhost:1", "LocalHost:65535", "[::1]", "[::1]:7426"] {
            assert!(hote_local(h), "{h}");
        }
        for h in [
            "",
            "exemple.fr",
            "localhost.exemple.fr",
            "localhost.exemple.fr:7426",
            "127.0.0.1.exemple.fr",
            "127.0.0.10",
            "exemple.fr:7426",
            "localhost:",
            "localhost:+80",
            "localhost:99999",
            "localhost:80@exemple.fr",
            "0.0.0.0:7426",
            "::1",
        ] {
            assert!(!hote_local(h), "{h}");
        }
    }

    #[test]
    fn une_autre_page_n_a_pas_acces() {
        assert!(!d_ici(&requete("")), "sans Host");
        assert!(d_ici(&requete("\r\nHost: localhost:9000")));
        assert!(d_ici(&requete("\r\nHost: localhost:9000\r\nOrigin: http://localhost:9000")));
        for origine in
            ["null", "https://exemple.fr", "http://localhost", "http://127.0.0.1:9000", "https://localhost:9000"]
        {
            assert!(!d_ici(&requete(&format!("\r\nHost: localhost:9000\r\nOrigin: {origine}"))), "{origine}");
        }
    }

    #[test]
    fn la_page_n_a_ni_trou_ni_script_sans_nonce() {
        for trou in ["{{NONCE}}", "{{JETON}}"] {
            assert!(PAGE.contains(trou), "{trou}");
        }
        assert!(PAGE.to_ascii_lowercase().contains(ENTETE_JETON), "elle joint le jeton");
        for balise in ["<script", "<style"] {
            assert_eq!(
                PAGE.matches(balise).count(),
                PAGE.matches(&format!("{balise} nonce=\"{{{{NONCE}}}}\"")).count()
            );
        }
        // Un texte de joueur n'y devient jamais du HTML, et rien ne s'y charge d'ailleurs.
        for interdit in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "://", " style=\""]
        {
            assert!(!PAGE.contains(interdit), "{interdit}");
        }
    }
}
