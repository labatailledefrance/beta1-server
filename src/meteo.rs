//! Plugin `meteo` : heure réelle et météo réelle (A-02, A-11).
//!
//! **Horloge** : le temps du jeu est le temps réel ; [`Horloge`] donne l'heure
//! UTC du tick 0, chaque tick dure 50 ms. Le serveur la pose au démarrage ;
//! les tests et `--determinism` gardent une date fixe.
//!
//! **Météo** : le CronJob `meteo` écrit `meteo.bin` (prévisions d'AROME et d'ARPEGE,
//! format `meteo` de beta1-common). Un thread relit le fichier quand il change ;
//! la simulation n'ingère la nouvelle prévision qu'à un tick fixé (une fois
//! par minute), comme un ordre de joueur : le tick n'attend jamais le disque
//! (A-12). Sans fichier, ou s'il est illisible, la dernière prévision reste ;
//! sans aucune, la météo est calme ([`MeteoLocale::CALME`]).
//!
//! **Ciel** : [`Ciel`] donne à chaque domaine la météo et les conditions de vue d'un lieu au tick
//! en cours (jour, nuit, lune, brouillard) : la vue des zombies et des tireurs, l'allure des véhicules.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bevy::prelude::*;
use crossbeam_channel::{Receiver, Sender, bounded};

use beta1_common::geo::{Pos, TileId};
use beta1_common::geodesie::geo_de;
use beta1_common::meteo::Prevision;
use beta1_common::protocol::{CarteMeteo, MeteoLocale, PrevisionVue, TICKS_PER_SECOND};
use beta1_common::vue::Conditions;

use crate::app::{Phase, Tick};

/// Heure du tick 0 par défaut (21 juin 2026, 12 h UTC) : tests et déterminisme.
pub const HEURE_FIXE: i64 = 1_782_043_200_000;
/// Période d'ingestion des prévisions (ticks) : une minute.
pub const PERIODE_INGESTION: u64 = 60 * TICKS_PER_SECOND as u64;
/// Tick d'ingestion dans la période (le premier, une seconde après le démarrage).
pub const PHASE_INGESTION: u64 = TICKS_PER_SECOND as u64;
/// Intervalle entre deux regards sur le fichier.
const RELECTURE: Duration = Duration::from_secs(30);

/// Heure UTC (ms depuis 1970) du tick 0.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Horloge {
    /// Heure du tick 0.
    pub depart: i64,
}

impl Default for Horloge {
    fn default() -> Self {
        Horloge { depart: HEURE_FIXE }
    }
}

impl Horloge {
    /// Heure réelle : maintenant au tick 0.
    pub fn maintenant() -> Horloge {
        let ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(HEURE_FIXE, |d| d.as_millis() as i64);
        Horloge { depart: ms }
    }
    /// Heure réelle à la reprise d'un instantané du tick `tick` : le tick 0 est recalé pour
    /// que `tick` soit maintenant. Le monde « dort » pendant l'arrêt et repart à l'heure
    /// réelle (A-02) : météo, marées, jour et nuit sautent de la durée de l'arrêt.
    pub fn reprise(tick: u64) -> Horloge {
        let h = Horloge::maintenant();
        Horloge { depart: h.depart - (tick as i64) * 1000 / i64::from(TICKS_PER_SECOND) }
    }
    /// Heure UTC du tick `tick`.
    pub fn heure(&self, tick: u64) -> i64 {
        self.depart + (tick as i64) * 1000 / i64::from(TICKS_PER_SECOND)
    }
    /// Tick où il est l'heure UTC `heure` ; `None` : avant le tick 0.
    pub fn tick(&self, heure: i64) -> Option<u64> {
        u64::try_from(((heure - self.depart) * i64::from(TICKS_PER_SECOND)).div_euclid(1000)).ok()
    }
}

/// Prévision en vigueur.
#[derive(Resource, Debug, Clone, Default)]
pub struct Meteo {
    /// Dernière prévision ingérée.
    pub prevision: Option<Arc<Prevision>>,
}

impl Meteo {
    /// Météo en `p` à l'heure `heure`.
    pub fn au_point(&self, p: Pos, heure: i64) -> MeteoLocale {
        locale(self.prevision.as_deref(), p, heure)
    }
    /// Run de la prévision (ms UTC), 0 sans prévision : versé au hash d'état.
    pub fn run(&self) -> i64 {
        self.prevision.as_ref().map_or(0, |p| p.run)
    }
}

