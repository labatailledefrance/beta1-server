//! Outils des tests : tiles fabriquées avec les encodeurs de beta1-common.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use bevy::prelude::App;

use beta1_common::catalogue::{Catalogue as Types, Contenu, TypeLieu};
use beta1_common::communes::Communes;
use beta1_common::fragments::{Fragment, Fragments};
use beta1_common::geo::{Pos, TileId};
use beta1_common::graph::RoadGraph;
use beta1_common::index::{NationalIndex, TileInfo};
use beta1_common::lieux::{CATEGORIES, Lieu, Lieux};
use beta1_common::marees::{Constantes, Marees, onde_par_nom};
use beta1_common::meteo::{Grille, Mer, Prevision};
use beta1_common::protocol::{GenreAlerte, MeteoLocale};
use beta1_common::tile::codes::{OCC_SEA, OCC_WATER, USAGE_RESIDENTIEL};
use beta1_common::tile::relief::{self, NONE, Nodes};
use beta1_common::tile::sections::{BITMAP_LEN, CELLS, GRID, Road};
use beta1_common::tile::{self, Header, Section, SectionId};
use beta1_server::alertes::Alertes;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue, Erreurs};
use beta1_server::determinisme::{HacheAu, HashParTick, StateHash};
use beta1_server::etat::{Etat, relever};
use beta1_server::incendies::objets::ObjetEnFeu;
use beta1_server::lieux::Lieux as LieuxDuServeur;
use beta1_server::meteo::{HEURE_FIXE, Horloge, Meteo};
use beta1_server::sauvegarde::reprise::Reprise;
use beta1_server::sauvegarde::{decoder, encoder, entete_du_monde};
use beta1_server::tiles::terrain::case;
use beta1_server::tiles::{Donnees, Publication, TilesActives};
use beta1_server::zombies::chasse::Bruits;
use beta1_server::zombies::{Zombie, Zombies};

/// Catalogue du mod `base` du dépôt.
pub fn base() -> Catalogue {
    catalogue::charger(&Path::new(env!("CARGO_MANIFEST_DIR")).join("mods"), &["base".to_owned()]).unwrap()
}

/// Mod `base`, et un mod d'essai qui surcharge le scénario officiel : Brest et
/// un groupe de combat dans le quartier Saint-Martin (tiles d'essai des tests),
/// sans tile sans zombie.
pub fn brest() -> Catalogue {
    avec_scenario(
        "essai-brest",
        r#"[scenario]
graine = 2030
densite_zombies = 1.0
type_zombie = "ordinaire"
zones_peuplees = ["LAMB93"]
tiles_actives = [{ zone = "LAMB93", x = [144, 147], y = [6837, 6840] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur", "fusilier", "fusilier", "fusilier", "mitrailleur"]
"#,
    )
}

/// Le mod `base`, et le mod d'essai `nom` dont le scénario `officiel` est `scenario` (TOML).
pub fn avec_scenario(nom: &str, scenario: &str) -> Catalogue {
    avec_objets(nom, scenario, &[])
}

/// De même, avec ces objets (fichier du mod, TOML), qui remplacent ceux de `base` du même nom.
pub fn avec_objets(nom: &str, scenario: &str, objets: &[(&str, &str)]) -> Catalogue {
    essayer_objets(nom, scenario, objets).unwrap()
}

/// De même, ou ce que le chargement refuse.
pub fn essayer_objets(nom: &str, scenario: &str, objets: &[(&str, &str)]) -> Result<Catalogue, Erreurs> {
    let d = dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    let essai = d.join(nom);
    std::fs::create_dir_all(essai.join("scenarios")).unwrap();
    let modele = format!("id = \"{nom}\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n");
    std::fs::write(essai.join("mod.toml"), modele).unwrap();
    std::fs::write(essai.join("scenarios/officiel.toml"), scenario).unwrap();
    for (fichier, toml) in objets {
        let f = essai.join(fichier);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, toml).unwrap();
    }
    catalogue::charger(&d, &["base".to_owned(), nom.to_owned()])
}

/// Ces groupes d'un scénario d'essai (TOML) : x et y en Lambert-93, membres, chacun à sa place exacte.
pub fn groupes(liste: &[(f64, f64, &[&str])]) -> String {
    let un = |(x, y, membres): &(f64, f64, &[&str])| {
        format!(
            "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = {y:.1}\nrayon_degage = 0.0\nmembres = {membres:?}\n"
        )
    };
    liste.iter().map(un).collect()
}

/// Un fichier du mod `base`, dont un essai change quelques lignes : chacune (`avant`, `apres`) y est.
pub fn fichier_de_base(chemin: &str, changements: &[(&str, &str)]) -> String {
    let mut texte =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base").join(chemin)).unwrap();
    for (avant, apres) in changements {
        assert!(texte.contains(avant), "{chemin} : {avant}");
        texte = texte.replace(avant, apres);
    }
    texte
}

pub fn dossier() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "essai-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn section(id: SectionId, brut: &[u8]) -> Section {
    Section { id, raw_len: brut.len(), data: compress_to_vec(brut, CompressionLevel::Fastest) }
}

