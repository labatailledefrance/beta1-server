//! Migrations (H-01) : un instantané d'un format plus ancien passe d'un format au suivant, jusqu'à [`FORMAT`], avant d'être
//! repris. Le fichier, lui, ne change pas : la partie se réécrit au format du jour à l'instantané suivant.
//!
//! Analogie : les migrations numérotées d'une base de données.
//!
//! Une section de l'état ([`crate::etat`]) qui apparaît, disparaît ou s'écrit autrement demande un format de plus, et ici
//! la fonction qui y mène depuis le précédent. Le type d'avant se garde dans cette fonction, pas dans le domaine. La CI
//! fait reprendre à chaque changement une partie écrite par la version en service.

use std::collections::BTreeMap;

use beta1_common::protocol::EtatProduction;

use super::FORMAT;
use crate::etat::Etat;
use crate::etat::format::sauver_struct;

/// Plus ancien format repris.
pub const PREMIER: u32 = 99;

/// Passe un état d'un format au suivant.
type Migration = fn(&mut Etat) -> Result<(), String>;

/// La première part de [`PREMIER`], la dernière arrive à [`FORMAT`].
const MIGRATIONS: [Migration; (FORMAT - PREMIER) as usize] = [vers_100, vers_101];

/// Le format 100 ne change que l'en-tête, qui emporte la numérotation du catalogue.
fn vers_100(_: &mut Etat) -> Result<(), String> {
    Ok(())
}

/// Un site de production jusqu'au format 100 : une seule recette, lot après lot.
struct Site100 {
    recette: u16,
    recus: Vec<f32>,
    lots: u32,
    etat: EtatProduction,
    propose: bool,
    sorti: Option<u64>,
    ouvriers: [u32; 2],
}

/// Une tâche de sa file au format 101 ; `lots` à 0 : sans fin.
struct Tache101 {
    recette: u16,
    lots: u16,
    recus: Vec<f32>,
    propose: bool,
}

/// Un site de production au format 101.
struct Site101 {
    file: Vec<Tache101>,
    lots: u32,
    etat: EtatProduction,
    sorti: Option<u64>,
    ouvriers: [u32; 2],
}

/// Les groupements tactiques au format 101, avant le premier : ni groupement, ni numéro donné, ni version.
struct Groupements101 {
    liste: Vec<u32>,
    dernier: u32,
    version: u64,
}

sauver_struct!(Site100 { recette, recus, lots, etat, propose, sorti, ouvriers });
sauver_struct!(Tache101 { recette, lots, recus, propose });
sauver_struct!(Site101 { file, lots, etat, sorti, ouvriers });
sauver_struct!(Groupements101 { liste, dernier, version });

/// Le format 101 donne une file à chaque site (A-09) : ce qu'il faisait en est la seule tâche, sans fin, avec ce que son lot
/// a déjà reçu. Il ajoute les groupements tactiques (D-01) : il n'y en a pas encore.
fn vers_101(etat: &mut Etat) -> Result<(), String> {
    let (sites, version): (BTreeMap<u32, Site100>, u64) = etat.valeur("production")?;
    let site = |s: Site100| {
        let Site100 { recette, recus, lots, etat, propose, sorti, ouvriers } = s;
        Site101 { file: vec![Tache101 { recette, lots: 0, recus, propose }], lots, etat, sorti, ouvriers }
    };
    let sites: BTreeMap<u32, Site101> = sites.into_iter().map(|(k, s)| (k, site(s))).collect();
    etat.poser("production", &(sites, version));
    if !etat.contient("groupements") {
        etat.poser("groupements", &Groupements101 { liste: Vec::new(), dernier: 0, version: 0 });
    }
    Ok(())
}

/// Mène `etat`, du format `format`, au format du jour.
pub fn migrer(etat: &mut Etat, format: u32) -> Result<(), String> {
    for (k, vers) in (PREMIER..FORMAT).zip(MIGRATIONS).skip_while(|(k, _)| *k < format) {
        vers(etat).map_err(|e| format!("migration du format {k} au {} : {e}", k + 1))?;
    }
    Ok(())
}

/// Catalogue de la partie officielle au format 99, dont l'en-tête n'a pas de numérotation, et empreinte de celle qu'il
/// avait : seul catalogue de ce format à se reprendre.
pub const CATALOGUE_99: &str = "6437f1bb8b15cc56152a4b725398c8aacda7681e813ac2d74dfaab332332435e";
/// Voir [`CATALOGUE_99`].
pub const NUMEROTATION_99: u64 = 0xc1d2_a656_4083_94e5;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groupements::Groupements;
    use crate::production::Production;

    /// Une usine en plein lot au format 100 garde sa recette, ce qu'elle a reçu et ses lots.
    #[test]
    fn une_usine_du_format_100_garde_son_lot() {
        let site = Site100 {
            recette: 3,
            recus: vec![0.5, 0.75],
            lots: 12,
            etat: EtatProduction::Manque(4),
            propose: false,
            sorti: Some(9),
            ouvriers: [240, 31],
        };
        let mut etat = Etat::default();
        etat.poser("production", &(BTreeMap::from([(7_u32, site)]), 42_u64));
        migrer(&mut etat, 100).unwrap();
        let (sites, version): (BTreeMap<u32, Site101>, u64) = etat.valeur("production").unwrap();
        let s = &sites[&7];
        let [t] = &s.file[..] else { panic!("une seule tâche") };
        assert_eq!((t.recette, t.lots, &t.recus[..], t.propose), (3, 0, &[0.5, 0.75][..], false));
        assert_eq!(
            (s.lots, s.etat, s.sorti, s.ouvriers, version),
            (12, EtatProduction::Manque(4), Some(9), [240, 31], 42)
        );
        // Le serveur du jour lit ce que la migration écrit.
        let p: Production = etat.valeur("production").unwrap();
        assert_eq!((p.version(), p.etats().collect::<Vec<_>>()), (42, vec![EtatProduction::Manque(4)]));
        assert_eq!(etat.valeur::<Groupements>("groupements").unwrap(), Groupements::default());
    }
}
