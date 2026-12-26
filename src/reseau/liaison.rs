//! Liaison d'un joueur (H-05) : ce que son lien retient, et ce qu'on lui envoie moins souvent quand il ne suit plus.
//!
//! Le serveur envoie, TCP met en file : dans le noyau, chez l'ingress, dans la box du joueur. Rien n'est refusé, tout
//! arrive en retard, les accusés de ses ordres compris. On mesure donc cette file au lieu d'attendre qu'elle déborde :
//! un écho (un ping du WebSocket, auquel tout client répond) part derrière les états, et son retour dit combien de
//! temps ils ont attendu. Moins l'aller-retour le plus court déjà vu, qui est celui de la distance : un joueur de La
//! Réunion est loin, pas saturé.
//!
//! L'attente monte : on ralentit d'abord le lointain, puis les tiles (le client n'en télécharge plus qu'une à la
//! fois), puis l'état proche ; jamais les accusés, les votes ni les alertes. Elle retombe : on rend un niveau à la
//! fois. Hors de la simulation, rien ici ne touche au hash d'état.

use std::time::{Duration, Instant};

use beta1_common::protocol::NiveauLiaison;

use super::PERIODE_DENSITES;
use super::etat::PERIODE_ETAT;

/// Attente à partir de laquelle chaque niveau s'impose, du premier au dernier.
const SEUILS: [Duration; 4] =
    [Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)];
/// Attente sous laquelle le lien est calme.
const CALME: Duration = Duration::from_millis(250);
/// Un niveau qui n'a pas fait reculer l'attente en ce délai ne suffit pas : le suivant.
const PATIENCE: Duration = Duration::from_secs(3);
/// Calme qu'il faut pour rendre un niveau.
const REPOS: Duration = Duration::from_secs(3);
/// Calme qu'il faut au plus, quand le lien retombe à chaque fois qu'on lui rend un niveau.
const REPOS_MAX: Duration = Duration::from_secs(60);
/// Un niveau repris dans ce délai après avoir été rendu l'avait été trop tôt : le calme qu'il exige double.
const RECHUTE: Duration = Duration::from_secs(30);
/// Entre deux échos, au moins.
const PERIODE_ECHO: Duration = Duration::from_millis(250);
/// Le lointain ralenti arrive une fois sur [`LOINTAIN_RALENTI`].
const LOINTAIN_RALENTI: u64 = 4;
/// L'état proche ralenti arrive une fois sur [`PROCHE_RALENTI`].
const PROCHE_RALENTI: u64 = 2;

/// Ce qu'un état apporte à un joueur, d'après le niveau de sa liaison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Zombies et unités sous la caméra, ce qui touche à la sélection.
    pub proche: bool,
    /// Densités, communes, couches du monde.
    pub lointain: bool,
}

/// Ce que l'état du tick `tick` apporte au `niveau`.
pub fn part(niveau: NiveauLiaison, tick: u64) -> Part {
    let proche = match niveau {
        NiveauLiaison::Engorgee => crate::app::secondes(1),
        NiveauLiaison::ProcheRalenti => PROCHE_RALENTI * PERIODE_ETAT,
        _ => PERIODE_ETAT,
    };
    let lointain = match niveau {
        NiveauLiaison::Libre => true,
        NiveauLiaison::Engorgee => false,
        _ => tick.is_multiple_of(LOINTAIN_RALENTI * PERIODE_DENSITES),
    };
    Part { proche: tick.is_multiple_of(proche), lointain }
}

/// Ce que le serveur sait du lien d'un joueur.
#[derive(Debug)]
pub struct Liaison {
    /// Écho sans retour : son numéro, quand il est parti.
    en_route: Option<(u64, Instant)>,
    /// Dernier écho parti.
    dernier: Option<(u64, Instant)>,
    /// Aller-retour le plus court ; `None` : aucun écho n'est encore revenu, on ne juge pas.
    aller_retour: Option<Duration>,
    /// Attente du dernier écho revenu.
    attente: Duration,
    /// Niveau en vigueur.
    niveau: NiveauLiaison,
    /// Attente à laquelle on compare la suivante, et quand elle a été relevée.
    repere: (Duration, Instant),
    /// Depuis quand le lien est calme.
    calme: Option<Instant>,
    /// Calme exigé pour rendre chaque niveau, du premier au dernier.
    repos: [Duration; SEUILS.len()],
    /// Rang du dernier niveau rendu, et quand.
    rendu: Option<(usize, Instant)>,
}

impl Liaison {
    /// Un joueur qui arrive.
    pub fn new(t: Instant) -> Liaison {
        Liaison {
            en_route: None,
            dernier: None,
            aller_retour: None,
            attente: Duration::ZERO,
            niveau: NiveauLiaison::Libre,
            repere: (Duration::ZERO, t),
            calme: None,
            repos: [REPOS; SEUILS.len()],
            rendu: None,
        }
    }

