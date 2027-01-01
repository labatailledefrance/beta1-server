//! Rejeu d'une partie enregistrée : le même départ, les mêmes entrées aux mêmes ticks, sans
//! joueur ni attente. Chaque repère (le hash d'état de la partie) doit être retrouvé ; le premier
//! qui ne l'est pas dit entre quels ticks chercher ce qui a changé.
//!
//! Il sert à refaire un défaut vu en partie, à vérifier qu'une réécriture garde le même jeu, et de
//! banc d'essai : les mêmes ticks, chronométrés d'une version à l'autre.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::ecs::message::signal_message_update_system;
use bevy::prelude::*;
use crossbeam_channel::Sender;

use beta1_common::meteo::Prevision;

use super::format::{Bloc, Entree, Lecteur};
use super::{DEPART, FICHIER};
use crate::app::{self, Phase, Tick};
use crate::commandement::{Decomposition, OrdreRecu, OrdresDuDepart};
use crate::determinisme::{Hachage, StateHash, hacher};
use crate::dissuasion::{Connectes, RequeteRecue, RequetesLues};
use crate::logistique::AjustementStock;
use crate::meteo::{self, Horloge};
use crate::sante::Restauration;
use crate::sauvegarde::{self, Entete, reprise::Reprise};
use crate::unites::ReceptionOrdres;

/// Une partie enregistrée, prête à être rejouée.
pub struct Partie {
    /// D'où elle vient.
    pub entete: Entete,
    /// Instantané dont elle est repartie ; aucun pour une partie neuve.
    pub depart: Option<Reprise>,
    lecteur: Lecteur<BufReader<File>>,
}

impl Partie {
    /// Lit l'enregistrement du dossier `partie` ([`super::commencer`]).
    pub fn lire(partie: &Path) -> Result<Partie, String> {
        let fichier = File::open(partie.join(FICHIER)).map_err(|e| format!("{FICHIER} : {e}"))?;
        let (entete, lecteur) = Lecteur::ouvrir(BufReader::new(fichier))?;
        let depart = match entete.tick {
            0 => None,
            _ => Some(sauvegarde::pour_le_banc(&partie.join(DEPART), &entete).map_err(|e| format!("{DEPART} : {e}"))?),
        };
        Ok(Partie { entete, depart, lecteur })
    }
}

/// Un repère que le rejeu n'a pas retrouvé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ecart {
    /// Tick du repère.
    pub tick: u64,
    /// Hash d'état de la partie.
    pub attendu: u64,
    /// Hash d'état du rejeu.
    pub trouve: u64,
    /// Dernier repère retrouvé avant lui.
    pub dernier_bon: Option<u64>,
}

/// Ce que donne un rejeu.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bilan {
    /// Ordres, demandes, voix, ajustements de stock et restaurations rejoués.
    pub ordres: usize,
    /// Repères retrouvés.
    pub reperes: usize,
    /// Premier repère manqué.
    pub ecart: Option<Ecart>,
    /// Enregistrement illisible à partir d'un bloc : le rejeu s'y est arrêté.
    pub illisible: Option<String>,
    /// Durée de chaque tick.
    pub ticks: Vec<Duration>,
}

impl Bilan {
    /// Durée que `part` des ticks ne dépassent pas (0,5 : la médiane).
    pub fn centile(&self, part: f64) -> Duration {
        let mut v = self.ticks.clone();
        v.sort_unstable();
        let k = (v.len() as f64 * part).ceil() as usize;
        v.get(k.saturating_sub(1)).copied().unwrap_or_default()
    }
}

/// Rejeu en cours.
#[derive(Resource)]
struct Rejeu {
    lecteur: Lecteur<BufReader<File>>,
    suivant: Option<Bloc>,
    meteo: Sender<Arc<Prevision>>,
    dernier_bon: Option<u64>,
    bilan: Bilan,
}

impl Rejeu {
    /// Retire le bloc suivant s'il convient.
    fn retirer(&mut self, si: impl Fn(&Bloc) -> bool) -> Option<Bloc> {
        let b = self.suivant.take_if(|b| si(b))?;
        self.suivant = self.lecteur.suivant().unwrap_or_else(|e| {
            self.bilan.illisible = Some(e);
            None
        });
        Some(b)
    }
}

