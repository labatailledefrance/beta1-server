//! Instantanés du monde (A-13, H-01) : toutes les [`PERIODE`] ticks (5 min, par défaut),
//! la simulation copie son état ([`Etat`]) et un thread l'écrit sur disque,
//! comme la sauvegarde d'une base de données en production.
//!
//! **En-tête** ([`Entete`]) : hash du catalogue, publication de tiles, version
//! du serveur, tick, hash d'état. Un instantané ne se reprend que dans le même
//! monde : même catalogue (un mod changé change le jeu), mêmes tiles, même
//! serveur (H-01 : une mise à jour du serveur remet le monde à zéro, sans
//! migration ; la version porte l'empreinte de l'exécutable, [`version_serveur`]).
//! Le reste est refusé, avec sa raison.
//!
//! **Écriture** : fichier temporaire, `fsync`, renommage, `fsync` du dossier :
//! un arrêt brutal laisse l'instantané précédent intact, jamais un fichier à
//! moitié écrit. Les derniers **de ce monde** sont gardés ([`GARDES`] par défaut). D'un autre
//! monde (une partie finie, H-07), le plus récent est **archivé** dans le dossier
//! [`ARCHIVES`], jamais repris (corpus pour le rejeu), et les autres supprimés : un
//! monde précédent plus avancé passerait sinon devant le monde en cours au tri par
//! tick. Le ménage des archives revient à l'opérateur. Une somme BLAKE3 du contenu
//! est vérifiée à la lecture.
//!
//! **Contenu** : tout l'état simulé, flottants au bit près (P-06). Les calculs
//! en tâche de fond en cours (itinéraires, champs de poursuite, chargement des
//! tiles) ne sont pas gardés : ils sont relancés à la reprise.

pub mod format;
pub mod reprise;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use bevy::prelude::*;
use crossbeam_channel::{Sender, TrySendError, bounded};

use beta1_common::catalogue::{AeronefInitial, ConstructionInitiale, GroupeInitial};
use beta1_common::codec::{Invalid, Reader, Writer};
use beta1_common::geo::{Pos, TileId};

use crate::aeronefs::avion::Avion;
use crate::aeronefs::navette::NavetteLargage;
use crate::aeronefs::pont::SurPont;
use crate::aeronefs::{Aeronef, AeronefsEnAttente, Emport, MissionFret, OrdreVol, Reservoir, Soute, Vol};
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::constructions::{Construction, ConstructionsEnAttente};
use crate::corps::Corps;
use crate::determinisme::{Hachage, StateHash};
use crate::frappes::{Bilan, BombeEnVol, BombesEnVol};
use crate::incendies::Incendies;
use crate::logistique::{Cargaison, Depot, ProchainDepot};
use crate::meteo::Horloge;
use crate::tiles::{Chargements, Donnees, TileActive, TilesActives};
use crate::unites::Planifications;
use crate::unites::colonne::{Colonne, ProchaineColonne};
use crate::unites::{ABord, Feu, GroupesEnAttente, Intention, Mobile, Mordue, Ordre, ProchaineUnite, Trajet, Unite};
use crate::vehicules::{Carburant, Passagers};
use crate::zombies::champs::{Champs, ChampsSauves};
use crate::zombies::chasse::{Abattus, Bruits};
use crate::zombies::feu::Pertes;
use crate::zombies::rangees::Rangees;
use crate::zombies::{Peuplement, ProchainZombie, Stocks, Zombie, Zombies};
use format::{Sauver, sauver_struct};

/// Période des instantanés par défaut (ticks) : 5 min (A-13) ; `--instantanes-periode`.
pub const PERIODE: u64 = 5 * 60 * beta1_common::protocol::TICKS_PER_SECOND as u64;
/// Instantanés gardés par défaut ; `--instantanes-gardes`.
pub const GARDES: usize = 3;
/// Sous-dossier des instantanés archivés des parties finies (H-07).
pub const ARCHIVES: &str = "archives";
/// Début de chaque fichier.
pub const MAGIQUE: [u8; 8] = *b"LBDFMOND";
/// Version du format ; une autre version n'est pas reprise.
pub const FORMAT: u32 = 23;
/// Octets lus au début d'un fichier pour son en-tête (largement plus que l'en-tête).
const OCTETS_ENTETE: u64 = 64 * 1024;