    /// Niveau en vigueur.
    pub fn niveau(&self) -> NiveauLiaison {
        self.niveau
    }

    /// L'écho à envoyer, s'il est temps : un seul en route à la fois, son retour vaut pour tout ce qui le précède.
    pub fn echo(&mut self, t: Instant) -> Option<[u8; 8]> {
        if self.en_route.is_some() || self.dernier.is_some_and(|(_, d)| t.duration_since(d) < PERIODE_ECHO) {
            return None;
        }
        let numero = self.dernier.map_or(0, |(n, _)| n + 1);
        self.dernier = Some((numero, t));
        self.en_route = self.dernier;
        Some(numero.to_le_bytes())
    }

    /// Le retour d'un écho ; tout autre est ignoré.
    pub fn retour(&mut self, octets: &[u8], t: Instant) {
        let Some((numero, parti)) = self.en_route else { return };
        if octets != numero.to_le_bytes() {
            return;
        }
        self.en_route = None;
        let duree = t.duration_since(parti);
        let court = self.aller_retour.map_or(duree, |a| a.min(duree));
        self.aller_retour = Some(court);
        self.attente = duree - court;
    }

    /// Ce que le lien retient, d'après le dernier écho revenu et l'âge de celui qui ne l'est pas ; `None` tant
    /// qu'aucun n'est revenu : le premier suit le catalogue, long à passer.
    pub fn attente(&self, t: Instant) -> Option<Duration> {
        let court = self.aller_retour?;
        let en_route = self.en_route.map_or(Duration::ZERO, |(_, parti)| t.duration_since(parti).saturating_sub(court));
        Some(self.attente.max(en_route))
    }

    /// Juge le lien ; le nouveau niveau, s'il change.
    pub fn juger(&mut self, t: Instant) -> Option<NiveauLiaison> {
        let attente = self.attente(t)?;
        let rang = self.niveau as usize;
        let mut voulu = rang.max(SEUILS.iter().filter(|s| attente >= **s).count());
        if voulu == rang && attente >= SEUILS[0] && t.duration_since(self.repere.1) >= PATIENCE {
            // La file ne se vide pas : ce niveau ne suffit pas.
            if attente >= self.repere.0.mul_f32(0.9) {
                voulu = (rang + 1).min(SEUILS.len());
            }
            self.repere = (attente, t);
        }
        if voulu > rang {
            match self.rendu {
                Some((r, quand)) if voulu >= r && t.duration_since(quand) < RECHUTE => {
                    self.repos[r - 1] = (self.repos[r - 1] * 2).min(REPOS_MAX);
                }
                _ => self.repos[voulu - 1] = REPOS,
            }
        } else if attente >= CALME {
            self.calme = None;
        } else if rang > 0 && t.duration_since(*self.calme.get_or_insert(t)) >= self.repos[rang - 1] {
            voulu = rang - 1;
            self.rendu = Some((rang, t));
        }
        if voulu == rang {
            return None;
        }
        (self.calme, self.repere) = (None, (attente, t));
        self.niveau = NiveauLiaison::TOUS[voulu];
        Some(self.niveau)
    }
}