/// Tile d'essai : bâti à l'ouest (i < 100), rivière sur la ligne j = 250, mer au sud (j = 0,
/// i < 300).
pub fn tile_essai(t: TileId) -> Vec<u8> {
    tile_vegetation(t, 0)
}

/// Tile d'essai, couverte hors du bâti de la classe de végétation `veg` (1 à 10).
pub fn tile_vegetation(t: TileId, veg: u8) -> Vec<u8> {
    let mut franchissable = vec![0u64; BITMAP_LEN / 8];
    let mut occupation = vec![0u8; CELLS];
    for j in 0..GRID {
        for i in 0..GRID {
            let k = j * GRID + i;
            if i >= 100 {
                franchissable[k >> 6] |= 1 << (k & 63);
                occupation[k] = veg;
            }
            if j == 250 {
                occupation[k] = OCC_WATER;
            }
            // La mer arrête les zombies (G-02) : une crique, pour qu'ils passent encore d'une
            // tile à celle du sud.
            if j == 0 && i < 300 {
                occupation[k] = OCC_SEA;
            }
        }
    }
    let bits: Vec<u8> = franchissable.iter().flat_map(|w| w.to_le_bytes()).collect();
    let h = Header {
        zone: t.zone(),
        ix: t.zone_ix(),
        iy: t.iy,
        flags: 3,
        built_share: 13_107,
        inhabitants: 42,
        buildings: 1,
    };
    tile::encode(&h, &[section(SectionId::Passable, &bits), section(SectionId::Occupation, &occupation)])
}

/// Tile d'essai (comme [`tile_essai`]) avec des pistes en dur, chacune de 30 m de large,
/// d'un bout à l'autre (m, repère de la tile).
pub fn tile_pistes(t: TileId, pistes: &[([f32; 2], [f32; 2])]) -> Vec<u8> {
    use beta1_common::codec::Writer;
    let octets = tile_essai(t);
    let essai = tile::decode(&octets, true).unwrap();
    let brut = |id| essai.section(id).unwrap().unwrap();
    let kind = beta1_common::tile::codes::PLACE_KINDS.iter().position(|k| *k == "Piste").unwrap() as u8;
    let q = |v: f32| (f64::from(v) * beta1_common::tile::QUANT).round() as i64;
    let mut w = Writer::default();
    w.varint(pistes.len() as u64);
    for (k, (a, b)) in pistes.iter().enumerate() {
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        let n = [-(b[1] - a[1]) / l * 15.0, (b[0] - a[0]) / l * 15.0];
        let coins = [
            [a[0] + n[0], a[1] + n[1]],
            [b[0] + n[0], b[1] + n[1]],
            [b[0] - n[0], b[1] - n[1]],
            [a[0] - n[0], a[1] - n[1]],
        ];
        w.u8(kind);
        w.varint(k as u64 + 1);
        w.string("");
        w.string("Piste en dur / ");
        w.u8(3);
        w.varint(1);
        w.varint(1);
        w.varint(4);
        let (mut x, mut y) = (0i64, 0i64);
        for c in coins {
            w.svarint(q(c[0]) - x);
            w.svarint(q(c[1]) - y);
            (x, y) = (q(c[0]), q(c[1]));
        }
    }
    tile::encode(
        &essai.header,
        &[
            section(SectionId::Passable, &brut(SectionId::Passable)),
            section(SectionId::Occupation, &brut(SectionId::Occupation)),
            section(SectionId::Places, &w.buf),
        ],
    )
}

/// Un bâtiment d'essai : identifiant, coins sud-ouest et nord-est de son emprise (m, repère de la
/// tile), hauteur (dm).
pub type Maison = (u64, [[f32; 2]; 2], u32);

