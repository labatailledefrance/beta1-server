//! Électricité et eau potable des régions (G-04) : quelles centrales marchent, quels lieux ont du courant,
//! quelles communes ont l'eau.
//!
//! - Une **centrale** alimente toutes les communes de sa région (`communes.bin`). À l'arrêt au départ, elle
//!   redémarre tant que sa garnison la tient et que les dépôts de son emprise ont le carburant de ses groupes
//!   de secours ; sans l'un ou l'autre, elle attend sans rien perdre. Redémarrée, elle marche pour toujours,
//!   sans personne.
//! - Un **lieu qui a besoin de courant** ([`Groupes`]) le reçoit de la région de sa commune, de l'une d'elles s'il en
//!   touche plusieurs ; tenu dans une
//!   région éteinte, il brûle le carburant de ses propres groupes, pris de même. Sans courant, il ne sert pas.
//! - Une **usine d'eau** en service donne l'eau à toutes les communes qu'elle dessert.
//! - Une commune sans centrale, ou sans usine, est alimentée d'office : l'outre-mer.
//!
//! Comme un site secouru par ses onduleurs et ses groupes en attendant le réseau : ici, seul l'état des
//! sources est gardé ; ce qui en découle ([`Courant`]) se lit, sans rien simuler des lignes ni des
//! conduites.

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{Groupes, IdRessource};
use beta1_common::communes::{Commune, Communes};
use beta1_common::geo::Pos;
use beta1_common::protocol::{EN_MARCHE, MAX_GARNISONS, SecoursVue};

use crate::app::{Phase, Tick, secondes, ticks_de};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::lieux::{Lieux, Tenue};
use crate::logistique::{Demande, Demandeur, Livraison, Service};
use crate::tiles::Donnees;

/// Période de la mise à jour des centrales et des groupes (ticks) : 10 s.
const PERIODE: u64 = secondes(10);
/// Ce que des groupes électrogènes prennent d'avance (s).
const AVANCE: f32 = 60.0;
/// Part d'un redémarrage qui vaut le tout : les livraisons s'arrondissent.
const PRESQUE: f32 = 0.999;

/// D'où vient le courant d'un point de la carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// D'office : sa commune n'a pas de centrale.
    Office,
    /// De cette centrale (rang dans `communes.bin`).
    Centrale(u32),
    /// De ses seuls groupes : la carte ne dit pas sa commune.
    Groupes,
}

impl Source {
    /// Celle de la commune où est `p`. Parcourt toutes les communes.
    pub fn en(communes: &Communes, p: Pos) -> Source {
        communes.proche(p).map_or(Source::Groupes, Source::de)
    }

    /// Celle d'une commune.
    fn de(commune: &Commune) -> Source {
        commune.centrale.map_or(Source::Office, Source::Centrale)
    }
}

/// Ce que la carte dit du courant et de l'eau.
#[derive(Resource, Debug, Clone, Default)]
pub struct Reseaux {
    /// Lieu de chaque centrale, dans l'ordre de `communes.bin`.
    centrales: Vec<Option<u32>>,
    /// Sources des lieux qui ont besoin de courant, triées : une seule suffit. Aucune : la carte ne dit pas leur commune.
    sources: BTreeMap<u32, Vec<Source>>,
    /// Usine d'eau de chaque commune, par son code ; `None` : elle a l'eau d'office.
    usines: BTreeMap<u32, Option<u32>>,
    /// Communes de chaque hôpital, par leur code.
    hopitaux: BTreeMap<u32, Vec<u32>>,
    /// Toutes les communes : la source de ce que les joueurs bâtissent.
    communes: Communes,
}

