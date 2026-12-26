//! Publication de tiles produite par `beta1-datachain` (H-06), lue sous `$TILES`.
//!
//! ```text
//! <publication>/COMPLET                          écrit en dernier par la chaîne
//! <publication>/MANIFESTE                        publication, version, Dxxx <empreinte>, graphe <empreinte>, index <empreinte>
//! <publication>/index.bin                        index national : drapeaux, bâti, habitants de chaque tile
//! <publication>/departements/Dxxx/paquets/*.p07  paquets de 16 × 16 tiles, index en tête
//! ```
//!
//! L'index national (`index.bin`, format de `beta1_common::index`) donne la
//! population de départ des tiles inertes sans lire un seul paquet ; il doit
//! avoir l'empreinte annoncée par le MANIFESTE et les mêmes tiles que les
//! paquets.
//!
//! À l'ouverture, le serveur lit l'index de chaque paquet (une lecture par
//! fichier, rien de décompressé) et en fait un index national : tile →
//! (paquet, décalage, taille). Lire une tile, c'est ensuite une lecture à un
//! décalage connu. Une tile n'appartient qu'à un département : une tile vue
//! deux fois est une publication invalide.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use beta1_common::carte;
use beta1_common::communes::Communes;
use beta1_common::geo::TileId;
use beta1_common::index::NationalIndex;
use beta1_common::lieux::Lieux;
use beta1_common::rails::Rails;
use beta1_common::surcharges::Retouches;
use beta1_common::tile::{self, PACK_SIDE, pack_index_len};

/// Erreur d'ouverture ou de lecture d'une publication.
#[derive(Debug)]
pub struct Erreur(pub String);

impl fmt::Display for Erreur {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Erreur {}

fn erreur(chemin: &Path, message: impl fmt::Display) -> Erreur {
    Erreur(format!("{} : {message}", chemin.display()))
}

/// Emplacement d'une tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Emplacement {
    paquet: u32,
    decalage: u64,
    taille: u32,
}

/// Publication ouverte : identifiant, départements, index national.
#[derive(Debug, Clone)]
pub struct Publication {
    /// Identifiant (première ligne du MANIFESTE, nom du dossier).
    pub id: String,
    /// Dossier de la publication.
    pub racine: PathBuf,
    /// Départements, dans l'ordre du MANIFESTE.
    pub departements: Vec<String>,
    /// Index national des tiles (`index.bin`).
    pub national: NationalIndex,
    /// Marées des tiles côtières (`marees.bin`, A-11) ; sans elles, la mer reste à son
    /// niveau moyen et n'a pas d'estran.
    pub marees: Option<beta1_common::marees::Marees>,
    /// Bâtiments que les mods et le scénario retouchent (B-02).
    pub(super) retouches: Retouches,
    paquets: Vec<PathBuf>,
    index: BTreeMap<TileId, Emplacement>,
}

/// Empreinte de l'index national annoncée par le MANIFESTE (ligne `index <empreinte>`).
pub fn empreinte_index(texte: &str) -> Option<&str> {
    texte.lines().find_map(|l| l.strip_prefix("index ")).map(str::trim).filter(|e| !e.is_empty())
}

/// Contenu utile d'un MANIFESTE : (publication, départements).
pub fn lire_manifeste(texte: &str) -> Result<(String, Vec<String>), String> {
    let mut lignes = texte.lines();
    let id = match lignes.next().and_then(|l| l.strip_prefix("publication ")) {
        Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()) => id.to_owned(),
        _ => return Err("première ligne attendue : « publication <hexadécimal> »".into()),
    };
    if !lignes.next().is_some_and(|l| l.starts_with("version ")) {
        return Err("deuxième ligne attendue : « version x.y.z »".into());
    }
    let mut departements = Vec::new();
    for l in lignes {
        let Some(nom) = l.split_whitespace().next() else { continue };
        // D029, D02A, D974 : D suivi de trois caractères alphanumériques.
        if nom.len() == 4 && nom.starts_with('D') && nom[1..].bytes().all(|b| b.is_ascii_alphanumeric()) {
            departements.push(nom.to_owned());
        }
    }
    if departements.is_empty() {
        return Err("aucun département".into());
    }
    Ok((id, departements))
}

