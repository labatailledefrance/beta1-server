//! Catalogue : tout ce qui décrit le jeu, lu depuis des mods (E-02, E-05, F-03).
//!
//! Analogie : les fichiers TOML sont des objets d'une CRD, ce module est
//! l'admission controller qui les refuse au moindre écart, puis les compile en
//! une ressource [`Catalogue`] indexée par entiers. Aucune chaîne de caractères
//! ne sert dans la boucle de simulation.
//!
//! Disposition d'un mod :
//!
//! ```text
//! mods/<id>/mod.toml                 identifiant, version, dépendances
//! mods/<id>/**/<objet>.toml          un objet par fichier, l'identifiant est le nom du fichier
//! mods/<id>/locales/fr/*.ftl         textes (Fluent), clés « <genre>-<identifiant> »
//! ```
//!
//! Un mod chargé plus tard remplace un objet de même genre et de même
//! identifiant, et un texte de même clé.
//!
//! Les noms affichés du matériel, réels (HK416, Rafale…), sont dans ces textes, jamais dans le
//! code (E-04) : en changer un ne touche que des données.

pub mod mods;
pub mod objets;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use fluent_syntax::ast::Entry;

use beta1_common::affichage::{self as aff, Affichage};
use beta1_common::catalogue::Contenu;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::TICKS_PER_SECOND;

use objets::Objet;

/// Dossier des textes dans un mod, et seule langue de la beta 1 (E-05).
pub const LOCALES: &str = "locales";
/// Langue des textes.
pub const LANGUE: &str = "fr";

