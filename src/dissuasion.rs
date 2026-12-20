//! Dissuasion (G-05, H-04) : vote des joueurs, CTM de Rosnay, tirs de M51.
//!
//! Une action irréversible ne s'ordonne pas, elle se **demande** ([`Requete::Demander`]) : la
//! demande ouvre un **vote** des joueurs connectés, une voix par adresse IP (la dernière compte),
//! [`DUREE_VOTE`] au plus, clos plus tôt quand toutes les adresses connectées ont voté. La
//! majorité des voix exprimées l'emporte, avec au moins une voix pour ; l'égalité refuse. Le
//! demandeur vote pour. Comme un changement soumis à l'approbation de plusieurs relecteurs : le
//! serveur garde la demande, compte les approbations, et n'exécute qu'une fois le seuil atteint.
//!
//! - **Frappe nucléaire** d'un avion qui porte un ASMP-A : acquise, l'avion reçoit l'ordre de
//!   frapper le point ([`FrappeAutorisee`]) ; il décolle, tire à portée et rentre. Aucun autre
//!   ordre ne le fait tirer : un ordre de frappe ordinaire est refusé à un avion armé ainsi.
//! - **Tir de M51** d'un SNLE (invisible, en patrouille) : une cible par tête (MIRV). Il faut le
//!   CTM (lieu de catégorie `ctm`) tenu, à la demande comme au vote acquis : une garnison du génie
//!   dans son emprise et du carburant pour ses groupes électrogènes aux dépôts de l'emprise (pris
//!   par la transmission). Acquis, l'ordre est transmis, puis le missile vole un temps fixe ; les
//!   têtes arrivent à l'écart du catalogue. Tout est fixé au vote : les tirs nucléaires partent
//!   aussitôt ([`crate::explosions`]), chacun à son tick ; un tir ordonné part même si le CTM tombe.
//!
//! Les votes ne sont pas sauvés : une reprise les perd (les adresses ne sont gardées que le temps
//! du vote). Les missiles et les tirs en cours le sont.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{ArmeNucleaire, IdBombe};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Demande, EtatDissuasion, EtatVote, RefusDemande, TirBalistiqueVue};

use crate::aeronefs::{Aeronef, Emport};
use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::explosions::Tir;
use crate::logistique::Depot;
use crate::unites::{ABord, Mobile, Unite};
use crate::zombies::DT;

/// Durée d'un vote (s, H-04).
pub const DUREE_VOTE: f32 = 120.0;
/// Durée où un vote clos reste montré (s).
const MONTRE: f32 = 30.0;
/// Votes ouverts au plus à la fois.
pub const VOTES_OUVERTS: usize = 4;
/// Numéro du demandeur du carburant du CTM à la logistique (aucune unité ne l'a).
pub const DEMANDEUR_CTM: u32 = u32::MAX;
/// Période de la mise à jour de l'état du CTM (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);

/// Ce qu'un joueur envoie hors des ordres.
#[derive(Debug, Clone, PartialEq)]
pub enum Requete {
    /// Une demande soumise au vote.
    Demander(Demande),
    /// Une voix.
    Voter {
        /// Numéro du vote.
        vote: u32,
        /// Pour ou contre.
        pour: bool,
    },
}

/// Une requête reçue (phase Entrees), avec la connexion et l'adresse de son auteur.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct RequeteRecue {
    /// Connexion de l'auteur (pour lui répondre).
    pub origine: u64,
    /// Adresse IP de l'auteur : son identité de votant.
    pub ip: String,
    /// La requête.
    pub requete: Requete,
}

/// Réponse à une demande, pour son seul auteur.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct ReponseDemande {
    /// Connexion de l'auteur.
    pub origine: u64,
    /// Numéro du vote ouvert, ou raison du refus.
    pub reponse: Result<u32, RefusDemande>,
}

/// Frappe nucléaire acquise : l'avion `avion` frappe `cible` (le plugin des aéronefs la donne).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct FrappeAutorisee {
    /// Numéro de l'avion.
    pub avion: u32,
    /// Point visé.
    pub cible: Pos,
}

/// Adresses des joueurs connectés : les votants possibles ([`Connectes`]).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Votants(pub BTreeSet<String>);

/// Les adresses des joueurs connectés ont changé (phase Entrees, le réseau l'écrit avant
/// [`RequetesLues`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Connectes(pub BTreeSet<String>);