/// Branche `partie` sur `app` (son monde bâti sur le même scénario et, le cas échéant, sur l'instantané du
/// départ), à la place du réseau et du fichier météo.
pub fn brancher(app: &mut App, partie: Partie) -> Result<(), String> {
    let Partie { entete, mut lecteur, .. } = partie;
    let suivant = lecteur.suivant()?;
    let meteo = meteo::alimenter(app);
    // Le hash d'état est une chaîne : il ne se calcule qu'aux repères, comme dans la partie.
    app.insert_resource(Horloge { depart: entete.depart })
        .insert_resource(Rejeu { lecteur, suivant, meteo, dernier_bon: None, bilan: Bilan::default() })
        .add_systems(
            FixedUpdate,
            rejouer
                .in_set(Phase::Entrees)
                .in_set(ReceptionOrdres)
                .after(OrdresDuDepart)
                .before(Decomposition)
                .before(RequetesLues)
                .before(meteo::Ingestion),
        )
        .add_systems(FixedPostUpdate, controler.after(Hachage).before(signal_message_update_system));
    Ok(())
}

/// Rend à la simulation les entrées de ce tick, là où le réseau les lui avait données.
fn rejouer(
    tick: Res<Tick>,
    mut rejeu: ResMut<Rejeu>,
    mut ordres: MessageWriter<OrdreRecu>,
    mut requetes: MessageWriter<RequeteRecue>,
    mut connectes: MessageWriter<Connectes>,
    mut ajustements: MessageWriter<AjustementStock>,
    mut restaurations: MessageWriter<Restauration>,
) {
    let voulu = |b: &Bloc| matches!(b, Bloc::Entrees { tick: t, .. } if *t == tick.0);
    while let Some(Bloc::Entrees { liste, .. }) = rejeu.retirer(voulu) {
        for e in liste {
            match e {
                Entree::Ordre(o) => {
                    rejeu.bilan.ordres += 1;
                    ordres.write(o);
                }
                Entree::Requete { origine, votant, requete } => {
                    rejeu.bilan.ordres += 1;
                    requetes.write(RequeteRecue { origine, ip: votant.to_string(), requete });
                }
                Entree::Connectes(v) => {
                    connectes.write(Connectes(v.iter().map(u32::to_string).collect()));
                }
                Entree::Meteo(p) => {
                    // La prévision précédente est ingérée depuis longtemps : la file a de la place.
                    let _ = rejeu.meteo.try_send(p);
                }
                Entree::Ajustement(a) => {
                    rejeu.bilan.ordres += 1;
                    ajustements.write(a);
                }
                Entree::Restauration(x) => {
                    rejeu.bilan.ordres += 1;
                    restaurations.write(x);
                }
            }
        }
    }
}

/// Compare le hash d'état de ce tick au repère de la partie, s'il y en a un.
fn controler(world: &mut World) {
    let tick = world.resource::<Tick>().0;
    let voulu = |b: &Bloc| matches!(b, Bloc::Repere { tick: t, .. } if *t == tick);
    let Some(Bloc::Repere { hash: attendu, .. }) = world.resource_mut::<Rejeu>().retirer(voulu) else { return };
    drop(hacher(world));
    let trouve = world.resource::<StateHash>().0;
    let mut r = world.resource_mut::<Rejeu>();
    // Le hash d'état est une chaîne : après un écart, tous les suivants diffèrent.
    if r.bilan.ecart.is_some() {
        return;
    }
    if trouve == attendu {
        r.bilan.reperes += 1;
        r.dernier_bon = Some(tick);
    } else {
        let dernier_bon = r.dernier_bon;
        r.bilan.ecart = Some(Ecart { tick, attendu, trouve, dernier_bon });
    }
}

/// Rejoue la partie branchée ([`brancher`]) jusqu'à sa dernière entrée, ou jusqu'au premier écart.
pub fn derouler(app: &mut App) -> Bilan {
    let mut ticks = Vec::new();
    loop {
        let r = app.world().resource::<Rejeu>();
        if r.suivant.is_none() || r.bilan.ecart.is_some() || app.should_exit().is_some() {
            break;
        }
        let debut = Instant::now();
        app::avancer_de(app, 1);
        ticks.push(debut.elapsed());
    }
    Bilan { ticks, ..app.world().resource::<Rejeu>().bilan.clone() }
}