/// Météo en `p` à l'heure `heure` d'après `prevision` ; calme sans prévision ou hors des grilles.
pub fn locale(prevision: Option<&Prevision>, p: Pos, heure: i64) -> MeteoLocale {
    prevision.and_then(|x| x.au_point(geo_de(p)?, heure)).unwrap_or(MeteoLocale::CALME)
}

/// Météo de tout le territoire de `p` à l'heure `heure`, pour la carte (C-02) ; aucune sans prévision ou hors des
/// grilles.
pub fn du_territoire(prevision: Option<&Prevision>, p: Pos, heure: i64) -> Option<CarteMeteo> {
    prevision?.carte(geo_de(p)?, heure)
}

/// Prévision à montrer au joueur en `p`, à partir de l'heure `heure` ; aucune sans prévision, une fois
/// la dernière passée, ou hors des grilles.
pub fn a_venir(prevision: Option<&Prevision>, p: Pos, heure: i64) -> PrevisionVue {
    prevision.zip(geo_de(p)).map_or(PrevisionVue::AUCUNE, |(x, g)| x.a_venir(g, heure))
}

/// Météo et conditions de vue d'un tick, en tout lieu (A-11).
#[derive(Clone, Copy)]
pub struct Ciel<'a> {
    heure: i64,
    meteo: &'a Meteo,
}

impl<'a> Ciel<'a> {
    /// Ciel du tick `tick`.
    pub fn new(tick: u64, horloge: &Horloge, meteo: &'a Meteo) -> Ciel<'a> {
        Ciel { heure: horloge.heure(tick), meteo }
    }
    /// Météo en `p`.
    pub fn meteo(&self, p: Pos) -> MeteoLocale {
        self.meteo.au_point(p, self.heure)
    }
    /// Conditions de vue dans la tile `t`, prises en son centre.
    pub fn conditions(&self, t: TileId) -> Conditions {
        let centre = Pos { tile: t, local: [0.0; 2] };
        let m = self.meteo(centre);
        geo_de(centre).map_or(Conditions::PLEIN_JOUR, |g| Conditions::new(self.heure, g, &m))
    }
}

/// Surveille `fichier` (`meteo.bin`) : ses prévisions seront ingérées à tick fixé.
pub fn brancher(app: &mut App, fichier: PathBuf) {
    let envoi = alimenter(app);
    std::thread::spawn(move || surveiller(&fichier, &envoi, RELECTURE));
}

/// Ingère à tick fixé les prévisions envoyées dans la file rendue.
pub fn alimenter(app: &mut App) -> Sender<Arc<Prevision>> {
    let (envoi, reception) = bounded(2);
    app.insert_resource(Arrivees(reception));
    app.add_systems(FixedUpdate, ingerer.in_set(Phase::Entrees).in_set(Ingestion));
    envoi
}

/// Ingestion de la dernière prévision arrivée.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ingestion;

/// Prévisions lues par le thread, en attente d'ingestion.
#[derive(Resource)]
struct Arrivees(Receiver<Arc<Prevision>>);

/// Plugin : horloge (date fixe, que `main` remplace par [`Horloge::maintenant`])
/// et prévision en vigueur ; [`brancher`] y ajoute la lecture d'un fichier.
pub struct MeteoPlugin;

impl Plugin for MeteoPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Horloge>().init_resource::<Meteo>();
    }
}

/// Tous les `relecture`, relit `fichier` si sa date a changé et envoie la prévision décodée, jusqu'à ce que plus personne ne la prenne. Le
/// CronJob réécrit le fichier même sans nouveau run : la même prévision n'est envoyée qu'une fois.
fn surveiller(fichier: &Path, envoi: &Sender<Arc<Prevision>>, relecture: Duration) {
    let mut vu: Option<SystemTime> = None;
    let mut derniere: Option<Arc<Prevision>> = None;
    loop {
        let date = std::fs::metadata(fichier).and_then(|m| m.modified()).ok();
        if date.is_some() && date != vu {
            match std::fs::read(fichier)
                .map_err(|e| e.to_string())
                .and_then(|b| Prevision::decode(&b).map_err(|_| "fichier invalide".to_owned()))
            {
                Ok(p) => {
                    vu = date;
                    if derniere.as_deref() != Some(&p) {
                        info!("météo : run {} ms, {} échéances, {} grilles", p.run, p.echeances, p.grilles.len());
                        let p = Arc::new(p);
                        derniere = Some(p.clone());
                        if envoi.send(p).is_err() {
                            return;
                        }
                    }
                }
                Err(e) => warn!("météo : {} : {e}", fichier.display()),
            }
        }
        std::thread::sleep(relecture);
    }
}

