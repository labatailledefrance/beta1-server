//! Banc de référence (A-12, F-02) : toujours la même partie, sur de vraies tiles, pour comparer deux versions du serveur sur
//! une même machine, ou deux nombres de threads sur une même version.
//!
//! **Brest** : vingt-cinq tiles, un zombie par habitant. Une compagnie entre en ville par ses rues, une autre tient la
//! lisière, une batterie tire sur le centre, des sapeurs bâtissent, des camions font la navette, des hélicoptères volent, une
//! lande brûle. Avec `--clients`, des joueurs regardent, à la vitesse du jeu, et comptent ce qu'ils reçoivent ; mille joueurs
//! se simulent avec les bots de charge (dépôt analyse).
//!
//! **Lande** : toute l'île d'Ouessant s'allume, tous les cent mètres, par vent fort et sec (A-06).
//!
//! ```text
//! cargo run --release --example banc -- --tiles PUBLICATION [--scene brest|lande] [--threads N] [--ticks N] [--clients N] [--hash] [--profilage] [--csv]
//! ```
//!
//! Sans joueurs, le banc enchaîne les ticks : une tâche de fond, qui a dans le jeu une demi-seconde ou plus pour finir, le
//! fait attendre. Le rapport donne la durée des ticks avec cette attente, puis sans elle : ce que le jeu, lui, ressent.
//!
//! Le rapport va sur la sortie d'erreur ; la sortie standard ne porte que le hash (`--hash`) ou une ligne de CSV
//! (`--csv`). La publication est celle de l'essai de beta1-datachain (`essai-brest.tar.zst`).

mod joueurs;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use clap::Parser;

use beta1_common::catalogue::IdFormation;
use beta1_common::geo::Pos;
use beta1_common::meteo::{Grille, Prevision};
use beta1_common::protocol::{
    Consigne, Destination, ElementPose, Forme, MeteoLocale, Obus, Patrouille, TICKS_PER_SECOND, ZonePose,
};
use beta1_server::aeronefs::Aeronef;
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::commandement::{Cible, OrdreRecu, Organigramme};
use beta1_server::determinisme::{HashParTick, StateHash};
use beta1_server::enregistrement::rejeu::Bilan;
use beta1_server::incendies::Allumage;
use beta1_server::incendies::objets::ObjetEnFeu;
use beta1_server::logistique::Depot;
use beta1_server::meteo::{Horloge, Meteo};
use beta1_server::releve::mesurer;
use beta1_server::reseau::{ReseauPlugin, Shared};
use beta1_server::telemetrie::{
    self,
    domaines::{Mesure, Releve},
};
use beta1_server::tiles::Publication;
use beta1_server::unites::Unite;
use joueurs::Joueurs;

type Resultat<T> = Result<T, Box<dyn std::error::Error>>;

/// Ce qui se joue : un scénario du mod du banc (examples/banc/mod).
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Scene {
    /// Un combat dans Brest.
    Brest,
    /// Un feu de lande sur toute l'île d'Ouessant.
    Lande,
}

impl Scene {
    fn scenario(self) -> &'static str {
        match self {
            Scene::Brest => "brest",
            Scene::Lande => "lande",
        }
    }
}

/// Ticks du début, hors des mesures : tiles qui se chargent, monde qui s'installe.
const CHAUFFE: u64 = secondes(10);
/// Les ordres partent.
const ORDRES: u64 = secondes(5);

