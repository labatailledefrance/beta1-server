//! Mesures des domaines (H-08, étape 2) : ce que contient le monde, relevé par [`crate::releve`] et lu à chaque export.
//!
//! Le relevé remplace le précédent d'un bloc ; l'export lit le dernier, comme un agent de supervision lit la page de
//! métriques d'un service. Une valeur absente du dernier relevé n'est pas exportée.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use opentelemetry::KeyValue;
use opentelemetry::metrics::Meter;

/// Une grandeur mesurée dans les domaines : une métrique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mesure {
    /// Zombies en vie, par état.
    Zombies,
    /// Zombies éliminés depuis le début de la partie.
    Elimines,
    /// Corps au sol.
    Corps,
    /// Corps incinérés depuis le début de la partie.
    Incineres,
    /// Communes, par état.
    Communes,
    /// Unités, aéronefs, navires et trains, par genre.
    Unites,
    /// Colons, par état.
    Colons,
    /// Dépôts.
    Depots,
    /// Stocks des dépôts, par ressource.
    Stocks,
    /// Constructions, par état.
    Constructions,
    /// Cases de végétation, par état.
    FeuCases,
    /// Bâtiments, par état.
    FeuBatiments,
    /// Tâches de fond en cours, par tâche.
    Taches,
    /// Alertes en cours, par genre.
    Alertes,
    /// Centrales, par état.
    Centrales,
    /// Usines, par état.
    Usines,
    /// Âge des prévisions météo.
    MeteoAge,
}

/// Une métrique, telle qu'elle est décrite au collecteur.
struct Description {
    mesure: Mesure,
    nom: &'static str,
    unite: &'static str,
    texte: &'static str,
    /// Attribut qui en distingue les séries ; vide : une seule.
    cle: &'static str,
    /// Compte depuis le début de la partie : un compteur, dont on lit le taux.
    cumul: bool,
}

/// Une valeur du moment.
const fn jauge(
    mesure: Mesure,
    nom: &'static str,
    unite: &'static str,
    cle: &'static str,
    texte: &'static str,
) -> Description {
    Description { mesure, nom, unite, texte, cle, cumul: false }
}

/// Un compte qui ne fait que monter.
const fn compteur(mesure: Mesure, nom: &'static str, unite: &'static str, texte: &'static str) -> Description {
    Description { mesure, nom, unite, texte, cle: "", cumul: true }
}

/// Toutes les métriques des domaines.
static METRIQUES: [Description; 17] = [
    jauge(
        Mesure::Zombies,
        "lbdf.zombies",
        "{zombie}",
        "etat",
        "Zombies en vie : par état dans les tiles actives, ou inertes",
    ),
    compteur(Mesure::Elimines, "lbdf.zombies.elimines", "{zombie}", "Zombies éliminés depuis le début de la partie"),
    jauge(Mesure::Corps, "lbdf.corps", "{corps}", "", "Corps au sol"),
    compteur(Mesure::Incineres, "lbdf.corps.incineres", "{corps}", "Corps incinérés depuis le début de la partie"),
    jauge(
        Mesure::Communes,
        "lbdf.communes",
        "{commune}",
        "etat",
        "Communes : zombies, cadavres, reprises, ou vides de tout",
    ),
    jauge(Mesure::Unites, "lbdf.unites", "{unite}", "genre", "Unités du monde, par genre"),
    jauge(Mesure::Colons, "lbdf.colons", "{colon}", "etat", "Colons : au travail, malades, ou ni l'un ni l'autre"),
    jauge(Mesure::Depots, "lbdf.depots", "{depot}", "", "Dépôts"),
    jauge(
        Mesure::Stocks,
        "lbdf.depots.stocks",
        "1",
        "ressource",
        "Stocks de tous les dépôts, dans l'unité de chaque ressource",
    ),
    jauge(
        Mesure::Constructions,
        "lbdf.constructions",
        "{construction}",
        "etat",
        "Constructions : en chantier, bloquées ou bâties",
    ),
    jauge(Mesure::FeuCases, "lbdf.feu.cases", "{case}", "etat", "Cases de végétation de 2 m en feu ou brûlées"),
    jauge(Mesure::FeuBatiments, "lbdf.feu.batiments", "{batiment}", "etat", "Bâtiments en feu ou brûlés"),
    jauge(Mesure::Taches, "lbdf.taches", "{tache}", "tache", "Calculs de fond en cours"),
    jauge(Mesure::Alertes, "lbdf.alertes", "{alerte}", "genre", "Alertes en cours, telles que les joueurs les voient"),
    jauge(Mesure::Centrales, "lbdf.centrales", "{centrale}", "etat", "Centrales en marche ou à l'arrêt"),
    jauge(Mesure::Usines, "lbdf.usines", "{usine}", "etat", "Usines, par état de leur production"),
    jauge(Mesure::MeteoAge, "lbdf.meteo.age", "s", "", "Âge du calcul des prévisions météo"),
];