/// Prend la dernière prévision arrivée, à tick fixé ; un run plus ancien est ignoré.
fn ingerer(tick: Res<Tick>, arrivees: Res<Arrivees>, mut meteo: ResMut<Meteo>) {
    if tick.0 % PERIODE_INGESTION != PHASE_INGESTION {
        return;
    }
    for p in arrivees.0.try_iter() {
        if meteo.prevision.as_ref().is_none_or(|x| p.run >= x.run) {
            meteo.prevision = Some(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geodesie::{Geo, dans_zone};
    use beta1_common::meteo::Grille;

    #[test]
    fn horloge() {
        let h = Horloge::default();
        assert_eq!(h.heure(0), HEURE_FIXE);
        assert_eq!(h.heure(20), HEURE_FIXE + 1000);
        assert_eq!([0, 90_000_000].map(|t| h.tick(h.heure(t))), [Some(0), Some(90_000_000)]);
        assert_eq!(h.tick(HEURE_FIXE - 1), None);
        assert!(Horloge::maintenant().depart > HEURE_FIXE - 365 * 86_400_000);
    }

    #[test]
    fn horloge_recalee_a_la_reprise() {
        // Tick 12 000 (10 min) repris : il est maintenant, à la seconde près.
        let avant = Horloge::maintenant().depart;
        let h = Horloge::reprise(12_000);
        let apres = Horloge::maintenant().depart;
        assert!((avant..=apres).contains(&h.heure(12_000)));
        assert_eq!(h.heure(12_000) - h.depart, 600_000);
    }

    /// Le CronJob réécrit `meteo.bin` sous le serveur : chaque nouveau run arrive une fois ; ni le même réécrit, ni un
    /// fichier illisible n'en font un ; le thread finit avec la partie.
    #[test]
    fn un_nouveau_run_arrive_une_fois() {
        let d = std::env::temp_dir().join(format!("lbdf-meteo-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("meteo.bin");
        let g = Grille { sud: 47_000, ouest: -6_000, pas: 250, lignes: 9, colonnes: 9 };
        let run = |t: i64| Prevision::new(t, 3_600_000, 1, vec![g]).unwrap();
        // Comme le CronJob : à côté, puis à sa place.
        let ecrire = |octets: &[u8]| {
            std::fs::write(d.join("neuf"), octets).unwrap();
            std::fs::rename(d.join("neuf"), &f).unwrap();
        };
        let encoder = |p: &Prevision| {
            p.encode(|b| ruzstd::encoding::compress_to_vec(b, ruzstd::encoding::CompressionLevel::Fastest))
        };
        let (envoi, arrivees) = bounded(2);
        let fil = std::thread::spawn({
            let f = f.clone();
            move || surveiller(&f, &envoi, Duration::from_millis(2))
        });
        let (long, court) = (Duration::from_secs(20), Duration::from_millis(100));
        assert!(arrivees.recv_timeout(court).is_err(), "pas encore de fichier");
        ecrire(&encoder(&run(HEURE_FIXE)));
        assert_eq!(*arrivees.recv_timeout(long).unwrap(), run(HEURE_FIXE));
        for octets in [encoder(&run(HEURE_FIXE)), b"pas une prevision".to_vec()] {
            ecrire(&octets);
            assert!(arrivees.recv_timeout(court).is_err());
        }
        ecrire(&encoder(&run(HEURE_FIXE + 1)));
        assert_eq!(arrivees.recv_timeout(long).unwrap().run, HEURE_FIXE + 1);
        drop(arrivees);
        // Une écriture trop proche de la précédente a la même date, au grain de l'horloge du noyau : on réécrit.
        while !fil.is_finished() {
            ecrire(&encoder(&run(HEURE_FIXE + 2)));
            std::thread::sleep(court);
        }
        fil.join().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn meteo_au_point() {
        let g = Grille { sud: 47_000, ouest: -6_000, pas: 250, lignes: 9, colonnes: 9 };
        let mut p = Prevision::new(HEURE_FIXE, 3_600_000, 1, vec![g]).unwrap();
        for v in &mut p.valeurs {
            v.temperature = 21;
        }
        let brest = dans_zone(0, Geo { lat: 48.39, lon: -4.49 }).unwrap();
        let paris = dans_zone(0, Geo { lat: 48.86, lon: 2.35 }).unwrap();
        let m = Meteo { prevision: Some(Arc::new(p)) };
        assert_eq!(m.au_point(brest, HEURE_FIXE).temperature, 21);
        assert_eq!(m.au_point(paris, HEURE_FIXE), MeteoLocale::CALME);
        assert_eq!(Meteo::default().au_point(brest, 0), MeteoLocale::CALME);
    }
}