impl Reseaux {
    /// Rattache les centrales, les usines et les lieux qui ont besoin de courant à la carte.
    pub fn new(catalogue: &Catalogue, lieux: &Lieux, communes: Communes) -> Reseaux {
        let proche = |categorie: &str, p: Pos| {
            let distances = lieux.de(categorie).map(|(k, q)| (q.distance(p), k));
            distances.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_, k)| k)
        };
        let centrales: Vec<Option<u32>> =
            communes.centrales().iter().map(|c| proche(lieux.categorie(c.categorie), c.pos)).collect();
        // Quelques usines n'ont pas de nom, donc pas de lieu : la plus proche en tient lieu.
        let lieux_d_eau: Vec<Option<u32>> = communes.usines().iter().map(|u| proche("eau", u.pos)).collect();
        let usine = |c: &Commune| match c.usine {
            None => Some((c.code, None)),
            Some(u) => Some((c.code, Some(lieux_d_eau.get(u as usize).copied().flatten()?))),
        };
        let usines = communes.communes().iter().filter_map(usine).collect();
        let types = catalogue.lieux().iter().filter(|t| t.groupes.is_some());
        let mut categories: Vec<&str> = types.map(|t| lieux.categorie(t.categorie)).collect();
        categories.sort_unstable();
        categories.dedup();
        let secourus = categories.into_iter().flat_map(|c| lieux.de(c));
        let secourus = secourus.filter(|(k, _)| lieux.genre(catalogue, *k).is_some_and(|t| t.groupes.is_some()));
        // Un lieu à cheval sur plusieurs communes est à toutes.
        let communes_de = |k: u32, p: Pos| communes.touchees(p, lieux.genre(catalogue, k).map_or(0.0, |t| t.rayon));
        let source = |(k, p)| {
            let mut v: Vec<Source> = communes_de(k, p).into_iter().map(Source::de).collect();
            v.sort_unstable();
            v.dedup();
            (k, v)
        };
        let sources = secourus.map(source).collect();
        let codes = |(k, p)| (k, communes_de(k, p).into_iter().map(|c| c.code).collect());
        let hopitaux = lieux.de("hopitaux").map(codes).collect();
        Reseaux { centrales, sources, usines, hopitaux, communes }
    }
}

/// Une centrale.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Centrale {
    /// Part de son redémarrage déjà faite, dans [0, 1].
    avancement: f32,
    /// Tick où elle s'est mise en marche.
    marche: Option<u64>,
}

impl Centrale {
    /// Ce que le client en voit.
    fn etape(&self) -> u8 {
        if self.marche.is_some() { EN_MARCHE } else { (self.avancement * f32::from(EN_MARCHE - 1)) as u8 }
    }
}

/// Groupes électrogènes d'un lieu tenu, dans une région éteinte.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Secours {
    /// Tick où ils auront brûlé ce qu'ils ont pris.
    fin: u64,
    /// Ils tournent.
    tournent: bool,
}

crate::etat::format::sauver_struct!(Centrale { avancement, marche });
crate::etat::format::sauver_struct!(Secours { fin, tournent });

/// Où en sont les centrales, et les lieux tenus sans elles.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Energie {
    /// Centrales, dans l'ordre de `communes.bin`.
    centrales: Vec<Centrale>,
    /// Lieux tenus des régions éteintes qui ont besoin de courant.
    secours: BTreeMap<u32, Secours>,
    /// Tick du dernier changement que voient les clients.
    version: u64,
}

crate::etat::format::sauver_struct!(Energie { centrales, secours, version });

/// Tous les groupes électrogènes des bases qui tournent, à la place de ceux qui tournaient (phase Logistique) : où, et
/// jusqu'où ils portent (m).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct GroupesEnMarche(pub Vec<(Pos, f32)>);

/// Quelqu'un en `0` voudrait du courant, et sa région n'en a pas (phase Logistique) : un groupe d'une base peut lui en
/// donner.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Brancher(pub Pos);

/// Les groupes électrogènes des bases qui tournent.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct GroupesDesBases(Vec<(Pos, f32)>);

crate::etat::format::sauver_newtype!(GroupesDesBases);

impl GroupesDesBases {
    /// L'un d'eux porte jusqu'en `p`.
    pub fn portent(&self, p: Pos) -> bool {
        self.0.iter().any(|(q, rayon)| q.distance(p) <= *rayon)
    }
}

impl Energie {
    /// Chaque centrale : est-elle en marche ?
    pub fn en_marche(&self) -> impl Iterator<Item = bool> + '_ {
        self.centrales.iter().map(|c| c.marche.is_some())
    }

    /// L'une de ces sources donne-t-elle du courant, sans groupes ?
    fn une_donne(&self, sources: &[Source]) -> bool {
        sources.iter().any(|s| self.donne(*s))
    }

    /// Cette source donne-t-elle du courant, sans groupes ?
    fn donne(&self, s: Source) -> bool {
        match s {
            Source::Office => true,
            Source::Centrale(c) => self.centrales.get(c as usize).is_some_and(|c| c.marche.is_some()),
            Source::Groupes => false,
        }
    }
}

/// Qui a du courant et de l'eau : ce que les autres domaines en lisent, avec les garnisons.
#[derive(SystemParam)]
pub struct Courant<'w> {
    /// Qui tient les lieux.
    pub tenue: Tenue<'w>,
    reseaux: Res<'w, Reseaux>,
    energie: Res<'w, Energie>,
}

