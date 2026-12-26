//! Filtre du journal et entités suivies, modifiables à chaud (H-08) : le serveur relit deux fichiers et change son
//! journal sans s'arrêter, donc sans remettre le monde à zéro (H-01).
//!
//! Le premier contient un filtre à la syntaxe de `RUST_LOG` : `info`, ou `info,beta1_server::sante=debug` pour suivre
//! un seul domaine. Vide ou absent, le filtre du démarrage reste. Le second donne les numéros des entités à suivre
//! ([`crate::suivi`]), séparés par des espaces ou des virgules. Dans le cluster, c'est une ConfigMap montée dans le
//! pod : seul qui administre le cluster la change, et le serveur n'écoute sur aucun port de plus.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use bevy::log::tracing_subscriber::reload::Handle;
use bevy::log::tracing_subscriber::{EnvFilter, Registry};
use bevy::log::{info, warn};

/// Variable d'environnement qui donne le fichier du filtre.
pub const VARIABLE_FILTRE: &str = "LBDF_JOURNAL_FILTRE";
/// Variable d'environnement qui donne le fichier des entités suivies.
pub const VARIABLE_SUIVI: &str = "LBDF_JOURNAL_SUIVI";
/// Période de relecture des fichiers.
const PERIODE: Duration = Duration::from_secs(5);
/// Entités suivies au plus : au-delà, le journal ne se lit plus.
const SUIVIES: usize = 100;

static SUIVIS: RwLock<Option<Arc<BTreeSet<u32>>>> = RwLock::new(None);

/// Numéros des entités suivies ; aucun : rien à suivre.
pub fn suivis() -> Option<Arc<BTreeSet<u32>>> {
    SUIVIS.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Change les entités suivies.
pub fn poser_suivis(numeros: BTreeSet<u32>) {
    let s = (!numeros.is_empty()).then(|| Arc::new(numeros));
    *SUIVIS.write().unwrap_or_else(PoisonError::into_inner) = s;
}

/// Filtre du démarrage : `RUST_LOG`, sinon `info`.
pub(super) fn du_demarrage() -> EnvFilter {
    let demande = std::env::var("RUST_LOG").ok().filter(|f| !f.trim().is_empty());
    demande.and_then(|f| ecrit(&f).ok()).unwrap_or_else(|| EnvFilter::new(avec_mesures("info")))
}

/// `filtre`, qui laisse passer les spans du profilage, s'il est allumé.
fn avec_mesures(filtre: &str) -> String {
    let mesures = if crate::profilage::allume() { ",bevy_ecs=info,lbdf_mesure=trace" } else { "" };
    format!("{filtre}{mesures}")
}

/// Filtre écrit en `texte`.
fn ecrit(texte: &str) -> Result<EnvFilter, String> {
    EnvFilter::try_new(avec_mesures(texte)).map_err(|e| e.to_string())
}

/// Ce que dit le fichier : son contenu, sans les blancs autour ; vide s'il est absent.
fn lire(fichier: &Path) -> String {
    std::fs::read_to_string(fichier).unwrap_or_default().trim().to_owned()
}

/// Filtre écrit en `texte` ; vide : celui du démarrage.
fn compiler(texte: &str) -> Result<EnvFilter, String> {
    if texte.is_empty() { Ok(du_demarrage()) } else { ecrit(texte) }
}

/// Numéros écrits en `texte`, séparés par des blancs ou des virgules.
fn numeros(texte: &str) -> Result<BTreeSet<u32>, String> {
    let mots = texte.split(|c: char| c == ',' || c.is_whitespace()).filter(|m| !m.is_empty());
    let n: BTreeSet<u32> =
        mots.map(|m| m.parse().map_err(|_| format!("« {m} » n'est pas un numéro"))).collect::<Result<_, _>>()?;
    if n.len() > SUIVIES { Err(format!("{} entités, {SUIVIES} au plus", n.len())) } else { Ok(n) }
}

/// Un fichier relu ; rend son contenu quand il change.
struct Relu {
    fichier: Option<PathBuf>,
    lu: String,
}

impl Relu {
    fn new(variable: &str) -> Relu {
        let fichier = std::env::var_os(variable).filter(|v| !v.is_empty()).map(PathBuf::from);
        Relu { fichier, lu: String::new() }
    }

    fn change(&mut self) -> Option<&str> {
        let texte = lire(self.fichier.as_deref()?);
        if texte == self.lu {
            return None;
        }
        self.lu = texte;
        Some(&self.lu)
    }
}

/// Suit les fichiers donnés par [`VARIABLE_FILTRE`] et [`VARIABLE_SUIVI`], s'il y en a : relus toutes les 5 s dans un
/// thread à part, le filtre remplace celui de `poignee` quand il change. Un fichier illisible est dit au journal, ce
/// qu'il disait avant reste.
pub(super) fn suivre(poignee: Handle<EnvFilter, Registry>) {
    let (mut filtre, mut suivi) = (Relu::new(VARIABLE_FILTRE), Relu::new(VARIABLE_SUIVI));
    if filtre.fichier.is_none() && suivi.fichier.is_none() {
        return;
    }
    let boucle = move || {
        loop {
            if let Some(texte) = filtre.change() {
                match compiler(texte).and_then(|f| poignee.reload(f).map_err(|e| e.to_string())) {
                    Ok(()) if texte.is_empty() => info!("filtre du journal : celui du démarrage"),
                    Ok(()) => info!("filtre du journal : {texte}"),
                    Err(e) => warn!("filtre du journal illisible, l'ancien reste : {e}"),
                }
            }
            if let Some(texte) = suivi.change() {
                match numeros(texte) {
                    Ok(n) => {
                        info!("entités suivies : {}", if n.is_empty() { "aucune" } else { texte });
                        poser_suivis(n);
                    }
                    Err(e) => warn!("entités suivies illisibles, les anciennes restent : {e}"),
                }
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

    #[test]
    fn les_numeros_suivis_se_lisent() {
        assert_eq!(numeros("12, 7\n4096"), Ok(BTreeSet::from([7, 12, 4_096])));
        assert_eq!(numeros(""), Ok(BTreeSet::new()));
        assert!(numeros("12;7").is_err());
        assert!(numeros(&(0..=SUIVIES as u32).map(|n| format!("{n} ")).collect::<String>()).is_err());
    }
}
