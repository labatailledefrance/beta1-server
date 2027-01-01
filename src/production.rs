//! Production des usines et des raffineries (A-09), arrivages des ports d'outre-mer (G-03).
//!
//! - Un **site** est un lieu dont le type a des recettes. S'il n'en a qu'une (le raffinage), il s'y met de
//!   lui-même, sans fin. Il suit sa **file** ([`file`]), que les joueurs changent ([`Consigne::Produire`]).
//! - Il produit **lot après lot**, tant qu'il est tenu et alimenté ([`Courant`]) : chaque lot prend ses intrants
//!   aux dépôts de l'emprise à mesure qu'il avance, et rend ses produits d'un coup au dépôt du site. Une matière
//!   qui manque l'arrête ; rien de ce qui est fait n'est perdu.
//! - Son **personnel** est sa garnison : juste ce qu'il faut, il va à l'allure de la recette ; jusqu'au double,
//!   d'autant plus vite, comme un chantier. S'y ajoutent les colons des environs qui y travaillent
//!   ([`crate::emplois`]) : sans eux il tourne, avec eux il tourne bien plus vite.
//! - Un lot peut monter un **engin neuf**, véhicule, aéronef ou navire. Fini, il attend dans l'usine que sa garnison ait
//!   de quoi lui donner un équipage, en plus de celle que le lieu exige ; puis l'usine le propose ([`EnginAPlacer`]) au
//!   domaine qui le mettra en service, à chaque période, jusqu'à ce qu'il ait trouvé où ([`EnginPlace`]) : le lot est
//!   alors rendu, et l'équipage monte ([`EquipagePris`]).
//! - Un **arrivage** se pose au dépôt de chaque port d'outre-mer dont le type en a, et de sa raffinerie, au début de la
//!   partie puis à chaque période : personne ne voit qui livre.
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
use crate::emplois::{Embauche, Emplois};
use crate::energie::{Courant, MiseEnMarche};
use crate::etat::Inscrire;
use crate::etat::format::Sauver;
use crate::lieux::{Lieux, Tenue};
use crate::logistique::{Demande, Demandeur, Livraison, MisesAuSol, Service, StocksDeLieu};
use crate::unites::{OrdreJoueur, ReceptionOrdres};

mod file;

use file::{File, Tache};

/// Période de la mise à jour des sites (ticks) : 10 s.
const PERIODE: u64 = secondes(10);
/// Part d'un lot qui vaut le tout : les livraisons s'arrondissent.
const PRESQUE: f32 = 0.999;
/// Allure au plus que sa garnison donne à un site, en parts de celle qu'elle lui donne juste au complet.
const ALLURE_MAX: f32 = 2.0;

/// Un site qui a eu quelque chose à faire ; sa file finie, il reste.
#[derive(Debug, Clone, PartialEq)]
struct Site {
    /// Ce qu'il a à faire.
    file: File,
    /// Lots finis, toutes recettes confondues.
    lots: u32,
    /// Où il en est.
    etat: EtatProduction,
    /// Tick où le dernier engin est sorti.
    sorti: Option<u64>,
    /// Colons qui y travaillent, et ceux d'entre eux qui sont du métier.
    ouvriers: [u32; 2],
}

/// Un engin fini, à mettre en service près de son usine (du tick où il est proposé au suivant).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct EnginAPlacer {
    /// L'usine : son indice dans les lieux.
    pub lieu: u32,
    /// Où elle est.
    pub pos: Pos,
    /// Sa recette (indice dans celles du catalogue), qui dit l'engin.
    pub recette: u16,
}

/// L'engin proposé est en service.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnginPlace {
    /// L'usine.
    pub lieu: u32,
    /// Personnes qu'il lui faut.
    pub equipage: u8,
}

/// L'équipage d'un engin quitte la garnison d'une usine.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquipagePris {
    /// L'usine.
    pub lieu: u32,
    /// Personnes.
    pub nombre: u8,
}