/// Section des bâtiments : ces maisons d'habitation, par identifiant croissant ; `porte` : une au milieu de
/// leur mur sud.
fn section_maisons(maisons: &[Maison], porte: bool) -> Section {
    use beta1_common::codec::Writer;
    let q = |v: f32| (f64::from(v) * tile::QUANT).round() as i64;
    let mut w = Writer::default();
    w.varint(maisons.len() as u64);
    let mut precedent = 0;
    for &(id, [[x0, y0], [x1, y1]], hauteur) in maisons {
        w.varint(id - precedent);
        precedent = id;
        // Nature, usages, champs présents : la hauteur, et la porte.
        for o in [0, USAGE_RESIDENTIEL, 0, if porte { 2 | 64 } else { 2 }] {
            w.u8(o);
        }
        w.varint(u64::from(hauteur));
        if porte {
            // Première arête de l'emprise, abscisse en huitièmes de mètre.
            w.varint(0);
            w.varint(((x1 - x0) * 4.0) as u64);
        }
        // Un polygone, un anneau, quatre points.
        for n in [1, 1, 4] {
            w.varint(n);
        }
        let (mut x, mut y) = (0i64, 0i64);
        for c in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
            w.svarint(q(c[0]) - x);
            w.svarint(q(c[1]) - y);
            (x, y) = (q(c[0]), q(c[1]));
        }
    }
    section(SectionId::Buildings, &w.buf)
}

/// Section des cases praticables de `franchissable`, celles des maisons en moins.
fn section_autour(mut franchissable: Vec<u8>, maisons: &[Maison]) -> Section {
    let centre = |i: usize| (i as f32 + 0.5) * 2.0 - 500.0;
    for &(_, [[x0, y0], [x1, y1]], _) in maisons {
        for k in (0..CELLS).filter(|k| (x0..x1).contains(&centre(k % GRID)) && (y0..y1).contains(&centre(k / GRID))) {
            franchissable[k >> 3] &= !(1 << (k & 7));
        }
    }
    section(SectionId::Passable, &franchissable)
}

/// Tile d'essai (comme [`tile_essai`]) avec ces bâtiments, par identifiant croissant, sans porte.
pub fn tile_batiments(t: TileId, maisons: &[Maison]) -> Vec<u8> {
    let octets = tile_essai(t);
    let essai = tile::decode(&octets, true).unwrap();
    let brut = |id| essai.section(id).unwrap().unwrap();
    tile::encode(
        &essai.header,
        &[
            section_maisons(maisons, false),
            section_autour(brut(SectionId::Passable), maisons),
            section(SectionId::Occupation, &brut(SectionId::Occupation)),
        ],
    )
}

/// Tile côtière ([`tile_cote`]), toute dans la commune `commune` ; ces maisons y sont des logements, leur
/// porte au sud.
pub fn tile_village(t: TileId, maisons: &[Maison], commune: u32) -> Vec<u8> {
    use beta1_common::codec::Writer;
    let octets = tile_cote(t);
    let cote = tile::decode(&octets, true).unwrap();
    let brut = |id| cote.section(id).unwrap().unwrap();
    let mut communes = Writer::default();
    communes.varint(1);
    for v in [u64::from(commune), CELLS as u64, 100] {
        communes.varint(v);
    }
    communes.bytes(&vec![0; BITMAP_LEN]);
    tile::encode(
        &cote.header,
        &[
            section(SectionId::Relief, &brut(SectionId::Relief)),
            section_maisons(maisons, true),
            section_autour(brut(SectionId::Passable), maisons),
            section(SectionId::Occupation, &brut(SectionId::Occupation)),
            section(SectionId::Communes, &communes.buf),
        ],
    )
}

/// Tile d'essai (comme [`tile_essai`]) partagée entre deux communes : `ouest` (x < 0) et
/// `est` (x ≥ 0), carte des communes à 2 m.
pub fn tile_communes(t: TileId, ouest: u32, est: u32) -> Vec<u8> {
    use beta1_common::codec::Writer;
    let octets = tile_essai(t);
    let essai = tile::decode(&octets, true).unwrap();
    let brut = |id| essai.section(id).unwrap().unwrap();
    let mut w = Writer::default();
    w.varint(2);
    for code in [ouest, est] {
        w.varint(u64::from(code));
        w.varint((CELLS / 2) as u64);
        w.varint(100);
    }
    let carte: Vec<u8> = (0..CELLS).map(|k| u8::from(k % GRID >= GRID / 2)).collect();
    w.bytes(&carte);
    tile::encode(
        &essai.header,
        &[
            section(SectionId::Passable, &brut(SectionId::Passable)),
            section(SectionId::Occupation, &brut(SectionId::Occupation)),
            section(SectionId::Communes, &w.buf),
        ],
    )
}

/// Tile toute de végétation `veg`, praticable partout.
pub fn tile_foret(t: TileId, veg: u8) -> Vec<u8> {
    tile_lisiere(t, veg, GRID)
}

