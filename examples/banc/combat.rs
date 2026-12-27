//! Le combat de Brest : toujours les mêmes ordres, au même tick. Le banc le chronomètre ; `examples/partie` l'enregistre pour
//! les essais du client.

use std::path::Path;

use bevy::prelude::*;

use beta1_common::catalogue::IdFormation;
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, Destination, ElementPose, Forme, Obus, Patrouille, ZonePose};
use beta1_server::aeronefs::Aeronef;
use beta1_server::app::secondes;
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::commandement::{Cible, OrdreRecu, Organigramme};
use beta1_server::incendies::objets::ObjetEnFeu;
use beta1_server::logistique::Depot;
use beta1_server::unites::Unite;

use crate::Resultat;

/// Les ordres partent.
pub const ORDRES: u64 = secondes(5);
/// Où regarder : tile et point (m) de la compagnie qui part, de son but, du centre sous les obus, de la lisière.
pub const VUES: [(i32, i32, f32, f32); 4] =
    [(147, 6840, 0.0, 0.0), (146, 6837, 100.0, 300.0), (147, 6836, 0.0, -300.0), (148, 6839, 0.0, 300.0)];

/// `base` et le mod du banc, réunis dans un dossier comme les mods d'un opérateur.
pub fn catalogue() -> Resultat<Catalogue> {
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
pub fn combattre(a: &mut App, tick: u64) -> Resultat<()> {
    if tick == ORDRES {
        ordonner(a)?;
    }
    if (ORDRES..ORDRES + secondes(20)).contains(&tick) {
        a.world_mut().write_message(ObjetEnFeu { pos: Pos::new(144, 6839, 410.0, 370.0), rayon: 5.0 });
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
