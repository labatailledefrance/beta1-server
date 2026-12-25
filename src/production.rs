//! Production des usines et des raffineries (A-09), arrivages des ports d'outre-mer (G-03).
//!
//! - Un **site** est un lieu dont le type a des recettes. S'il n'en a qu'une (le raffinage), il s'y met de
//!   lui-même ; s'il en a plusieurs, le joueur choisit ([`Consigne::Produire`]), et le choix dure.
//! - Il produit **lot après lot**, tant qu'il est tenu et alimenté ([`Courant`]) : chaque lot prend ses intrants
//!   aux dépôts de l'emprise à mesure qu'il avance, et rend ses produits d'un coup au dépôt du site. Une matière
//!   qui manque l'arrête ; rien de ce qui est fait n'est perdu.
//! - Son **personnel** est sa garnison : juste ce qu'il faut, il va à l'allure de la recette ; jusqu'au double,
//!   d'autant plus vite, comme un chantier.
//! - Un **arrivage** se pose au dépôt de chaque port d'outre-mer dont le type en a, au début de la partie puis à
//!   chaque période : personne ne voit qui livre.
//!
//! Le domaine ne tient aucun stock : il demande et dépose par les messages de [`crate::logistique`].

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IdRecette, Recette, TypeLieu};
use beta1_common::codec::{Codec, Reader, Result, Writer};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, EtatProduction, MAX_GARNISONS, ProductionVue};

use crate::app::{Phase, Tick, secondes, ticks_de};
use crate::catalogue::Catalogue;
use crate::energie::{Courant, MiseEnMarche};
use crate::etat::Inscrire;
use crate::etat::format::Sauver;
use crate::lieux::{Lieux, Tenue};
use crate::logistique::{Demande, Demandeur, Livraison, MisesAuSol, Service, StocksDeLieu};
use crate::unites::{OrdreJoueur, ReceptionOrdres};

/// Période de la mise à jour des sites (ticks) : 10 s.
const PERIODE: u64 = secondes(10);
/// Part d'un lot qui vaut le tout : les livraisons s'arrondissent.
const PRESQUE: f32 = 0.999;
/// Allure au plus d'un site, en parts de celle que donne juste sa garnison.
const ALLURE_MAX: f32 = 2.0;

/// Un site qui a une production choisie.
#[derive(Debug, Clone, PartialEq)]
struct Site {
    /// Sa recette (indice dans celles du catalogue).
    recette: u16,
    /// Part de chaque intrant déjà reçue pour le lot en cours, dans l'ordre de la recette, de 0 à 1.
    recus: Vec<f32>,
    /// Lots finis, toutes recettes confondues.
    lots: u32,
    /// Où il en est.
    etat: EtatProduction,
}

impl Sauver for EtatProduction {
    fn ecrire(&self, w: &mut Writer) {
        Codec::ecrire(self, w);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Codec::lire(r)
    }
}

crate::etat::format::sauver_struct!(Site { recette, recus, lots, etat });

impl Site {
    /// Il entame un lot de `recette`.
    fn nouveau(recette: IdRecette, r: &Recette, lots: u32) -> Site {
        Site { recette: recette.0, recus: vec![0.0; r.intrants.len()], lots, etat: EtatProduction::SansGarnison }
    }

    /// Part faite du lot : celle de l'intrant le moins servi.
    fn avancement(&self) -> f32 {
        self.recus.iter().copied().fold(1.0, f32::min)
    }

    /// Jusqu'où le lot ira en une période, à cette allure.
    fn cible(&self, r: &Recette, allure: f32) -> f32 {
        (self.avancement() + PERIODE as f32 / ticks_de(r.duree).max(1) as f32 * allure).min(1.0)
    }
}

/// Ce que produit chaque site, par l'indice de son lieu.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Production {
    sites: BTreeMap<u32, Site>,
    /// Tick du dernier changement que voient les clients.
    version: u64,
}

crate::etat::format::sauver_struct!(Production { sites, version });

impl Production {
    /// Au départ : les sites qui n'ont qu'une recette s'y mettent.
    fn depart(catalogue: &Catalogue, lieux: &Lieux) -> Production {
        let seule = |(k, t): (u32, &TypeLieu)| match t.recettes[..] {
            [r] => Some((k, Site::nouveau(r, catalogue.recette(r)?, 0))),
            _ => None,
        };
        let sites: BTreeMap<u32, Site> = lieux.types(catalogue).filter_map(seule).collect();
        let version = u64::from(!sites.is_empty());
        Production { sites, version }
    }