/// Tile praticable partout : végétation `veg` à l'ouest (cases i < `lisiere`), terre nue à l'est.
pub fn tile_lisiere(t: TileId, veg: u8, lisiere: usize) -> Vec<u8> {
    let bits = vec![0xFFu8; BITMAP_LEN];
    let occupation: Vec<u8> = (0..CELLS).map(|k| if k % GRID < lisiere { veg } else { 0 }).collect();
    let h =
        Header { zone: t.zone(), ix: t.zone_ix(), iy: t.iy, flags: 3, built_share: 0, inhabitants: 0, buildings: 0 };
    tile::encode(&h, &[section(SectionId::Passable, &bits), section(SectionId::Occupation, &occupation)])
}

/// Plaine que traverse, du nord au sud, un cours d'eau de `largeur` cases de 2 m, depuis le milieu de la tile (x = 0).
pub fn tile_fleuve(t: TileId, largeur: usize) -> Vec<u8> {
    let bits = vec![0xFFu8; BITMAP_LEN];
    let eau = GRID / 2..GRID / 2 + largeur;
    let occupation: Vec<u8> = (0..CELLS).map(|k| if eau.contains(&(k % GRID)) { OCC_WATER } else { 0 }).collect();
    let h =
        Header { zone: t.zone(), ix: t.zone_ix(), iy: t.iy, flags: 3, built_share: 0, inhabitants: 0, buildings: 0 };
    tile::encode(&h, &[section(SectionId::Passable, &bits), section(SectionId::Occupation, &occupation)])
}

/// Plaine que traverse ce morceau de route, au sol, seul de son réseau.
pub fn tile_route(t: TileId, route: &Road) -> Vec<u8> {
    use beta1_common::codec::Writer;
    let mut w = Writer::default();
    w.varint(1);
    w.svarint(route.id as i64);
    w.varint(u64::from(route.rank));
    w.bytes(&[route.nature, route.importance, 0]);
    w.varint(u64::from(route.width_dm));
    // Ni voies, ni sens, ni accès, ni vitesse ; sans limite (poids, hauteur, largeur) ; ni classe, ni numéro ; sans
    // aménagement cyclable ni bus.
    w.bytes(&[0; 4]);
    w.bytes(&[0; 3]);
    w.u8(0);
    w.string("");
    w.bytes(&[0; 5]);
    w.varint(u64::from(route.offset_dm));
    w.varint(u64::from(route.length_dm));
    // Ni marges, ni marques aux deux bouts ; aucune zone de ligne axiale.
    w.bytes(&[0; 5]);
    w.varint(route.points.len() as u64);
    let mut de = [0i64; 2];
    for p in &route.points {
        let q = [p[0], p[1]].map(|v| (f64::from(v) * tile::QUANT).round() as i64);
        w.svarint(q[0] - de[0]);
        w.svarint(q[1] - de[1]);
        de = q;
    }
    // Aucune voie ferrée.
    w.varint(0);
    let h =
        Header { zone: t.zone(), ix: t.zone_ix(), iy: t.iy, flags: 3, built_share: 0, inhabitants: 0, buildings: 0 };
    let plaine = [section(SectionId::Passable, &[0xFF; BITMAP_LEN]), section(SectionId::Occupation, &[0; CELLS])];
    tile::encode(&h, &[plaine.as_slice(), &[section(SectionId::Network, &w.buf)]].concat())
}

/// Publication d'un département `D029`, un paquet par groupe de tiles (d'une même zone), avec son index national.
pub fn publication(racine: &Path, paquets: &[&[TileId]]) {
    publication_de(racine, paquets, tile_essai)
}

/// Publication de tiles fabriquées par `fabrique`.
pub fn publication_de(racine: &Path, paquets: &[&[TileId]], fabrique: impl Fn(TileId) -> Vec<u8>) {
    let d = racine.join("departements/D029/paquets");
    std::fs::create_dir_all(&d).unwrap();
    let mut infos = Vec::new();
    for (k, ts) in paquets.iter().enumerate() {
        let tiles: Vec<(TileId, Vec<u8>)> = ts.iter().map(|t| (*t, fabrique(*t))).collect();
        for (_, b) in &tiles {
            infos.push(TileInfo::from_header(&tile::decode_header(b).unwrap()).unwrap());
        }
        // Comme la chaîne : ix dans la zone (la zone est dans l'en-tête de chaque tile).
        let v: Vec<(i32, i32, &[u8])> = tiles.iter().map(|(t, b)| (t.zone_ix(), t.iy, b.as_slice())).collect();
        std::fs::write(d.join(format!("bloc_{k}.p07")), tile::encode_pack(&v)).unwrap();
    }
    // Une tile en double est refusée par les paquets, avant l'index : index vide.
    ecrire_index(racine, NationalIndex::new(infos).unwrap_or_default());
    std::fs::write(racine.join("COMPLET"), "").unwrap();
}