impl Sauver for EtatProduction {
    fn ecrire(&self, w: &mut Writer) {
        Codec::ecrire(self, w);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Codec::lire(r)
    }
}

crate::etat::format::sauver_struct!(EnginAPlacer { lieu, pos, recette });
crate::etat::format::sauver_struct!(Site { file, lots, etat, sorti, ouvriers });

impl Site {
    fn nouveau(file: File) -> Site {
        Site { file, lots: 0, etat: EtatProduction::SansGarnison, sorti: None, ouvriers: [0; 2] }
    }

    /// Le lot de la tâche `place` est rendu. Rend sa recette.
    fn rendre(&mut self, place: usize) -> Option<IdRecette> {
        self.lots = self.lots.saturating_add(1);
        self.file.rendre(place)
    }
}

/// Jusqu'où le lot de `t` ira en une période, à cette allure.
fn cible(t: &Tache, r: &Recette, allure: f32) -> f32 {
    (t.avancement() + PERIODE as f32 / ticks_de(r.duree).max(1) as f32 * allure).min(1.0)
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
            [r] => Some((k, Site::nouveau(File::sans_fin(r, catalogue.recette(r)?)))),
            _ => None,
        };
        let sites: BTreeMap<u32, Site> = lieux.types(catalogue).filter_map(seule).collect();
        let version = u64::from(!sites.is_empty());
        Production { sites, version }
    }

    /// Ce qu'en voit le client.
    pub fn vue(&self, lieux: &Lieux) -> Vec<ProductionVue> {
        let vue = |(&k, s): (&u32, &Site)| {
            let (categorie, rang) = lieux.rang(k)?;
            let [ouvriers, qualifies] = s.ouvriers;
            let (file, etat, lots) = (s.file.vue(), s.etat, s.lots);
            Some(ProductionVue { categorie, rang, etat, file, lots, ouvriers, qualifies })
        };
        self.au_travail().filter_map(vue).take(MAX_GARNISONS).collect()
    }

    /// Les sites qui ont quelque chose à faire.
    fn au_travail(&self) -> impl Iterator<Item = (&u32, &Site)> {
        self.sites.iter().filter(|(_, s)| !s.file.vide())
    }

    /// Où en est chaque site qui a quelque chose à faire.
    pub fn etats(&self) -> impl Iterator<Item = EtatProduction> + '_ {
        self.au_travail().map(|(_, s)| s.etat)
    }

    /// Change avec [`Self::vue`].
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Sites tenus et alimentés qu'une matière qui manque arrête, et où.
    pub fn arretes<'a>(&'a self, lieux: &'a Lieux) -> impl Iterator<Item = (u32, Pos)> + 'a {
        self.sites(lieux, |s| !s.file.vide() && matches!(s.etat, EtatProduction::Manque(_)))
    }

    /// Sites dont l'engin fini attend un équipage ou une place, et où.
    pub fn en_attente<'a>(&'a self, lieux: &'a Lieux) -> impl Iterator<Item = (u32, Pos)> + 'a {
        self.sites(lieux, |s| {
            !s.file.vide() && matches!(s.etat, EtatProduction::SansEquipage | EtatProduction::SansPlace)
        })
    }

    /// Sites d'où un engin neuf est sorti il y a moins de `duree` ticks, et où.
    pub fn sorties<'a>(&'a self, lieux: &'a Lieux, tick: u64, duree: u64) -> impl Iterator<Item = (u32, Pos)> + 'a {
        self.sites(lieux, move |s| s.sorti.is_some_and(|t| tick.saturating_sub(t) < duree))
    }

    fn sites<'a>(
        &'a self,
        lieux: &'a Lieux,
        est: impl Fn(&Site) -> bool + 'a,
    ) -> impl Iterator<Item = (u32, Pos)> + 'a {
        self.sites.iter().filter(move |(_, s)| est(s)).filter_map(move |(&k, _)| Some((k, lieux.position(k)?)))
    }
}