/// Un relevé : par mesure, la valeur de chaque série.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Releve(BTreeMap<Mesure, BTreeMap<Cow<'static, str>, f64>>);

impl Releve {
    /// Ajoute `valeur` à la série `serie` de `mesure`.
    pub fn ajouter(&mut self, mesure: Mesure, serie: impl Into<Cow<'static, str>>, valeur: f64) {
        *self.0.entry(mesure).or_default().entry(serie.into()).or_default() += valeur;
    }

    /// Note la valeur d'une mesure sans séries.
    pub fn noter(&mut self, mesure: Mesure, valeur: f64) {
        self.ajouter(mesure, "", valeur);
    }

    /// Valeur d'une série.
    pub fn valeur(&self, mesure: Mesure, serie: &str) -> Option<f64> {
        self.0.get(&mesure)?.get(serie).copied()
    }

    /// Séries d'une mesure.
    pub fn series(&self, mesure: Mesure) -> impl Iterator<Item = (&str, f64)> {
        self.0.get(&mesure).into_iter().flatten().map(|(s, v)| (&**s, *v))
    }
}

/// Le dernier relevé.
static DERNIER: Mutex<Releve> = Mutex::new(Releve(BTreeMap::new()));

/// Remplace le dernier relevé : le prochain export lit celui-ci.
pub fn poser(releve: Releve) {
    *DERNIER.lock().unwrap_or_else(PoisonError::into_inner) = releve;
}

/// Le dernier relevé de `d`, avec les attributs de ses séries.
fn lire(d: &Description) -> Vec<(f64, Vec<KeyValue>)> {
    let releve = DERNIER.lock().unwrap_or_else(PoisonError::into_inner);
    let attributs = |s: &str| if d.cle.is_empty() { Vec::new() } else { vec![KeyValue::new(d.cle, s.to_owned())] };
    releve.series(d.mesure).map(|(s, v)| (v, attributs(s))).collect()
}

/// Enregistre les métriques des domaines, lues à chaque export.
pub(super) fn observer(m: &Meter) {
    for d in &METRIQUES {
        if d.cumul {
            let lue = m.f64_observable_counter(d.nom).with_unit(d.unite).with_description(d.texte);
            lue.with_callback(move |o| lire(d).iter().for_each(|(v, a)| o.observe(*v, a))).build();
        } else {
            let lue = m.f64_observable_gauge(d.nom).with_unit(d.unite).with_description(d.texte);
            lue.with_callback(move |o| lire(d).iter().for_each(|(v, a)| o.observe(*v, a))).build();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chaque_mesure_a_une_metrique_et_un_nom_a_elle() {
        let mut mesures: Vec<Mesure> = METRIQUES.iter().map(|d| d.mesure).collect();
        let mut noms: Vec<&str> = METRIQUES.iter().map(|d| d.nom).collect();
        // `MeteoAge` est la dernière : aucune n'est oubliée.
        assert_eq!(mesures.len(), Mesure::MeteoAge as usize + 1);
        mesures.sort_unstable();
        mesures.dedup();
        noms.sort_unstable();
        noms.dedup();
        assert_eq!((mesures.len(), noms.len()), (METRIQUES.len(), METRIQUES.len()));
    }

    #[test]
    fn une_serie_s_ajoute_et_porte_son_attribut() {
        let mut r = Releve::default();
        r.ajouter(Mesure::Zombies, "chasse", 2.0);
        r.ajouter(Mesure::Zombies, "chasse", 3.0);
        r.noter(Mesure::Corps, 7.0);
        assert_eq!(r.valeur(Mesure::Zombies, "chasse"), Some(5.0));
        assert_eq!(r.valeur(Mesure::Zombies, "errance"), None);
        poser(r);
        let description = |m| METRIQUES.iter().find(|d| d.mesure == m).unwrap();
        assert_eq!(lire(description(Mesure::Zombies)), vec![(5.0, vec![KeyValue::new("etat", "chasse")])]);
        assert_eq!(lire(description(Mesure::Corps)), vec![(7.0, Vec::new())]);
        assert!(lire(description(Mesure::Depots)).is_empty());
    }
}