/// Compile la dotation d'une arme (nom, coups) d'une unité ou d'un aéronef ; `None`, erreur
/// rapportée, si l'arme n'existe pas ou n'a pas tant de munitions.
fn compiler_dotation(
    armes: &[TypeArme],
    nom: &str,
    dotation: &objets::DotationArme,
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<Dotation> {
    let Ok(i) = armes.binary_search_by(|x| x.id.as_str().cmp(nom)) else {
        erreurs.ajouter(chemin, format!("arme « {nom} » : aucune arme de ce nom"));
        return None;
    };
    let n = armes[i].munitions.len();
    let liste = match dotation {
        objets::DotationArme::Un(k) => vec![*k],
        objets::DotationArme::ParMunition(v) => v.clone(),
    };
    if liste.len() > n {
        erreurs.ajouter(chemin, format!("arme « {nom} » : {} dotations pour {n} munitions", liste.len()));
        return None;
    }
    let mut coups = [0; MAX_MUNITIONS_ARME];
    coups[..liste.len()].copy_from_slice(&liste);
    Some(Dotation { arme: IdArme(i as u16), coups })
}

/// Erreurs de chargement, toutes rapportées d'un coup, une par ligne.
#[derive(Debug, Default)]
pub struct Erreurs(Vec<String>);

impl Erreurs {
    fn ajouter(&mut self, chemin: &Path, message: impl fmt::Display) {
        self.0.push(format!("{} : {message}", chemin.display()));
    }
    fn vide(&self) -> bool {
        self.0.is_empty()
    }
    /// Nombre d'erreurs.
    pub fn len(&self) -> usize {
        self.0.len()
    }
    /// Aucune erreur.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Messages, un par erreur.
    pub fn messages(&self) -> &[String] {
        &self.0
    }
}

impl fmt::Display for Erreurs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for e in &self.0 {
            writeln!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Erreurs {}

pub use beta1_common::catalogue::{
    AeronefInitial, ArmeDeBord, Categorie, Charge, ChargePont, ClasseItineraire, ConstructionInitiale, DepotInitial,
    Dotation, Echelon, Eclats, ElementFormation, ElementPlan, Emballages, Emplacement, FormationInitiale, Fret,
    Gabarit, GroupeInitial, Hopital, IdAeronef, IdArme, IdBombe, IdCombustible, IdConstruction, IdFormation,
    IdItineraire, IdNavire, IdRegiment, IdRessource, IdUnite, IdZombie, Incinerateur, LargageFret,
    MAX_EFFECTIF_FORMATION, MAX_MUNITIONS_ARME, Motorisation, MunitionArme, NavireInitial, Plan, PontEnvol, Regiment,
    ReglesSante, Scenario, SnleInitial, StocksLieux, SurchargeMaree, Textes, TirIndirect, TypeAeronef, TypeArme,
    TypeBombe, TypeCombustible, TypeConstruction, TypeFormation, TypeNavire, TypeOuvrage, TypeRessource, TypeUnite,
    TypeZombie, UniteCompte, VoilureFixe, identifiant_valide,
};
use beta1_common::catalogue::{Chargement, cap_scenario};

/// Catalogue compilé (types de `beta1-common`, que le client décode à
/// l'identique) : ressource Bevy, en lecture seule pendant la partie.
/// L'affichage (styles régionaux) l'accompagne, mais reste hors de son hash,
/// donc hors du hash d'état (B-02, E-02).
#[derive(Resource, Debug, Clone, Deref)]
pub struct Catalogue {
    /// Données du jeu : leur hash entre dans le hash d'état.
    #[deref]
    pub donnees: beta1_common::catalogue::Catalogue,
    /// Affichage : envoyé au client, hors du hash d'état (hash d'affichage).
    pub affichage: Affichage,
    /// Rayon (m) des dépôts bâtis, par type de construction. Hors du catalogue commun : le client
    /// le reçoit avec chaque dépôt ouvert ([`crate::logistique::Depot`]), qui entre dans le hash d'état.
    rayons_depots: BTreeMap<IdConstruction, f32>,
}

impl Catalogue {
    /// Rayon (m) du dépôt qu'ouvre une construction de ce type, une fois bâtie ; `None` : aucun.
    pub fn rayon_depot(&self, genre: IdConstruction) -> Option<f32> {
        self.rayons_depots.get(&genre).copied()
    }
}

/// Objet lu, avec son fichier.
struct Lu {
    objet: Objet,
    chemin: PathBuf,
}

/// Charge les mods de `liste` depuis `racine`, les fusionne, les valide et les compile.
pub fn charger(racine: &Path, liste: &[String]) -> Result<Catalogue, Erreurs> {
    let mut erreurs = Erreurs::default();
    if liste.is_empty() {
        erreurs.ajouter(racine, "aucun mod à charger");
        return Err(erreurs);
    }
    let ordre = mods::ordonner(racine, liste, &mut erreurs);
    if !erreurs.vide() {
        return Err(erreurs);
    }
    // (genre, identifiant) → objet ; un mod suivant remplace.
    let mut objets: BTreeMap<(&'static str, String), Lu> = BTreeMap::new();
    // Clés Fluent de tous les mods.
    let mut cles: BTreeSet<String> = BTreeSet::new();
    let mut textes = Vec::new();
    for m in &ordre {
        let id_mod = &m.manifeste.id;
        let mut fichiers = Vec::new();
        parcourir(&m.dossier, &m.dossier, &mut fichiers, &mut erreurs);
        fichiers.sort();
        let mut dans_ce_mod: BTreeMap<(&'static str, String), PathBuf> = BTreeMap::new();
        let mut cles_du_mod: BTreeMap<String, PathBuf> = BTreeMap::new();
        for relatif in fichiers {
            let chemin = m.dossier.join(&relatif);
            let texte = match std::fs::read_to_string(&chemin) {
                Ok(t) => t,
                Err(e) => {
                    erreurs.ajouter(&chemin, format!("lecture impossible : {e}"));
                    continue;
                }
            };
            if relatif.starts_with(LOCALES) {
                for cle in lire_fluent(&chemin, texte.clone(), &mut erreurs) {
                    if let Some(avant) = cles_du_mod.insert(cle.clone(), chemin.clone()) {
                        erreurs.ajouter(&chemin, format!("clé « {cle} » déjà définie dans {}", avant.display()));
                    }
                    cles.insert(cle);
                }
                let chemin_texte = relatif.to_string_lossy().replace('\\', "/");
                textes.push(Textes { module: id_mod.clone(), chemin: chemin_texte, source: texte });
                continue;
            }
            let Some(id) = relatif.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
                erreurs.ajouter(&chemin, "nom de fichier illisible");
                continue;
            };
            if !identifiant_valide(&id) {
                erreurs
                    .ajouter(&chemin, format!("identifiant « {id} » invalide (minuscules ASCII, chiffres et tirets)"));
                continue;
            }
            let objet: Objet = match toml::from_str(&texte) {
                Ok(o) => o,
                Err(e) => {
                    erreurs.ajouter(&chemin, e.to_string().trim_end());
                    continue;
                }
            };
            let mut hors_bornes = Vec::new();
            objet.verifier(&mut hors_bornes);
            for h in hors_bornes {
                erreurs.ajouter(&chemin, h);
            }
            let cle = (objet.genre(), id);
            if let Some(avant) = dans_ce_mod.insert(cle.clone(), chemin.clone()) {
                erreurs.ajouter(&chemin, format!("{} « {} » déjà défini dans {}", cle.0, cle.1, avant.display()));
                continue;
            }
            objets.insert(cle, Lu { objet, chemin });
        }
    }
    verifier_textes(&objets, &cles, &mut erreurs);
    // Les ressources d'abord : tout le reste y renvoie.
    let mut ressources: Vec<TypeRessource> = Vec::new();
    for ((_, id), lu) in &objets {
        let Objet::Ressource(x) = &lu.objet else { continue };
        ressources.push(TypeRessource {
            id: id.clone(),
            unite: match x.unite {
                objets::UniteCompte::Litre => UniteCompte::Litre,
                objets::UniteCompte::Kilogramme => UniteCompte::Kilogramme,
                objets::UniteCompte::Piece => UniteCompte::Piece,
            },
            masse: x.masse as f32,
            volume: x.volume as f32,
        });
    }
    if ressources.len() > u16::MAX as usize {
        erreurs.ajouter(racine, "plus de 65 535 ressources");
    }
    // Ressource par identifiant ; une erreur sur le fichier sinon.
    let ressource = |nom: &str, champ: &str, chemin: &Path, erreurs: &mut Erreurs| -> Option<IdRessource> {
        id_ressource(&ressources, nom, champ, chemin, erreurs)
    };
    // Seuils de souffle d'une catégorie de blindage, par identifiant.
    let blindage = |v: &objets::Vehicule| {
        objets.iter().find_map(|((_, id), lu)| match &lu.objet {
            Objet::Blindage(b) if *id == v.blindage => Some(b.seuils.map(|x| x as f32)),
            _ => None,
        })
    };
    let mut zombies = Vec::new();
    let mut scenarios = Vec::new();
    let mut itineraires = Vec::new();
    let mut armes: Vec<TypeArme> = Vec::new();
    let mut bombes: Vec<TypeBombe> = Vec::new();
    let mut combustibles: Vec<TypeCombustible> = Vec::new();
    let mut ouvrages: Vec<TypeOuvrage> = Vec::new();
    for ((_, id), lu) in &objets {
        match &lu.objet {
            Objet::Zombie(z) => match compiler_zombie(id, z) {
                Ok(t) => zombies.push(t),
                Err(e) => {
                    for m in e {
                        erreurs.ajouter(&lu.chemin, m);
                    }
                }
            },
            Objet::Ressource(_)
            | Objet::Scenario(_)
            | Objet::Navire(_)
            | Objet::Unite(_)
            | Objet::Style(_)
            | Objet::Marquage(_)
            | Objet::GrandOuvrage(_)
            | Objet::SurchargeMaree(_)
            | Objet::Sante(_)
            | Objet::Emballages(_)
            | Objet::Regiment(_)
            | Objet::Plan(_)
            | Objet::Formation(_)
            | Objet::Aeronef(_)
            | Objet::Construction(_)
            | Objet::Blindage(_) => {}
            Objet::Ouvrage(o) if ouvrages.iter().any(|x: &TypeOuvrage| x.charge == o.charge as f32) => {
                erreurs.ajouter(&lu.chemin, "ouvrage : un autre type a déjà cette charge")
            }
            Objet::Ouvrage(o) => ouvrages.push(o.compiler(id)),
            Objet::Bombe(b) => {
                let Some(munition) = ressource(&b.munition, "munition", &lu.chemin, &mut erreurs) else { continue };
                let carburant = match b.nucleaire.as_ref().and_then(|n| n.balistique.as_ref()) {
                    Some(x) => match ressource(&x.carburant, "carburant", &lu.chemin, &mut erreurs) {
                        Some(c) => Some(c),
                        None => continue,
                    },
                    None => None,
                };
                bombes.push(b.compiler(id, munition, carburant));
            }
            Objet::Combustible(c) => match c.classe() {
                Some(k) if !combustibles.iter().any(|x| x.vegetation == k) => combustibles.push(c.compiler(id, k)),
                Some(_) => erreurs
                    .ajouter(&lu.chemin, format!("vegetation « {} » déjà dans un autre combustible", c.vegetation)),
                // Déjà signalé par la vérification.
                None => {}
            },
            Objet::Arme(a) => {
                let munitions: Vec<MunitionArme> = a
                    .munitions
                    .iter()
                    .filter_map(|m| {
                        let r = ressource(&m.ressource, "munition", &lu.chemin, &mut erreurs)?;
                        Some(MunitionArme {
                            ressource: r,
                            rayon_effet: m.rayon_effet as f32,
                            efficacite: m.efficacite as f32,
                            // Obus : des bombes, rattachées une fois toutes lues.
                            obus: None,
                            incendiaire: m.incendiaire,
                            vitesse: m.vitesse.unwrap_or(0.0) as f32,
                        })
                    })
                    .collect();
                if munitions.len() < a.munitions.len() {
                    continue;
                }
                armes.push(TypeArme {
                    id: id.clone(),
                    munitions,
                    portee: a.portee as f32,
                    portee_errants: a.portee_errants as f32,
                    intervalle: (60.0 / a.cadence) as f32,
                    rafale: a.rafale,
                    pause: a.pause.map(|v| v as f32),
                    chargeur: a.chargeur,
                    rechargement: a.rechargement as f32,
                    reaction: a.reaction.map(|v| v as f32),
                    touche_pres: a.touche_pres as f32,
                    distance_touche: a.distance_touche as f32,
                    touche_plancher: a.touche_plancher as f32,
                    facteur_mouvement: a.facteur_mouvement as f32,
                    portee_bruit: a.portee_bruit as f32,
                    tourelle: a.tourelle,
                    indirect: a.indirect.as_ref().map(|t| TirIndirect {
                        portee_min: (t.portee_min * 1000.0) as f32,
                        portee_max: (t.portee_max * 1000.0) as f32,
                        mise_en_batterie: t.mise_en_batterie as f32,
                    }),
                    groupe_min: a.groupe_min,
                })
            }
            Objet::Itineraire(i) => itineraires.push(compiler_itineraire(id, i)),
        }
    }
    // Obus des armes à tir indirect : des bombes, toutes lues.
    for ((_, id), lu) in &objets {
        let Objet::Arme(a) = &lu.objet else { continue };
        let Ok(i) = armes.binary_search_by(|x| x.id.as_str().cmp(id)) else { continue };
        for (k, m) in a.munitions.iter().enumerate() {
            let Some(nom) = &m.obus else { continue };
            match bombes.binary_search_by(|b| b.id.as_str().cmp(nom)) {
                Ok(b) => armes[i].munitions[k].obus = Some(IdBombe(b as u16)),
                Err(_) => {
                    erreurs.ajouter(&lu.chemin, format!("munitions[{k}].obus « {nom} » : aucune bombe de ce nom"))
                }
            }
        }
    }
    // Les aéronefs renvoient aux bombes : après elles.
    let mut aeronefs: Vec<TypeAeronef> = Vec::new();
    for ((_, id), lu) in &objets {
        let Objet::Aeronef(a) = &lu.objet else { continue };
        let mut chargements = Vec::with_capacity(a.chargements.len());
        for (k, c) in a.chargements.iter().enumerate() {
            match bombes.binary_search_by(|b| b.id.as_str().cmp(&c.bombe)) {
                Ok(i) if bombes[i].nucleaire.as_ref().is_some_and(|n| n.balistique.is_some()) => erreurs.ajouter(
                    &lu.chemin,
                    format!("chargements[{k}].bombe « {} » : un missile balistique ne part pas d'un avion", c.bombe),
                ),
                Ok(i) => chargements.push(Chargement { id: c.id.clone(), bombe: IdBombe(i as u16), nombre: c.nombre }),
                Err(_) => erreurs
                    .ajouter(&lu.chemin, format!("chargements[{k}].bombe « {} » : aucune bombe de ce nom", c.bombe)),
            }
        }
        if chargements.len() < a.chargements.len() {
            continue;
        }
        let Some(carburant) = ressource(&a.carburant, "carburant", &lu.chemin, &mut erreurs) else { continue };
        let mut armes_de_bord = Vec::with_capacity(a.armes.len());
        for x in &a.armes {
            let Some(dotation) = compiler_dotation(&armes, &x.arme, &x.dotation, &lu.chemin, &mut erreurs) else {
                continue;
            };
            let t = &armes[usize::from(dotation.arme.0)];
            if t.tourelle || t.indirect.is_some() {
                let m = format!("arme « {} » : en tourelle ou à tir indirect, pas à bord d'un aéronef", x.arme);
                erreurs.ajouter(&lu.chemin, m);
                continue;
            }
            // Du sens horaire depuis le nez au sens trigonométrique, dans [-π, π].
            let axe = if x.axe > 180.0 { 360.0 - x.axe } else { -x.axe };
            let ouverture = (x.ouverture / 2.0).to_radians() as f32;
            armes_de_bord.push(ArmeDeBord {
                dotation,
                axe: axe.to_radians() as f32,
                ouverture: ouverture.min(std::f32::consts::PI),
            });
        }
        aeronefs.push(TypeAeronef {
            id: id.clone(),
            vitesse: (a.vitesse / 3.6) as f32,
            vitesse_verticale: a.vitesse_verticale as f32,
            hauteur_croisiere: a.hauteur_croisiere as f32,
            places: a.places,
            carburant,
            reservoir: a.reservoir as f32,
            consommation: (a.consommation / 3600.0) as f32,
            debit_plein: (a.debit_plein / 60.0) as f32,
            portee_bruit: a.portee_bruit as f32,
            voilure_fixe: a.voilure_fixe.as_ref().map(|f| VoilureFixe {
                vitesse_min: (f.vitesse_min / 3.6) as f32,
                roulage: f.roulage as f32,
                virage: f.virage.to_radians() as f32,
                vitesse_roulage: (f.vitesse_roulage / 3.6) as f32,
                gabarit: gabarit(f.gabarit),
                embarque: f.embarque,
            }),
            chargements,
            fret: a.fret.as_ref().map(objets::Fret::compiler),
            // Plateforme : une construction, rattachée une fois toutes lues.
            largage: None,
            reconnaissance: a.reconnaissance as f32,
            armes: armes_de_bord,
        });
    }
    let mut navires: Vec<TypeNavire> = Vec::new();
    for ((_, id), lu) in &objets {
        let Objet::Navire(n) = &lu.objet else { continue };
        navires.push(TypeNavire {
            id: id.clone(),
            vitesse: (n.vitesse / 3.6) as f32,
            virage: n.virage.to_radians() as f32,
            tirant_eau: n.tirant_eau as f32,
            longueur: n.longueur as f32,
            largeur: n.largeur as f32,
            passagers: n.passagers,
            vehicules: n.vehicules,
            embarcations: n.embarcations,
            embarcation: n.embarcation,
            portee_bruit: n.portee_bruit as f32,
            chargement: n.chargement as f32,
            charge: n.charge as f32,
            pont: n.pont.as_ref().map(|p| PontEnvol {
                hauteur: p.hauteur as f32,
                spots: p.spots.iter().map(|x| [x[0] as f32, x[1] as f32]).collect(),
                avions: p.avions,
            }),
        });
    }
    // Une coupure du réseau désigne les classes par un masque de 64 bits (B-05).
    if itineraires.len() > 64 {
        erreurs.ajouter(racine, "plus de 64 classes d'itinéraire");
    }
    // Les unités renvoient aux itinéraires et aux armes : après eux.
    let mut unites = Vec::new();
    for ((_, id), lu) in &objets {
        if let Objet::Unite(u) = &lu.objet {
            let mut dotations = Vec::with_capacity(u.armes.len());
            for a in &u.armes {
                dotations.extend(compiler_dotation(&armes, &a.arme, &a.dotation, &lu.chemin, &mut erreurs));
            }
            if dotations.len() < u.armes.len() {
                continue;
            }
            let tourelle = u.vehicule.as_ref().is_some_and(|v| v.vitesse_tourelle > 0.0);
            if !tourelle && let Some(d) = dotations.iter().find(|d| armes[d.arme.0 as usize].tourelle) {
                let nom = &armes[d.arme.0 as usize].id;
                erreurs
                    .ajouter(&lu.chemin, format!("arme « {nom} » en tourelle : il faut vehicule.vitesse_tourelle > 0"));
                continue;
            }
            let carburant = match &u.vehicule {
                None => None,
                Some(v) => match (ressource(&v.carburant, "vehicule.carburant", &lu.chemin, &mut erreurs), blindage(v))
                {
                    (Some(c), Some(b)) => Some((c, b)),
                    (_, None) => {
                        erreurs.ajouter(&lu.chemin, format!("blindage « {} » : aucun de ce nom", v.blindage));
                        continue;
                    }
                    _ => continue,
                },
            };
            match itineraires.binary_search_by(|c| c.id.as_str().cmp(&u.itineraire)) {
                Ok(i) => unites.push(TypeUnite {
                    id: id.clone(),
                    itineraire: IdItineraire(i as u8),
                    vitesse_marche: u.vitesse_marche as f32,
                    vitesse_course: u.vitesse_course as f32,
                    armes: dotations,
                    seuil_alerte: u.seuil_alerte as f32,
                    sanitaire: u.sanitaire,
                    // Résolue une fois tous les types compilés (elle peut viser un type d'après).
                    reaffectation: None,
                    infirmier: u.infirmier,
                    guidage: u.guidage as f32,
                    reconnaissance: u.reconnaissance as f32,
                    experience: u.experience as f32,
                    inventaire: u.inventaire.as_ref().map(objets::Inventaire::compiler),
                    vehicule: u.vehicule.as_ref().zip(carburant).map(|(v, (c, souffle))| v.compiler(c, souffle)),
                }),
                Err(_) => {
                    erreurs.ajouter(&lu.chemin, format!("itineraire « {} » : aucune classe de ce nom", u.itineraire))
                }
            }
        }
    }
    if unites.len() > u16::MAX as usize {
        erreurs.ajouter(racine, "plus de 65 535 types d'unités");
    }
    // Garnison du CTM des missiles balistiques : des unités, toutes lues.
    for ((_, id), lu) in &objets {
        let Objet::Bombe(b) = &lu.objet else { continue };
        let Some(x) = b.nucleaire.as_ref().and_then(|n| n.balistique.as_ref()) else { continue };
        let Ok(i) = bombes.binary_search_by(|t| t.id.as_str().cmp(id)) else { continue };
        let mut ids = Vec::with_capacity(x.unites_garnison.len());
        for nom in &x.unites_garnison {
            match unites.binary_search_by(|u: &TypeUnite| u.id.as_str().cmp(nom)) {
                Ok(k) => ids.push(IdUnite(k as u16)),
                Err(_) => erreurs.ajouter(&lu.chemin, format!("unites_garnison « {nom} » : aucune unité de ce nom")),
            }
        }
        ids.sort_unstable();
        ids.dedup();
        if let Some(b) = bombes[i].nucleaire.as_mut().and_then(|n| n.balistique.as_mut()) {
            b.ctm.unites = ids;
        }
    }
    // Postes à l'arrière des amputés (A-18) : un fantassin, autre que soi.
    for ((_, id), lu) in &objets {
        let Objet::Unite(u) = &lu.objet else { continue };
        let (Some(x), Ok(k)) = (&u.reaffectation, unites.binary_search_by(|t| t.id.as_str().cmp(id))) else {
            continue;
        };
        match unites.binary_search_by(|t| t.id.as_str().cmp(x)) {
            Ok(i) if i != k && unites[i].vehicule.is_none() => unites[k].reaffectation = Some(IdUnite(i as u16)),
            Ok(_) => erreurs.ajouter(&lu.chemin, format!("reaffectation « {x} » : un fantassin, autre que soi")),
            Err(_) => erreurs.ajouter(&lu.chemin, format!("reaffectation : aucune unité « {x} »")),
        }
    }
    // Les constructions renvoient aux unités (bâtisseurs) : après elles.
    let mut constructions = Vec::new();
    for ((_, id), lu) in &objets {
        let Objet::Construction(c) = &lu.objet else { continue };
        let mut batisseurs = Vec::with_capacity(c.batisseurs.len());
        for b in &c.batisseurs {
            match unites.binary_search_by(|u| u.id.as_str().cmp(b)) {
                Ok(i) => batisseurs.push(IdUnite(i as u16)),
                Err(_) => erreurs.ajouter(&lu.chemin, format!("batisseurs : aucune unité « {b} »")),
            }
        }
        if batisseurs.len() < c.batisseurs.len() {
            continue;
        }
        batisseurs.sort_unstable();
        let mut cout = Vec::with_capacity(c.cout.len());
        for (r, &q) in &c.cout {
            if let Some(x) = ressource(r, "cout", &lu.chemin, &mut erreurs) {
                cout.push((x, q as f32));
            }
        }
        if cout.len() < c.cout.len() {
            continue;
        }
        let incinerateur = match &c.incinerateur {
            Some(i) => {
                let combustible = match i.combustible.iter().next() {
                    Some((r, &q)) => match ressource(r, "incinerateur.combustible", &lu.chemin, &mut erreurs) {
                        Some(x) => Some((x, q as f32)),
                        None => continue,
                    },
                    None => None,
                };
                Some(Incinerateur { debit: i.debit as f32, portee: i.portee as f32, combustible })
            }
            None => None,
        };
        // Les identifiants sont triés, donc leurs indices aussi.
        constructions.push(c.compiler(id, batisseurs, cout, incinerateur));
    }
    if constructions.len() > u16::MAX as usize {
        erreurs.ajouter(racine, "plus de 65 535 types de constructions");
    }
    // Largage des aéronefs : leur plateforme est une construction.
    for ((_, id), lu) in &objets {
        let Objet::Aeronef(a) = &lu.objet else { continue };
        let (Some(l), Ok(i)) = (&a.largage, aeronefs.binary_search_by(|x| x.id.as_str().cmp(id))) else { continue };
        match constructions.binary_search_by(|c: &TypeConstruction| c.id.as_str().cmp(&l.plateforme)) {
            Ok(c) => {
                aeronefs[i].largage = Some(LargageFret {
                    plateforme: IdConstruction(c as u16),
                    charge: l.charge as f32,
                    hauteur: l.hauteur as f32,
                    descente: l.descente as f32,
                    intervalle: l.intervalle as f32,
                })
            }
            Err(_) => erreurs.ajouter(
                &lu.chemin,
                format!("largage.plateforme « {} » : aucune construction de ce nom", l.plateforme),
            ),
        }
    }
    // Plans : leurs éléments renvoient aux constructions ; un élément empilé suit celui du dessous.
    let mut plans = Vec::new();
    for ((_, id), lu) in &objets {
        let Objet::Plan(p) = &lu.objet else { continue };
        let mut elements: Vec<ElementPlan> = Vec::with_capacity(p.constructions.len());
        for (k, e) in p.constructions.iter().enumerate() {
            let Ok(i) = constructions.binary_search_by(|c: &TypeConstruction| c.id.as_str().cmp(&e.genre)) else {
                erreurs.ajouter(&lu.chemin, format!("constructions[{k}] : aucune construction « {} »", e.genre));
                continue;
            };
            let x = ElementPlan {
                genre: IdConstruction(i as u16),
                decalage: [e.x as f32, e.y as f32],
                cap: cap_scenario(e.cap),
                niveau: e.niveau,
            };
            let dessous = x.niveau == 0
                || elements.iter().any(|o| {
                    o.genre == x.genre
                        && o.cap == x.cap
                        && o.niveau + 1 == x.niveau
                        && (o.decalage[0] - x.decalage[0]).hypot(o.decalage[1] - x.decalage[1])
                            < crate::constructions::EMPILE
                });
            if x.niveau >= constructions[i].niveaux || !dessous {
                erreurs.ajouter(
                    &lu.chemin,
                    format!("constructions[{k}] : niveau {} sans l'élément du dessous, ou au-delà du type", e.niveau),
                );
                continue;
            }
            elements.push(x);
        }
        plans.push(Plan { id: id.clone(), elements });
    }
    // Régiments : les identifiants sont triés, donc leurs indices aussi.
    let regiments: Vec<Regiment> = objets
        .iter()
        .filter_map(|((_, id), lu)| match &lu.objet {
            Objet::Regiment(r) => {
                Some(Regiment { id: id.clone(), moral: r.moral as f32, debandade: r.debandade as f32 })
            }
            _ => None,
        })
        .collect();
    let formations = compiler_formations(&objets, &unites, &mut erreurs);
    let sante = compiler_sante(&objets, &ressources, racine, &mut erreurs);
    verifier_inventaires(&objets, &unites, (&ressources, &armes, sante.as_ref()), &mut erreurs);
    let emballages = compiler_emballages(&objets, &ressources, racine, &mut erreurs);
    // Les scénarios renvoient aux zombies et aux unités : après eux.
    for ((_, id), lu) in &objets {
        if let Objet::Scenario(s) = &lu.objet {
            let ids: Vec<&str> = zombies.iter().map(|z| z.id.as_str()).collect();
            let Ok(z) = ids.binary_search(&s.type_zombie.as_str()) else {
                erreurs.ajouter(&lu.chemin, format!("type_zombie « {} » : aucun zombie de ce nom", s.type_zombie));
                continue;
            };
            // Navires d'abord : les groupes à bord renvoient à leur nom.
            let mut flotte: Vec<NavireInitial> = Vec::with_capacity(s.navires.len());
            let mut noms: Vec<&str> = Vec::with_capacity(s.navires.len());
            let porteur = |nom: &str, noms: &[&str]| noms.iter().position(|n| *n == nom).map(|k| k as u16);
            for (k, n) in s.navires.iter().enumerate() {
                let Ok(i) = navires.binary_search_by(|t| t.id.as_str().cmp(&n.genre)) else {
                    erreurs.ajouter(&lu.chemin, format!("navires[{k}] : aucun navire « {} »", n.genre));
                    noms.push("");
                    continue;
                };
                let a_bord = match &n.a_bord {
                    None => None,
                    Some(nom) => {
                        match porteur(nom, &noms) {
                            Some(p)
                                if navires[i].embarcation
                                    && navires[flotte[usize::from(p)].genre.0 as usize].embarcations > 0 =>
                            {
                                Some(p)
                            }
                            Some(_) => {
                                erreurs.ajouter(
                                &lu.chemin,
                                format!("navires[{k}] : « {} » n'est pas une embarcation, ou « {nom} » n'a pas de radier", n.genre),
                            );
                                None
                            }
                            None => {
                                erreurs.ajouter(&lu.chemin, format!("navires[{k}] : aucun navire « {nom} » avant lui"));
                                None
                            }
                        }
                    }
                };
                let nom = n.nom.as_deref().unwrap_or("");
                if !nom.is_empty() && noms.contains(&nom) {
                    erreurs.ajouter(&lu.chemin, format!("navires[{k}] : nom « {nom} » en double"));
                }
                // À bord : la position du porteur.
                let position = match a_bord {
                    Some(p) => flotte[usize::from(p)].position,
                    None => position(n.zone, n.x, n.y),
                };
                noms.push(nom);
                let mut compiler = |champ: &str, liste: &BTreeMap<String, f64>| -> Vec<(IdRessource, f32)> {
                    let champ = format!("navires[{k}].{champ}");
                    for (r, q) in liste.iter().filter(|(_, q)| !(**q > 0.0 && q.is_finite())) {
                        erreurs.ajouter(&lu.chemin, format!("{champ}.{r} = {q} : quantité nulle ou négative"));
                    }
                    let mut v: Vec<(IdRessource, f32)> = liste
                        .iter()
                        .filter_map(|(r, &q)| ressource(r, &champ, &lu.chemin, &mut erreurs).map(|x| (x, q as f32)))
                        .collect();
                    v.sort_unstable_by_key(|x| x.0);
                    v
                };
                let stocks = compiler("stocks", &n.stocks);
                let aviation = compiler("aviation", &n.aviation);
                if !aviation.is_empty() && navires[i].pont.is_none() {
                    let m = format!("navires[{k}].aviation : « {} » n'a pas de pont d'envol", n.genre);
                    erreurs.ajouter(&lu.chemin, m);
                }
                flotte.push(NavireInitial {
                    genre: IdNavire(i as u16),
                    position,
                    cap: cap_scenario(n.cap),
                    porteur: a_bord,
                    nom: n.nom_affiche.clone().unwrap_or_default(),
                    stocks,
                    aviation,
                });
            }
            let mut groupes = Vec::new();
            for (k, g) in s.groupes.iter().enumerate() {
                let regiment = match &g.regiment {
                    None => None,
                    Some(r) => match regiments.binary_search_by(|x| x.id.as_str().cmp(r)) {
                        Ok(i) => Some(IdRegiment(i as u16)),
                        Err(_) => {
                            erreurs.ajouter(&lu.chemin, format!("groupes[{k}] : aucun régiment « {r} »"));
                            None
                        }
                    },
                };
                let mut membres = Vec::new();
                for m in &g.membres {
                    match unites.binary_search_by(|u| u.id.as_str().cmp(m)) {
                        Ok(i) => membres.push(IdUnite(i as u16)),
                        Err(_) => erreurs.ajouter(&lu.chemin, format!("groupes[{k}] : aucune unité « {m} »")),
                    }
                }
                let navire = match &g.a_bord {
                    None => None,
                    Some(nom) => {
                        let p = porteur(nom, &noms);
                        if p.is_none() {
                            erreurs.ajouter(&lu.chemin, format!("groupes[{k}] : aucun navire « {nom} »"));
                        }
                        p
                    }
                };
                // À bord : la position du navire.
                let pos = match navire {
                    Some(p) => flotte[usize::from(p)].position,
                    None => position(g.zone, g.x, g.y),
                };
                groupes.push(GroupeInitial {
                    position: pos,
                    cap: cap_scenario(g.cap),
                    membres,
                    rayon_degage: g.rayon_degage as f32,
                    regiment,
                    navire,
                });
            }
            let mut posees_formations = Vec::with_capacity(s.formations.len());
            for (k, f) in s.formations.iter().enumerate() {
                let Ok(i) = formations.binary_search_by(|x| x.id.as_str().cmp(&f.formation)) else {
                    erreurs.ajouter(&lu.chemin, format!("formations[{k}] : aucune formation « {} »", f.formation));
                    continue;
                };
                let regiment = match &f.regiment {
                    None => None,
                    Some(r) => match regiments.binary_search_by(|x| x.id.as_str().cmp(r)) {
                        Ok(i) => Some(IdRegiment(i as u16)),
                        Err(_) => {
                            erreurs.ajouter(&lu.chemin, format!("formations[{k}] : aucun régiment « {r} »"));
                            None
                        }
                    },
                };
                let navire = match &f.a_bord {
                    None => None,
                    Some(nom) => {
                        let p = porteur(nom, &noms);
                        if p.is_none() {
                            erreurs.ajouter(&lu.chemin, format!("formations[{k}] : aucun navire « {nom} »"));
                        }
                        p
                    }
                };
                let pos = match navire {
                    Some(p) => flotte[usize::from(p)].position,
                    None => position(f.zone, f.x, f.y),
                };
                posees_formations.push(FormationInitiale {
                    modele: IdFormation(i as u16),
                    position: pos,
                    cap: cap_scenario(f.cap),
                    rayon_degage: f.rayon_degage as f32,
                    regiment,
                    navire,
                });
            }
            for e in surcharges_navires(&flotte, &noms, &groupes, &posees_formations, &navires, &unites, &formations) {
                erreurs.ajouter(&lu.chemin, e);
            }
            let mut places = Vec::new();
            for (k, a) in s.aeronefs.iter().enumerate() {
                match aeronefs.binary_search_by(|t| t.id.as_str().cmp(&a.genre)) {
                    Ok(i) => {
                        let champ = format!("aeronefs[{k}].cargaison");
                        let cargaison: Vec<(IdRessource, f32)> = a
                            .cargaison
                            .iter()
                            .filter_map(|(r, &q)| ressource(r, &champ, &lu.chemin, &mut erreurs).map(|x| (x, q as f32)))
                            .collect();
                        let t = &aeronefs[i];
                        let chargement = match &a.chargement {
                            None => Some(0),
                            Some(c) => t.chargements.iter().position(|x| x.id == *c).map(|k| k as u8),
                        };
                        let Some(chargement) = chargement else {
                            let m =
                                format!("aeronefs[{k}] : « {} » n'a pas de chargement « {:?} »", a.genre, a.chargement);
                            erreurs.ajouter(&lu.chemin, m);
                            continue;
                        };
                        // Sur un pont : un navire nommé, qui en a un, et qui accueille les avions
                        // s'il en est un (embarqué).
                        let pont = match &a.pont {
                            None => None,
                            Some(nom) => {
                                let p = porteur(nom, &noms);
                                let genre = p.map(|p| flotte[usize::from(p)].genre);
                                let pont = genre.and_then(|g| navires[g.0 as usize].pont.as_ref());
                                let accueille = pont.is_some_and(|x| match &t.voilure_fixe {
                                    None => true,
                                    Some(f) => f.embarque && x.avions,
                                });
                                if !accueille {
                                    let m = format!(
                                        "aeronefs[{k}] : pas de pont d'envol pour « {} » sur « {nom} »",
                                        a.genre
                                    );
                                    erreurs.ajouter(&lu.chemin, m);
                                    continue;
                                }
                                p
                            }
                        };
                        let position = match pont {
                            Some(p) => flotte[usize::from(p)].position,
                            None => position(a.zone, a.x, a.y),
                        };
                        places.push(AeronefInitial {
                            genre: IdAeronef(i as u16),
                            position,
                            cap: cap_scenario(a.cap),
                            carburant: a.carburant as f32,
                            cargaison,
                            chargement,
                            pont,
                        })
                    }
                    Err(_) => erreurs.ajouter(&lu.chemin, format!("aeronefs[{k}] : aucun aéronef « {} »", a.genre)),
                }
            }
            let mut depots = Vec::with_capacity(s.depots.len());
            for (k, d) in s.depots.iter().enumerate() {
                let champ = format!("depots[{k}].stocks");
                let stocks: Vec<(IdRessource, f32)> = d
                    .stocks
                    .iter()
                    .filter_map(|(r, &q)| ressource(r, &champ, &lu.chemin, &mut erreurs).map(|x| (x, q as f32)))
                    .collect();
                depots.push(DepotInitial { position: position(d.zone, d.x, d.y), rayon: d.rayon as f32, stocks });
            }
            let mut posees = Vec::with_capacity(s.constructions.len());
            for (k, c) in s.constructions.iter().enumerate() {
                match constructions.binary_search_by(|t| t.id.as_str().cmp(&c.genre)) {
                    Ok(i) if c.niveau < constructions[i].niveaux => posees.push(ConstructionInitiale {
                        genre: IdConstruction(i as u16),
                        position: position(c.zone, c.x, c.y),
                        cap: cap_scenario(c.cap),
                        niveau: c.niveau,
                    }),
                    Ok(i) => erreurs.ajouter(
                        &lu.chemin,
                        format!(
                            "constructions[{k}] : niveau {} pour « {} », qui a {} niveau(x)",
                            c.niveau, c.genre, constructions[i].niveaux
                        ),
                    ),
                    Err(_) => {
                        erreurs.ajouter(&lu.chemin, format!("constructions[{k}] : aucune construction « {} »", c.genre))
                    }
                }
            }
            let mut stocks_lieux: Vec<StocksLieux> = Vec::with_capacity(s.stocks_lieux.len());
            for (k, x) in s.stocks_lieux.iter().enumerate() {
                let Some(categorie) = beta1_common::lieux::CATEGORIES.iter().position(|c| *c == x.categorie) else {
                    continue;
                };
                let champ = format!("stocks_lieux[{k}].stocks");
                let stocks: Vec<(IdRessource, f32)> = x
                    .stocks
                    .iter()
                    .filter_map(|(r, &q)| ressource(r, &champ, &lu.chemin, &mut erreurs).map(|y| (y, q as f32)))
                    .collect();
                stocks_lieux.push(StocksLieux { categorie: categorie as u8, rayon: x.rayon as f32, stocks });
            }
            stocks_lieux.sort_by_key(|x| x.categorie);
            let mut sc = compiler_scenario(id, s, IdZombie(z as u16), groupes);
            sc.formations = posees_formations;
            sc.aeronefs = places;
            sc.navires = flotte;
            sc.depots = depots;
            sc.constructions = posees;
            sc.stocks_lieux = stocks_lieux;
            for (k, x) in s.snle.iter().enumerate() {
                let missile = bombes
                    .binary_search_by(|b| b.id.as_str().cmp(&x.missile))
                    .ok()
                    .filter(|&i| bombes[i].nucleaire.as_ref().is_some_and(|n| n.balistique.is_some()));
                match missile {
                    Some(i) => {
                        sc.snle.push(SnleInitial { nom: x.nom.clone(), missile: IdBombe(i as u16), nombre: x.nombre })
                    }
                    None => erreurs
                        .ajouter(&lu.chemin, format!("snle[{k}] : « {} » n'est pas un missile balistique", x.missile)),
                }
            }
            if sc.snle.len() > beta1_common::catalogue::MAX_SNLE {
                erreurs.ajouter(&lu.chemin, "plus de 8 SNLE");
            }
            scenarios.push(sc);
        }
    }
    if zombies.len() > u16::MAX as usize {
        erreurs.ajouter(racine, "plus de 65 535 types de zombies");
    }
    let mut affichage = compiler_styles(&objets, racine, &mut erreurs);
    let charges_ponts;
    (affichage.grands_ouvrages, charges_ponts) = compiler_grands_ouvrages(&objets, &mut erreurs);
    let surcharges_marees = compiler_surcharges_marees(&objets, &mut erreurs);
    if !erreurs.vide() {
        return Err(erreurs);
    }
    let contenu = Contenu {
        mods: ordre.iter().map(|m| (m.manifeste.id.clone(), m.manifeste.version.clone())).collect(),
        ressources,
        emballages,
        zombies,
        scenarios,
        itineraires,
        armes,
        bombes,
        combustibles,
        ouvrages,
        unites,
        aeronefs,
        navires,
        constructions,
        plans,
        surcharges_marees,
        charges_ponts,
        regiments,
        formations,
        sante,
        textes,
    };
    assembler(contenu, affichage, &objets, racine)
}

/// Catalogue des données compilées. Ce que la validation laisse passer, le décodage du client
/// l'accepte : sinon, c'est un défaut du serveur.
fn assembler(
    contenu: Contenu,
    affichage: aff::Contenu,
    objets: &BTreeMap<(&'static str, String), Lu>,
    racine: &Path,
) -> Result<Catalogue, Erreurs> {
    match (beta1_common::catalogue::Catalogue::new(contenu), Affichage::new(affichage)) {
        (Ok(d), Ok(affichage)) => Ok(Catalogue { rayons_depots: rayons_depots(objets, &d), donnees: d, affichage }),
        (d, a) => {
            let mut erreurs = Erreurs::default();
            for (refus, quoi) in [(d.is_err(), "catalogue"), (a.is_err(), "affichage")] {
                if refus {
                    erreurs
                        .ajouter(racine, format!("{quoi} refusé par le décodeur de beta1-common (défaut du serveur)"));
                }
            }
            Err(erreurs)
        }
    }
}

/// Navires du scénario qui portent plus que leur capacité au catalogue (soldats, véhicules,
/// engins) : une erreur par navire et par dépassement.
fn surcharges_navires(
    flotte: &[NavireInitial],
    noms: &[&str],
    groupes: &[GroupeInitial],
    posees: &[FormationInitiale],
    navires: &[TypeNavire],
    unites: &[TypeUnite],
    formations: &[TypeFormation],
) -> Vec<String> {
    // (à pied, véhicules) d'une liste de membres, puis de chaque modèle avec ses subordonnées,
    // du plus petit échelon au plus grand.
    let compter = |membres: &[IdUnite]| {
        let v = membres.iter().filter(|m| unites.get(m.0 as usize).is_some_and(|u| u.vehicule.is_some())).count();
        (membres.len() - v, v)
    };
    let mut effectifs: Vec<(usize, usize)> = formations.iter().map(|f| compter(&f.membres)).collect();
    for e in Echelon::TOUS {
        for (k, f) in formations.iter().enumerate().filter(|(_, f)| f.echelon == e) {
            for x in &f.elements {
                let (a, v) = effectifs[x.modele.0 as usize];
                effectifs[k].0 += a * usize::from(x.nombre);
                effectifs[k].1 += v * usize::from(x.nombre);
            }
        }
    }
    let mut charges = vec![(0usize, 0usize, 0usize); flotte.len()];
    let a_bord = groupes
        .iter()
        .map(|g| (g.navire, compter(&g.membres)))
        .chain(posees.iter().map(|f| (f.navire, effectifs[f.modele.0 as usize])));
    for (navire, (a, v)) in a_bord {
        if let Some(c) = navire.and_then(|n| charges.get_mut(usize::from(n))) {
            c.0 += a;
            c.1 += v;
        }
    }
    for n in flotte {
        if let Some(c) = n.porteur.and_then(|p| charges.get_mut(usize::from(p))) {
            c.2 += 1;
        }
    }
    let mut erreurs = Vec::new();
    for (k, (n, (a, v, e))) in flotte.iter().zip(charges).enumerate() {
        let Some(t) = navires.get(n.genre.0 as usize) else { continue };
        let nom = noms.get(k).copied().unwrap_or_default();
        for (quoi, porte, place) in
            [("à pied", a, t.passagers), ("véhicules", v, t.vehicules), ("engins", e, t.embarcations)]
        {
            if porte > usize::from(place) {
                erreurs.push(format!("navires[{k}] « {nom} » ({}) : {porte} {quoi} à bord, {place} places", t.id));
            }
        }
    }
    erreurs
}

/// Modèles de formation (D-01), triés par identifiant : membres et subordonnées résolus ;
/// subordonnées d'un échelon plus petit, effectif borné ([`MAX_EFFECTIF_FORMATION`]).
fn compiler_formations(
    objets: &BTreeMap<(&'static str, String), Lu>,
    unites: &[TypeUnite],
    erreurs: &mut Erreurs,
) -> Vec<TypeFormation> {
    let lus: Vec<(&String, &objets::Formation, &Path)> = objets
        .iter()
        .filter_map(|((_, id), lu)| match &lu.objet {
            Objet::Formation(f) => Some((id, f, lu.chemin.as_path())),
            _ => None,
        })
        .collect();
    let echelon = |e: objets::Echelon| match e {
        objets::Echelon::Equipe => Echelon::Equipe,
        objets::Echelon::Groupe => Echelon::Groupe,
        objets::Echelon::Section => Echelon::Section,
        objets::Echelon::Compagnie => Echelon::Compagnie,
        objets::Echelon::Regiment => Echelon::Regiment,
    };
    let mut formations = Vec::with_capacity(lus.len());
    for (id, f, chemin) in &lus {
        let mut membres = Vec::with_capacity(f.membres.len());
        for m in &f.membres {
            match unites.binary_search_by(|u| u.id.as_str().cmp(m)) {
                Ok(i) => membres.push(IdUnite(i as u16)),
                Err(_) => erreurs.ajouter(chemin, format!("membres : aucune unité « {m} »")),
            }
        }
        let mut elements = Vec::with_capacity(f.subordonnees.len());
        for (k, x) in f.subordonnees.iter().enumerate() {
            match lus.binary_search_by(|(i, ..)| i.as_str().cmp(&x.formation)) {
                Ok(i) if echelon(lus[i].1.echelon) < echelon(f.echelon) => {
                    elements.push(ElementFormation { modele: IdFormation(i as u16), nombre: x.nombre })
                }
                Ok(_) => erreurs.ajouter(
                    chemin,
                    format!("subordonnees[{k}] : « {} » n'est pas d'un échelon plus petit", x.formation),
                ),
                Err(_) => erreurs.ajouter(chemin, format!("subordonnees[{k}] : aucune formation « {} »", x.formation)),
            }
        }
        formations.push(TypeFormation {
            id: (*id).clone(),
            echelon: echelon(f.echelon),
            membres,
            elements,
            ecart: f.ecart as f32,
            numerotee: f.numerotee,
        });
    }
    // Effectifs, du plus petit échelon au plus grand.
    let mut effectifs = vec![0u64; formations.len()];
    for e in Echelon::TOUS {
        for k in 0..formations.len() {
            if formations[k].echelon != e {
                continue;
            }
            let f = &formations[k];
            let n = f.membres.len() as u64
                + f.elements.iter().map(|x| effectifs[x.modele.0 as usize] * u64::from(x.nombre)).sum::<u64>();
            if n > u64::from(MAX_EFFECTIF_FORMATION) {
                erreurs.ajouter(lus[k].2, format!("effectif de {n} unités, plus de {MAX_EFFECTIF_FORMATION}"));
            }
            effectifs[k] = n.min(u64::from(MAX_EFFECTIF_FORMATION) + 1);
        }
    }
    formations
}

/// Rayon des dépôts bâtis, par type de construction ([`Catalogue::rayon_depot`]).
fn rayons_depots(
    objets: &BTreeMap<(&'static str, String), Lu>,
    donnees: &beta1_common::catalogue::Catalogue,
) -> BTreeMap<IdConstruction, f32> {
    let rayon = |id: &str, lu: &Lu| match &lu.objet {
        Objet::Construction(c) => Some((donnees.id_construction(id)?, c.depot.as_ref()?.rayon as f32)),
        _ => None,
    };
    objets.iter().filter_map(|((_, id), lu)| rayon(id, lu)).collect()
}

/// Chaque objet a son nom affiché ; sauf les styles, le marquage et les grands ouvrages, de
/// l'affichage : leur nom entrerait dans les textes, donc dans le hash d'état ; et les règles
/// (marée, santé).
fn verifier_textes(objets: &BTreeMap<(&'static str, String), Lu>, cles: &BTreeSet<String>, erreurs: &mut Erreurs) {
    for ((genre, id), lu) in objets {
        if matches!(*genre, "style" | "marquage" | "grand_ouvrage" | "surcharge_maree" | "sante" | "emballages") {
            continue;
        }
        let cle = format!("{genre}-{id}");
        if !cles.contains(&cle) {
            erreurs.ajouter(&lu.chemin, format!("texte « {cle} » absent des fichiers {LOCALES}/{LANGUE}/*.ftl"));
        }
    }
}

/// Ressource par identifiant ; une erreur sur le fichier sinon.
fn id_ressource(
    ressources: &[TypeRessource],
    nom: &str,
    champ: &str,
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<IdRessource> {
    match ressources.binary_search_by(|x| x.id.as_str().cmp(nom)) {
        Ok(i) => Some(IdRessource(i as u16)),
        Err(_) => {
            erreurs.ajouter(chemin, format!("{champ} « {nom} » : aucune ressource de ce nom"));
            None
        }
    }
}

/// Règles de santé : un objet `sante` au plus ; sans lui, la santé n'est pas simulée.
fn compiler_sante(
    objets: &BTreeMap<(&'static str, String), Lu>,
    ressources: &[TypeRessource],
    racine: &Path,
    erreurs: &mut Erreurs,
) -> Option<ReglesSante> {
    let mut sante = None;
    let mut objets_sante = 0;
    for lu in objets.values() {
        let Objet::Sante(x) = &lu.objet else { continue };
        objets_sante += 1;
        let r = &x.ressources;
        let mut ids = Vec::new();
        for (nom, valeur) in [
            ("ration", &r.ration),
            ("eau", &r.eau),
            ("medicaments", &r.medicaments),
            ("materiel", &r.materiel),
            ("vetements", &r.vetements),
            ("couvertures", &r.couvertures),
            ("corps", &r.corps),
        ] {
            ids.extend(id_ressource(ressources, valeur, &format!("ressources.{nom}"), &lu.chemin, erreurs));
        }
        if let [ration, eau, medicaments, materiel, vetements, couvertures, corps] = ids[..] {
            let base = ReglesSante {
                ration,
                eau,
                medicaments,
                materiel,
                vetements,
                couvertures,
                corps,
                ..ReglesSante::uniformes(ration, 0.0)
            };
            sante = Some(x.parametres.regles(base));
        }
    }
    if objets_sante > 1 {
        erreurs.ajouter(racine, format!("{objets_sante} objets « sante » : un seul au plus"));
    }
    sante
}

/// Le plein de chaque soldat (munitions et provisions) tient dans son inventaire (D-05).
fn verifier_inventaires(
    objets: &BTreeMap<(&'static str, String), Lu>,
    unites: &[TypeUnite],
    (ressources, armes, sante): (&[TypeRessource], &[TypeArme], Option<&ReglesSante>),
    erreurs: &mut Erreurs,
) {
    for u in unites {
        let Some(i) = &u.inventaire else { continue };
        let (plein, place) = (u.charge(ressources, armes, sante, &i.provisions), i.place());
        if !plein.tient_dans(place)
            && let Some(lu) = objets.get(&("unite", u.id.clone()))
        {
            erreurs.ajouter(
                &lu.chemin,
                format!(
                    "inventaire : le plein fait {:.1} kg et {:.1} L, pour {:.1} kg et {:.1} L au plus",
                    plein.masse, plein.volume, place.masse, place.volume
                ),
            );
        }
    }
}

/// Emballages (D-05) : un objet `emballages` au plus ; sans lui, rien ne s'emballe.
fn compiler_emballages(
    objets: &BTreeMap<(&'static str, String), Lu>,
    ressources: &[TypeRessource],
    racine: &Path,
    erreurs: &mut Erreurs,
) -> Option<Emballages> {
    let mut trouves = objets.values().filter_map(|lu| match &lu.objet {
        Objet::Emballages(e) => Some((e, &lu.chemin)),
        _ => None,
    });
    let (e, chemin) = trouves.next()?;
    if trouves.next().is_some() {
        erreurs.ajouter(racine, "plusieurs objets « emballages » : un seul au plus");
    }
    let mut compiler = |nom: &str, x: &objets::Emballage| {
        let id = |v: &String| id_ressource(ressources, v, &format!("{nom}.contenant"), chemin, erreurs);
        x.compiler(x.contenant.as_ref().and_then(id))
    };
    let (caisse, palette) = (compiler("caisse", &e.caisse), compiler("palette", &e.palette));
    let conteneur = e
        .conteneur
        .as_ref()
        .and_then(|x| Some(x.compiler(id_ressource(ressources, &x.vide, "conteneur.vide", chemin, erreurs)?)));
    Some(Emballages { caisse, palette, conteneur })
}

/// Styles régionaux (B-02) : `defaut` obligatoire, chaque département dans un seul style.
fn compiler_styles(
    objets: &BTreeMap<(&'static str, String), Lu>,
    racine: &Path,
    erreurs: &mut Erreurs,
) -> aff::Contenu {
    let mut styles = Vec::new();
    let mut vus: BTreeMap<&str, &str> = BTreeMap::new();
    for ((_, id), lu) in objets {
        let Objet::Style(s) = &lu.objet else { continue };
        if (id == aff::DEFAUT) != s.departements.is_empty() {
            erreurs.ajouter(
                &lu.chemin,
                format!("le style « {} » seul ne cite aucun département ; les autres en citent", aff::DEFAUT),
            );
        }
        for d in &s.departements {
            if let Some(autre) = vus.insert(d, id) {
                erreurs.ajouter(&lu.chemin, format!("département {d} déjà dans le style « {autre} »"));
            }
        }
        let teintes = |l: &objets::Teintes| l.iter().filter_map(|t| objets::teinte(t)).collect::<Vec<_>>();
        let mut departements = s.departements.clone();
        departements.sort();
        departements.dedup();
        styles.push(aff::Style {
            id: id.clone(),
            departements,
            murs: s.murs.listes().map(|(_, l)| teintes(l)),
            toits: s.toits.listes().map(|(_, l)| teintes(l)),
            facade: s.facade.compiler(),
            habitat: s.habitat.compiler(),
        });
    }
    if !styles.iter().any(|s| s.id == aff::DEFAUT) {
        erreurs.ajouter(racine, format!("style « {} » absent (styles/{}.toml)", aff::DEFAUT, aff::DEFAUT));
    }
    // Modèles 3D des unités, aéronefs, navires, constructions, ressources et armes : triés par (genre,
    // identifiant), comme la table.
    let mut modeles = Vec::new();
    for ((_, id), lu) in objets {
        let (genre, modele) = match &lu.objet {
            Objet::Unite(u) => (aff::GenreModele::Unite, &u.modele),
            Objet::Aeronef(a) => (aff::GenreModele::Aeronef, &a.modele),
            Objet::Navire(n) => (aff::GenreModele::Navire, &n.modele),
            Objet::Construction(c) => (aff::GenreModele::Construction, &c.modele),
            Objet::Ressource(r) => (aff::GenreModele::Ressource, &r.modele),
            Objet::Arme(a) => (aff::GenreModele::Arme, &a.modele),
            _ => continue,
        };
        if let Some(m) = modele {
            modeles.push(aff::Modele { genre, id: id.clone(), modele: m.clone() });
        }
    }
    modeles.sort_by(|a, b| (a.genre, &a.id).cmp(&(b.genre, &b.id)));
    // Marquage des routes (C-09) : un objet au plus ; sans lui, les valeurs de P-28.
    let mut marquage = aff::Marquage::default();
    let mut vus = 0;
    for lu in objets.values() {
        let Objet::Marquage(m) = &lu.objet else { continue };
        vus += 1;
        if vus > 1 {
            erreurs.ajouter(&lu.chemin, "marquage : un seul objet de ce genre");
        }
        marquage = m.compiler();
    }
    aff::Contenu { styles, modeles, marquage, grands_ouvrages: Vec::new() }
}

/// Grands ouvrages (C-09), dans l'ordre des identifiants, et les charges limites qu'ils donnent
/// (B-03), par pont croissant ; un pont n'est que dans un ouvrage.
fn compiler_grands_ouvrages(
    objets: &BTreeMap<(&'static str, String), Lu>,
    erreurs: &mut Erreurs,
) -> (Vec<aff::grands_ouvrages::GrandOuvrage>, Vec<ChargePont>) {
    let mut deja: BTreeMap<u64, &String> = BTreeMap::new();
    let (mut ouvrages, mut charges) = (Vec::new(), Vec::new());
    for ((_, id), lu) in objets {
        let Objet::GrandOuvrage(o) = &lu.objet else { continue };
        for &pont in &o.ponts {
            if let Some(autre) = deja.insert(pont, id) {
                erreurs.ajouter(&lu.chemin, format!("pont {pont} déjà dans « {autre} »"));
            }
            charges.extend(o.charge.map(|charge_t| ChargePont { pont, charge_t }));
        }
        ouvrages.push(o.compiler(id));
    }
    charges.sort_unstable_by_key(|c| c.pont);
    (ouvrages, charges)
}

/// Liste les fichiers d'un mod (chemins relatifs), sauf `mod.toml` ; refuse ce qui n'a rien à y faire.
fn parcourir(racine: &Path, dossier: &Path, sortie: &mut Vec<PathBuf>, erreurs: &mut Erreurs) {
    let entrees = match std::fs::read_dir(dossier) {
        Ok(e) => e,
        Err(e) => {
            erreurs.ajouter(dossier, format!("lecture impossible : {e}"));
            return;
        }
    };
    for entree in entrees.flatten() {
        let chemin = entree.path();
        let Ok(relatif) = chemin.strip_prefix(racine).map(Path::to_path_buf) else { continue };
        if chemin.is_dir() {
            parcourir(racine, &chemin, sortie, erreurs);
            continue;
        }
        let ext = chemin.extension().and_then(|e| e.to_str()).unwrap_or("");
        let dans_locales = relatif.starts_with(Path::new(LOCALES).join(LANGUE));
        match ext {
            _ if relatif == Path::new("mod.toml") => {}
            "md" => {}
            "ftl" if dans_locales => sortie.push(relatif),
            "toml" if !relatif.starts_with(LOCALES) => sortie.push(relatif),
            _ => erreurs.ajouter(&chemin, "fichier inattendu dans un mod"),
        }
    }
}

/// Vérifie la syntaxe d'un fichier Fluent et rend ses clés de messages.
fn lire_fluent(chemin: &Path, source: String, erreurs: &mut Erreurs) -> Vec<String> {
    let ressource = match fluent_syntax::parser::parse(source) {
        Ok(r) => r,
        Err((_, fautes)) => {
            for f in fautes {
                erreurs.ajouter(chemin, format!("Fluent, octets {:?} : {:?}", f.pos, f.kind));
            }
            return Vec::new();
        }
    };
    ressource
        .body
        .into_iter()
        .filter_map(|e| match e {
            Entry::Message(m) => Some(m.id.name),
            _ => None,
        })
        .collect()
}

/// Secondes en ticks ; refuse ce qui ne tombe pas sur un tick.
fn ticks(champ: &str, secondes: f64, erreurs: &mut Vec<String>) -> u32 {
    let t = secondes * f64::from(TICKS_PER_SECOND);
    let arrondi = t.round();
    if (t - arrondi).abs() > 1e-6 {
        erreurs.push(format!("{champ} = {secondes} s ne tombe pas sur un tick (multiple de 1/{TICKS_PER_SECOND} s)"));
    }
    arrondi as u32
}

fn compiler_zombie(id: &str, z: &objets::Zombie) -> Result<TypeZombie, Vec<String>> {
    let mut e = Vec::new();
    let t = TypeZombie {
        id: id.to_owned(),
        vitesse_errance: z.vitesse_errance as f32,
        vitesse_course: z.vitesse_course as f32,
        ecart_vitesse: z.ecart_vitesse as f32,
        ecart_direction: z.ecart_direction as f32,
        facteur_eau: z.facteur_eau as f32,
        periode_cap: ticks("periode_cap", z.periode_cap, &mut e),
        cos_demi_cone: (z.cone_vision / 2.0).to_radians().cos() as f32,
        portee_vue: z.portee_vue as f32,
        rayon_odorat: z.rayon_odorat as f32,
        perception_errance: ticks("perception_errance", z.perception_errance, &mut e),
        perception_chasse: ticks("perception_chasse", z.perception_chasse, &mut e),
        memoire_proie: ticks("memoire_proie", z.memoire_proie, &mut e),
        rayon_relais: z.rayon_relais as f32,
        fraicheur_alerte: ticks("fraicheur_alerte", z.fraicheur_alerte, &mut e),
        rayon_fumee: z.rayon_fumee as f32,
        duree_attirance: ticks("duree_attirance", z.duree_attirance, &mut e),
        rayon_contact: z.rayon_contact as f32,
        delai_zombification: ticks("delai_zombification", z.delai_zombification, &mut e),
        duree_brulure: ticks("duree_brulure", z.duree_brulure, &mut e),
        souffle_letal: z.souffle_letal as f32,
        morsure_interieur: z.morsure_interieur as f32,
        coups: z.coups as f32,
    };
    if z.vitesse_course < z.vitesse_errance {
        e.push("vitesse_course inférieure à vitesse_errance".to_owned());
    }
    if e.is_empty() { Ok(t) } else { Err(e) }
}

fn compiler_itineraire(id: &str, i: &objets::Itineraire) -> ClasseItineraire {
    let v = &i.vitesses;
    let kmh = |x: f64| x.round() as u16;
    ClasseItineraire {
        id: id.to_owned(),
        masse_t: i.gabarit.masse.ceil() as u16,
        largeur_dm: (i.gabarit.largeur * 10.0).round() as u16,
        hauteur_dm: (i.gabarit.hauteur * 10.0).round() as u16,
        chenille: i.chenille,
        vmax: [v.autoroute, v.deux_chaussees, v.une_chaussee, v.bretelle, v.rond_point, v.empierree, v.chemin].map(kmh),
    }
}

/// Position du scénario : coordonnées projetées (m) en tile + position locale centrée.
fn position(zone: objets::ZoneProjection, x: f64, y: f64) -> Pos {
    let (ix, iy) = ((x / 1000.0).floor(), (y / 1000.0).floor());
    let local = [(x - ix * 1000.0 - 500.0) as f32, (y - iy * 1000.0 - 500.0) as f32];
    // Bornes déjà vérifiées : la zone et x sont valides.
    let tile = TileId::from_zone(zone.indice(), ix as i32, iy as i32).unwrap_or(TileId { ix: 0, iy: 0 });
    Pos { tile, local }.normalized()
}

/// Coordonnées du scénario d'une position : (indice de la zone, m vers l'est, m vers le nord),
/// pour désigner un objet dans un message.
pub fn lieu_de(p: Pos) -> (u8, f64, f64) {
    (
        p.tile.zone(),
        (f64::from(p.tile.zone_ix()) + 0.5) * 1000.0 + f64::from(p.local[0]),
        (f64::from(p.tile.iy) + 0.5) * 1000.0 + f64::from(p.local[1]),
    )
}

/// Gabarit d'avion du catalogue.
fn gabarit(g: objets::GabaritAvion) -> Gabarit {
    match g {
        objets::GabaritAvion::Chasseur => Gabarit::Chasseur,
        objets::GabaritAvion::GrosPorteur => Gabarit::GrosPorteur,
    }
}

/// Surcharges de marée (A-11), dans l'ordre des identifiants : une tile surchargée une seule
/// fois, jamais source d'elle-même.
fn compiler_surcharges_marees(
    objets: &BTreeMap<(&'static str, String), Lu>,
    erreurs: &mut Erreurs,
) -> Vec<SurchargeMaree> {
    let mut deja: BTreeMap<TileId, String> = BTreeMap::new();
    let mut sortie = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::SurchargeMaree(s) = &lu.objet else { continue };
        let Some(source) = TileId::from_zone(s.source.zone.indice(), s.source.x, s.source.y) else {
            erreurs.ajouter(&lu.chemin, "source : tile hors de la zone");
            continue;
        };
        let tiles = tiles_de(&s.tiles);
        if tiles.contains(&source) {
            erreurs.ajouter(&lu.chemin, "la source est parmi les tiles surchargées");
        }
        for t in &tiles {
            if let Some(autre) = deja.insert(*t, id.clone()) {
                erreurs.ajouter(&lu.chemin, format!("tile ({}, {}) déjà surchargée par « {autre} »", t.ix, t.iy));
            }
        }
        sortie.push(SurchargeMaree { id: id.clone(), source, tiles });
    }
    sortie
}

/// Tiles de rectangles, triées, sans doublon.
fn tiles_de(rectangles: &[objets::Rectangle]) -> Vec<TileId> {
    let mut tiles = std::collections::BTreeSet::new();
    for r in rectangles {
        for x in r.x[0]..=r.x[1] {
            for y in r.y[0]..=r.y[1] {
                // Bornes déjà vérifiées : la zone et x sont valides.
                if let Some(t) = TileId::from_zone(r.zone.indice(), x, y) {
                    tiles.insert(t);
                }
            }
        }
    }
    tiles.into_iter().collect()
}

fn compiler_scenario(id: &str, s: &objets::Scenario, type_zombie: IdZombie, groupes: Vec<GroupeInitial>) -> Scenario {
    let mut zones: Vec<u8> = s.zones_peuplees.iter().map(|z| z.indice()).collect();
    zones.sort_unstable();
    zones.dedup();
    Scenario {
        id: id.to_owned(),
        graine: s.graine as u64,
        densite_zombies: s.densite_zombies as f32,
        type_zombie,
        zones_peuplees: zones,
        tiles_actives: tiles_de(&s.tiles_actives),
        sans_zombie: tiles_de(&s.sans_zombie),
        groupes,
        formations: Vec::new(),
        aeronefs: Vec::new(),
        navires: Vec::new(),
        depots: Vec::new(),
        constructions: Vec::new(),
        stocks_lieux: Vec::new(),
        snle: Vec::new(),
    }
}

/// JSON Schemas des fichiers de mods, versionnés dans `schema/` (E-02) : (nom du fichier, contenu).
pub fn schemas() -> Vec<(&'static str, String)> {
    let json = |s: schemars::Schema| {
        let mut t = serde_json::to_string_pretty(&s).unwrap_or_default();
        t.push('\n');
        t
    };
    vec![
        ("mod.schema.json", json(schemars::schema_for!(mods::Manifeste))),
        ("objet.schema.json", json(schemars::schema_for!(Objet))),
    ]
}

/// Insère le catalogue dans l'`App` ; il a été chargé et validé avant.
pub struct CataloguePlugin(pub Catalogue);

impl Plugin for CataloguePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(self.0.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_exacts() {
        let mut e = Vec::new();
        assert_eq!(ticks("x", 0.25, &mut e), 5);
        assert_eq!(ticks("x", 60.0, &mut e), 1200);
        assert!(e.is_empty());
        ticks("x", 0.01, &mut e);
        assert_eq!(e.len(), 1);
    }
}
