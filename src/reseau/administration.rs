//! Ce que le panneau d'administration ([`crate::admin`]) voit des connexions, et ce qu'il en fait : qui est là, qui est
//! exclu et pour combien de temps, ce que l'administrateur dit à tous. La simulation n'en sait rien.
//!
//! Une exclusion vise l'**adresse** du joueur, comme sa voix aux votes (H-04) : toutes ses connexions tombent, et les
//! suivantes sont refusées tant qu'elle dure. Elle n'est qu'en mémoire : un redémarrage l'oublie. L'adresse, elle, ne sort
//! pas d'ici : le panneau n'en a que le pseudonyme du jour ([`crate::identite::pseudonyme`]).

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

use beta1_common::catalogue::IdRegiment;
use beta1_common::protocol::{MAX_TEXTE, propre};

use super::{DepotsVus, Shared, au_journal};

/// Auteur des annonces, dans la discussion.
pub const ADMINISTRATEUR: &str = "Administrateur";

/// Un joueur connecté.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Connecte {
    /// Numéro de connexion.
    pub connexion: u64,
    /// Pseudonyme du jour, celui du journal.
    pub joueur: String,
    /// Dernier pseudo sous lequel il a parlé.
    pub pseudo: Option<String>,
    /// Depuis quand il est là (s).
    pub duree_s: u64,
    /// Connexions de la même adresse, celle-ci comprise : une exclusion les coupe toutes.
    pub meme_adresse: usize,
}

/// Une adresse exclue.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Exclu {
    /// Numéro de l'exclusion.
    pub numero: u32,
    /// Pseudonyme du jour.
    pub joueur: String,
    /// Dernier pseudo connu.
    pub pseudo: Option<String>,
    /// Ce qu'il lui reste (s) ; `None` : jusqu'au redémarrage.
    pub reste_s: Option<u64>,
}

#[derive(Debug)]
struct Exclusion {
    numero: u32,
    adresse: String,
    pseudo: Option<String>,
    /// `None` : jusqu'au redémarrage.
    fin: Option<Instant>,
}

/// Les exclusions, au plus une par adresse.
#[derive(Debug, Default)]
struct Registre {
    dernier: u32,
    liste: Vec<Exclusion>,
}

/// Les adresses exclues.
#[derive(Debug, Default)]
pub(super) struct Exclusions(Mutex<Registre>);

impl Exclusions {
    /// Celles qui durent encore.
    fn en_cours(&self) -> MutexGuard<'_, Registre> {
        let (mut r, t) = (self.0.lock().unwrap_or_else(PoisonError::into_inner), Instant::now());
        r.liste.retain(|x| x.fin.is_none_or(|fin| t < fin));
        r
    }

    /// Exclut `adresse` pour `duree` à partir de maintenant ; une exclusion d'avant est remplacée.
    fn ajouter(&self, adresse: &str, pseudo: Option<String>, duree: Option<Duration>) {
        let mut r = self.en_cours();
        r.liste.retain(|x| x.adresse != adresse);
        r.dernier += 1;
        let fin = duree.and_then(|d| Instant::now().checked_add(d));
        let x = Exclusion { numero: r.dernier, adresse: adresse.to_owned(), pseudo, fin };
        r.liste.push(x);
    }

    /// Cette adresse est exclue.
    pub(super) fn vise(&self, adresse: &str) -> bool {
        self.en_cours().liste.iter().any(|x| x.adresse == adresse)
    }
}

impl Shared {
    /// Dernier tick publié.
    pub fn tick(&self) -> u64 {
        self.tick.load(Ordering::Relaxed)
    }

    /// Les joueurs connectés, dans l'ordre de leur arrivée.
    pub fn connectes(&self) -> Vec<Connecte> {
        let clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        let mut par_adresse: BTreeMap<&str, usize> = BTreeMap::new();
        for a in clients.iter() {
            *par_adresse.entry(&a.adresse).or_default() += 1;
        }
        let vu = |a: &super::Abonne| Connecte {
            connexion: a.connexion,
            joueur: au_journal(&a.adresse),
            pseudo: a.pseudo.clone(),
            duree_s: a.depuis.elapsed().as_secs(),
            meme_adresse: par_adresse[a.adresse.as_str()],
        };
        clients.iter().map(vu).collect()
    }

    /// Le joueur de la connexion `connexion` se fait appeler `pseudo` ; rend sa couleur, ou rien s'il est parti.
    pub(super) fn nommer(&self, connexion: u64, pseudo: &str) -> Option<u16> {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        let a = clients.iter_mut().find(|a| a.connexion == connexion)?;
        if a.pseudo.as_deref() != Some(pseudo) {
            a.pseudo = Some(pseudo.to_owned());
        }
        Some(a.couleur)
    }

    /// Exclut le joueur de la connexion `connexion` pour `duree`, ou jusqu'au redémarrage : son thread voit sa file
    /// fermée, lui dit pourquoi, et raccroche. Rend son pseudonyme du jour et les connexions coupées ; rien s'il est parti.
    pub fn exclure(&self, connexion: u64, duree: Option<Duration>) -> Option<(String, usize)> {
        let (adresse, pseudo) = {
            let clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
            let a = clients.iter().find(|a| a.connexion == connexion)?;
            (a.adresse.clone(), a.pseudo.clone())
        };
        // Refusée avant d'être coupée : son jeu peut revenir aussitôt.
        self.exclusions.ajouter(&adresse, pseudo, duree);
        let coupees = {
            let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
            let avant = clients.len();
            clients.retain(|a| a.adresse != adresse);
            avant - clients.len()
        };
        self.mouvements.fetch_add(1, Ordering::Release);
        Some((au_journal(&adresse), coupees))
    }

