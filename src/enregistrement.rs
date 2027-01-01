//! Parties enregistrées (A-12) : tout ce qui entre dans la simulation, tick par tick, à la suite
//! dans un fichier. La simulation étant déterministe, le même départ et les mêmes entrées
//! redonnent le même monde ([`rejeu`]) : comme le journal des transactions d'une base de données,
//! qu'on rejoue sur sa dernière sauvegarde.
//!
//! **Entrées** : les ordres et les votes des joueurs, les votants connectés, les prévisions météo, les stocks changés et les
//! états restaurés par l'administrateur.
//! Ce que la simulation décide elle-même (réflexes compris) n'y est pas : le rejeu le refait.
//! **Repères** : le hash d'état aux ticks où la partie l'a calculé (ceux des instantanés) ; le
//! rejeu doit les retrouver.
//!
//! **Un dossier par démarrage** du serveur, dans [`DOSSIER`], à côté des instantanés : le fichier
//! des entrées ([`FICHIER`]) et, après une reprise, l'instantané dont la partie est repartie
//! ([`DEPART`]), pour que le dossier se suffise. Jamais supprimés : le ménage revient à
//! l'opérateur, comme pour les archives.
//!
//! Aucune adresse n'est écrite (H-08) : un votant y est un numéro, donné dans l'ordre d'arrivée.

pub mod format;
pub mod rejeu;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use bevy::ecs::message::signal_message_update_system;
use bevy::prelude::*;
use crossbeam_channel::{Sender, bounded};

use crate::app::{Phase, Tick};
use crate::commandement::OrdreRecu;
use crate::determinisme::{Hachage, StateHash, hache_a_ce_tick};
use crate::dissuasion::{Connectes, RequeteRecue};
use crate::logistique::AjustementStock;
use crate::meteo::{Horloge, Meteo};
use crate::sante::Restauration;
use crate::sauvegarde::{self, Entete, Instantanes};

use format::{Bloc, Entree};

/// Sous-dossier des parties enregistrées, dans celui des instantanés.
pub const DOSSIER: &str = "ordres";
/// Fichier des entrées d'une partie.
pub const FICHIER: &str = "ordres.lbdf";
/// Instantané dont la partie est repartie ; absent d'une partie neuve.
pub const DEPART: &str = "depart.lbdf";
/// Blocs en attente d'écriture au plus : des minutes de jeu, si le disque ne suit pas.
const FILE: usize = 4096;

/// L'enregistrement en cours. Libéré, il finit d'écrire ce qui attend.
#[derive(Resource)]
pub struct Enregistrement {
    /// File du thread d'écriture ; aucune une fois l'enregistrement arrêté.
    file: Option<Sender<Bloc>>,
    ecrivain: Option<JoinHandle<()>>,
    /// Numéro de chaque votant, en mémoire seulement.
    votants: BTreeMap<String, u32>,
}

impl Enregistrement {
    fn numero(&mut self, votant: &str) -> u32 {
        let suivant = self.votants.len() as u32 + 1;
        *self.votants.entry(votant.to_owned()).or_insert(suivant)
    }

    /// Confie un bloc au thread d'écriture. S'il en manquait un, le rejeu donnerait un autre
    /// monde : au premier qui ne passe pas, l'enregistrement s'arrête là.
    fn confier(&mut self, b: Bloc) {
        let tick = b.tick();
        if self.file.as_ref().is_some_and(|f| f.try_send(b).is_err()) {
            error!("enregistrement des ordres arrêté au tick {tick} : le disque ne suit pas, ou ne s'écrit plus");
            self.file = None;
        }
    }
}

impl Drop for Enregistrement {
    fn drop(&mut self) {
        self.file = None;
        if self.ecrivain.take().is_some_and(|f| f.join().is_err()) {
            error!("enregistrement des ordres : thread d'écriture tombé");
        }
    }
}

