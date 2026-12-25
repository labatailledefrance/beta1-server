//! Règles du jeu qui tiennent en un seul objet du catalogue : le feu (A-06), les gravats (B-02), les
//! cratères (B-05). Un objet de chaque genre au plus, et un dès qu'un autre objet en a besoin.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{ReglesCrateres, ReglesFeu, ReglesGravats};

use super::objets::{Objet, RemiseConstruction};
use super::{Erreurs, Lu};

/// Règles du feu, des gravats et des cratères.
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    racine: &Path,
    erreurs: &mut Erreurs,
) -> (Option<ReglesFeu>, Option<ReglesGravats>, Option<ReglesCrateres>) {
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
    (garder(feu, racine, erreurs), garder(gravats, racine, erreurs), garder(crateres, racine, erreurs))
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
fn seule<T: Copy>(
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
    Ok(regles.first().copied())
}