    /// Les exclusions en cours, dans l'ordre où elles ont été décidées.
    pub fn exclus(&self) -> Vec<Exclu> {
        let t = Instant::now();
        let vue = |x: &Exclusion| Exclu {
            numero: x.numero,
            joueur: au_journal(&x.adresse),
            pseudo: x.pseudo.clone(),
            reste_s: x.fin.map(|fin| fin.saturating_duration_since(t).as_secs()),
        };
        self.exclusions.en_cours().liste.iter().map(vue).collect()
    }

    /// Lève l'exclusion `numero` ; rend le pseudonyme du jour de qui peut revenir, ou rien si elle n'est plus en cours.
    pub fn lever(&self, numero: u32) -> Option<String> {
        let mut r = self.exclusions.en_cours();
        let k = r.liste.iter().position(|x| x.numero == numero)?;
        Some(au_journal(&r.liste.remove(k).adresse))
    }

    /// Dit `texte` à tous, au nom de l'administrateur, tel qu'il peut se montrer ([`propre`]) ; le rend, ou rien s'il
    /// n'en reste rien.
    pub fn annoncer(&self, texte: &str) -> Option<String> {
        let texte = Some(propre(texte, MAX_TEXTE)).filter(|t| !t.is_empty())?;
        self.paroles.dire(self.tick(), (ADMINISTRATEUR.to_owned(), 0), texte.clone(), None);
        Some(texte)
    }

    /// Régiment de la formation `n`, au dernier organigramme.
    pub fn regiment(&self, n: u32) -> Option<IdRegiment> {
        let armee = self.armee();
        armee.organigramme.formations.iter().find(|(_, f)| f.numero == n).and_then(|(_, f)| f.regiment).map(IdRegiment)
    }

    /// Nom du groupement `n`.
    pub fn groupement(&self, n: u32) -> Option<String> {
        self.armee().groupement(n).map(|g| g.nom.clone())
    }

    /// Les dépôts, au dernier relevé.
    pub fn depots(&self) -> DepotsVus {
        self.depots.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_exclusion_vise_une_adresse_et_finit() {
        let x = Exclusions::default();
        x.ajouter("192.0.2.1", None, Some(Duration::from_secs(600)));
        x.ajouter("192.0.2.2", None, None);
        x.ajouter("192.0.2.3", None, Some(Duration::ZERO));
        assert!(x.vise("192.0.2.1") && x.vise("192.0.2.2"));
        assert!(!x.vise("192.0.2.3") && !x.vise("192.0.2.4"), "finie, ou jamais exclue");
        // De nouveau : la dernière décision compte, sous un nouveau numéro.
        x.ajouter("192.0.2.1", None, None);
        let numeros: Vec<_> = x.en_cours().liste.iter().map(|x| (x.numero, x.fin.is_none())).collect();
        assert_eq!(numeros, [(2, true), (4, true)]);
    }

    #[test]
    fn toutes_les_connexions_d_une_adresse_tombent() {
        let shared = Shared::default();
        let (a, _fa) = shared.subscribe("192.0.2.1".into());
        let (b, fb) = shared.subscribe("192.0.2.1".into());
        let (c, fc) = shared.subscribe("192.0.2.9".into());
        assert_eq!([(b, "Marin"), (c, "Marin")].map(|(n, pseudo)| shared.nommer(n, pseudo)), [Some(2), Some(3)]);
        let vus: Vec<_> = shared.connectes().into_iter().map(|x| (x.connexion, x.pseudo, x.meme_adresse)).collect();
        assert_eq!(vus, [(a, None, 2), (b, Some("Marin".into()), 2), (c, Some("Marin".into()), 1)]);
        let mouvements = shared.mouvements();
        let (joueur, coupees) = shared.exclure(b, Some(Duration::from_secs(600))).unwrap();
        assert_eq!((joueur.as_str(), coupees), (au_journal("192.0.2.1").as_str(), 2));
        assert!(fb.etats().is_none() && fc.etats().is_some());
        assert!(shared.mouvements() > mouvements, "les votants ont changé");
        assert_eq!(shared.exclure(b, None), None, "déjà parti");
        // Les couleurs des partis servent aux suivants ; celle de qui reste, jamais.
        let suivants = [(); 3].map(|()| shared.subscribe("192.0.2.20".into()));
        assert_eq!(suivants.each_ref().map(|(n, _)| shared.nommer(*n, "Été")), [1, 2, 4].map(Some));
        assert_eq!(shared.nommer(b, "Marin"), None, "parti");
        let exclus = shared.exclus();
        let [x] = &exclus[..] else { panic!("{exclus:?}") };
        assert_eq!((x.pseudo.as_deref(), x.joueur == joueur), (Some("Marin"), true));
        assert!(x.reste_s.is_some_and(|s| (590..=600).contains(&s)));
        assert_eq!((shared.lever(x.numero), shared.lever(x.numero)), (Some(joueur), None));
        assert!(!shared.exclusions.vise("192.0.2.1"));
    }

    #[test]
    fn une_annonce_se_montre_ou_ne_part_pas() {
        let shared = Shared::default();
        assert_eq!(shared.annoncer(" \n\u{200b}"), None);
        assert_eq!(shared.annoncer(" Redémarrage\nà minuit "), Some("Redémarrage à minuit".into()));
        let mut attendue = 0;
        let Some(beta1_common::protocol::ServerMessage::Paroles { paroles }) = shared.paroles.nouvelles(&mut attendue)
        else {
            panic!("une parole")
        };
        let [p] = &paroles[..] else { panic!("{paroles:?}") };
        assert_eq!((p.auteur.as_str(), p.couleur, p.texte.as_str()), (ADMINISTRATEUR, 0, "Redémarrage à minuit"));
        assert!(beta1_common::protocol::recevable(&p.auteur, &p.texte, false));
    }
}