/// Même partie, à chaque version.
#[derive(Parser)]
struct Args {
    /// Publication des tiles de Brest et d'Ouessant.
    #[arg(long, default_value = "../data/generated/essai-ci/publication")]
    tiles: PathBuf,
    /// Ce qui se joue.
    #[arg(long, value_enum, default_value = "brest")]
    scene: Scene,
    /// Threads de la simulation.
    #[arg(long, default_value_t = 4)]
    threads: usize,
    /// Ticks joués.
    #[arg(long, default_value_t = 3000)]
    ticks: u64,
    /// Joueurs qui regardent ; le banc tourne alors à la vitesse du jeu.
    #[arg(long, default_value_t = 0)]
    clients: usize,
    /// Calcule le hash d'état à chaque tick, et l'écrit.
    #[arg(long)]
    hash: bool,
    /// Donne les systèmes les plus coûteux ; le chronomètre a lui-même un coût.
    #[arg(long)]
    profilage: bool,
    /// Écrit une ligne : ticks, threads, médiane, p99, maximum (ms), mémoire (Mo) ; avec des joueurs : leur nombre,
    /// ce que chacun reçoit en moyenne et au plus (ko/s).
    #[arg(long, conflicts_with = "hash")]
    csv: bool,
}

fn main() -> Resultat<()> {
    let args = Args::parse();
    let _telemetrie = telemetrie::installer(false, args.profilage, args.scene.scenario());
    let publication = Arc::new(Publication::ouvrir(&args.tiles, args.threads)?);
    let monde = Monde::new(catalogue()?, Some(publication), args.scene.scenario())?;
    let (c, affichage) = (monde.catalogue.octets().to_vec(), monde.catalogue.affichage.octets().to_vec());
    let shared = Arc::new(Shared::new(monde.camera(), monde.depart(), c, affichage));
    let mut a = app::app(monde, args.threads, false);
    a.insert_resource(HashParTick(args.hash));
    if args.clients > 0 {
        a.add_plugins(ReseauPlugin(shared.clone()));
    }
    app::verifier(&mut a)?;
    let mut joueurs = if args.clients > 0 { Some(Joueurs::connecter(&shared, args.clients)?) } else { None };
    let (mut ticks, mut calculs) = (Vec::new(), Vec::new());
    for tick in 1..=args.ticks {
        match args.scene {
            Scene::Brest => combattre(&mut a, tick)?,
            Scene::Lande => incendier(&mut a, tick)?,
        }
        if tick == CHAUFFE {
            beta1_server::profilage::bilan(1.0);
            if let Some(j) = &mut joueurs {
                j.remettre_a_zero();
            }
        }
        let (debut, attendu) = (Instant::now(), telemetrie::attendu());
        app::avancer_de(&mut a, 1);
        if tick >= CHAUFFE {
            let duree = debut.elapsed();
            ticks.push(duree);
            calculs.push(duree.saturating_sub(telemetrie::attendu() - attendu));
        }
        if joueurs.is_some() {
            std::thread::sleep((Duration::from_secs(1) / TICKS_PER_SECOND).saturating_sub(debut.elapsed()));
        }
    }
    let releve = a.world_mut().run_system_once(mesurer).map_err(|e| e.to_string())?;
    let bilan = |ticks| Bilan { ticks, ..default() };
    rapporter(&args, [&bilan(ticks), &bilan(calculs)], &releve)?;
    if let Some(j) = &joueurs {
        let (moyen, max) = j.debits()?;
        eprintln!("{} joueurs : {moyen:.1} ko/s chacun, {max:.1} au plus", args.clients);
        let types = j.par_message(8).into_iter().map(|(nom, d)| format!("{nom} {d:.1}"));
        eprintln!("ko/s par joueur et par message : {}", types.collect::<Vec<_>>().join(", "));
        if args.csv {
            println!("{},{moyen:.1},{max:.1}", args.clients);
        }
    }
    if args.hash {
        println!("{:016x}", a.world().resource::<StateHash>().0);
    }
    Ok(())
}

/// `base` et le mod du banc, réunis dans un dossier comme les mods d'un opérateur.
fn catalogue() -> Resultat<Catalogue> {
    let racine = Path::new(env!("CARGO_MANIFEST_DIR"));
    let d = std::env::temp_dir().join(format!("lbdf-banc-{}", std::process::id()));
    std::fs::create_dir_all(&d)?;
    std::os::unix::fs::symlink(racine.join("mods/base"), d.join("base"))?;
    std::os::unix::fs::symlink(racine.join("examples/banc/mod"), d.join("banc"))?;
    let c = catalogue::charger(&d, &["base".to_owned(), "banc".to_owned()]);
    std::fs::remove_dir_all(&d)?;
    Ok(c?)
}