/// Un vote.
#[derive(Debug, Clone, PartialEq)]
pub struct Vote {
    /// Numéro.
    pub numero: u32,
    /// Ce qu'il décide.
    pub demande: Demande,
    /// Tick de sa fin, ou de sa clôture.
    pub fin: u64,
    /// Voix, par adresse.
    pub voix: BTreeMap<String, bool>,
    /// Où il en est.
    pub etat: EtatVote,
}

impl Vote {
    /// Voix pour et contre.
    pub fn compte(&self) -> (u16, u16) {
        let pour = self.voix.values().filter(|&&p| p).count();
        (pour as u16, (self.voix.len() - pour) as u16)
    }
}

/// Votes en cours et récents.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Votes {
    /// Votes, par numéro croissant.
    pub liste: Vec<Vote>,
    /// Numéro du prochain.
    pub prochain: u32,
    /// Change à chaque changement (le réseau le suit).
    pub version: u64,
}

/// Un tir de missile balistique en cours.
#[derive(Debug, Clone, PartialEq)]
pub struct TirBalistique {
    /// SNLE (rang dans le scénario).
    pub snle: u8,
    /// Cibles, une par tête.
    pub cibles: Vec<Pos>,
    /// Tick du lancement (fin de la transmission).
    pub depart: u64,
    /// Tick de l'explosion de la première tête.
    pub arrivee: u64,
    /// Écart entre deux têtes (ticks).
    pub ecart: u64,
}

/// État de la dissuasion : missiles des SNLE, tirs en cours (sauvés), et le CTM (relu).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Dissuasion {
    /// Missiles à bord de chaque SNLE du scénario.
    pub missiles: Vec<u16>,
    /// Tirs en cours.
    pub tirs: Vec<TirBalistique>,
    /// Position du CTM, s'il est dans les données.
    pub ctm: Option<Pos>,
    /// Garnison dans son emprise, à la dernière mise à jour.
    pub garnison: u16,
    /// Carburant aux dépôts de son emprise, à la dernière mise à jour.
    pub carburant: f32,
    /// Change à chaque changement (le réseau le suit).
    pub version: u64,
}

impl Dissuasion {
    /// Empreinte des missiles et des tirs en cours, pour le hash d'état.
    pub fn empreinte(&self, h: u64) -> u64 {
        let missiles = self.missiles.iter().fold(0, |a, &m| a * 131 + u64::from(m));
        let h = beta1_common::rng::hash3(h, missiles, self.tirs.len() as u64);
        self.tirs.iter().fold(h, |h, t| beta1_common::rng::hash3(h, t.depart, t.arrivee ^ u64::from(t.snle) << 56))
    }

    /// Ce que l'instantané en garde : les missiles et les tirs en cours (pas les votes).
    pub fn sauvee(&self) -> DissuasionSauvee {
        DissuasionSauvee { missiles: self.missiles.clone(), tirs: self.tirs.clone() }
    }

    /// Reprend ce que l'instantané en a gardé.
    pub fn reprendre(&mut self, s: &DissuasionSauvee) {
        self.missiles = s.missiles.clone();
        self.tirs = s.tirs.clone();
    }

    /// Ce que le client en voit.
    pub fn vue(&self) -> EtatDissuasion {
        EtatDissuasion {
            ctm: self.ctm,
            garnison: self.garnison,
            carburant: self.carburant,
            missiles: self.missiles.clone(),
            tirs: self
                .tirs
                .iter()
                .map(|t| TirBalistiqueVue {
                    snle: t.snle,
                    cibles: t.cibles.clone(),
                    depart: t.depart,
                    arrivee: t.arrivee,
                })
                .collect(),
        }
    }
}

/// Ensemble des systèmes de la dissuasion : les tirs nucléaires qu'ils lancent sont lus après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tirs;

/// Plugin de la dissuasion.
pub struct DissuasionPlugin;

