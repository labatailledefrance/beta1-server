//! Règles du jeu qui tiennent en un seul objet du catalogue : le feu (A-06), les gravats (B-02), les
//! cratères (B-05), les colons (A-15), les camps d'entraînement (G-06). Un objet de chaque genre au plus, et un dès qu'un autre objet en a besoin.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    ReglesCamps, ReglesColons, ReglesCrateres, ReglesFeu, ReglesGravats, TypeRessource, TypeUnite,
};

use super::objets::{Objet, RemiseConstruction};
use super::{Erreurs, Lu, id_ressource, types_unites};

/// Règles en un seul objet chacune.
pub(super) struct Regles {
    pub(super) feu: Option<ReglesFeu>,
    pub(super) gravats: Option<ReglesGravats>,
    pub(super) crateres: Option<ReglesCrateres>,
    pub(super) colons: Option<ReglesColons>,
    pub(super) camps: Option<ReglesCamps>,
}

/// Règles du feu, des gravats, des cratères, des colons et des camps d'entraînement.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (ressources, unites): (&[TypeRessource], &[TypeUnite]),
    racine: &Path,
    erreurs: &mut Erreurs,
) -> Regles {
    let feu = seule(
        objets,
        |o| if let Objet::Feu(f) = o { Some(f.compiler()) } else { None },
        |o| matches!(o, Objet::Combustible(_)),
        "« feu » : il en faut un pour les combustibles",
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
    let vivres = objets.values().find_map(|lu| match &lu.objet {
        Objet::Colons(c) => id_ressource(ressources, &c.vivres, "vivres", &lu.chemin, erreurs),
        _ => None,
    });
    let requis = |o: &Objet| match o {
        Objet::Scenario(s) => !s.poches.is_empty() || s.navires.iter().any(|n| n.colons > 0),
        Objet::Unite(u) => u.civil,
        _ => false,
    };
    let colons = seule(
        objets,
        |o| if let Objet::Colons(c) = o { Some(vivres.map(|v| c.compiler(v))) } else { None },
        requis,
        "« colons » : il en faut un pour les navires qui en embarquent, les poches de survivants et les civils",
    );
    let garnison = objets.values().find_map(|lu| match &lu.objet {
        Objet::Camps(c) => Some(types_unites(unites, &c.unites_garnison, "unites_garnison", &lu.chemin, erreurs)),
        _ => None,
    });
    let camps = seule(
        objets,
        |o| if let Objet::Camps(c) = o { Some(c.compiler(garnison.clone().unwrap_or_default())) } else { None },
        |o| matches!(o, Objet::Formation(f) if f.instruction.is_some()),
        "« camps » : il en faut un pour les formations qui s'instruisent",
    );
    Regles {
        feu: garder(feu, racine, erreurs),
        gravats: garder(gravats, racine, erreurs),
        crateres: garder(crateres, racine, erreurs),
        colons: garder(colons, racine, erreurs).flatten(),
        camps: garder(camps, racine, erreurs),
    }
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