/// Ports, et raffinerie, qui reçoivent des arrivages : leur lieu, et la période (ticks).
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
        app.inscrire_ressource::<Production>("production")
            .inscrire_messages::<EnginAPlacer>("production.engins")
            .add_message::<EnginPlace>()
            .add_message::<EquipagePris>();
        app.insert_resource(production)
            .insert_resource(ports)
            .add_systems(FixedUpdate, choisir.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                demander.in_set(Phase::Logistique).in_set(DemandesDesSites).after(crate::colons::Vie).before(Service),
            )
            .add_systems(
                FixedUpdate,
                (sortir, produire.before(MiseEnMarche), livrer)
                    .chain()
                    .in_set(Phase::Logistique)
                    .after(Service)
                    .before(MisesAuSol),
            );
    }
}

/// Les gestes des joueurs sur les files : seules les recettes que ce type de lieu sait faire y entrent.
fn choisir(
    (tick, catalogue, lieux): (Res<Tick>, Res<Catalogue>, Res<Lieux>),
    mut lus: MessageReader<OrdreJoueur>,
    mut production: ResMut<Production>,
) {
    for o in lus.read() {
        let Consigne::Produire { categorie, rang, geste } = o.consigne else { continue };
        let Some(k) = lieux.indice(categorie, rang) else { continue };
        let Some(genre) = lieux.genre(&catalogue, k) else { continue };
        let recette = |r| catalogue.recette(r).filter(|_| genre.recettes.binary_search(&r).is_ok());
        let mut site = production.sites.get(&k).cloned().unwrap_or_else(|| Site::nouveau(File::default()));
        if site.file.changer(geste, recette) {
            info!("{} : file de production changée", lieux.nom(k));
            production.sites.insert(k, site);
            production.version = tick.0.max(1);
        }
    }
}

/// Allure d'un site, d'après ceux qui y sont : 1 avec juste sa garnison, ou en outre-mer ; plus ce que font les colons
/// qui y travaillent.
fn allure(tenue: &Tenue, emplois: &Emplois, k: u32) -> f32 {
    let garnison = match tenue.lieux.exigee(k) {
        0 => 1.0,
        n => (f32::from(tenue.garnison(k)) / f32::from(n)).min(ALLURE_MAX),
    };
    garnison + emplois.0.get(&k).map_or(0.0, |e| e.allure)
}

/// Les sites en service demandent aux dépôts de leur emprise de quoi avancer d'une période, et des bras ; un engin fini
/// qui attend sa place n'en a pas l'usage.
fn demander(
    (tick, catalogue, production): (Res<Tick>, Res<Catalogue>, Res<Production>),
    (courant, emplois): (Courant, Res<Emplois>),
    mut demandes: MessageWriter<Demande>,
    mut embauches: MessageWriter<Embauche>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let lieux = &courant.tenue.lieux;
    for (&k, s) in production.au_travail().filter(|(k, _)| courant.en_service(**k)) {
        let (Some(pos), Some(genre)) = (lieux.position(k), lieux.genre(&catalogue, k)) else { continue };
        let Some(t) = s.file.en_cours() else { continue };
        let Some(r) = catalogue.recette(IdRecette(t.recette)) else { continue };
        if !t.propose {
            embauches.write(Embauche { lieu: k, novices: true });
        }
        let cible = cible(t, r, allure(&courant.tenue, &emplois, k));
        for (&(ressource, q), recu) in r.intrants.iter().zip(&t.recus) {
            let (demandeur, quantite) = (Demandeur::Usine(k), q * (cible - recu));
            demandes.write(Demande { demandeur, pos, ressource, secours: None, quantite, portee: genre.rayon });
        }
    }
}

/// La garnison du site a de quoi donner un équipage de `equipage` personnes, en plus de celle qu'il exige.
fn equipe(tenue: &Tenue, k: u32, equipage: u8) -> bool {
    tenue.garnison(k) >= tenue.lieux.exigee(k).saturating_add(equipage.into())
}

