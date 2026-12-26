//! Règles du jeu qui tiennent en un seul objet du catalogue : le feu (A-06), les bâtiments et leurs gravats
//! (B-02), les cratères et les épaves (B-05), les cours d'eau (A-08), la marche motorisée (D-01), les colons (A-15) : un
//! objet de chaque genre au plus, et un dès qu'un autre objet en a besoin.
//! Et la haute mer (G-01), dont tous les objets ne font qu'un réseau.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    ClasseItineraire, IdItineraire, IdRessource, IdUnite, Oceans, ReglesBatiments, ReglesColons, ReglesCrateres,
    ReglesEaux, ReglesEpaves, ReglesFeu, ReglesGravats, ReglesMarche, TypeRessource, TypeUnite,
};

use super::objets::{Epaves, Objet, RemiseConstruction};
use super::{Erreurs, Lu, id_ressource, oceans};

/// Règles qui valent pour tout le jeu.
pub(super) struct Regles {
    pub(super) feu: Option<ReglesFeu>,
    pub(super) batiments: Option<ReglesBatiments>,
    pub(super) gravats: Option<ReglesGravats>,
    pub(super) crateres: Option<ReglesCrateres>,
    pub(super) eaux: Option<ReglesEaux>,
    pub(super) epaves: Option<ReglesEpaves>,
    pub(super) marche: Option<ReglesMarche>,
    pub(super) colons: Option<ReglesColons>,
    pub(super) oceans: Option<Oceans>,
}

/// Règles du feu, des bâtiments, des gravats, des cratères, des cours d'eau, des épaves, de la marche, des colons et de la
/// haute mer.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (ressources, unites, itineraires): (&[TypeRessource], &[TypeUnite], &[ClasseItineraire]),
    racine: &Path,
    erreurs: &mut Erreurs,
) -> Regles {
    let feu = seule(
        objets,
        |o| if let Objet::Feu(f) = o { Some(f.compiler()) } else { None },
        |o| matches!(o, Objet::Combustible(_)),
        "« feu » : il en faut un pour les combustibles",
    );
    let batiments = seule(
        objets,
        |o| if let Objet::Batiments(b) = o { Some(b.compiler()) } else { None },
        |_| false,
        "« batiments » : un au plus",
    );
    let gravats = seule(
        objets,
        |o| if let Objet::Gravats(g) = o { Some(g.compiler()) } else { None },
        |o| matches!(o, Objet::Construction(c) if c.remise == Some(RemiseConstruction::Gravats)),
        "« gravats » : il en faut un pour les déblayer",
    );
    let creuse = |o: &Objet| {
        let Objet::Bombe(b) = o else { return false };
        b.charge.as_ref().is_some_and(|c| c.cratere.is_some())
    };
    let crateres = seule(
        objets,
        |o| if let Objet::Crateres(c) = o { Some(c.compiler()) } else { None },
        creuse,
        "« crateres » : il en faut un pour les armes qui en creusent",
    );
    let eaux = seule(
        objets,
        |o| if let Objet::Eaux(e) = o { Some(e.compiler()) } else { None },
        |_| false,
        "« eaux » : un au plus",
    );
    let en_epaves = objets.values().find_map(|lu| match &lu.objet {
        Objet::Epaves(e) => en_vehicules(e, (ressources, unites), &lu.chemin, erreurs),
        _ => None,
    });
    let epaves = seule(
        objets,
        |o| if let Objet::Epaves(e) = o { Some(en_epaves.as_ref().map(|(r, u)| e.compiler(*r, u))) } else { None },
        |o| matches!(o, Objet::Construction(c) if c.remise == Some(RemiseConstruction::Epaves)),
        "« epaves » : il en faut un pour les dégager",
    );
    let marche = seule(
        objets,
        |o| if let Objet::Marche(m) = o { Some(m.compiler()) } else { None },
        |_| false,
        "« marche » : un au plus",
    );
    let vivres = objets.values().find_map(|lu| match &lu.objet {
        Objet::Colons(c) => id_ressource(ressources, &c.vivres, "vivres", &lu.chemin, erreurs),
        _ => None,
    });
    let rues = objets.values().find_map(|lu| match &lu.objet {
        Objet::Colons(c) => en_classe(itineraires, &c.journee.as_ref()?.itineraire, &lu.chemin, erreurs),
        _ => None,
    });
    let requis = |o: &Objet| match o {
        Objet::Scenario(s) => !s.poches.is_empty() || !s.refugies.is_empty() || s.navires.iter().any(|n| n.colons > 0),
        Objet::Navire(n) => n.colons > 0,
        Objet::Unite(u) => u.civil,
        _ => false,
    };
    let colons = seule(
        objets,
        |o| if let Objet::Colons(c) = o { Some(vivres.map(|v| c.compiler(v, rues))) } else { None },
        requis,
        "« colons » : il en faut un pour les navires qui en embarquent, les poches de survivants et les civils",
    );
    Regles {
        feu: garder(feu, racine, erreurs),
        batiments: garder(batiments, racine, erreurs),
        gravats: garder(gravats, racine, erreurs),
        crateres: garder(crateres, racine, erreurs),
        eaux: garder(eaux, racine, erreurs),
        epaves: garder(epaves, racine, erreurs).flatten(),
        marche: garder(marche, racine, erreurs),
        colons: garder(colons, racine, erreurs).flatten(),
        oceans: oceans::compiler(objets, erreurs),
    }
}