impl Plugin for DissuasionPlugin {
    fn build(&self, app: &mut App) {
        let scenario = app.world().get_resource::<ScenarioEnCours>().and_then(|s| s.0.clone());
        let missiles: Vec<u16> =
            scenario.as_ref().map(|s| s.snle.iter().map(|x| x.nombre).collect()).unwrap_or_default();
        // Le CTM : le premier lieu de sa catégorie.
        let racine =
            app.world().get_resource::<crate::tiles::Donnees>().and_then(|d| d.0.clone()).map(|p| p.racine.clone());
        let categorie = beta1_common::lieux::CATEGORIES.iter().position(|c| *c == "ctm");
        let ctm = racine
            .and_then(|r| std::fs::read(r.join("lieux.bin")).ok())
            .and_then(|o| beta1_common::lieux::Lieux::decode(&o).ok())
            .and_then(|l| l.lieux().iter().find(|x| Some(usize::from(x.categorie)) == categorie).map(|x| x.pos));
        match ctm {
            Some(p) => info!("CTM en ({}, {})", p.tile.ix, p.tile.iy),
            None => info!("pas de CTM dans les données : pas de tir de missile balistique"),
        }
        // Version 1 dès qu'il y a quelque chose à montrer : les clients la reçoivent à la connexion.
        let version = u64::from(ctm.is_some() || !missiles.is_empty());
        app.insert_resource(Dissuasion { missiles, ctm, version, ..Default::default() })
            .init_resource::<Votes>()
            .init_resource::<Votants>()
            .add_message::<RequeteRecue>()
            .add_message::<Connectes>()
            .add_message::<ReponseDemande>()
            .add_message::<FrappeAutorisee>()
            .add_systems(
                FixedUpdate,
                (noter_votants, tenir_ctm, traiter, clore)
                    .chain()
                    .in_set(Phase::Entrees)
                    .in_set(Tirs)
                    .after(RequetesLues)
                    .after(crate::unites::ReceptionOrdres),
            )
            .add_systems(FixedUpdate, finir_tirs.in_set(Phase::Nettoyage));
    }
}

/// Les requêtes du tick sont lues (le réseau les écrit avant).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequetesLues;

/// Les votants : les adresses connectées, d'après le réseau.
fn noter_votants(mut lus: MessageReader<Connectes>, mut votants: ResMut<Votants>) {
    if let Some(c) = lus.read().last()
        && votants.0 != c.0
    {
        votants.0 = c.0.clone();
    }
}

/// Garnison et carburant du CTM, une fois par seconde.
fn tenir_ctm(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: Query<(&Unite, &Mobile), Without<ABord>>,
    depots: Query<&Depot>,
    mut d: ResMut<Dissuasion>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let Some(ctm) = d.ctm else { return };
    let Some(regles) = regles_ctm(&catalogue) else { return };
    let garnison = unites
        .iter()
        .filter(|(u, m)| regles.unites.contains(&u.genre) && m.pos.distance(ctm) <= regles.rayon)
        .count()
        .min(usize::from(u16::MAX)) as u16;
    let carburant = depots
        .iter()
        .filter(|x| x.libre && x.navire.is_none() && x.pos.distance(ctm) <= regles.rayon)
        .map(|x| x.quantite(regles.carburant))
        .sum::<f32>();
    if d.garnison != garnison || (d.carburant - carburant).abs() > 0.5 {
        d.garnison = garnison;
        d.carburant = carburant;
        d.version = tick.0;
    }
}

/// Règles du CTM : celles du premier missile balistique du catalogue.
fn regles_ctm(catalogue: &Catalogue) -> Option<&beta1_common::catalogue::ReglesCtm> {
    catalogue.bombes().iter().find_map(|b| b.nucleaire.as_ref()?.balistique.as_ref()).map(|b| &b.ctm)
}

/// Le CTM peut-il transmettre un ordre de tir de ce missile ?
fn ctm_tenu(d: &Dissuasion, n: &ArmeNucleaire) -> Result<(), RefusDemande> {
    let Some(b) = &n.balistique else { return Err(RefusDemande::SansMissile) };
    if d.ctm.is_none() {
        return Err(RefusDemande::SansCtm);
    }
    if d.garnison < b.ctm.garnison {
        return Err(RefusDemande::CtmSansGarnison);
    }
    if d.carburant < b.ctm.consommation {
        return Err(RefusDemande::CtmSansCarburant);
    }
    Ok(())
}

/// Bombe armée d'un avion (son chargement, s'il en porte) et sa charge nucléaire tirée d'avion.
fn arme_nucleaire<'a>(
    catalogue: &'a Catalogue,
    aeronefs: &Query<(&Aeronef, &Emport)>,
    avion: u32,
) -> Option<(IdBombe, &'a ArmeNucleaire)> {
    let (a, e) = aeronefs.iter().find(|(a, _)| a.numero == avion)?;
    let (b, _) = catalogue.aeronef(a.genre)?.emport(e.chargement)?;
    let n = catalogue.bombe(b)?.nucleaire.as_ref().filter(|n| n.balistique.is_none())?;
    (e.nombre > 0 && e.voulu == e.chargement).then_some((b, n))
}

