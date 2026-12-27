//! `base` sans l'outre-mer, dont le jeu d'essai n'a pas les tiles : le serveur y refuserait des constructions. Le banc y joue
//! la partie officielle ; `examples/partie` l'enregistre pour les essais du client.

use std::path::Path;

use beta1_server::catalogue::{self, Catalogue};

use crate::Resultat;

/// Les scénarios réduits : la partie officielle, et un exemplaire de chaque unité.
const SCENARIOS: [&str; 2] = ["officiel", "vitrine"];

/// `base`, ses scénarios réduits à la métropole.
pub fn catalogue() -> Resultat<Catalogue> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base");
    let d = std::env::temp_dir().join(format!("lbdf-metropole-{}", std::process::id()));
    let scenarios = d.join("metropole/scenarios");
    std::fs::create_dir_all(&scenarios)?;
    std::os::unix::fs::symlink(&base, d.join("base"))?;
    std::fs::write(
        d.join("metropole/mod.toml"),
        "id = \"metropole\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )?;
    for s in SCENARIOS {
        let fichier = format!("{s}.toml");
        let mut t: toml::Table = std::fs::read_to_string(base.join("scenarios").join(&fichier))?.parse()?;
        let listes = t.get_mut("scenario").and_then(toml::Value::as_table_mut).ok_or("pas de scénario")?;
        for liste in listes.iter_mut().filter_map(|(_, v)| v.as_array_mut()) {
            liste.retain(|x| x.get("zone").and_then(toml::Value::as_str).is_none_or(|z| z == "LAMB93"));
        }
        std::fs::write(scenarios.join(&fichier), toml::to_string(&t)?)?;
    }
    let c = catalogue::charger(&d, &["base".to_owned(), "metropole".to_owned()]);
    std::fs::remove_dir_all(&d)?;
    Ok(c?)
}
