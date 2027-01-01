//! Migrations (H-01) : un instantané d'un format plus ancien passe d'un format au suivant, jusqu'à [`FORMAT`], avant d'être
//! repris. Le fichier, lui, ne change pas : la partie se réécrit au format du jour à l'instantané suivant.
//!
//! Analogie : les migrations numérotées d'une base de données.
//!
//! Une section de l'état ([`crate::etat`]) qui apparaît, disparaît ou s'écrit autrement demande un format de plus, et ici
//! la fonction qui y mène depuis le précédent. Le type d'avant se garde dans cette fonction, pas dans le domaine. La CI
//! fait reprendre à chaque changement une partie écrite par la version en service.

use super::FORMAT;
use crate::etat::Etat;

/// Plus ancien format repris.
pub const PREMIER: u32 = 99;

/// Passe un état d'un format au suivant.
type Migration = fn(&mut Etat) -> Result<(), String>;

/// La première part de [`PREMIER`], la dernière arrive à [`FORMAT`].
const MIGRATIONS: [Migration; (FORMAT - PREMIER) as usize] = [vers_100];

/// Le format 100 ne change que l'en-tête, qui emporte la numérotation du catalogue.
fn vers_100(_: &mut Etat) -> Result<(), String> {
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