impl Courant<'_> {
    /// Cette source donne du courant.
    pub fn donne(&self, s: Source) -> bool {
        self.energie.donne(s)
    }

    /// D'où vient le courant de ce qu'on bâtit en `p`. Parcourt toutes les communes : à garder.
    pub fn source(&self, p: Pos) -> Source {
        Source::en(&self.reseaux.communes, p)
    }

    /// Le lieu a du courant, de sa région ou de ses groupes, ou s'en passe.
    pub fn alimente(&self, k: u32) -> bool {
        let sources = self.reseaux.sources.get(&k);
        sources.is_none_or(|s| self.energie.une_donne(s) || self.energie.secours.get(&k).is_some_and(|x| x.tournent))
    }

    /// Le lieu sert : tenu, et alimenté.
    pub fn en_service(&self, k: u32) -> bool {
        self.tenue.tenu(k) && self.alimente(k)
    }

    /// L'eau arrive dans la commune de code `commune` : son usine est en service, ou elle s'en passe.
    pub fn eau(&self, commune: u32) -> bool {
        let usine = self.reseaux.usines.get(&commune);
        usine.is_some_and(|u| u.is_none_or(|k| self.en_service(k)))
    }

    /// L'eau arrive à l'hôpital `k`, par l'une de ses communes.
    pub fn eau_de_l_hopital(&self, k: u32) -> bool {
        self.reseaux.hopitaux.get(&k).is_some_and(|communes| communes.iter().any(|c| self.eau(*c)))
    }

    /// Centrales mises en marche depuis moins de `duree` ticks : leur lieu, et où.
    pub fn demarrees(&self, tick: u64, duree: u64) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let toutes = self.reseaux.centrales.iter().zip(&self.energie.centrales);
        let recentes = toutes.filter(move |(_, c)| c.marche.is_some_and(|t| tick < t + duree));
        recentes.filter_map(|(lieu, _)| Some(((*lieu)?, self.tenue.lieux.position((*lieu)?)?)))
    }

    /// Lieux tenus qui ne servent pas, faute de courant, et où.
    pub fn eteints(&self) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let eteints = self.energie.secours.iter().filter(|(_, x)| !x.tournent);
        eteints.filter_map(|(&k, _)| Some((k, self.tenue.lieux.position(k)?)))
    }

    /// Change quand une centrale avance, ou qu'un lieu prend ou perd ses groupes.
    pub fn version(&self) -> u64 {
        self.energie.version
    }

    /// Ce que le client en reçoit.
    pub fn vue(&self) -> EnergieVue {
        let secours = |(&k, x): (&u32, &Secours)| {
            let (categorie, rang) = self.tenue.lieux.rang(k)?;
            Some(SecoursVue { categorie, rang, groupes: x.tournent })
        };
        let secours = self.energie.secours.iter().filter_map(secours).take(MAX_GARNISONS).collect();
        (self.energie.centrales.iter().map(Centrale::etape).collect(), secours)
    }
}

/// Les centrales et les lieux sans elles, comme le client les reçoit (`ServerMessage::Energie`).
pub type EnergieVue = (Vec<u8>, Vec<SecoursVue>);

/// Demandes des lieux aux dépôts (phase Logistique, avant [`Service`]) : qui demande aussi se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DemandesDesLieux;

/// Les centrales avancent, les groupes tournent (phase Logistique, après [`Service`]) : qui lit le courant qui
/// valait quand il a demandé se range avant.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MiseEnMarche;

/// Plugin de l'électricité et de l'eau.
pub struct EnergiePlugin;

impl Plugin for EnergiePlugin {
    fn build(&self, app: &mut App) {
        let publication = app.world().get_resource::<Donnees>().and_then(|d| d.0.clone());
        let communes = publication.as_ref().and_then(|p| p.communes());
        if publication.is_some() && communes.is_none() {
            warn!("communes.bin absent ou illisible : ni courant ni eau des régions");
        }
        let world = app.world();
        let reseaux = Reseaux::new(world.resource(), world.resource(), communes.unwrap_or_default());
        if !reseaux.centrales.is_empty() {
            let secourus = reseaux.sources.len();
            info!("{} centrales, {secourus} lieux qui ont besoin de courant", reseaux.centrales.len());
        }
        let centrales = vec![Centrale::default(); reseaux.centrales.len()];
        app.inscrire_ressource::<Energie>("energie").inscrire_ressource::<GroupesDesBases>("energie.bases");
        app.init_resource::<GroupesDesBases>()
            .add_message::<GroupesEnMarche>()
            .add_message::<Brancher>()
            .add_systems(FixedUpdate, retenir.in_set(Phase::Nettoyage));
        app.insert_resource(Energie { centrales, ..default() })
            .insert_resource(reseaux)
            .add_systems(
                FixedUpdate,
                demander
                    .in_set(Phase::Logistique)
                    .in_set(DemandesDesLieux)
                    .after(crate::unites::combat::demander_munitions)
                    .before(Service),
            )
            .add_systems(FixedUpdate, recevoir.in_set(Phase::Logistique).in_set(MiseEnMarche).after(Service));
    }
}