/// Missile d'un SNLE du scénario et sa charge.
fn missile<'a>(catalogue: &'a Catalogue, scenario: &ScenarioEnCours, snle: u8) -> Option<(IdBombe, &'a ArmeNucleaire)> {
    let s = scenario.0.as_ref()?.snle.get(usize::from(snle))?;
    Some((s.missile, catalogue.bombe(s.missile)?.nucleaire.as_ref()?))
}

/// Traite les requêtes du tick, dans l'ordre d'arrivée : demandes (vote ouvert, ou refus) et voix.
#[allow(clippy::too_many_arguments)]
fn traiter(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    donnees: Res<crate::tiles::Donnees>,
    d: Res<Dissuasion>,
    aeronefs: Query<(&Aeronef, &Emport)>,
    mut lues: MessageReader<RequeteRecue>,
    mut votes: ResMut<Votes>,
    mut reponses: MessageWriter<ReponseDemande>,
) {
    let dans_le_monde = |p: Pos| donnees.0.as_ref().is_none_or(|x| x.national.rank(p.normalized().tile).is_some());
    for r in lues.read() {
        match &r.requete {
            Requete::Voter { vote, pour } => {
                let k = votes.liste.iter().position(|v| v.numero == *vote && v.etat == EtatVote::EnCours);
                if let Some(k) = k {
                    votes.liste[k].voix.insert(r.ip.clone(), *pour);
                    votes.version = tick.0;
                }
            }
            Requete::Demander(demande) => {
                let ouverts: Vec<Demande> =
                    votes.liste.iter().filter(|v| v.etat == EtatVote::EnCours).map(|v| v.demande.clone()).collect();
                let reponse = match demande {
                    Demande::FrappeNucleaire { avion, cible } => {
                        let deja = ouverts
                            .iter()
                            .any(|v| matches!(v, Demande::FrappeNucleaire { avion: a, .. } if a == avion));
                        if arme_nucleaire(&catalogue, &aeronefs, *avion).is_none() {
                            Err(RefusDemande::SansArme)
                        } else if !dans_le_monde(*cible) {
                            Err(RefusDemande::HorsMonde)
                        } else if deja {
                            Err(RefusDemande::DejaEnVote)
                        } else {
                            Ok(())
                        }
                    }
                    Demande::TirBalistique { snle, cibles } => {
                        let deja =
                            ouverts.iter().any(|v| matches!(v, Demande::TirBalistique { snle: s, .. } if s == snle));
                        match missile(&catalogue, &scenario, *snle) {
                            None => Err(RefusDemande::SansMissile),
                            Some(_) if d.missiles.get(usize::from(*snle)).is_none_or(|&n| n == 0) => {
                                Err(RefusDemande::SansMissile)
                            }
                            Some((_, n)) if cibles.len() != usize::from(n.tetes) => Err(RefusDemande::Cibles),
                            Some(_) if !cibles.iter().all(|c| dans_le_monde(*c)) => Err(RefusDemande::HorsMonde),
                            Some(_) if deja => Err(RefusDemande::DejaEnVote),
                            Some((_, n)) => ctm_tenu(&d, n),
                        }
                    }
                };
                let reponse = reponse.and_then(|()| {
                    if ouverts.len() >= VOTES_OUVERTS {
                        return Err(RefusDemande::TropDeVotes);
                    }
                    let numero = votes.prochain;
                    votes.prochain += 1;
                    let fin = tick.0 + (DUREE_VOTE / DT) as u64;
                    // Le demandeur vote pour.
                    let voix = BTreeMap::from([(r.ip.clone(), true)]);
                    votes.liste.push(Vote { numero, demande: demande.clone(), fin, voix, etat: EtatVote::EnCours });
                    votes.version = tick.0;
                    info!("vote {numero} ouvert : {demande:?}");
                    Ok(numero)
                });
                reponses.write(ReponseDemande { origine: r.origine, reponse });
            }
        }
    }
}