/// Tile côtière : mer au sud (j < 10, sans relief), grève en pente de -3 m (j = 10) à
/// +7 m (j = 110), terre au-dessus ; un mur sur la grève en (300, 40).
pub fn tile_cote(t: TileId) -> Vec<u8> {
    tile_littorale(t, |j| -300 + (j as i32 - 10) * 10)
}

/// Comme [`tile_cote`], mais la grève ne monte qu'à 50 cm : un banc de sable, que la pleine mer
/// couvre tout entier.
pub fn tile_banc(t: TileId) -> Vec<u8> {
    tile_littorale(t, |j| (-300 + (j as i32 - 10) * 10).min(50))
}

/// Plage en pente douce (1 %) : de -3 m au bord de la mer (j = 10) à 0 en j = 160, et au-dessus.
pub fn tile_plage(t: TileId) -> Vec<u8> {
    tile_littorale(t, |j| -300 + (j as i32 - 10) * 2)
}

/// Plaine à 10 m d'altitude au nord d'une plage, qui monte de 5 % à partir de y = 100.
pub fn tile_coteau(t: TileId) -> Vec<u8> {
    tile_littorale(t, |j| 1000 + (j as i32 - 300).max(0) * 10)
}

/// Versant d'une seule pente, qui monte vers le nord de `pas` cm par case de 2 m, tout de végétation `veg`.
pub fn tile_versant(t: TileId, veg: u8, pas: i32) -> Vec<u8> {
    let mut nodes = Nodes::new(2);
    for (k, cm) in nodes.cm.iter_mut().enumerate() {
        *cm = (k / (GRID + 1)) as i32 * pas;
    }
    tile_au_relief(t, &nodes, &[0xFF; BITMAP_LEN], &[veg; CELLS])
}

/// Tile de ce relief, de ces cases franchissables et de cette occupation du sol, sans rien de bâti.
fn tile_au_relief(t: TileId, nodes: &Nodes, franchissable: &[u8], occupation: &[u8]) -> Vec<u8> {
    let h =
        Header { zone: t.zone(), ix: t.zone_ix(), iy: t.iy, flags: 3, built_share: 0, inhabitants: 0, buildings: 0 };
    tile::encode(
        &h,
        &[
            section(SectionId::Relief, &relief::encode(nodes, 1)),
            section(SectionId::Passable, franchissable),
            section(SectionId::Occupation, occupation),
        ],
    )
}

/// Tile côtière dont le relief suit `altitude` (cm) par ligne de nœuds, au nord de la mer.
fn tile_littorale(t: TileId, altitude: impl Fn(usize) -> i32) -> Vec<u8> {
    let mut occupation = vec![0u8; CELLS];
    let mut franchissable = vec![!0u64; BITMAP_LEN / 8];
    let mut nodes = Nodes::new(2);
    for j in 0..=GRID {
        for i in 0..=GRID {
            nodes.cm[j * (GRID + 1) + i] = if j < 10 { NONE } else { altitude(j) };
        }
    }
    for j in 0..10 {
        for i in 0..GRID {
            occupation[j * GRID + i] = OCC_SEA;
        }
    }
    let mur = 40 * GRID + 300;
    franchissable[mur >> 6] &= !(1 << (mur & 63));
    let bits: Vec<u8> = franchissable.iter().flat_map(|w| w.to_le_bytes()).collect();
    tile_au_relief(t, &nodes, &bits, &occupation)
}

/// `marees.bin` d'une onde M2, son amplitude (mm) par tile : niveau moyen 0, plus haute mer +4 m.
pub fn marees_cote(racine: &Path, amplitudes: &[(TileId, u16)]) {
    let c = |&(tile, amplitude): &(TileId, u16)| Constantes {
        tile,
        niveau_moyen: 0,
        plus_haute: 400,
        plus_basse: -400,
        ondes: vec![(amplitude, 0)],
    };
    let m = Marees::new(vec![onde_par_nom("M2").unwrap() as u8], amplitudes.iter().map(c).collect()).unwrap();
    let b = m.encode(|x| compress_to_vec(x, CompressionLevel::Fastest));
    std::fs::write(racine.join("marees.bin"), &b).unwrap();
    let manifeste = std::fs::read_to_string(racine.join("MANIFESTE")).unwrap();
    std::fs::write(racine.join("MANIFESTE"), format!("{manifeste}marees {}\n", &blake3::hash(&b).to_hex()[..16]))
        .unwrap();
}

/// Écrit `lieux.bin` : des lieux d'une même catégorie, avec leur nom.
pub fn ecrire_lieux(racine: &Path, categorie: &str, noms: &[(&str, Pos)]) {
    ecrire_les_lieux(racine, &noms.iter().map(|&(nom, pos)| (categorie, nom, pos)).collect::<Vec<_>>());
}

