//! `base` sans l'outre-mer, dont le jeu d'essai n'a pas les tiles : le serveur y refuserait des constructions. Le banc y joue
//! la partie officielle, les essais aussi ; `examples/partie` l'enregistre pour ceux du client.

use std::collections::BTreeSet;
use std::error::Error;
use std::path::Path;

use beta1_server::catalogue::{self, Catalogue};

/// Le scénario réduit : la partie officielle.
const SCENARIO: &str = "officiel.toml";

/// `base`, son scénario réduit à la métropole. `au_repos` : sans les ordres du départ qui font bouger quelqu'un.
pub fn catalogue(au_repos: bool) -> Result<Catalogue, Box<dyn Error>> {
    let d = std::env::temp_dir().join(format!("lbdf-metropole-{}", std::process::id()));
    std::fs::create_dir_all(&d)?;
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base"))?;
    ecrire(&d, au_repos)?;
    let c = catalogue::charger(&d, &["base".to_owned(), "metropole".to_owned()]);
    std::fs::remove_dir_all(&d)?;
    Ok(c?)
}

/// Écrit dans `d` le mod `metropole`, à côté du mod `base` qui y est : celui de ce serveur, ou d'une autre version.
pub fn ecrire(d: &Path, au_repos: bool) -> Result<(), Box<dyn Error>> {
    let scenarios = d.join("metropole/scenarios");
    std::fs::create_dir_all(&scenarios)?;
    std::fs::write(
        d.join("metropole/mod.toml"),
        "id = \"metropole\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )?;
    let mut t: toml::Table = std::fs::read_to_string(d.join("base/scenarios").join(SCENARIO))?.parse()?;
    let listes = t.get_mut("scenario").and_then(toml::Value::as_table_mut).ok_or("pas de scénario")?;
    for liste in listes.iter_mut().filter_map(|(_, v)| v.as_array_mut()) {
        liste.retain(|x| x.get("zone").and_then(toml::Value::as_str).is_none_or(|z| z == "LAMB93"));
    }
    // Les convois et les patrouilles d'outre-mer partis, ce qui les décrit aussi.
    let nommes = |liste: &str, champ: &str| -> Vec<String> {
        let liste = listes.get(liste).and_then(toml::Value::as_array).into_iter().flatten();
        liste.filter_map(|x| Some(x.get(champ)?.as_str()?.to_owned())).collect()
    };
    let restes: BTreeSet<String> =
        nommes("navires", "groupe").into_iter().chain(nommes("aeronefs", "patrouille")).collect();
    if let Some(liste) = listes.get_mut("constitues").and_then(toml::Value::as_array_mut) {
        liste.retain(|x| x.get("nom").and_then(toml::Value::as_str).is_some_and(|n| restes.contains(n)));
    }
    if au_repos {
        for liste in listes.iter_mut().filter_map(|(_, v)| v.as_array_mut()) {
            liste.iter_mut().for_each(arreter);
        }
    }
    std::fs::write(scenarios.join(SCENARIO), toml::to_string(&t)?)?;
    Ok(())
}

/// Retire son ordre à cet objet du scénario et à ses places, sauf celui de monter à son poste.
fn arreter(x: &mut toml::Value) {
    let Some(t) = x.as_table_mut() else { return };
    if t.get("ordre").is_some_and(|o| o.get("poster").is_none()) {
        t.remove("ordre");
    }
    t.get_mut("places").and_then(toml::Value::as_array_mut).into_iter().flatten().for_each(arreter);
}
