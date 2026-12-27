//! Relevé des domaines pour la télémétrie (H-08, étape 2) : ce que contient le monde, compté toutes les 10 s.
//!
//! Lecture seule, en fin de tick : rien ici n'écrit le monde ni n'entre dans son hash (A-12), et aucun domaine ne
//! connaît le relevé. C'est l'agent de supervision posé à côté du service : il lit les compteurs, personne ne l'appelle.
//! Télémétrie éteinte, il ne tourne pas. Les valeurs partent aux métriques de [`crate::telemetrie::domaines`].

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::protocol::{C_BLOQUE, EtatProduction};

use crate::aeronefs::Aeronef;
use crate::alertes::Alertes;
use crate::app::{Phase, Tick, secondes};
use crate::batiments::FeuxBatiments;
use crate::catalogue::Catalogue;
use crate::colons::Recensement;
use crate::constructions::Construction;
use crate::controle::{Calcul, Controle};
use crate::corps::Corps;
use crate::energie::Energie;
use crate::incendies::Incendies;
use crate::logistique::Depot;
use crate::meteo::Meteo;
use crate::navigation::Routeur;
use crate::navires::Navire;
use crate::production::Production;
use crate::telemetrie::domaines::{Mesure, Releve, poser};
use crate::telemetrie::{allumee, maintenant_ms};
use crate::trains::Train;
use crate::unites::Unite;
use crate::unites::trajet::Planifications;
use crate::zombies::batiments::ZombiesDedans;
use crate::zombies::stocks::Stocks;
use crate::zombies::veille::Rythme;
use crate::zombies::{Etat, Zombies};

/// Période du relevé (ticks) : celle de l'export des métriques.
const PERIODE: u64 = secondes(10);

/// Plugin du relevé.
pub struct RelevePlugin;

impl Plugin for RelevePlugin {
    fn build(&self, app: &mut App) {
        let releve = mesurer.pipe(|In(r): In<Releve>| poser(r));
        app.add_systems(FixedUpdate, releve.in_set(Phase::Sortie).after(Calcul).run_if(c_est_l_heure));
    }
}

/// Le relevé sert, et son tick est venu.
fn c_est_l_heure(tick: Res<Tick>) -> bool {
    allumee() && tick.0.is_multiple_of(PERIODE)
}

/// Les zombies, leurs corps, et ce qu'ils tiennent.
#[derive(SystemParam)]
pub struct Zombifie<'w, 's> {
    inertes: Res<'w, Stocks>,
    tiles: Query<'w, 's, &'static Zombies>,
    dedans: Res<'w, ZombiesDedans>,
    corps: Res<'w, Corps>,
    controle: Res<'w, Controle>,
    catalogue: Res<'w, Catalogue>,
}

impl Zombifie<'_, '_> {
    fn mesurer(&self, r: &mut Releve) {
        r.ajouter(Mesure::Zombies, "inerte", self.inertes.total() as f64);
        let rythmes = Rythme::tous(self.catalogue.zombies());
        for z in &self.tiles {
            for zombie in &z.liste {
                let etat = match zombie.etat {
                    Etat::Errance if rythmes[usize::from(zombie.genre.0)].dort(zombie, z.eveil) => "veille",
                    Etat::Errance => "errance",
                    Etat::Chasse => "chasse",
                    Etat::Attire => "attire",
                };
                r.ajouter(Mesure::Zombies, etat, 1.0);
            }
            r.ajouter(Mesure::Zombies, "a_placer", f64::from(z.total()) - z.liste.len() as f64);
        }
        let dedans: usize = self.dedans.0.values().map(Vec::len).sum();
        r.ajouter(Mesure::Zombies, "batiment", dedans as f64);
        r.noter(Mesure::Corps, self.corps.total() as f64);
        let Some(etat) = &self.controle.etat else { return };
        r.noter(Mesure::Elimines, etat.bilan.elimines as f64);
        r.noter(Mesure::Incineres, etat.bilan.incineres as f64);
        for (c, _) in &etat.communes {
            // Les couleurs de la vue contrôle (C-02).
            let etat = match (c.zombies, c.corps, c.mairie) {
                (0, 0, true) => "reprise",
                (0, 0, false) => "vide",
                (0, ..) => "cadavres",
                _ => "zombies",
            };
            r.ajouter(Mesure::Communes, etat, 1.0);
        }
    }
}

/// Ceux que les joueurs commandent, et les colons.
#[derive(SystemParam)]
pub struct Effectifs<'w, 's> {
    unites: Query<'w, 's, &'static Unite>,
    aeronefs: Query<'w, 's, (), With<Aeronef>>,
    navires: Query<'w, 's, (), With<Navire>>,
    trains: Query<'w, 's, (), With<Train>>,
    colons: Res<'w, Recensement>,
}