/// Les engins qui ont trouvé leur place : leur lot est rendu, et leur équipage quitte la garnison.
fn sortir(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut places: MessageReader<EnginPlace>,
    mut production: ResMut<Production>,
    mut equipages: MessageWriter<EquipagePris>,
    mut depots: MessageWriter<StocksDeLieu>,
) {
    for &EnginPlace { lieu, equipage } in places.read() {
        if equipage > 0 {
            equipages.write(EquipagePris { lieu, nombre: equipage });
        }
        // Sa tâche a pu être retirée entre-temps : aucune autre n'est finie.
        let production = &mut *production;
        let Some(s) = production.sites.get_mut(&lieu) else { continue };
        s.sorti = Some(tick.0);
        if let Some(place) = s.file.proposee() {
            s.etat = EtatProduction::Marche;
            let recette = s.rendre(place).and_then(|r| catalogue.recette(r));
            let produits = recette.map(|r| r.produits.clone()).unwrap_or_default();
            if !produits.is_empty() {
                depots.write(StocksDeLieu { lieu, stock: produits.into() });
            }
        }
        production.version = tick.0.max(1);
    }
}

/// Le lot reçoit ses ressources ; la première dont rien n'est venu, alors qu'il en fallait pour atteindre `cible`.
fn recevoir(t: &mut Tache, r: &Recette, cible: f32, recu: impl Fn(u16) -> f32) -> Option<u16> {
    let mut manque = None;
    for (&(ressource, q), part) in r.intrants.iter().zip(&mut t.recus) {
        let recu = recu(ressource.0);
        if recu == 0.0 && *part < cible {
            manque = manque.or(Some(ressource.0));
        }
        *part = (*part + recu / q).min(1.0);
    }
    manque
}

/// Ce que les dépôts ont donné au même tick : les lots avancent, et finis, se déposent.
fn produire(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (courant, emplois): (Courant, Res<Emplois>),
    mut livraisons: MessageReader<Livraison>,
    mut production: ResMut<Production>,
    mut depots: MessageWriter<StocksDeLieu>,
    mut engins: MessageWriter<EnginAPlacer>,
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
    for (&k, s) in sites.iter_mut().filter(|(_, s)| !s.file.vide()) {
        s.etat = match (courant.tenue.tenu(k), courant.alimente(k)) {
            (false, _) => EtatProduction::SansGarnison,
            (_, false) => EtatProduction::SansCourant,
            _ => EtatProduction::Marche,
        };
        s.ouvriers = emplois.0.get(&k).map_or([0; 2], |e| [e.ouvriers, e.qualifies]);
        let Some(t) = s.file.en_cours_mut().filter(|_| s.etat == EtatProduction::Marche) else { continue };
        let Some(r) = catalogue.recette(IdRecette(t.recette)) else { continue };
        let cible = cible(t, r, allure(&courant.tenue, &emplois, k));
        if let Some(manque) = recevoir(t, r, cible, |x| recus.get(&(k, x)).copied().unwrap_or(0.0)) {
            s.etat = EtatProduction::Manque(manque);
        }
        if t.avancement() < PRESQUE {
            continue;
        }
        let Some((neuf, pos)) = r.engin.zip(courant.tenue.lieux.position(k)) else {
            s.rendre(0);
            depots.write(StocksDeLieu { lieu: k, stock: r.produits.clone().into() });
            continue;
        };
        // Proposé à la période d'avant, et encore là : personne ne lui a trouvé de place.
        s.etat = match equipe(&courant.tenue, k, neuf.equipage) {
            false => EtatProduction::SansEquipage,
            true if t.propose => EtatProduction::SansPlace,
            true => EtatProduction::Marche,
        };
        if s.etat != EtatProduction::SansEquipage {
            engins.write(EnginAPlacer { lieu: k, pos, recette: t.recette });
            t.propose = true;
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
        depots.write(StocksDeLieu { lieu, stock: a.stocks.clone().into() });
    }
}