/// Nom d'un niveau, en attribut de la télémétrie.
pub fn nom(niveau: NiveauLiaison) -> &'static str {
    match niveau {
        NiveauLiaison::Libre => "libre",
        NiveauLiaison::LointainRalenti => "lointain_ralenti",
        NiveauLiaison::TilesUneAUne => "tiles_une_a_une",
        NiveauLiaison::ProcheRalenti => "proche_ralenti",
        NiveauLiaison::Engorgee => "engorgee",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un lien simulé : il garde `file` octets en attente, en passe `debit` par seconde, et l'aller-retour dure
    /// `distance`.
    struct Lien {
        debit: f64,
        distance: Duration,
        file: f64,
        retours: Vec<(Instant, [u8; 8])>,
    }

    /// Fait vivre une liaison `duree` secondes : `envoi` donne les octets par seconde envoyés à chaque niveau.
    /// Rend le niveau à la fin, et la plus longue attente de la file.
    fn vivre(
        l: &mut Liaison,
        lien: &mut Lien,
        t: &mut Instant,
        duree: u64,
        envoi: impl Fn(NiveauLiaison) -> f64,
    ) -> (NiveauLiaison, f64) {
        let mut pire: f64 = 0.0;
        let pas = Duration::from_millis(5);
        for _ in 0..duree * 200 {
            *t += pas;
            lien.file = (lien.file + (envoi(l.niveau()) - lien.debit) * pas.as_secs_f64()).max(0.0);
            pire = pire.max(lien.file / lien.debit);
            let retour = *t + lien.distance + Duration::from_secs_f64(lien.file / lien.debit);
            if let Some(e) = l.echo(*t) {
                lien.retours.push((retour, e));
            }
            let maintenant = *t;
            lien.retours.retain(|(quand, e)| {
                let la = *quand <= maintenant;
                if la {
                    l.retour(e, maintenant);
                }
                !la
            });
            l.juger(*t);
        }
        (l.niveau(), pire)
    }

    fn neuf(debit: f64, distance_ms: u64) -> (Liaison, Lien, Instant) {
        let t = Instant::now();
        let lien = Lien { debit, distance: Duration::from_millis(distance_ms), file: 0.0, retours: Vec::new() };
        (Liaison::new(t), lien, t)
    }

    /// Octets par seconde d'une scène chargée, à chaque niveau : 40 ko de lointain, 60 ko de proche.
    fn scene(n: NiveauLiaison) -> f64 {
        match n {
            NiveauLiaison::Libre => 100e3,
            NiveauLiaison::LointainRalenti | NiveauLiaison::TilesUneAUne => 70e3,
            NiveauLiaison::ProcheRalenti => 40e3,
            NiveauLiaison::Engorgee => 6e3,
        }
    }

    #[test]
    fn loin_n_est_pas_sature() {
        let (mut l, mut lien, mut t) = neuf(1e6, 300);
        assert_eq!(vivre(&mut l, &mut lien, &mut t, 60, scene).0, NiveauLiaison::Libre);
        assert!(l.attente(t).unwrap() < CALME);
    }

    #[test]
    fn le_lointain_cede_d_abord() {
        // Le lien passe tout sauf le lointain : l'état proche ne ralentit jamais.
        let (mut l, mut lien, mut t) = neuf(80e3, 40);
        let mut plus_haut = NiveauLiaison::Libre;
        for _ in 0..120 {
            plus_haut = plus_haut.max(vivre(&mut l, &mut lien, &mut t, 1, scene).0);
        }
        assert!(plus_haut >= NiveauLiaison::LointainRalenti && plus_haut < NiveauLiaison::ProcheRalenti);
    }

    #[test]
    fn un_lien_trop_petit_garde_une_file_courte() {
        let (mut l, mut lien, mut t) = neuf(45e3, 40);
        vivre(&mut l, &mut lien, &mut t, 30, scene);
        let (_, pire) = vivre(&mut l, &mut lien, &mut t, 300, scene);
        assert!(pire < 3.0, "la file ne dépasse pas quelques secondes : {pire:.1} s");
        // Sans la liaison, elle aurait grandi sans fin : 300 s à 55 ko de trop par seconde.
        // Le lien redevient bon : tout est rendu, en quelques minutes au plus.
        lien.debit = 1e6;
        assert_eq!(vivre(&mut l, &mut lien, &mut t, 300, scene).0, NiveauLiaison::Libre);
    }

    #[test]
    fn sans_retour_on_ne_juge_pas() {
        let (mut l, _, t) = neuf(1e6, 40);
        let e = l.echo(t).unwrap();
        assert_eq!(l.echo(t + Duration::from_secs(1)), None, "un seul écho en route");
        assert_eq!(l.juger(t + Duration::from_secs(60)), None, "le catalogue passe encore");
        l.retour(b"autre", t + Duration::from_secs(60));
        assert_eq!(l.attente(t + Duration::from_secs(60)), None, "un retour inconnu ne compte pas");
        l.retour(&e, t + Duration::from_secs(60));
        assert_eq!(l.attente(t + Duration::from_secs(60)), Some(Duration::ZERO));
        // Un lien qui se tait ensuite est jugé sans attendre son retour.
        let t = t + Duration::from_secs(61);
        l.aller_retour = Some(Duration::from_millis(40));
        l.echo(t).unwrap();
        assert_eq!(l.juger(t + Duration::from_secs(5)), Some(NiveauLiaison::Engorgee));
    }

    #[test]
    fn part_de_chaque_niveau() {
        let parts = |n, duree| {
            let ticks = (0..crate::app::secondes(duree)).filter(|t| t.is_multiple_of(PERIODE_ETAT));
            ticks.map(|t| part(n, t)).fold((0, 0), |(p, l), x| (p + u32::from(x.proche), l + u32::from(x.lointain)))
        };
        assert_eq!(parts(NiveauLiaison::Libre, 8), (80, 80));
        assert_eq!(parts(NiveauLiaison::LointainRalenti, 8), (80, 1));
        assert_eq!(parts(NiveauLiaison::TilesUneAUne, 8), (80, 1));
        assert_eq!(parts(NiveauLiaison::ProcheRalenti, 8), (40, 1));
        assert_eq!(parts(NiveauLiaison::Engorgee, 8), (8, 0));
        // Le lointain ralenti tombe sur un tick qui porte densités et positions.
        assert!(part(NiveauLiaison::ProcheRalenti, LOINTAIN_RALENTI * PERIODE_DENSITES).lointain);
        const { assert!((LOINTAIN_RALENTI * PERIODE_DENSITES).is_multiple_of(PERIODE_DENSITES)) };
    }
}