/// Brest au tick `tick` : les ordres partent, puis une épave brûle dans la lande pendant vingt secondes.
fn combattre(a: &mut App, tick: u64) -> Resultat<()> {
    if tick == ORDRES {
        ordonner(a)?;
    }
    if (ORDRES..ORDRES + secondes(20)).contains(&tick) {
        a.world_mut().write_message(ObjetEnFeu { pos: Pos::new(144, 6839, 410.0, 370.0), rayon: 5.0 });
    }
    Ok(())
}

/// Ouessant au tick `tick` : un vent d'ouest de 15 m/s, un air chaud et sec, puis le feu tous les cent mètres. Les points en
/// mer ne prennent pas.
fn incendier(a: &mut App, tick: u64) -> Resultat<()> {
    let w = a.world_mut();
    if tick == 1 {
        let grille = Grille { sud: 46_000, ouest: -7_000, pas: 500, lignes: 8, colonnes: 12 };
        let depart = w.resource::<Horloge>().depart;
        let mut p = Prevision::new(depart - 3_600_000, 6 * 3_600_000, 4, vec![grille]).ok_or("prévision refusée")?;
        p.valeurs.fill(MeteoLocale { vent: [30, 0], temperature: 30, humidite: 25, ..MeteoLocale::CALME });
        w.resource_mut::<Meteo>().prevision = Some(Arc::new(p));
    }
    if tick == ORDRES {
        let cote = |k: i32| -450.0 + 100.0 * k as f32;
        let tiles = (99..=106).flat_map(|x| (6845..=6850).map(move |y| (x, y)));
        let points = tiles.flat_map(|(x, y)| (0..100).map(move |k| Pos::new(x, y, cote(k % 10), cote(k / 10))));
        w.write_message_batch(points.map(|pos| Allumage { pos }));
    }
    Ok(())
}

/// Les ordres de la partie, tous au même tick.
fn ordonner(a: &mut App) -> Resultat<()> {
    let w = a.world();
    let c = w.resource::<Catalogue>().clone();
    let formation = |modele: &str| -> Resultat<Cible> {
        let id: Option<IdFormation> = Some(c.id_formation(modele).ok_or("modèle inconnu")?);
        let toutes = &w.resource::<Organigramme>().formations;
        let (&n, _) = toutes.iter().find(|(_, f)| f.modele == id).ok_or("formation absente")?;
        Ok(Cible::Formation(n))
    };
    let mut ordres = vec![
        // À travers la ville, vers le centre.
        (formation("compagnie-griffon")?, Consigne::Rejoindre { but: Pos::new(146, 6837, 100.0, 300.0) }),
        (formation("compagnie-infanterie")?, Consigne::Rejoindre { but: Pos::new(148, 6839, 0.0, 300.0) }),
        (
            formation("batterie-caesar")?,
            Consigne::MissionDeFeu {
                centre: Pos::new(147, 6836, 0.0, -300.0),
                rayon: 200,
                coups: 6,
                obus: Obus::Explosif,
            },
        ),
    ];
    let sacs = c.id_construction("sacs-de-sable").ok_or("construction inconnue")?;
    let elements: Vec<ElementPose> = (0..10u8)
        .map(|k| ElementPose {
            construction: sacs.0,
            pos: Pos::new(147, 6840, -80.0 + 8.0 * f32::from(k), -260.0),
            cap: 0,
            niveau: 0,
        })
        .collect();
    let zone = ZonePose::de(&elements).ok_or("pose vide")?;
    ordres.push((formation("groupe-genie")?, Consigne::Construire { elements, zone, jeton: 1 }));
    let camion = c.id_unite("gbc-180").ok_or("véhicule inconnu")?;
    let rations = c.id_ressource("rations-de-combat").ok_or("ressource inconnue")?;
    let w = a.world_mut();
    let camions = numeros(w.query::<&Unite>().iter(w).filter(|u| u.genre == camion).map(|u| u.numero));
    let depot = w.query::<&Depot>().iter(w).map(|d| d.numero).min().ok_or("aucun dépôt")?;
    let vers = Destination::Point(Pos::new(148, 6840, -100.0, 100.0));
    let navette = Consigne::Charger { depot, ressource: rations.0, quantite: 0.0, vers, navette: true };
    ordres.push((camions, navette));
    let (caiman, tigre) = (c.id_aeronef("nh90-caiman-tth"), c.id_aeronef("tigre-hap"));
    let mut vols = w.query::<&Aeronef>();
    let transports = numeros(vols.iter(w).filter(|x| Some(x.genre) == caiman).map(|x| x.numero));
    let combat = numeros(vols.iter(w).filter(|x| Some(x.genre) == tigre).map(|x| x.numero));
    ordres.push((transports, Consigne::Rejoindre { but: Pos::new(148, 6840, 200.0, 0.0) }));
    let cercle = Patrouille { centre: Pos::new(146, 6838, 0.0, 0.0), rayon: 800, axe: 0, forme: Forme::Cercle };
    ordres.push((combat, Consigne::Patrouiller(cercle)));
    for (cible, consigne) in ordres {
        w.write_message(OrdreRecu { origine: 0, cible, consigne });
    }
    Ok(())
}

