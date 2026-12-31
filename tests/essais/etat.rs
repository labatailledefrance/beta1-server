//! Registre de l'état (A-12, A-13) : rien de ce qui est simulé ne lui échappe. Une donnée
//! oubliée ne serait ni hachée ni reprise, et le hash d'état ne pourrait pas le voir ; ces essais
//! le lisent dans le monde et dans l'ordre des systèmes.

use std::collections::BTreeMap;

use bevy::ecs::component::ComponentId;
use bevy::ecs::system::SystemAccess;
use bevy::prelude::*;

use crate::commun;
use beta1_server::app::{self, Monde};
use beta1_server::etat::hors_de_l_etat;

fn monde() -> App {
    let mut a = app::app(Monde::new(commun::base(), None, "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 1);
    a
}

/// Composants et ressources qui ne sont pas de l'état, et pourquoi. Un nouveau s'inscrit dans le
/// plugin de son domaine ([`beta1_server::etat::Inscrire`]), ou s'ajoute ici avec sa raison.
const HORS_DE_L_ETAT: &[&str] = &[
    // Contenu et réglages, lus au démarrage (leur identité est dans l'en-tête de l'instantané).
    "app::DepartEnCours",
    "app::ScenarioEnCours",
    "catalogue::Catalogue",
    "colons::Mairies",
    "commandement::ouverture::Ouverture",
    "energie::Reseaux",
    "lieux::Lieux",
    "navigation::Carte",
    "production::Ports",
    "rails::reseau::Reseau",
    "routes::Chargement",
    "routes::Routes",
    "sauvegarde::Saison",
    "tiles::Donnees",
    "tiles::Lecteur",
    "tiles::TilesDuScenario",
    "zombies::Degages",
    // Horloge du serveur : tick et heure de départ dans l'en-tête, cadence mesurée.
    "app::Cadence",
    "app::Tick",
    "app::TickDeDepart",
    "meteo::Horloge",
    // Entrées : la prévision en vigueur est dans le hash d'état ; les voix sont des adresses, qui
    // ne s'écrivent pas, et un vote en cours tombe avec les connexions.
    "dissuasion::Votants",
    "dissuasion::Votes",
    "meteo::Meteo",
    // Connexions : les colons à montrer dépendent des vues des joueurs, rien de simulé n'en dépend.
    "reseau::SharedRes",
    // Posés et servis au même tick.
    "colons::vivre::Besoins",
    // Calculs en cours et index, refaits depuis l'état.
    "aeronefs::ecopage::Recherches",
    // Relevés à chaque tick, avant qu'on les lise.
    "aeronefs::saut::Sauteurs",
    "arbres::Calculs",
    "batiments::effondrement::Calculs",
    "batiments::lecture::Lectures",
    "batiments::souffle::Precalculs",
    "incendies::LecturesFeu",
    "incendies::eclair::Precalculs",
    "incendies::tempete::Champs",
    "mairies::Lectures",
    "routes::barrages::Barrages",
    "sante::Affectations",
    "sante::Registre",
    // Vues et journaux pour les joueurs.
    "actions::ActionsEnCours",
    "aeronefs::service::VuePistes",
    "alertes::Alertes",
    "colonisation::Menaces",
    "commandement::OrganigrammeVu",
    "commandement::parcours::Suites",
    "constructions::VueConstructions",
    "constructions::installations::VueInstallations",
    "controle::Controle",
    "passants::Passants",
    "passants::Rues",
    "routes::vue::VueCoupures",
    "transports::Transports",
    // Le registre et le hash eux-mêmes.
    "determinisme::HacheAu",
    "determinisme::HashParTick",
    "determinisme::StateHash",
    "etat::Registre",
    "etat::Relevees",
];

#[test]
fn toute_donnee_est_inscrite_ou_declaree_hors_de_l_etat() {
    let hors = hors_de_l_etat(monde().world());
    let oubliees: Vec<&String> = hors.iter().filter(|n| !HORS_DE_L_ETAT.contains(&n.as_str())).collect();
    assert!(oubliees.is_empty(), "ni inscrites, ni déclarées hors de l'état : {oubliees:#?}");
    let perimees: Vec<&&str> = HORS_DE_L_ETAT.iter().filter(|n| !hors.iter().any(|h| h == *n)).collect();
    assert!(perimees.is_empty(), "déclarées hors de l'état, mais inscrites ou disparues : {perimees:?}");
}

/// Un message écrit après un de ses lecteurs n'est lu par lui qu'au tick suivant : il fait partie
/// de l'état. Seuls les messages d'après le repère sont sauvés : relus par les seuls lecteurs qui
/// ne les ont pas vus.
#[test]
fn tout_message_en_transit_est_inscrit() {
    /// Relus sans effet : (message, lecteur).
    const RELUS: &[(&str, &str)] = &[
        // Émis et lu au tick d'examen des chantiers ; au tick suivant, il ne regarde pas.
        ("constructions::Degager", "constructions::travaux::travailler"),
    ];
    #[derive(Default)]
    struct Acces {
        lecteurs: Vec<(usize, String)>,
        ecrivains: Vec<(usize, String)>,
        /// Place du dernier repère ; 0 : le début du tick.
        repere: usize,
        inscrit: bool,
    }
    let nom = |n: &str, de: &str| {
        let m = n.split_once(&format!("{de}<beta1_server::"))?.1;
        Some(m.trim_end_matches('>').to_owned())
    };
    let mut a = monde();
    a.world_mut().schedule_scope(FixedUpdate, |world, s| {
        let mut messages: BTreeMap<ComponentId, String> = BTreeMap::new();
        let mut transits: BTreeMap<ComponentId, String> = BTreeMap::new();
        let mut acces: BTreeMap<String, Acces> = BTreeMap::new();
        for (id, c) in world.components().iter_registered() {
            let c = c.name().to_string();
            if let Some(m) = nom(&c, "Messages") {
                messages.insert(id, m);
            } else if let Some(m) = nom(&c, "EnTransit") {
                acces.entry(m.clone()).or_default().inscrit = true;
                transits.insert(id, m);
            }
        }
        assert!(messages.len() > 40 && !transits.is_empty(), "{messages:?} {transits:?}");
        for (k, (_, x)) in (1..).zip(s.systems_with_access().unwrap()) {
            let SystemAccess::Shared(lus) = x.access() else { continue };
            let lus = lus.combined_access();
            let systeme = x.system().name().to_string().replace("beta1_server::", "");
            for (id, m) in &transits {
                if lus.has_write(*id) {
                    acces.entry(m.clone()).or_default().repere = k;
                }
            }
            if systeme.starts_with("etat::") {
                continue;
            }
            for (id, m) in &messages {
                let e = acces.entry(m.clone()).or_default();
                if lus.has_write(*id) {
                    e.ecrivains.push((k, systeme.clone()));
                } else if lus.has_read(*id) {
                    e.lecteurs.push((k, systeme.clone()));
                }
            }
        }
        let mut erreurs = Vec::new();
        for (m, e) in &acces {
            let en_transit = e.lecteurs.iter().any(|r| e.ecrivains.iter().any(|w| w.0 > r.0));
            if en_transit != e.inscrit {
                erreurs.push(format!("{m} : en transit {en_transit}, inscrit {}", e.inscrit));
            }
            if !e.inscrit {
                continue;
            }
            for (r, lecteur) in &e.lecteurs {
                for (w, ecrivain) in &e.ecrivains {
                    if w > r && *w < e.repere {
                        erreurs.push(format!("{m} de {ecrivain} à {lecteur} : pas lu, et pas sauvé"));
                    }
                    if w < r && *w > e.repere && !RELUS.contains(&(m, lecteur)) {
                        erreurs.push(format!("{m} de {ecrivain} à {lecteur} : lu, et relu à la reprise"));
                    }
                }
            }
        }
        assert!(erreurs.is_empty(), "{erreurs:#?}");
    });
}