/// Retient les groupes des bases qui tournent (phase Nettoyage).
fn retenir(mut lus: MessageReader<GroupesEnMarche>, mut groupes: ResMut<GroupesDesBases>) {
    if let Some(x) = lus.read().last()
        && groupes.0 != x.0
    {
        groupes.0 = x.0.clone();
    }
}

/// Ce que les groupes d'un lieu brûlent en `duree` secondes.
fn bruler(g: Groupes, duree: f32) -> f32 {
    g.par_heure * duree / 3600.0
}

/// Les centrales tenues qui redémarrent, et les groupes qui arrivent au bout de ce qu'ils ont pris,
/// demandent leur carburant aux dépôts de leur emprise.
fn demander(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (tenue, reseaux, energie): (Tenue, Res<Reseaux>, Res<Energie>),
    mut demandes: MessageWriter<Demande>,
) {
    let t = tick.0;
    if !t.is_multiple_of(PERIODE) {
        return;
    }
    let lieux = &tenue.lieux;
    let mut prendre = |k: u32, ressource: IdRessource, quantite: f32| {
        if let (Some(pos), Some(g)) = (lieux.position(k), lieux.genre(&catalogue, k)) {
            demandes.write(Demande {
                demandeur: Demandeur::Lieu(k),
                pos,
                ressource,
                secours: None,
                quantite,
                portee: g.rayon,
            });
        }
    };
    for (lieu, c) in reseaux.centrales.iter().zip(&energie.centrales) {
        let Some(k) = lieu.filter(|k| c.marche.is_none() && tenue.tenu(*k)) else { continue };
        if let Some(r) = lieux.genre(&catalogue, k).and_then(|g| g.redemarrage) {
            let part = PERIODE as f32 / ticks_de(r.duree).max(1) as f32;
            prendre(k, r.ressource, r.quantite * part.min(1.0 - c.avancement));
        }
    }
    for (&k, sources) in &reseaux.sources {
        let pleins = energie.secours.get(&k).is_some_and(|x| x.fin >= t + PERIODE);
        if pleins || energie.une_donne(sources) || !tenue.tenu(k) {
            continue;
        }
        if let Some(g) = lieux.genre(&catalogue, k).and_then(|g| g.groupes) {
            prendre(k, g.ressource, bruler(g, AVANCE));
        }
    }
}

/// Ce que les dépôts ont donné au même tick : les centrales avancent, les groupes tournent.
fn recevoir(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (tenue, reseaux): (Tenue, Res<Reseaux>),
    mut livraisons: MessageReader<Livraison>,
    mut energie: ResMut<Energie>,
) {
    let mut recus: BTreeMap<u32, f32> = BTreeMap::new();
    for l in livraisons.read() {
        if let Demandeur::Lieu(k) = l.demandeur {
            *recus.entry(k).or_insert(0.0) += l.quantite;
        }
    }
    let t = tick.0;
    if !t.is_multiple_of(PERIODE) {
        return;
    }
    let genre = |k: u32| tenue.lieux.genre(&catalogue, k);
    let mut centrales = energie.centrales.clone();
    for (lieu, c) in reseaux.centrales.iter().zip(&mut centrales) {
        let Some((k, recu)) = lieu.and_then(|k| Some((k, *recus.get(&k)?))) else { continue };
        let Some(r) = genre(k).and_then(|g| g.redemarrage) else { continue };
        c.avancement += recu / r.quantite;
        if c.marche.is_none() && c.avancement >= PRESQUE {
            (c.avancement, c.marche) = (1.0, Some(t));
            info!("centrale en marche : {}", tenue.lieux.nom(k));
        }
    }
    let mut secours: BTreeMap<u32, Secours> = BTreeMap::new();
    for (&k, sources) in &reseaux.sources {
        if energie.une_donne(sources) || !tenue.tenu(k) {
            continue;
        }
        let Some(g) = genre(k).and_then(|g| g.groupes) else { continue };
        let reste = energie.secours.get(&k).map_or(t, |x| x.fin.max(t));
        let fin = reste + ticks_de(recus.get(&k).map_or(0.0, |x| x / bruler(g, 1.0)));
        secours.insert(k, Secours { fin, tournent: fin > t });
    }
    let etapes = |c: &[Centrale]| c.iter().map(Centrale::etape).collect::<Vec<u8>>();
    let tournent = |s: &BTreeMap<u32, Secours>| s.iter().map(|(k, x)| (*k, x.tournent)).collect::<Vec<_>>();
    if etapes(&energie.centrales) != etapes(&centrales) || tournent(&energie.secours) != tournent(&secours) {
        energie.version = t.max(1);
    }
    (energie.centrales, energie.secours) = (centrales, secours);
}