/// Ces unités, par numéro croissant.
fn numeros(n: impl Iterator<Item = u32>) -> Cible {
    let mut n: Vec<u32> = n.collect();
    n.sort_unstable();
    Cible::Unites(n)
}

/// Ce que la partie a coûté, et ce qui s'y est passé : une partie où rien n'arrive ne mesure rien. `calculs` : les mêmes
/// ticks que `b`, sans ce qu'ils ont attendu des tâches de fond.
fn rapporter(args: &Args, [b, calculs]: [&Bilan; 2], r: &Releve) -> Resultat<()> {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let centiles = |b: &Bilan| [0.5, 0.99, 1.0].map(|c| ms(b.centile(c)));
    let [mediane, p99, max] = centiles(b);
    let memoire = memoire_mo()?;
    let total: Duration = b.ticks.iter().sum();
    // Depuis zéro : la somme de rien est -0.
    let somme = |m| r.series(m).fold(0.0, |s, x| s + x.1);
    eprintln!(
        "banc {} : {} ticks mesurés à {} threads en {:.1} s ; médiane {mediane:.2} ms, p99 {p99:.2} ms, \
         maximum {max:.2} ms ; mémoire {memoire} Mo",
        args.scene.scenario(),
        b.ticks.len(),
        args.threads,
        total.as_secs_f64()
    );
    let [m, p, x] = centiles(calculs);
    eprintln!("sans l'attente des tâches de fond : médiane {m:.2} ms, p99 {p:.2} ms, maximum {x:.2} ms");
    eprintln!(
        "à la fin : {} zombies, {} éliminés, {} unités, {} constructions, {} cases en feu, {} bâtiments en feu",
        somme(Mesure::Zombies),
        somme(Mesure::Elimines),
        somme(Mesure::Unites),
        somme(Mesure::Constructions),
        somme(Mesure::FeuCases),
        somme(Mesure::FeuBatiments)
    );
    if args.profilage {
        eprintln!("{}", beta1_server::profilage::bilan(ms(total) as f32).replace(" ; ", "\n"));
    }
    if args.csv && args.clients == 0 {
        println!("{},{},{mediane:.3},{p99:.3},{max:.3},{memoire}", b.ticks.len(), args.threads);
    }
    Ok(())
}

/// Mémoire résidente la plus haute du processus (Mo).
fn memoire_mo() -> Resultat<u64> {
    let etat = std::fs::read_to_string("/proc/self/status")?;
    let ligne = etat.lines().find_map(|l| l.strip_prefix("VmHWM:")).ok_or("VmHWM absent")?;
    Ok(ligne.trim().trim_end_matches(" kB").parse::<u64>()? / 1000)
}