/// Version du serveur, dans l'en-tête (H-01) : celle du paquet, qui ne change pas d'une
/// mise à jour à l'autre, et l'empreinte BLAKE3 de l'exécutable : une mise à jour du code
/// seul (même catalogue, mêmes tiles) remet aussi le monde à zéro. Le même exécutable
/// redémarré reprend son monde.
pub fn version_serveur() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let paquet = env!("CARGO_PKG_VERSION");
        let empreinte = std::env::current_exe().and_then(|chemin| {
            let mut h = blake3::Hasher::new();
            h.update_reader(std::fs::File::open(chemin)?)?;
            Ok(h.finalize())
        });
        match empreinte {
            Ok(h) => format!("{paquet}+{}", &h.to_hex()[..16]),
            Err(e) => {
                warn!("exécutable illisible ({e}) : version du serveur sans empreinte");
                paquet.to_owned()
            }
        }
    })
}

/// Ce qui dit de quel monde vient un instantané.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entete {
    /// Hash BLAKE3 du catalogue compilé (mods).
    pub catalogue: [u8; 32],
    /// Identifiant de la publication de tiles ; vide sans publication.
    pub publication: String,
    /// Version du serveur qui l'a écrit.
    pub serveur: String,
    /// Tick de l'instantané.
    pub tick: u64,
    /// Hash d'état à ce tick.
    pub hash: u64,
}

impl Entete {
    /// L'instantané est-il de ce monde ? Sinon, pourquoi.
    pub fn reprendre_dans(&self, attendu: &Entete) -> Result<(), String> {
        if self.serveur != attendu.serveur {
            return Err(format!("serveur {} (en cours : {})", self.serveur, attendu.serveur));
        }
        if self.catalogue != attendu.catalogue {
            return Err(format!(
                "catalogue {} (en cours : {})",
                blake3::Hash::from(self.catalogue),
                blake3::Hash::from(attendu.catalogue)
            ));
        }
        if self.publication != attendu.publication {
            return Err(format!("tiles {} (en cours : {})", self.publication, attendu.publication));
        }
        Ok(())
    }

    /// Banc d'essai (`--banc`) : le même monde (catalogue, tiles), mais d'un exécutable
    /// quelconque, pour mesurer une autre version du code sur un monde réel.
    pub fn reprendre_au_banc(&self, attendu: &Entete) -> Result<(), String> {
        Entete { serveur: attendu.serveur.clone(), ..self.clone() }.reprendre_dans(attendu)
    }
}

/// Une tile active : depuis quand, sa dernière demande, ses zombies.
#[derive(Debug, Clone, PartialEq)]
pub struct TileSauvee {
    /// Tile.
    pub id: TileId,
    /// Tick d'activation.
    pub depuis: u64,
    /// Tick de la dernière demande.
    pub requise: u64,
    /// Zombies, dans leur ordre.
    pub zombies: Vec<Zombie>,
    /// Zombies sans place.
    pub sans_place: u32,
    /// Peuplement en cours.
    pub peuplement: Option<Peuplement>,
}
sauver_struct!(TileSauvee { id, depuis, requise, zombies, sans_place, peuplement });

/// Une unité, au sol ou à bord.
#[derive(Debug, Clone, PartialEq)]
pub struct UniteSauvee {
    pub unite: Unite,
    pub mobile: Option<Mobile>,
    pub ordre: Option<Ordre>,
    pub intention: Option<Intention>,
    pub trajet: Option<Trajet>,
    pub mordue: Option<Mordue>,
    pub feu: Option<Feu>,
    pub colonne: Option<Colonne>,
    pub a_bord: Option<ABord>,
    pub carburant: Option<Carburant>,
    pub passagers: Option<Passagers>,
    pub cargaison: Option<Cargaison>,
    pub sante: Option<crate::sante::Sante>,
    pub dedans: Option<crate::unites::Dedans>,
}
sauver_struct!(UniteSauvee {
    unite,
    mobile,
    ordre,
    intention,
    trajet,
    mordue,
    feu,
    colonne,
    a_bord,
    carburant,
    passagers,
    cargaison,
    sante,
    dedans
});

/// Un aéronef.
#[derive(Debug, Clone, PartialEq)]
pub struct AeronefSauve {
    pub aeronef: Aeronef,
    pub vol: Vol,
    pub reservoir: Reservoir,
    pub soute: Soute,
    pub ordre: OrdreVol,
    pub emport: Emport,
    pub avion: Option<Avion>,
    pub mission: MissionFret,
    pub cargaison: Option<Cargaison>,
    pub pont: SurPont,
    pub navette: NavetteLargage,
    pub feu: Option<Feu>,
}
sauver_struct!(AeronefSauve {
    aeronef,
    vol,
    reservoir,
    soute,
    ordre,
    emport,
    avion,
    mission,
    cargaison,
    pont,
    navette,
    feu
});