    /// Ce qu'en voit le client.
    pub fn vue(&self, lieux: &Lieux) -> Vec<ProductionVue> {
        let vue = |(&k, s): (&u32, &Site)| {
            let ((categorie, rang), avancement) = (lieux.rang(k)?, (s.avancement() * 255.0) as u8);
            Some(ProductionVue { categorie, rang, recette: s.recette, etat: s.etat, avancement, lots: s.lots })
        };
        self.sites.iter().filter_map(vue).take(MAX_GARNISONS).collect()
    }

    /// Change avec [`Self::vue`].
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Sites tenus et alimentés qu'une matière qui manque arrête, et où.
    pub fn arretes<'a>(&'a self, lieux: &'a Lieux) -> impl Iterator<Item = (u32, Pos)> + 'a {
        let arretes = self.sites.iter().filter(|(_, s)| matches!(s.etat, EtatProduction::Manque(_)));
        arretes.filter_map(move |(&k, _)| Some((k, lieux.position(k)?)))
    }
}

/// Ports qui reçoivent des arrivages : leur lieu, et la période (ticks).
#[derive(Resource, Debug, Clone, Default)]
pub struct Ports(Vec<(u32, u64)>);

impl Ports {
    fn new(catalogue: &Catalogue, lieux: &Lieux) -> Ports {
        // En outre-mer : tenus d'office.
        let port = |(k, t): (u32, &TypeLieu)| {
            let a = t.arrivages.as_ref().filter(|_| lieux.exigee(k) == 0)?;
            Some((k, ticks_de(a.periode).max(PERIODE).next_multiple_of(PERIODE)))
        };
        Ports(lieux.types(catalogue).filter_map(port).collect())
    }

    /// Ports où un arrivage s'est posé il y a moins de `duree` ticks.
    pub fn recents(&self, tick: u64, duree: u64) -> impl Iterator<Item = u32> + '_ {
        let recent = move |periode: u64| tick >= PERIODE && (tick - PERIODE) % periode < duree;
        self.0.iter().filter(move |(_, p)| recent(*p)).map(|x| x.0)
    }
}

/// Demandes des sites (phase Logistique, avant [`Service`]), après celles des colons.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DemandesDesSites;

/// Plugin de la production.
pub struct ProductionPlugin;

impl Plugin for ProductionPlugin {
    fn build(&self, app: &mut App) {
        let (catalogue, lieux) = (app.world().resource::<Catalogue>(), app.world().resource::<Lieux>());
        let (production, ports) = (Production::depart(catalogue, lieux), Ports::new(catalogue, lieux));
        if !ports.0.is_empty() {
            info!("{} ports reçoivent des arrivages", ports.0.len());
        }
        app.inscrire_ressource::<Production>("production");
        app.insert_resource(production)
            .insert_resource(ports)
            .add_systems(FixedUpdate, choisir.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                demander.in_set(Phase::Logistique).in_set(DemandesDesSites).after(crate::colons::Vie).before(Service),
            )
            .add_systems(
                FixedUpdate,
                (produire.before(MiseEnMarche), livrer)
                    .chain()
                    .in_set(Phase::Logistique)
                    .after(Service)
                    .before(MisesAuSol),
            );
    }
}

/// Les choix des joueurs : une recette que ce type de lieu sait faire, ou l'arrêt. Changer perd le lot entamé.
fn choisir(
    (tick, catalogue, lieux): (Res<Tick>, Res<Catalogue>, Res<Lieux>),
    mut lus: MessageReader<OrdreJoueur>,
    mut production: ResMut<Production>,
) {
    for o in lus.read() {
        let Consigne::Produire { categorie, rang, recette } = o.consigne else { continue };
        let Some(k) = lieux.indice(categorie, rang) else { continue };
        let avant = production.sites.get(&k).map(|s| (s.recette, s.lots));
        let change = match recette.map(IdRecette) {
            None => production.sites.remove(&k).is_some(),
            Some(r) if avant.is_some_and(|(x, _)| x == r.0) => false,
            Some(r) => {
                let sait = lieux.genre(&catalogue, k).is_some_and(|t| t.recettes.binary_search(&r).is_ok());
                let Some(x) = catalogue.recette(r).filter(|_| sait) else { continue };
                info!("{} : production de « {} »", lieux.nom(k), x.id);
                production.sites.insert(k, Site::nouveau(r, x, avant.map_or(0, |x| x.1)));
                true
            }
        };
        if change {
            production.version = tick.0.max(1);
        }
    }
}