impl Effectifs<'_, '_> {
    fn mesurer(&self, catalogue: &Catalogue, r: &mut Releve) {
        for t in self.unites.iter().filter_map(|u| catalogue.unite(u.genre)) {
            let genre = match (&t.vehicule, t.civil) {
                (Some(_), _) => "vehicule",
                (None, true) => "civil",
                (None, false) => "fantassin",
            };
            r.ajouter(Mesure::Unites, genre, 1.0);
        }
        r.ajouter(Mesure::Unites, "aeronef", self.aeronefs.iter().count() as f64);
        r.ajouter(Mesure::Unites, "navire", self.navires.iter().count() as f64);
        r.ajouter(Mesure::Unites, "train", self.trains.iter().count() as f64);
        for c in self.colons.communes.values() {
            r.ajouter(Mesure::Colons, "travaille", f64::from(c.travaillent));
            r.ajouter(Mesure::Colons, "malade", f64::from(c.malades));
            r.ajouter(Mesure::Colons, "disponible", f64::from(c.colons.saturating_sub(c.travaillent + c.malades)));
        }
    }
}

/// Ce qui se stocke, se bâtit et se produit.
#[derive(SystemParam)]
pub struct Economie<'w, 's> {
    depots: Query<'w, 's, &'static Depot>,
    constructions: Query<'w, 's, &'static Construction>,
    energie: Res<'w, Energie>,
    production: Res<'w, Production>,
}

impl Economie<'_, '_> {
    fn mesurer(&self, catalogue: &Catalogue, r: &mut Releve) {
        for d in &self.depots {
            r.noter(Mesure::Depots, 1.0);
            let en_conteneurs = d.stock.conteneurs.iter().flat_map(|c| &c.contenu);
            for (id, quantite) in d.stock.lots.iter().chain(en_conteneurs) {
                let Some(t) = catalogue.ressource(*id) else { continue };
                r.ajouter(Mesure::Stocks, t.id.clone(), f64::from(*quantite));
            }
        }
        for c in &self.constructions {
            let etat = match (c.batie(), c.drapeaux & C_BLOQUE != 0) {
                (true, _) => "batie",
                (false, true) => "bloquee",
                (false, false) => "chantier",
            };
            r.ajouter(Mesure::Constructions, etat, 1.0);
        }
        for en_marche in self.energie.en_marche() {
            r.ajouter(Mesure::Centrales, if en_marche { "marche" } else { "arret" }, 1.0);
        }
        for etat in self.production.etats() {
            let etat = match etat {
                EtatProduction::Marche => "marche",
                EtatProduction::SansGarnison => "sans_garnison",
                EtatProduction::SansCourant => "sans_courant",
                EtatProduction::Manque(_) => "manque",
                EtatProduction::SansEquipage => "sans_equipage",
                EtatProduction::SansPlace => "sans_place",
            };
            r.ajouter(Mesure::Usines, etat, 1.0);
        }
    }
}

/// Le feu, les calculs de fond, les alertes et la météo.
#[derive(SystemParam)]
pub struct Reste<'w> {
    incendies: Res<'w, Incendies>,
    batiments: Res<'w, FeuxBatiments>,
    chemins: Res<'w, Planifications>,
    routes: Res<'w, Routeur>,
    alertes: Res<'w, Alertes>,
    meteo: Res<'w, Meteo>,
}

impl Reste<'_> {
    fn mesurer(&self, r: &mut Releve) {
        r.ajouter(Mesure::FeuCases, "en_feu", self.incendies.nb_en_feu() as f64);
        r.ajouter(Mesure::FeuCases, "brulee", self.incendies.nb_brulees() as f64);
        r.ajouter(Mesure::FeuBatiments, "en_feu", self.batiments.en_feu as f64);
        r.ajouter(Mesure::FeuBatiments, "brule", self.batiments.brules as f64);
        r.ajouter(Mesure::Taches, "itineraire", self.chemins.len() as f64);
        r.ajouter(Mesure::Taches, "route_maritime", self.routes.en_cours().len() as f64);
        for a in &self.alertes.liste {
            r.ajouter(Mesure::Alertes, en_attribut(&format!("{:?}", a.genre)), 1.0);
        }
        // Sans prévision, pas d'âge : le tableau montre un trou plutôt qu'un faux zéro.
        if self.meteo.prevision.is_some() {
            r.noter(Mesure::MeteoAge, (maintenant_ms() - self.meteo.run()) as f64 / 1000.0);
        }
    }
}

/// Le nom d'une variante en attribut : `MunitionsBasses` devient `munitions_basses`.
fn en_attribut(variante: &str) -> String {
    let mut nom = String::with_capacity(variante.len() + 4);
    for c in variante.chars() {
        if c.is_ascii_uppercase() && !nom.is_empty() {
            nom.push('_');
        }
        nom.push(c.to_ascii_lowercase());
    }
    nom
}

/// Compte ce que contient le monde.
pub fn mesurer(
    catalogue: Res<Catalogue>,
    zombifie: Zombifie,
    effectifs: Effectifs,
    economie: Economie,
    reste: Reste,
) -> Releve {
    let mut r = Releve::default();
    zombifie.mesurer(&mut r);
    effectifs.mesurer(&catalogue, &mut r);
    economie.mesurer(&catalogue, &mut r);
    reste.mesurer(&mut r);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_variante_devient_un_attribut() {
        assert_eq!(en_attribut("MunitionsBasses"), "munitions_basses");
        assert_eq!(en_attribut("Vote"), "vote");
        assert_eq!(en_attribut("GroupeASec"), "groupe_a_sec");
    }
}