/// Écrit `lieux.bin` : des lieux, avec leur catégorie et leur nom.
pub fn ecrire_les_lieux(racine: &Path, lieux: &[(&str, &str, Pos)]) {
    let lieu = |&(categorie, nom, pos): &(&str, &str, Pos)| Lieu { categorie: indice(categorie), pos, nom: nom.into() };
    let lieux = Lieux::new(lieux.iter().map(lieu).collect()).unwrap();
    let b = lieux.encode(|x| compress_to_vec(x, CompressionLevel::Fastest));
    std::fs::write(racine.join("lieux.bin"), b).unwrap();
}

/// Les lieux du type `sans` se passent de garnison, comme en outre-mer : rien ne tient dans une tile sans données.
pub fn sans_garnison(a: &mut App, sans: &str) {
    let d_office = |t: &TypeLieu| TypeLieu {
        garnison: if t.id == sans { 0 } else { t.garnison },
        unites: vec![],
        regiments: vec![],
        redemarrage: None,
        groupes: None,
        recettes: vec![],
        emploi: None,
        arrivages: None,
        ..t.clone()
    };
    let types = a.world().resource::<Catalogue>().lieux().iter().map(d_office).collect();
    let types = Types::new(Contenu { lieux: types, ..Default::default() }).unwrap();
    let carte = a.world().resource::<Donnees>().0.as_ref().unwrap().tous_les_lieux();
    a.insert_resource(LieuxDuServeur::new(&types, carte));
}

/// Indice d'une catégorie de lieux.
pub fn indice(categorie: &str) -> u8 {
    CATEGORIES.iter().position(|c| *c == categorie).unwrap() as u8
}

/// Écrit `communes.bin`.
pub fn ecrire_communes(racine: &Path, communes: &Communes) {
    std::fs::write(racine.join("communes.bin"), communes.encode(|x| compress_to_vec(x, CompressionLevel::Fastest)))
        .unwrap();
}

/// Écrit `fragments.bin` : les habitants de chaque commune dans chaque tile.
pub fn ecrire_fragments(racine: &Path, tiles: &[(TileId, &[(u32, u32)])]) {
    let fragments = |f: &[(u32, u32)]| f.iter().map(|&(code, habitants)| Fragment { code, habitants }).collect();
    let f = Fragments::new(tiles.iter().map(|&(t, f)| (t, fragments(f))).collect()).unwrap();
    std::fs::write(racine.join("fragments.bin"), f.encode(|x| compress_to_vec(x, CompressionLevel::Fastest))).unwrap();
}

/// Dossier du jeu d'essai de Brest, que publie la chaîne de données : vingt-cinq vraies tiles (`sortie`), leur graphe
/// routier et leurs index. Sans lui l'essai se saute ; il échoue là où ce jeu est promis, en CI (`LBDF_DONNEES_D_ESSAI`).
pub fn essai_de_brest() -> Option<PathBuf> {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci");
    if d.join("graphe.bin").is_file() && d.join("sortie/paquets").is_dir() {
        return Some(d.canonicalize().unwrap());
    }
    let promis = std::env::var("LBDF_DONNEES_D_ESSAI").is_ok_and(|x| !x.is_empty());
    assert!(!promis, "jeu d'essai de Brest absent de {}", d.display());
    eprintln!("pas de jeu d'essai de Brest : essai sauté");
    None
}

/// Publication de ses vingt-cinq tiles.
pub fn publication_de_brest() -> Option<Arc<Publication>> {
    let sortie = essai_de_brest()?.join("sortie");
    let d = dossier();
    std::fs::create_dir_all(d.join("departements")).unwrap();
    ecrire_index(&d, index_des_paquets(&sortie.join("paquets")));
    std::os::unix::fs::symlink(sortie, d.join("departements/D029")).unwrap();
    std::fs::write(d.join("COMPLET"), "").unwrap();
    Some(Arc::new(Publication::ouvrir(&d, 4).unwrap()))
}

/// Son graphe routier.
pub fn graphe_de_brest() -> Option<RoadGraph> {
    Some(RoadGraph::decode(&std::fs::read(essai_de_brest()?.join("graphe.bin")).unwrap()).unwrap())
}

/// Écrit `index.bin` et le MANIFESTE qui annonce son empreinte.
pub fn ecrire_index(racine: &Path, index: NationalIndex) {
    let b = index.encode(|b| compress_to_vec(b, CompressionLevel::Fastest));
    std::fs::write(racine.join("index.bin"), &b).unwrap();
    let empreinte = &blake3::hash(&b).to_hex()[..16];
    std::fs::write(
        racine.join("MANIFESTE"),
        format!("publication abcd\nversion 0.1.0\nD029 00\ngraphe 00\nindex {empreinte}\n"),
    )
    .unwrap();
}