/// Un navire : à flot ([`crate::navires::Nage`]) ou à bord d'un autre.
#[derive(Debug, Clone, PartialEq)]
pub struct NavireSauve {
    pub navire: crate::navires::Navire,
    pub nage: Option<crate::navires::Nage>,
    pub embarquee: Option<crate::navires::Embarquee>,
    pub ordre: crate::navires::OrdreNavire,
    pub cale: crate::navires::Cale,
    pub trajet: crate::navigation::RouteMer,
}
sauver_struct!(NavireSauve { navire, nage, embarquee, ordre, cale, trajet });

/// Compteurs du monde.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Compteurs {
    pub prochain_zombie: u32,
    pub prochaine_unite: u32,
    pub prochaine_colonne: u32,
    pub prochain_depot: u32,
    pub abattus: u64,
    /// Souffle, brûlés, enflammés.
    pub pertes: [u64; 3],
    /// Bombes larguées, explosions.
    pub bilan: [u64; 2],
    /// Corps incinérés.
    pub incineres: u64,
}
sauver_struct!(Compteurs {
    prochain_zombie,
    prochaine_unite,
    prochaine_colonne,
    prochain_depot,
    abattus,
    pertes,
    bilan,
    incineres
});

/// Tout l'état simulé à un tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Etat {
    /// Heure UTC du tick 0 (ms) de la partie, pour mémoire : la reprise la recale
    /// ([`crate::meteo::Horloge::reprise`]).
    pub horloge: i64,
    pub tiles: Vec<TileSauvee>,
    pub stocks: Stocks,
    /// Zombies des tiles désactivées, à leur place.
    pub rangees: Rangees,
    pub unites: Vec<UniteSauvee>,
    pub aeronefs: Vec<AeronefSauve>,
    pub navires: Vec<NavireSauve>,
    pub depots: Vec<Depot>,
    pub constructions: Vec<Construction>,
    pub bombes: Vec<BombeEnVol>,
    /// Coups de tir direct en vol, dans l'ordre de leur départ.
    pub coups: Vec<crate::unites::combat::CoupEnVol>,
    /// Plateformes de largage sous voile.
    pub plateformes: Vec<crate::largages::PlateformeEnVol>,
    pub incendies: Incendies,
    pub corps: Corps,
    pub bruits: Vec<(Pos, f32, u64)>,
    pub compteurs: Compteurs,
    pub groupes_en_attente: Vec<(u32, GroupeInitial)>,
    pub aeronefs_en_attente: Vec<AeronefInitial>,
    /// Navires du scénario pas encore à flot, et numéro de chacun une fois déployé.
    pub navires_en_attente: Vec<(u16, beta1_common::catalogue::NavireInitial)>,
    pub numeros_navires: Vec<Option<u32>>,
    pub constructions_en_attente: Vec<(u32, ConstructionInitiale)>,
    /// Champs des zombies : sources de ceux en service et calculs en cours.
    pub champs: ChampsSauves,
    /// Itinéraires en calcul : (unité, but, tick de reprise).
    pub itineraires_en_cours: Vec<(u32, Pos, u64)>,
    /// Routes maritimes en calcul : (navire, but, tick de reprise).
    pub routes_en_cours: Vec<(u32, Pos, u64)>,
    /// Tiles en cours de lecture : (tile, tick de mise en service).
    pub chargements: Vec<(TileId, u64)>,
    /// Événements de santé en attente de la prochaine mise à jour.
    pub file_sante: crate::sante::FileSante,
    /// Carte de risque sanitaire.
    pub carte_sanitaire: crate::sante::CarteSanitaire,
    /// Zombies entrés dans les bâtiments occupés.
    pub zombies_dedans: std::collections::BTreeMap<(TileId, u64), Vec<crate::catalogue::IdZombie>>,
    /// Organigramme des formations (D-01).
    pub organigramme: crate::commandement::Organigramme,
    /// Explosions nucléaires de la partie, même à venir (G-05).
    pub nucleaires: crate::explosions::Nucleaires,
    /// Explosions à venir, toutes armes (G-05) : leurs précalculs sont relancés.
    pub a_venir: crate::explosions::AVenir,
    /// Barre de vie perdue des véhicules endommagés (G-05).
    pub avaries: crate::vehicules::Avaries,
    /// Dégâts et feu des bâtiments (B-02).
    pub degats: crate::batiments::Degats,
    pub feux_batiments: crate::batiments::FeuxBatiments,
    /// Missiles des SNLE et tirs en cours (les votes ne sont pas sauvés).
    pub dissuasion: crate::dissuasion::DissuasionSauvee,
    /// Cratères des explosions au sol (B-05).
    pub crateres: crate::explosions::Crateres,
    /// Ponts touchés par le souffle (B-05).
    pub ponts: crate::routes::ponts::Ponts,
    /// Coupures du réseau routier : causes, appliquées, en cours (relancée à la reprise).
    pub coupures: crate::routes::coupures::CoupuresSauvees,
}
sauver_struct!(Etat {
    horloge,
    tiles,
    stocks,
    rangees,
    unites,
    aeronefs,
    navires,
    depots,
    constructions,
    bombes,
    coups,
    plateformes,
    incendies,
    corps,
    bruits,
    compteurs,
    groupes_en_attente,
    aeronefs_en_attente,
    navires_en_attente,
    numeros_navires,
    constructions_en_attente,
    champs,
    itineraires_en_cours,
    routes_en_cours,
    chargements,
    file_sante,
    carte_sanitaire,
    zombies_dedans,
    organigramme,
    nucleaires,
    a_venir,
    avaries,
    degats,
    feux_batiments,
    dissuasion,
    crateres,
    ponts,
    coupures,
});