impl Publication {
    /// Ouvre la publication du dossier `racine` ; `threads` lisent les index en parallèle.
    pub fn ouvrir(racine: &Path, threads: usize) -> Result<Publication, Erreur> {
        if !racine.join("COMPLET").is_file() {
            return Err(erreur(racine, "publication incomplète (pas de fichier COMPLET)"));
        }
        let chemin = racine.join("MANIFESTE");
        let texte = std::fs::read_to_string(&chemin).map_err(|e| erreur(&chemin, e))?;
        let (id, departements) = lire_manifeste(&texte).map_err(|e| erreur(&chemin, e))?;
        // Paquets de chaque département, triés : l'index ne dépend pas de l'ordre du disque.
        let mut paquets = Vec::new();
        for d in &departements {
            let dossier = racine.join("departements").join(d).join("paquets");
            let mut fichiers: Vec<PathBuf> = std::fs::read_dir(&dossier)
                .map_err(|e| erreur(&dossier, e))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "p07"))
                .collect();
            fichiers.sort();
            paquets.extend(fichiers);
        }
        // Index des paquets, lus en parallèle, réunis dans l'ordre des paquets.
        let threads = threads.clamp(1, 64);
        let mut lus: Vec<Result<(u8, Vec<tile::PackEntry>), Erreur>> = Vec::with_capacity(paquets.len());
        std::thread::scope(|s| {
            let parts: Vec<_> = (0..threads)
                .map(|t| {
                    let paquets = &paquets;
                    s.spawn(move || {
                        (t..paquets.len()).step_by(threads).map(|k| (k, lire_index(&paquets[k]))).collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut tous: Vec<_> = parts.into_iter().flat_map(|p| p.join().unwrap_or_default()).collect();
            tous.sort_by_key(|(k, _)| *k);
            lus = tous.into_iter().map(|(_, r)| r).collect();
        });
        if lus.len() != paquets.len() {
            return Err(erreur(racine, "lecture des index interrompue"));
        }
        let mut index = BTreeMap::new();
        for (k, r) in lus.into_iter().enumerate() {
            let (zone, entrees) = r?;
            for e in entrees {
                // Les paquets rangent les tiles par ix dans leur zone : la zone vient de l'en-tête.
                let t = TileId::from_zone(zone, e.ix, e.iy)
                    .ok_or_else(|| erreur(&paquets[k], format!("tile ({}, {}) hors de la zone {zone}", e.ix, e.iy)))?;
                let place = Emplacement { paquet: k as u32, decalage: e.offset, taille: e.len };
                if index.insert(t, place).is_some() {
                    return Err(erreur(&paquets[k], format!("tile ({}, {}) déjà dans un autre paquet", t.ix, t.iy)));
                }
            }
        }
        let national = lire_national(racine, &texte, &index)?;
        let marees = lire_marees(racine, &texte)?;
        let racine = racine.to_path_buf();
        Ok(Publication { id, racine, departements, national, marees, retouches: Retouches::default(), paquets, index })
    }

    /// Applique les surcharges de marée du catalogue (A-11) : la chaîne ignore les mods.
    pub fn surcharger_marees(&mut self, surcharges: &[beta1_common::catalogue::SurchargeMaree]) {
        if let Some(m) = &mut self.marees {
            for s in surcharges {
                m.surcharger(s.source, &s.tiles);
            }
        }
    }

    /// Nombre de tiles.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Aucune tile.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Nombre de paquets.
    pub fn nb_paquets(&self) -> usize {
        self.paquets.len()
    }

    /// La publication a cette tile (sinon : hors des données, de la mer).
    pub fn contient(&self, t: TileId) -> bool {
        self.index.contains_key(&t)
    }

    /// Octets d'une tile ; `None` si elle est hors des données.
    pub fn lire(&self, t: TileId) -> Result<Option<Vec<u8>>, Erreur> {
        let Some(e) = self.index.get(&t) else { return Ok(None) };
        let chemin = &self.paquets[e.paquet as usize];
        let mut f = File::open(chemin).map_err(|x| erreur(chemin, x))?;
        f.seek(SeekFrom::Start(e.decalage)).map_err(|x| erreur(chemin, x))?;
        let mut b = vec![0; e.taille as usize];
        f.read_exact(&mut b).map_err(|x| erreur(chemin, format!("tile ({}, {}) : {x}", t.ix, t.iy)))?;
        Ok(Some(b))
    }

    /// Lieux de la publication (`lieux.bin`), toutes catégories ; aucun si elle n'en a pas de lisibles.
    pub fn tous_les_lieux(&self) -> Lieux {
        let octets = std::fs::read(self.racine.join("lieux.bin")).unwrap_or_default();
        Lieux::decode(&octets).unwrap_or_default()
    }

    /// Communes de la publication (`communes.bin`) ; `None` : absentes ou illisibles.
    pub fn communes(&self) -> Option<Communes> {
        Communes::decode(&std::fs::read(self.racine.join("communes.bin")).ok()?).ok()
    }

    /// Réseau ferré de la publication (`rails.bin`) ; `None` : absent ou illisible.
    pub fn rails(&self) -> Option<Rails> {
        Rails::decode(&std::fs::read(self.racine.join("rails.bin")).ok()?).ok()
    }

    /// Tuile (`x`, `y`) du niveau `n` de la carte de fond ; `None` si la publication ne l'a pas.
    pub fn lire_carte(&self, n: u32, x: i32, y: i32) -> Result<Option<carte::Tuile>, Erreur> {
        let (bx, by) = (x.div_euclid(PACK_SIDE), y.div_euclid(PACK_SIDE));
        let chemin = self.racine.join(format!("carte/n{n}/{bx}_{by}.p07"));
        let Ok(mut f) = File::open(&chemin) else { return Ok(None) };
        let mut b = Vec::new();
        let index = pack_index_len((PACK_SIDE * PACK_SIDE) as usize) as u64;
        (&mut f).take(index).read_to_end(&mut b).map_err(|e| erreur(&chemin, e))?;
        let entrees = tile::decode_pack_index(&b).map_err(|_| erreur(&chemin, "index de paquet invalide"))?;
        let Some(e) = entrees.iter().find(|e| (e.ix, e.iy) == (x, y)) else { return Ok(None) };
        f.seek(SeekFrom::Start(e.offset)).map_err(|e| erreur(&chemin, e))?;
        let mut b = vec![0; e.len as usize];
        f.read_exact(&mut b).map_err(|e| erreur(&chemin, e))?;
        carte::Tuile::decode(&b).map(Some).map_err(|_| erreur(&chemin, format!("tuile ({x}, {y}) illisible")))
    }
}

/// Lit `index.bin` : empreinte du MANIFESTE, mêmes tiles que les paquets.
fn lire_national(
    racine: &Path,
    manifeste: &str,
    paquets: &BTreeMap<TileId, Emplacement>,
) -> Result<NationalIndex, Erreur> {
    let chemin = racine.join("index.bin");
    let attendue = empreinte_index(manifeste).ok_or_else(|| {
        erreur(&racine.join("MANIFESTE"), "pas de ligne « index » (chaîne antérieure à l'index national)")
    })?;
    let b = std::fs::read(&chemin).map_err(|e| erreur(&chemin, e))?;
    let obtenue = blake3::hash(&b).to_hex();
    if !obtenue.starts_with(attendue) || attendue.len() < 16 {
        return Err(erreur(&chemin, format!("empreinte {} au lieu de {attendue}", &obtenue[..16])));
    }
    let national = NationalIndex::decode(&b).map_err(|_| erreur(&chemin, "index illisible"))?;
    // Deux listes triées : comparées d'un seul parcours.
    if !national.tiles().iter().map(|t| t.tile).eq(paquets.keys().copied()) {
        return Err(erreur(
            &chemin,
            format!("{} tiles, les paquets en ont {} : pas les mêmes", national.len(), paquets.len()),
        ));
    }
    Ok(national)
}

/// Marées (`marees.bin`), si le MANIFESTE en annonce (ligne `marees <empreinte>`) :
/// empreinte vérifiée, décodage strict.
fn lire_marees(racine: &Path, manifeste: &str) -> Result<Option<beta1_common::marees::Marees>, Erreur> {
    let Some(attendue) = manifeste.lines().find_map(|l| l.strip_prefix("marees ")).map(str::trim) else {
        return Ok(None);
    };
    let chemin = racine.join("marees.bin");
    let b = std::fs::read(&chemin).map_err(|e| erreur(&chemin, e))?;
    let obtenue = blake3::hash(&b).to_hex();
    if attendue.len() < 16 || !obtenue.starts_with(attendue) {
        return Err(erreur(&chemin, format!("empreinte {} au lieu de {attendue}", &obtenue[..16])));
    }
    beta1_common::marees::Marees::decode(&b).map(Some).map_err(|_| erreur(&chemin, "marées illisibles"))
}

/// Index d'un paquet et zone de ses tiles, en une lecture : l'index le plus
/// long tient en 5 ko, et l'en-tête de la première tile (qui porte la zone,
/// celle de tout le paquet) le suit immédiatement.
fn lire_index(chemin: &Path) -> Result<(u8, Vec<tile::PackEntry>), Erreur> {
    let mut f = File::open(chemin).map_err(|e| erreur(chemin, e))?;
    let mut b = vec![0; pack_index_len((PACK_SIDE * PACK_SIDE) as usize) + tile::HEADER];
    let mut n = 0;
    while n < b.len() {
        match f.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) => return Err(erreur(chemin, e)),
        }
    }
    b.truncate(n);
    let entrees = tile::decode_pack_index(&b).map_err(|_| erreur(chemin, "index de paquet invalide"))?;
    let Some(premiere) = entrees.first() else { return Ok((0, entrees)) };
    let h = usize::try_from(premiere.offset)
        .ok()
        .and_then(|o| b.get(o..))
        .and_then(|e| tile::decode_header(e).ok())
        .filter(|h| (h.ix, h.iy) == (premiere.ix, premiere.iy))
        .ok_or_else(|| erreur(chemin, "en-tête de la première tile absent ou faux"))?;
    Ok((h.zone, entrees))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifeste() {
        let t = "publication e3bcea35\nversion 0.1.0\nD029 eb1c\nD02A bb\nD974 aa\ngraphe c52b\n";
        let (id, d) = lire_manifeste(t).unwrap();
        assert_eq!(id, "e3bcea35");
        assert_eq!(d, ["D029", "D02A", "D974"]);
        assert!(lire_manifeste("version 0.1.0\n").is_err());
        assert!(lire_manifeste("publication ../x\nversion 0.1.0\nD029 a\n").is_err());
        assert!(lire_manifeste("publication ab\nversion 0.1.0\ngraphe c\n").is_err());
        assert_eq!(empreinte_index(t), None);
        assert_eq!(empreinte_index("publication ab\nindex 7d086c472cb241fa\n"), Some("7d086c472cb241fa"));
    }
}