/// Ce que donnent les épaves `e`, écrites dans `chemin` : leur ressource, et le véhicule que chaque modèle redevient ;
/// `None`, erreurs rapportées, si l'un manque.
fn en_vehicules(
    e: &Epaves,
    (ressources, unites): (&[TypeRessource], &[TypeUnite]),
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<(IdRessource, Vec<Option<IdUnite>>)> {
    let ressource = id_ressource(ressources, &e.ressource, "ressource", chemin, erreurs);
    let mut vehicules = Vec::with_capacity(e.modeles.len());
    for nom in e.modeles.iter().map(|m| m.unite.as_deref()) {
        let Some(nom) = nom else {
            vehicules.push(None);
            continue;
        };
        match unites.binary_search_by(|u| u.id.as_str().cmp(nom)) {
            Ok(k) if !unites[k].a_pied() => vehicules.push(Some(IdUnite(k as u16))),
            _ => erreurs.ajouter(chemin, format!("modeles.unite « {nom} » : aucun véhicule de ce nom")),
        }
    }
    (vehicules.len() == e.modeles.len()).then_some((ressource?, vehicules))
}

/// La classe d'itinéraire `nom`, citée par la journée des colons dans `chemin` ; `None`, erreur rapportée, si elle manque.
fn en_classe(
    itineraires: &[ClasseItineraire],
    nom: &str,
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<IdItineraire> {
    let rang = itineraires.binary_search_by(|c| c.id.as_str().cmp(nom)).ok();
    if rang.is_none() {
        erreurs.ajouter(chemin, format!("journee.itineraire « {nom} » : aucun itinéraire de ce nom"));
    }
    rang.map(|k| IdItineraire(k as u8))
}

/// La règle, ou l'erreur rapportée.
fn garder<T>(regle: Result<Option<T>, String>, racine: &Path, erreurs: &mut Erreurs) -> Option<T> {
    regle.unwrap_or_else(|e| {
        erreurs.ajouter(racine, e);
        None
    })
}

/// La règle que donne le seul objet de son genre ; en erreur (`faute`) s'il y en a plusieurs, ou
/// aucun alors qu'un autre objet la demande (`requise`).
fn seule<T>(
    objets: &BTreeMap<(&'static str, String), Lu>,
    regle: impl Fn(&Objet) -> Option<T>,
    requise: impl Fn(&Objet) -> bool,
    faute: &str,
) -> Result<Option<T>, String> {
    let regles: Vec<T> = objets.values().filter_map(|lu| regle(&lu.objet)).collect();
    let manque = regles.is_empty() && objets.values().any(|lu| requise(&lu.objet));
    if regles.len() > 1 || manque {
        return Err(format!("{} objets {faute}", regles.len()));
    }
    Ok(regles.into_iter().next())
}