/// Index national des paquets d'un dossier (en-têtes des tiles).
pub fn index_des_paquets(paquets: &Path) -> NationalIndex {
    let mut infos = Vec::new();
    for f in std::fs::read_dir(paquets).unwrap() {
        let b = std::fs::read(f.unwrap().path()).unwrap();
        for e in tile::decode_pack_index(&b).unwrap() {
            let h = tile::decode_header(&b[e.offset as usize..]).unwrap();
            infos.push(TileInfo::from_header(&h).unwrap());
        }
    }
    NationalIndex::new(infos).unwrap()
}

/// Ouvre une publication fabriquée.
pub fn ouvrir(paquets: &[&[TileId]]) -> Arc<Publication> {
    let d = dossier();
    publication(&d, paquets);
    Arc::new(Publication::ouvrir(&d, 4).unwrap())
}

/// Monde du scénario officiel, avec ces tiles actives au départ, sans ses groupes, ses
/// formations, ses navires, ses aéronefs ni ses constructions (qui activent leurs tiles).
pub fn monde(publication: Option<Arc<Publication>>, tiles: Vec<TileId>) -> Monde {
    let c = base();
    let mut s = c.scenario("officiel").unwrap().clone();
    s.tiles_actives = tiles;
    s.groupes.clear();
    s.formations.clear();
    s.navires.clear();
    s.aeronefs.clear();
    s.constructions.clear();
    Monde { catalogue: c, publication, scenario: Some(s), saison: Default::default(), reprise: None }
}

/// Alertes en cours (D-04), relevées une fois par seconde : numéro, genre.
pub fn alertes(a: &App) -> Vec<(u32, GenreAlerte)> {
    a.world().resource::<Alertes>().liste.iter().map(|x| (x.unite, x.genre)).collect()
}

/// Des flammes en `pos`, 3 m autour, jusqu'à la seconde suivante : celles d'un objet voisin.
pub fn flamme(a: &mut App, pos: Pos) {
    a.world_mut().write_message(ObjetEnFeu { pos, rayon: 3.0 });
}

/// Prévision uniforme sur la Bretagne ; s'il y a des vagues, la mer est partout.
pub fn meteo(a: &mut App, m: MeteoLocale) {
    let p = prevision(a.world().resource::<Horloge>().depart, m);
    a.world_mut().resource_mut::<Meteo>().prevision = Some(Arc::new(p));
}

/// De même, pour une partie qui commence à `depart` (ms UTC).
pub fn prevision(depart: i64, m: MeteoLocale) -> Prevision {
    let g = Grille { sud: 46_000, ouest: -7_000, pas: 500, lignes: 8, colonnes: 12 };
    let mut pr = Prevision::new(depart - 3_600_000, 6 * 3_600_000, 4, vec![g]).unwrap();
    pr.valeurs.iter_mut().for_each(|v| *v = m);
    if m.vagues > 0 {
        let mut mer = Mer::new(g, 6 * 3_600_000, 4).unwrap();
        mer.hauteurs.fill(m.vagues);
        pr.mers.push(mer);
    }
    pr
}

/// Il est minuit (UTC), douze heures avant l'heure fixe des essais.
pub fn minuit(a: &mut App) {
    a.world_mut().resource_mut::<Horloge>().depart = HEURE_FIXE - 12 * 3_600_000;
}

/// Tiles que [`maintenir`] garde actives.
#[derive(bevy::prelude::Resource)]
struct Maintenues(Vec<TileId>);

/// Garde `tiles` actives, en plus de celles d'un appel d'avant, comme si des unités s'y tenaient :
/// leur demande est renouvelée chaque seconde (A-01). Sans elle, une tile sans unité se désactive
/// au bout d'une minute.
pub fn maintenir(a: &mut App, tiles: Vec<TileId>) {
    use beta1_server::app::{Phase, Tick};
    use beta1_server::tiles::{ActiverTile, Expiration, PERIODE_DEMANDE};
    use bevy::prelude::*;
    if let Some(mut m) = a.world_mut().get_resource_mut::<Maintenues>() {
        m.0.extend(tiles);
        return;
    }
    a.insert_resource(Maintenues(tiles));
    let demander = |tick: Res<Tick>, tiles: Res<Maintenues>, mut w: MessageWriter<ActiverTile>| {
        if tick.0.is_multiple_of(PERIODE_DEMANDE) {
            w.write_batch(tiles.0.iter().copied().map(ActiverTile));
        }
    };
    a.add_systems(FixedUpdate, demander.in_set(Phase::Tiles).before(Expiration));
}