/// Commence l'enregistrement de la partie de `world`, avant son premier tick, à côté des instantanés
/// du dossier `sauvegardes` ; rend le dossier de cette partie.
pub fn commencer(world: &mut World, sauvegardes: &Path) -> std::io::Result<PathBuf> {
    let depart = Entete {
        tick: world.resource::<Tick>().0,
        hash: world.resource::<StateHash>().0,
        depart: world.resource::<Horloge>().depart,
        ..sauvegarde::entete_du_monde(world)
    };
    let (e, partie) = ouvrir(sauvegardes, &depart)?;
    world.insert_resource(e);
    Ok(partie)
}

fn ouvrir(sauvegardes: &Path, e: &Entete) -> std::io::Result<(Enregistrement, PathBuf)> {
    // Triés par nom, ils le sont par date : à chaque démarrage, le tick 0 est plus tard.
    let partie = sauvegardes.join(DOSSIER).join(format!("{:013}-{:016}", e.depart, e.tick));
    std::fs::create_dir_all(&partie)?;
    if e.tick > 0 {
        // Un lien : l'instantané survit au ménage des siens, sans s'écrire deux fois.
        let (source, depart) = (sauvegardes.join(sauvegarde::nom(e.tick)), partie.join(DEPART));
        std::fs::hard_link(&source, &depart).or_else(|_| std::fs::copy(&source, &depart).map(drop))?;
    }
    let mut fichier = std::fs::File::create_new(partie.join(FICHIER))?;
    fichier.write_all(&format::debut(e))?;
    let (file, blocs) = bounded::<Bloc>(FILE);
    let ecrivain = std::thread::Builder::new().name("ordres".into()).spawn(move || {
        for b in blocs {
            if let Err(e) = fichier.write_all(&b.encoder()) {
                // La file se ferme : la simulation le voit au bloc suivant.
                error!("enregistrement des ordres : {e}");
                return;
            }
        }
    })?;
    Ok((Enregistrement { file: Some(file), ecrivain: Some(ecrivain), votants: BTreeMap::new() }, partie))
}

/// Le repère d'un tick dont le hash d'état est calculé.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reperes;

/// Plugin de l'enregistrement : rien tant que la ressource [`Enregistrement`] n'est pas posée.
pub struct EnregistrementPlugin;

impl Plugin for EnregistrementPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(FixedUpdate, noter.in_set(Phase::Sortie).run_if(resource_exists::<Enregistrement>))
            .add_systems(
                FixedPostUpdate,
                reperer
                    .in_set(Reperes)
                    .after(Hachage)
                    .after(Instantanes)
                    .before(signal_message_update_system)
                    .run_if(resource_exists::<Enregistrement>)
                    .run_if(hache_a_ce_tick),
            );
    }
}

/// Entrées de ce tick, une fois prises par la simulation.
fn noter(
    tick: Res<Tick>,
    meteo: Res<Meteo>,
    mut e: ResMut<Enregistrement>,
    mut ordres: MessageReader<OrdreRecu>,
    mut requetes: MessageReader<RequeteRecue>,
    mut connectes: MessageReader<Connectes>,
    (mut ajustements, mut restaurations): (MessageReader<AjustementStock>, MessageReader<Restauration>),
) {
    let mut liste = Vec::new();
    if meteo.is_changed() {
        liste.extend(meteo.prevision.clone().map(Entree::Meteo));
    }
    for c in connectes.read() {
        liste.push(Entree::Connectes(c.0.iter().map(|v| e.numero(v)).collect()));
    }
    // Origine 0 : un réflexe, que le rejeu refera de lui-même.
    liste.extend(ordres.read().filter(|o| o.origine != 0).cloned().map(Entree::Ordre));
    for r in requetes.read() {
        liste.push(Entree::Requete { origine: r.origine, votant: e.numero(&r.ip), requete: r.requete.clone() });
    }
    liste.extend(ajustements.read().copied().map(Entree::Ajustement));
    liste.extend(restaurations.read().copied().map(Entree::Restauration));
    if !liste.is_empty() {
        e.confier(Bloc::Entrees { tick: tick.0, liste });
    }
}

/// Hash d'état de ce tick, si la partie l'a calculé.
fn reperer(tick: Res<Tick>, hash: Res<StateHash>, mut e: ResMut<Enregistrement>) {
    e.confier(Bloc::Repere { tick: tick.0, hash: hash.0 });
}