/// Allure d'un site, d'après ceux qui y sont : 1 avec juste sa garnison, ou en outre-mer.
fn allure(tenue: &Tenue, k: u32) -> f32 {
    match tenue.lieux.exigee(k) {
        0 => 1.0,
        n => (f32::from(tenue.garnison(k)) / f32::from(n)).min(ALLURE_MAX),
    }
}

/// Les sites en service demandent aux dépôts de leur emprise de quoi avancer d'une période.
fn demander(
    (tick, catalogue, production): (Res<Tick>, Res<Catalogue>, Res<Production>),
    courant: Courant,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let lieux = &courant.tenue.lieux;
    for (&k, s) in production.sites.iter().filter(|(k, _)| courant.en_service(**k)) {
        let (Some(pos), Some(genre)) = (lieux.position(k), lieux.genre(&catalogue, k)) else { continue };
        let Some(r) = catalogue.recette(IdRecette(s.recette)) else { continue };
        let cible = s.cible(r, allure(&courant.tenue, k));
        for (&(ressource, q), recu) in r.intrants.iter().zip(&s.recus) {
            let (demandeur, quantite) = (Demandeur::Usine(k), q * (cible - recu));
            demandes.write(Demande { demandeur, pos, ressource, secours: None, quantite, portee: genre.rayon });
        }
    }
}

/// Ce que les dépôts ont donné au même tick : les lots avancent, et finis, se déposent.
fn produire(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    courant: Courant,
    mut livraisons: MessageReader<Livraison>,
    mut production: ResMut<Production>,
    mut depots: MessageWriter<StocksDeLieu>,
) {
    let mut recus: BTreeMap<(u32, u16), f32> = BTreeMap::new();
    for l in livraisons.read() {
        if let Demandeur::Usine(k) = l.demandeur {
            *recus.entry((k, l.ressource.0)).or_insert(0.0) += l.quantite;
        }
    }
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut sites = production.sites.clone();
    for (&k, s) in &mut sites {
        s.etat = match (courant.tenue.tenu(k), courant.alimente(k)) {
            (false, _) => EtatProduction::SansGarnison,
            (_, false) => EtatProduction::SansCourant,
            _ => EtatProduction::Marche,
        };
        let Some(r) = catalogue.recette(IdRecette(s.recette)).filter(|_| s.etat == EtatProduction::Marche) else {
            continue;
        };
        let cible = s.cible(r, allure(&courant.tenue, k));
        for (&(ressource, q), part) in r.intrants.iter().zip(&mut s.recus) {
            let recu = recus.get(&(k, ressource.0)).copied().unwrap_or(0.0);
            // Rien n'est venu de ce qu'il fallait : le premier qui manque se dit.
            if recu == 0.0 && *part < cible && s.etat == EtatProduction::Marche {
                s.etat = EtatProduction::Manque(ressource.0);
            }
            *part = (*part + recu / q).min(1.0);
        }
        if s.avancement() >= PRESQUE {
            s.recus.fill(0.0);
            s.lots = s.lots.saturating_add(1);
            depots.write(StocksDeLieu { lieu: k, stocks: r.produits.clone() });
        }
    }
    if sites != production.sites {
        (production.sites, production.version) = (sites, tick.0.max(1));
    }
}

/// Les arrivages : le premier au début de la partie, puis un par période.
fn livrer(
    (tick, catalogue, lieux, ports): (Res<Tick>, Res<Catalogue>, Res<Lieux>, Res<Ports>),
    mut depots: MessageWriter<StocksDeLieu>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    for lieu in ports.recents(tick.0, 1) {
        let Some(a) = lieux.genre(&catalogue, lieu).and_then(|t| t.arrivages.as_ref()) else { continue };
        info!("arrivage : {}", lieux.nom(lieu));
        depots.write(StocksDeLieu { lieu, stocks: a.stocks.clone() });
    }
}