/// Encode un instantané : magique, format, en-tête, somme BLAKE3 et longueur du contenu, contenu.
pub fn encoder(e: &Entete, etat: &Etat) -> Vec<u8> {
    let mut corps = Writer::default();
    etat.ecrire(&mut corps);
    let mut w = Writer::default();
    w.bytes(&MAGIQUE);
    w.u32(FORMAT);
    w.bytes(&e.catalogue);
    w.string(&e.publication);
    w.string(&e.serveur);
    w.u64(e.tick);
    w.u64(e.hash);
    w.bytes(blake3::hash(&corps.buf).as_bytes());
    w.u64(corps.buf.len() as u64);
    w.bytes(&corps.buf);
    w.buf
}

/// Lit l'en-tête seul (sans vérifier le contenu).
pub fn lire_entete(octets: &[u8]) -> Result<Entete, String> {
    entete(&mut Reader::new(octets))
}

fn entete(r: &mut Reader) -> Result<Entete, String> {
    let invalide = |_| "en-tête illisible".to_owned();
    if r.bytes::<8>().map_err(invalide)? != MAGIQUE {
        return Err("pas un instantané".into());
    }
    let format = r.u32().map_err(invalide)?;
    if format != FORMAT {
        return Err(format!("format {format} (attendu : {FORMAT})"));
    }
    Ok(Entete {
        catalogue: r.bytes().map_err(invalide)?,
        publication: r.string().map_err(invalide)?,
        serveur: r.string().map_err(invalide)?,
        tick: r.u64().map_err(invalide)?,
        hash: r.u64().map_err(invalide)?,
    })
}

/// Décode un instantané entier ; vérifie la somme du contenu.
pub fn decoder(octets: &[u8]) -> Result<(Entete, Etat), String> {
    let mut r = Reader::new(octets);
    let e = entete(&mut r)?;
    let illisible = |_: Invalid| "contenu illisible".to_owned();
    let somme: [u8; 32] = r.bytes().map_err(illisible)?;
    let n = usize::try_from(r.u64().map_err(illisible)?).map_err(|_| "contenu illisible".to_owned())?;
    let corps = r.slice(n).map_err(illisible)?;
    r.finish().map_err(illisible)?;
    if blake3::hash(corps).as_bytes() != &somme {
        return Err("somme du contenu fausse".into());
    }
    let mut c = Reader::new(corps);
    let etat = Etat::lire(&mut c).map_err(illisible)?;
    c.finish().map_err(illisible)?;
    Ok((e, etat))
}

/// Nom du fichier de l'instantané du tick `tick` : triés par nom, ils le sont par tick.
pub fn nom(tick: u64) -> String {
    format!("monde-{tick:016}.lbdf")
}

/// Instantanés du dossier, du plus récent au plus ancien.
pub fn instantanes(dossier: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dossier)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("monde-") && n.ends_with(".lbdf"))
        })
        .collect();
    v.sort();
    v.reverse();
    v
}

/// En-tête du fichier `chemin`, lu sans le reste.
pub fn entete_du_fichier(chemin: &Path) -> Result<Entete, String> {
    use std::io::Read;
    let mut debut = Vec::new();
    std::fs::File::open(chemin)
        .and_then(|f| f.take(OCTETS_ENTETE).read_to_end(&mut debut))
        .map_err(|e| e.to_string())?;
    lire_entete(&debut)
}