/// Dijkstra de référence sur les arcs (poids par numéro d'arc).
pub fn dijkstra(g: &RoadGraph, w: &[u32], s: u32, t: u32) -> Option<u64> {
    let n = g.node_count();
    let mut sortants = vec![Vec::new(); n];
    for e in 0..g.edge_count() {
        sortants[g.u[e] as usize].push((2 * e, g.v[e]));
        sortants[g.v[e] as usize].push((2 * e + 1, g.u[e]));
    }
    let mut dist = vec![u64::MAX; n];
    let mut tas = std::collections::BinaryHeap::new();
    dist[s as usize] = 0;
    tas.push(std::cmp::Reverse((0u64, s)));
    while let Some(std::cmp::Reverse((d, q))) = tas.pop() {
        if q == t {
            return Some(d);
        }
        if d > dist[q as usize] {
            continue;
        }
        for &(a, v) in &sortants[q as usize] {
            if w[a] >= beta1_server::routes::classes::INFINI {
                continue;
            }
            let nd = d + u64::from(w[a]);
            if nd < dist[v as usize] {
                dist[v as usize] = nd;
                tas.push(std::cmp::Reverse((nd, v)));
            }
        }
    }
    None
}

/// Instantané de `a`, tel qu'un autre serveur le relirait de son fichier.
pub fn instantane(a: &mut App) -> Arc<Reprise> {
    let etat = relever(a.world_mut());
    let w = a.world();
    let mut entete = entete_du_monde(w);
    (entete.tick, entete.hash) = (w.resource::<app::Tick>().0, w.resource::<StateHash>().0);
    let (entete, relu) = decoder(&encoder(&entete, &etat)).unwrap();
    assert_eq!(relu.differences(&etat), Vec::<String>::new(), "relu à l'identique");
    Arc::new(Reprise { entete, etat: relu })
}

/// Fait calculer à `a` son hash d'état à chaque tick, comme `--determinism` : une divergence passagère se voit encore à la
/// fin. Un essai qui ne compare pas de hash s'en passe : c'est plus de la moitié du coût d'un tick.
pub fn hacher_a_chaque_tick(a: &mut App) {
    a.insert_resource(HashParTick(true));
}

/// Hash d'état de `a` à ce tick : qu'il ait été calculé est vérifié ([`hacher_a_chaque_tick`]), deux mondes qui ne le
/// calculent pas auraient toujours le même.
pub fn hash(a: &App) -> u64 {
    let (tick, au) = (a.world().resource::<app::Tick>().0, a.world().resource::<HacheAu>().tick());
    assert_eq!(au, Some(tick), "hash d'état pas calculé à ce tick");
    a.world().resource::<StateHash>().0
}

/// Avance `ticks` ticks le monde continué `a` et le monde repris `b` : même hash d'état à chaque
/// tick ; sinon, les sections qui diffèrent.
pub fn avancer_ensemble(a: &mut App, b: &mut App, ticks: u64) {
    hacher_a_chaque_tick(a);
    hacher_a_chaque_tick(b);
    let hash = |x: &App| (x.world().resource::<app::Tick>().0, x.world().resource::<StateHash>().0);
    for k in 0..=ticks {
        if hash(a) != hash(b) {
            let differences = relever(a.world_mut()).differences(&relever(b.world_mut()));
            panic!("écart {k} ticks après la reprise (tick {}) : {differences:?}", hash(a).0);
        }
        if k < ticks {
            app::avancer_de(a, 1);
            app::avancer_de(b, 1);
        }
    }
}

/// Zombies de chaque tile active d'un instantané.
pub fn zombies(etat: &Etat) -> Vec<Vec<beta1_server::zombies::Zombie>> {
    type Tiles = Vec<(TileId, (Vec<beta1_server::zombies::Zombie>, u32, Option<beta1_server::zombies::Peuplement>))>;
    etat.valeur::<Tiles>("zombies").unwrap().into_iter().map(|t| t.1.0).collect()
}

/// Plus un zombie, ni un bruit pour en faire venir.
pub fn sans_zombies(a: &mut App) {
    let mut q = a.world_mut().query::<&mut Zombies>();
    for mut z in q.iter_mut(a.world_mut()) {
        z.liste.clear();
        z.occupation.iter_mut().for_each(|o| *o = 0);
    }
    a.world_mut().resource_mut::<Bruits>().0.clear();
}

/// Pose un zombie ordinaire en `p`, tourné vers `cap` (radians depuis l'est).
pub fn poser_zombie(a: &mut App, p: Pos, cap: f32) {
    let Pos { tile, local } = p.normalized();
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&tile];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    z.occupation[case(local).unwrap()] += 1;
    z.liste.push(Zombie::new(1000, genre, local, cap));
}
