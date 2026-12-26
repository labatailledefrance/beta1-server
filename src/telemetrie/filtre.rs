//! Filtre du journal, modifiable à chaud (H-08) : le serveur relit un fichier et change ses niveaux sans s'arrêter,
//! donc sans remettre le monde à zéro (H-01).
//!
//! Le fichier contient un filtre à la syntaxe de `RUST_LOG` : `info`, ou `info,beta1_server::sante=debug` pour suivre
//! un seul domaine. Vide ou absent, le filtre du démarrage reste. Dans le cluster, c'est une ConfigMap montée dans le
//! pod : seul qui administre le cluster la change, et le serveur n'écoute sur aucun port de plus.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy::log::tracing_subscriber::reload::Handle;
use bevy::log::tracing_subscriber::{EnvFilter, Registry};
use bevy::log::{info, warn};

/// Variable d'environnement qui donne le fichier du filtre.
pub const VARIABLE_FILTRE: &str = "LBDF_JOURNAL_FILTRE";
/// Période de relecture du fichier.
const PERIODE: Duration = Duration::from_secs(5);

/// Filtre du démarrage : `RUST_LOG`, sinon `info` (et les mesures du profilage).
pub(super) fn du_demarrage() -> EnvFilter {
    let defaut = if cfg!(feature = "profilage") { "info,lbdf_mesure=trace" } else { "info" };
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(defaut))
}

/// Ce que dit le fichier : son filtre, sans les blancs autour ; vide s'il est absent.
fn lire(fichier: &Path) -> String {
    std::fs::read_to_string(fichier).unwrap_or_default().trim().to_owned()
}

/// Filtre écrit en `texte` ; vide : celui du démarrage.
fn compiler(texte: &str) -> Result<EnvFilter, String> {
    if texte.is_empty() { Ok(du_demarrage()) } else { EnvFilter::try_new(texte).map_err(|e| e.to_string()) }
}

/// Suit le fichier donné par [`VARIABLE_FILTRE`], s'il y en a un : relu toutes les 5 s dans un thread à part, son
/// filtre remplace celui de `poignee` quand il change. Un filtre illisible est dit au journal, l'ancien reste.
pub(super) fn suivre(poignee: Handle<EnvFilter, Registry>) {
    let Some(fichier) = std::env::var_os(VARIABLE_FILTRE).filter(|v| !v.is_empty()).map(PathBuf::from) else { return };
    let boucle = move || {
        let mut lu = String::new();
        loop {
            let texte = lire(&fichier);
            if texte != lu {
                match compiler(&texte).and_then(|f| poignee.reload(f).map_err(|e| e.to_string())) {
                    Ok(()) if texte.is_empty() => info!("filtre du journal : celui du démarrage"),
                    Ok(()) => info!("filtre du journal : {texte}"),
                    Err(e) => warn!("filtre du journal illisible, l'ancien reste : {e}"),
                }
                lu = texte;
            }
            std::thread::sleep(PERIODE);
        }
    };
    if let Err(e) = std::thread::Builder::new().name("journal-filtre".into()).spawn(boucle) {
        warn!("filtre du journal : thread impossible ({e}), il ne changera pas");
    }
}

#[cfg(test)]
mod tests {
    use bevy::log::tracing_subscriber::filter::LevelFilter;

    use super::*;

    #[test]
    fn un_filtre_se_lit_et_un_faux_se_refuse() {
        let bavard = compiler("warn,beta1_server::sante=debug").unwrap();
        assert_eq!(bavard.max_level_hint(), Some(LevelFilter::DEBUG));
        assert_eq!(compiler("warn").unwrap().max_level_hint(), Some(LevelFilter::WARN));
        assert!(compiler("beta1_server=fort").is_err());
        assert!(compiler("").is_ok());
        assert_eq!(lire(Path::new("/absent/filtre")), "");
    }
}