/// Format d'un fichier qui commence comme un instantané, quel que soit ce format.
fn format_du_fichier(chemin: &Path) -> Option<u32> {
    use std::io::Read;
    let mut debut = [0u8; 12];
    std::fs::File::open(chemin).ok()?.read_exact(&mut debut).ok()?;
    let mut r = Reader::new(&debut);
    (r.bytes::<8>().ok()? == MAGIQUE).then(|| r.u32().ok())?
}

/// Range `fichier` dans les archives, sous `nom`.
fn archiver(dossier: &Path, fichier: &Path, nom: &str) -> std::io::Result<()> {
    let a = dossier.join(ARCHIVES);
    std::fs::create_dir_all(&a)?;
    std::fs::rename(fichier, a.join(nom))?;
    std::fs::File::open(&a)?.sync_all()?;
    info!("instantané d'une partie finie archivé : {ARCHIVES}/{nom}");
    Ok(())
}

/// Écrit l'instantané `e` (`octets`, son encodage) dans `dossier` sans jamais laisser de
/// fichier à moitié écrit, puis ne garde que les `gardes` plus récents de son monde. D'un
/// autre monde, le plus récent est archivé ([`ARCHIVES`], nommé par son tick et son hash
/// d'état) et les autres supprimés. D'un autre **format**, dont l'en-tête ne se lit plus, le
/// plus récent de chaque format est archivé aussi, sous son nom et son format : une mise à jour
/// du serveur qui change le format finit un monde comme une autre (H-07). Un fichier qui n'est
/// pas un instantané est supprimé.
pub fn ecrire(dossier: &Path, e: &Entete, octets: &[u8], gardes_max: usize) -> std::io::Result<()> {
    use std::io::Write;
    let nom = nom(e.tick);
    std::fs::create_dir_all(dossier)?;
    let tmp = dossier.join(format!("{nom}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(octets)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, dossier.join(&nom))?;
    std::fs::File::open(dossier)?.sync_all()?;
    let mut gardes = 0;
    // Mondes finis dont le plus récent instantané est archivé : (serveur, catalogue, tiles).
    let mut archives: std::collections::BTreeSet<(String, [u8; 32], String)> = Default::default();
    let mut formats: std::collections::BTreeSet<u32> = Default::default();
    for f in instantanes(dossier) {
        if let Some(x) = format_du_fichier(&f).filter(|x| *x != FORMAT) {
            if formats.insert(x) {
                let tronc = f.file_stem().and_then(|n| n.to_str()).unwrap_or("monde").to_owned();
                archiver(dossier, &f, &format!("{tronc}-format{x}.lbdf"))?;
            } else {
                std::fs::remove_file(f)?;
            }
            continue;
        }
        match entete_du_fichier(&f) {
            Ok(x) if x.reprendre_dans(e).is_ok() && gardes < gardes_max.max(1) => gardes += 1,
            Ok(x)
                if x.reprendre_dans(e).is_err()
                    && archives.insert((x.serveur.clone(), x.catalogue, x.publication.clone())) =>
            {
                archiver(dossier, &f, &format!("monde-{:016}-{:016x}.lbdf", x.tick, x.hash))?;
            }
            _ => std::fs::remove_file(f)?,
        }
    }
    Ok(())
}

/// En-tête attendu d'un instantané de ce monde (tick et hash à zéro).
pub fn entete_du_monde(catalogue: &Catalogue, donnees: &Donnees) -> Entete {
    entete_de(catalogue, donnees.0.as_deref())
}

/// En-tête attendu d'un instantané du monde de ce catalogue et de ces tiles.
pub fn entete_de(catalogue: &Catalogue, publication: Option<&crate::tiles::Publication>) -> Entete {
    Entete {
        catalogue: catalogue.hash(),
        publication: publication.map(|p| p.id.clone()).unwrap_or_default(),
        serveur: version_serveur().to_owned(),
        tick: 0,
        hash: 0,
    }
}

/// Plugin des instantanés : écrits dans `dossier` toutes les `periode` ticks.
pub struct SauvegardePlugin {
    /// Dossier des instantanés (un volume persistant) ; `None` : aucun.
    pub dossier: Option<PathBuf>,
    /// Période (ticks) : [`PERIODE`] par défaut, plus courte en essai.
    pub periode: u64,
    /// Instantanés gardés de ce monde : [`GARDES`] par défaut.
    pub gardes: usize,
}

/// Période des instantanés de cette partie.
#[derive(Resource)]
struct Periode(u64);

/// File vers le thread d'écriture (un instantané en attente au plus : si le disque ne
/// suit pas, le suivant est sauté plutôt que de faire attendre la simulation).
#[derive(Resource)]
struct Ecrivain(Sender<(Entete, Box<Etat>)>);

impl Plugin for SauvegardePlugin {
    fn build(&self, app: &mut App) {
        let Some(dossier) = self.dossier.clone() else { return };
        let (envoi, file) = bounded::<(Entete, Box<Etat>)>(1);
        let gardes = self.gardes;
        let lance = std::thread::Builder::new().name("sauvegarde".into()).spawn(move || {
            for (e, etat) in file.iter() {
                let debut = std::time::Instant::now();
                let octets = encoder(&e, &etat);
                let resultat = ecrire(&dossier, &e, &octets, gardes);
                let duree = debut.elapsed().as_secs_f64();
                let issue = match resultat {
                    Ok(()) => {
                        info!(
                            "instantané du tick {} : {} Mo en {:.0} ms",
                            e.tick,
                            octets.len() / 1_000_000,
                            duree * 1000.0
                        );
                        let j = &crate::telemetrie::JAUGES;
                        j.instantane_dernier.store(crate::telemetrie::maintenant_s(), Ordering::Relaxed);
                        j.instantane_octets.store(octets.len() as u64, Ordering::Relaxed);
                        crate::telemetrie::instruments().instantane.record(duree, &[]);
                        "ecrit"
                    }
                    Err(err) => {
                        error!("instantané du tick {} : {err}", e.tick);
                        "erreur"
                    }
                };
                compter_instantane(issue);
            }
        });
        if let Err(e) = lance {
            error!("sauvegarde : thread impossible : {e}");
            return;
        }
        app.insert_resource(Ecrivain(envoi)).insert_resource(Periode(self.periode.max(1))).add_systems(
            FixedUpdate,
            photo.pipe(envoyer).in_set(Phase::Sortie).after(Hachage).run_if(au_tick_d_instantane),
        );
    }
}

fn au_tick_d_instantane(tick: Res<Tick>, periode: Res<Periode>) -> bool {
    tick.0 > 0 && tick.0.is_multiple_of(periode.0)
}

/// Ce que l'instantané lit d'une unité.
type LectureUnite = (
    &'static Unite,
    Option<&'static Mobile>,
    Option<&'static Ordre>,
    Option<&'static Intention>,
    Option<&'static Trajet>,
    Option<&'static Mordue>,
    Option<&'static Feu>,
    Option<&'static Colonne>,
    Option<&'static ABord>,
    Option<&'static Carburant>,
    Option<&'static Passagers>,
    Option<&'static Cargaison>,
    Option<&'static crate::sante::Sante>,
    Option<&'static crate::unites::Dedans>,
);

/// Ce que l'instantané lit d'un aéronef.
type LectureAeronef = (
    &'static Aeronef,
    &'static Vol,
    &'static Reservoir,
    &'static Soute,
    &'static OrdreVol,
    &'static Emport,
    Option<&'static Avion>,
    &'static MissionFret,
    Option<&'static Cargaison>,
    (&'static SurPont, &'static NavetteLargage, Option<&'static Feu>),
);

/// Copie l'état (système : [`photographier`] le lance sur un `World`).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn photo(
    horloge: Res<Horloge>,
    (actives, tiles, zombies, stocks, rangees): (
        Res<TilesActives>,
        Query<&TileActive>,
        Query<&Zombies>,
        Res<Stocks>,
        Res<Rangees>,
    ),
    (unites, aeronefs, depots, constructions): (
        Query<LectureUnite>,
        Query<LectureAeronef>,
        Query<&Depot>,
        Query<&Construction>,
    ),
    (bombes, incendies, bruits, groupes, attente_aeronefs, attente_constructions): (
        (Res<BombesEnVol>, Res<crate::largages::PlateformesEnVol>, Res<crate::unites::CoupsEnVol>),
        Res<Incendies>,
        Res<Bruits>,
        Res<GroupesEnAttente>,
        Res<AeronefsEnAttente>,
        Res<ConstructionsEnAttente>,
    ),
    (prochain_zombie, prochaine_unite, prochaine_colonne, prochain_depot, abattus, pertes, bilan, incineres): (
        Res<ProchainZombie>,
        Res<ProchaineUnite>,
        Res<ProchaineColonne>,
        Res<ProchainDepot>,
        Res<Abattus>,
        Res<Pertes>,
        Res<Bilan>,
        Res<crate::logistique::Incineres>,
    ),
    (champs, planifications, routeur, chargements, corps): (
        Res<Champs>,
        Res<Planifications>,
        Res<crate::navigation::Routeur>,
        Res<Chargements>,
        Res<Corps>,
    ),
    (file_sante, carte_sanitaire, zombies_dedans, organigramme): (
        Res<crate::sante::FileSante>,
        Res<crate::sante::CarteSanitaire>,
        Res<crate::zombies::batiments::ZombiesDedans>,
        Res<crate::commandement::Organigramme>,
    ),
    ((nucleaires, a_venir, crateres), (avaries, ponts, coupures), degats, feux_batiments, dissuasion): (
        (Res<crate::explosions::Nucleaires>, Res<crate::explosions::AVenir>, Res<crate::explosions::Crateres>),
        (Res<crate::vehicules::Avaries>, Res<crate::routes::ponts::Ponts>, Res<crate::routes::Coupures>),
        Res<crate::batiments::Degats>,
        Res<crate::batiments::FeuxBatiments>,
        Res<crate::dissuasion::Dissuasion>,
    ),
    (navires, navires_en_attente, numeros_navires): (
        Query<(
            &crate::navires::Navire,
            Option<&crate::navires::Nage>,
            Option<&crate::navires::Embarquee>,
            &crate::navires::OrdreNavire,
            &crate::navires::Cale,
            &crate::navigation::RouteMer,
        )>,
        Res<crate::navires::NaviresEnAttente>,
        Res<crate::navires::NumerosNavires>,
    ),
) -> Etat {
    let tiles = tiles_sauvees(&actives, &tiles, &zombies);
    let u = trier(
        unites.iter().map(
            |(
                unite,
                mobile,
                ordre,
                intention,
                trajet,
                mordue,
                feu,
                colonne,
                a_bord,
                carburant,
                passagers,
                cargaison,
                sante,
                dedans,
            )| {
                UniteSauvee {
                    unite: *unite,
                    mobile: mobile.copied(),
                    ordre: ordre.copied(),
                    intention: intention.copied(),
                    trajet: trajet.cloned(),
                    mordue: mordue.copied(),
                    feu: feu.cloned(),
                    colonne: colonne.copied(),
                    a_bord: a_bord.copied(),
                    carburant: carburant.copied(),
                    passagers: passagers.cloned(),
                    cargaison: cargaison.cloned(),
                    sante: sante.copied(),
                    dedans: dedans.copied(),
                }
            },
        ),
        |x: &UniteSauvee| x.unite.numero,
    );
    let a = trier(
        aeronefs.iter().map(|(aeronef, vol, reservoir, soute, ordre, emport, avion, mission, cargaison, x)| {
            AeronefSauve {
                aeronef: *aeronef,
                vol: *vol,
                reservoir: *reservoir,
                soute: soute.clone(),
                ordre: *ordre,
                emport: *emport,
                avion: avion.copied(),
                mission: *mission,
                cargaison: cargaison.cloned(),
                pont: *x.0,
                navette: x.1.clone(),
                feu: x.2.cloned(),
            }
        }),
        |x: &AeronefSauve| x.aeronef.numero,
    );
    let n = trier(
        navires.iter().map(|(navire, nage, embarquee, ordre, cale, trajet)| NavireSauve {
            navire: *navire,
            nage: nage.copied(),
            embarquee: embarquee.copied(),
            ordre: *ordre,
            cale: cale.clone(),
            trajet: trajet.clone(),
        }),
        |x: &NavireSauve| x.navire.numero,
    );
    let d = trier(depots.iter().cloned(), |x: &Depot| x.numero);
    let c = trier(constructions.iter().cloned(), |x: &Construction| x.numero);
    Etat {
        horloge: horloge.depart,
        tiles,
        stocks: stocks.clone(),
        rangees: rangees.clone(),
        unites: u,
        aeronefs: a,
        navires: n,
        depots: d,
        constructions: c,
        bombes: bombes.0.0.clone(),
        coups: bombes.2.0.clone(),
        plateformes: bombes.1.0.clone(),
        incendies: incendies.clone(),
        corps: corps.clone(),
        bruits: bruits.0.clone(),
        compteurs: Compteurs {
            prochain_zombie: prochain_zombie.0,
            prochaine_unite: prochaine_unite.0,
            prochaine_colonne: prochaine_colonne.0,
            prochain_depot: prochain_depot.0,
            abattus: abattus.0,
            pertes: [pertes.souffle, pertes.brules, pertes.enflammes],
            bilan: [bilan.larguees, bilan.explosions],
            incineres: incineres.0,
        },
        groupes_en_attente: groupes.0.clone(),
        aeronefs_en_attente: attente_aeronefs.0.clone(),
        navires_en_attente: navires_en_attente.0.clone(),
        numeros_navires: numeros_navires.0.clone(),
        constructions_en_attente: attente_constructions.0.clone(),
        champs: champs.sauver(),
        itineraires_en_cours: planifications.en_cours(),
        routes_en_cours: routeur.en_cours(),
        chargements: chargements.en_cours(),
        file_sante: file_sante.clone(),
        carte_sanitaire: carte_sanitaire.clone(),
        zombies_dedans: zombies_dedans.0.clone(),
        organigramme: organigramme.clone(),
        nucleaires: nucleaires.clone(),
        a_venir: a_venir.clone(),
        avaries: avaries.clone(),
        degats: degats.clone(),
        feux_batiments: feux_batiments.clone(),
        dissuasion: dissuasion.sauvee(),
        crateres: crateres.clone(),
        ponts: ponts.clone(),
        coupures: coupures.sauvees(),
    }
}

/// Tiles actives et leurs zombies, pour l'instantané.
fn tiles_sauvees(actives: &TilesActives, tiles: &Query<&TileActive>, zombies: &Query<&Zombies>) -> Vec<TileSauvee> {
    actives
        .0
        .iter()
        .filter_map(|(&id, &e)| {
            let (t, z) = (tiles.get(e).ok()?, zombies.get(e).ok());
            Some(TileSauvee {
                id,
                depuis: t.depuis,
                requise: t.requise,
                zombies: z.map(|z| z.liste.clone()).unwrap_or_default(),
                sans_place: z.map_or(0, |z| z.sans_place),
                peuplement: z.and_then(|z| z.peuplement.clone()),
            })
        })
        .collect()
}

/// Les éléments de `it`, triés par `cle`.
fn trier<T>(it: impl Iterator<Item = T>, cle: impl FnMut(&T) -> u32) -> Vec<T> {
    let mut v: Vec<T> = it.collect();
    v.sort_unstable_by_key(cle);
    v
}

/// Confie l'état copié au thread d'écriture.
fn envoyer(
    etat: In<Etat>,
    tick: Res<Tick>,
    hash: Res<StateHash>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    ecrivain: Res<Ecrivain>,
) {
    let e = Entete { tick: tick.0, hash: hash.0, ..entete_du_monde(&catalogue, &donnees) };
    match ecrivain.0.try_send((e, Box::new(etat.0))) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => {
            warn!("instantané du tick {} sauté : le précédent s'écrit encore", tick.0);
            compter_instantane("saute");
        }
        Err(TrySendError::Disconnected(_)) => error!("instantané du tick {} : thread d'écriture arrêté", tick.0),
    }
}

/// Compte un instantané selon son issue (télémétrie, H-08).
fn compter_instantane(issue: &'static str) {
    crate::telemetrie::instruments().instantanes.add(1, &[opentelemetry::KeyValue::new("issue", issue)]);
}

/// L'état de `world`, tel qu'un instantané le garde.
pub fn photographier(world: &mut World) -> Result<Etat, String> {
    use bevy::ecs::system::RunSystemOnce;
    world.run_system_once(photo).map_err(|e| e.to_string())
}

/// Banc d'essai : l'instantané `fichier`, même écrit par un autre exécutable
/// ([`Entete::reprendre_au_banc`]).
pub fn pour_le_banc(fichier: &Path, attendu: &Entete) -> Result<reprise::Reprise, String> {
    let (entete, etat) = std::fs::read(fichier).map_err(|e| e.to_string()).and_then(|o| decoder(&o))?;
    entete.reprendre_au_banc(attendu)?;
    Ok(reprise::Reprise { entete, etat })
}

/// Le plus récent instantané de `dossier` qui soit de ce monde (`attendu`) et lisible, et
/// pourquoi les plus récents ont été écartés.
pub fn le_plus_recent(dossier: &Path, attendu: &Entete) -> (Option<reprise::Reprise>, Vec<String>) {
    let mut ecartes = Vec::new();
    for f in instantanes(dossier) {
        let lu = std::fs::read(&f).map_err(|e| e.to_string()).and_then(|o| decoder(&o));
        match lu.and_then(|(e, etat)| e.reprendre_dans(attendu).map(|()| (e, etat))) {
            Ok((entete, etat)) => return (Some(reprise::Reprise { entete, etat }), ecartes),
            Err(e) => ecartes.push(format!("{} : {e}", f.display())),
        }
    }
    (None, ecartes)
}