/// Clôt les votes finis, ou que toutes les adresses connectées ont votés ; donne les ordres des
/// votes acquis. Oublie les votes clos depuis [`MONTRE`].
#[allow(clippy::too_many_arguments)]
fn clore(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    votants: Res<Votants>,
    aeronefs: Query<(&Aeronef, &Emport)>,
    mut votes: ResMut<Votes>,
    mut d: ResMut<Dissuasion>,
    mut frappes: MessageWriter<FrappeAutorisee>,
    mut tirs: MessageWriter<Tir>,
    mut demandes: MessageWriter<crate::logistique::Demande>,
) {
    let garde = (MONTRE / DT) as u64;
    let avant = votes.liste.len();
    votes.liste.retain(|v| v.etat == EtatVote::EnCours || v.fin + garde > tick.0);
    let mut change = votes.liste.len() != avant;
    for k in 0..votes.liste.len() {
        let v = &votes.liste[k];
        if v.etat != EtatVote::EnCours {
            continue;
        }
        let tous = !votants.0.is_empty() && votants.0.iter().all(|ip| v.voix.contains_key(ip));
        if tick.0 < v.fin && !tous {
            continue;
        }
        let (pour, contre) = v.compte();
        let mut etat = if pour > contre && pour > 0 { EtatVote::Acquis } else { EtatVote::Refuse };
        if etat == EtatVote::Acquis {
            match &v.demande {
                Demande::FrappeNucleaire { avion, cible } => match arme_nucleaire(&catalogue, &aeronefs, *avion) {
                    Some(_) => {
                        frappes.write(FrappeAutorisee { avion: *avion, cible: *cible });
                    }
                    None => etat = EtatVote::Annule,
                },
                Demande::TirBalistique { snle, cibles } => {
                    let reste = d.missiles.get(usize::from(*snle)).copied().unwrap_or(0);
                    match missile(&catalogue, &scenario, *snle) {
                        Some((bombe, n)) if reste > 0 && ctm_tenu(&d, n).is_ok() => {
                            let Some(b) = &n.balistique else { continue };
                            let depart = tick.0 + (b.transmission / DT).round() as u64;
                            let arrivee = depart + (b.vol / DT).round().max(1.0) as u64;
                            let ecart = (b.ecart_tetes / DT).round() as u64;
                            for (k, c) in cibles.iter().enumerate() {
                                let quand = arrivee + k as u64 * ecart;
                                let id = beta1_common::rng::hash3(u64::from(*snle), quand, k as u64);
                                tirs.write(Tir { pos: *c, bombe, tick: quand, id });
                            }
                            // Les groupes électrogènes du CTM : le carburant de la transmission.
                            if let Some(ctm) = d.ctm {
                                demandes.write(crate::logistique::Demande {
                                    demandeur: DEMANDEUR_CTM,
                                    chantier: false,
                                    pos: ctm,
                                    ressource: b.ctm.carburant,
                                    quantite: b.ctm.consommation,
                                    portee: b.ctm.rayon,
                                });
                            }
                            d.missiles[usize::from(*snle)] = reste - 1;
                            d.tirs.push(TirBalistique { snle: *snle, cibles: cibles.clone(), depart, arrivee, ecart });
                            d.version = tick.0;
                            info!(
                                "tir de missile balistique du SNLE {snle} : lancement au tick {depart}, arrivée au tick {arrivee}"
                            );
                        }
                        _ => etat = EtatVote::Annule,
                    }
                }
            }
        }
        let v = &mut votes.liste[k];
        info!("vote {} clos : {pour} pour, {contre} contre : {etat:?}", v.numero);
        v.etat = etat;
        v.fin = tick.0;
        // Les adresses ne sont gardées que le temps du vote ; le compte reste montré.
        let voix = std::mem::take(&mut v.voix);
        v.voix = voix.into_values().enumerate().map(|(i, p)| (format!("#{i}"), p)).collect();
        change = true;
    }
    if change {
        votes.version = tick.0;
    }
}

/// Oublie les tirs dont la dernière tête a explosé.
fn finir_tirs(tick: Res<Tick>, mut d: ResMut<Dissuasion>) {
    let avant = d.tirs.len();
    d.tirs.retain(|t| t.arrivee + t.ecart * t.cibles.len().saturating_sub(1) as u64 >= tick.0);
    if d.tirs.len() != avant {
        d.version = tick.0;
    }
}

// Instantané : missiles et tirs en cours (le CTM est relu, les votes perdus).
crate::sauvegarde::format::sauver_struct!(TirBalistique { snle, cibles, depart, arrivee, ecart });

/// Ce que l'instantané garde de la dissuasion.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DissuasionSauvee {
    /// Missiles à bord de chaque SNLE.
    pub missiles: Vec<u16>,
    /// Tirs en cours.
    pub tirs: Vec<TirBalistique>,
}
crate::sauvegarde::format::sauver_struct!(DissuasionSauvee { missiles, tirs });
