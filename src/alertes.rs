//! Alertes communes (D-04) : les mêmes pour tous les joueurs, sans résumé du front.
//!
//! Une fois par seconde, le plugin relève les unités au sol dont une arme est sous le
//! seuil « munitions basses » de son type (part de la dotation, comparée arme par arme)
//! les véhicules dont le réservoir est sous le seuil « carburant bas » de leur motorisation, ceux
//! que le souffle a immobilisés, et les avions qui attendent une piste bloquée par un avion posé dessus
//! sans emplacement (bases aériennes). Une alerte garde sa position et son tick d'apparition tant qu'elle
//! dure ; elle disparaît quand l'unité est ravitaillée (ou n'est plus). Le réseau envoie
//! la liste entière à tous les clients quand elle change ([`Alertes::version`]).
//!
//! **Unité attaquée** : une alerte par groupe au combat (un membre a tiré ou a été mordu depuis
//! moins de [`COMBAT`]), sur son membre de plus petit rang ; elle tombe [`COMBAT`] après le
//! dernier coup.
//!
//! Santé (A-17, A-18) : blessé grave, blessé psychique, débandade, usure au seuil de la
//! relève, malade sans soin, faim ou soif pressante (pas de vivres à portée).
//!
//! **Chantier bloqué** (CONSTRUCTIONS.md, 2026-12-13) : un chantier qui n'avance plus depuis
//! 2 min, ses bâtisseurs à pied d'œuvre (`C_BLOQUE`, posé par [`crate::constructions`]) ; le
//! numéro de l'alerte est celui du chantier (même suite que les unités).
//!
//! **Construction attaquée, construction détruite** (CONSTRUCTIONS.md) : endommagée, ou détruite,
//! depuis moins de [`COMBAT`] ; une alerte par tile et par genre, sur le plus petit numéro : un mur
//! de cent éléments ne noie pas les autres alertes.
//!
//! **Construction en feu, dépôt en feu** (A-06) : tant qu'ils brûlent ; une par tile et par genre, comme ci-dessus.
//!
//! **Fosse commune pleine** (A-16) : tant que des équipes y sont affectées, sans plus rien à y faire.
//!
//! **Colonie menacée, colonie affamée** (A-15) : une alerte par commune, dont le numéro est le code :
//! des zombies dans la tile d'un logement ou à côté ; des colons qui manquent de vivres ou d'eau.
//!
//! **Poche à bout** (A-10) : une poche de survivants dont le stock ne dure plus que `preavis` ; le numéro est
//! son rang dans le scénario.
//!
//! **Instruction finie** (G-06) : une formation neuve attend à son camp ; sur la première de ses unités,
//! une minute.
//!
//! **Centrale en marche, lieu sans courant** (G-04) : la première [`NOUVELLE`] après sa mise en marche ; un lieu
//! tenu qui ne sert pas, dans une région éteinte, tant que ses groupes électrogènes n'ont pas de carburant.
//!
//! **Usine arrêtée, arrivage** (A-09, G-03) : une usine tenue et alimentée, tant qu'une matière lui manque ; un
//! port d'outre-mer, [`NOUVELLE`] après l'arrivage.
//!
//! **Groupe à sec** (G-04) : un groupe électrogène bâti n'a plus de carburant, et une installation compte sur lui.
//!
//! **Navire plein** (G-06) : des unités attendent à la grève un navire qui n'a plus de place pour elles.
//!
//! **Colons en attente** (A-15) : un navire en convoi n'a pas de port repris où aller, plus un réfugié à prendre, ou
//! plus de logement libre autour du point choisi.
//!
//! **Plafond bas, mer forte** (A-11) : un aéronef que des nuages trop bas empêchent de frapper, de larguer ou d'observer ;
//! un aéronef qui ne peut pas apponter, un engin de débarquement qui ne peut rien mettre à terre, par trop de houle.
//!
//! **Entretien dû** (bases aériennes) : un aéronef à bout de potentiel, jusqu'à son entretien.
//!
//! **Aéronef avarié** (G-05) : tant qu'il l'est ; [`NOUVELLE`] pour celui dont il ne reste qu'une épave.
//!
//! **Équipage éjecté** (D-04) : l'équipage d'un avion perdu descend en parachute, là où il touchera le sol.
//!
//! **Fin de traversée** (G-01) : un navire est au large du territoire où il allait ; [`NOUVELLE`].
//!
//! **Train arrêté** (D-03) : il attend, faute de conducteur, de courant ou de voie, ou un souffle l'a immobilisé.
//!
//! **Vote ouvert, explosion nucléaire, pont détruit** (H-04, G-05, B-05) : le vote jusqu'à sa
//! clôture, les deux autres [`NOUVELLE`] après l'événement.
//!
//! Chaque genre a sa priorité ([`GenreAlerte::priorite`]) : au-delà de [`MAX_ALERTES`], les plus
//! pressantes sont gardées.
//!
//! Elles se déduisent de l'état : ni dans le hash d'état, ni dans l'instantané (après une
//! reprise, elles réapparaissent à la première seconde, avec ce tick d'apparition).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{AlerteVue, C_BLOQUE, Demande, EtatVote, GenreAlerte, MAX_ALERTES, ModeTir};

use crate::aeronefs::avion::Avion;
use crate::aeronefs::{Aeronef, Touches, Vol, entretien, plafond};
use crate::app::{Phase, Tick, a_son_tour, ticks_de};
use crate::catalogue::Catalogue;
use crate::colonisation::Menaces;
use crate::colonisation::convois::EnAttente;
use crate::colons::{Colonies, Recensement};
use crate::constructions::Construction;
use crate::constructions::vie::Detruites;
use crate::dissuasion::Votes;
use crate::energie::Courant;
use crate::explosions::Nucleaires;
use crate::horaire;
use crate::largages::PlateformesEnVol;
use crate::logistique::{Depot, Depots};
use crate::navires::houle;
use crate::navires::navettes::retour::Combles;
use crate::navires::soutes::ACourt;
use crate::navires::traversee::Arrives;
use crate::poches::Poches;
use crate::production::{Ports, Production};
use crate::quais::Quais;
use crate::routes::Routes;
use crate::routes::ponts::{Ponts, milieu, remettre};
use crate::sante::{Blessure, Sante};
use crate::securite::Gardes;
use crate::soutien::Soutien;
use crate::trains::Arretes;
use crate::unites::flammes::Flammes;
use crate::unites::maree::Surprises;
use crate::unites::{ConsignesTir, Feu, Mobile, Mordue, Ordre, Sorties, Unite};
use crate::vehicules::{Avaries, Carburant};

/// Période du relevé (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);
/// Un groupe reste « attaqué » ce temps après le dernier coup ou la dernière morsure (ticks) :
/// 30 s, plus long que les pauses entre deux rafales et qu'un rechargement.
pub const COMBAT: u64 = crate::app::secondes(30);
/// Un pont détruit, une explosion nucléaire : une nouvelle ce temps après l'événement (ticks), 2 min,
/// le temps que tous les joueurs la lisent.
pub const NOUVELLE: u64 = crate::app::secondes(120);

/// Alertes en cours, (unité, genre) strictement croissants, [`MAX_ALERTES`] au plus.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Alertes {
    /// Alertes.
    pub liste: Vec<AlerteVue>,
    /// Change avec la liste.
    pub version: u64,
}

/// Plugin des alertes.
pub struct AlertesPlugin;

impl Plugin for AlertesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Alertes>().add_systems(
            FixedUpdate,
            relever
                .in_set(Phase::Nettoyage)
                .after(crate::unites::Deceder)
                .after(crate::unites::Embarquements)
                .after(crate::colons::Zombifications)
                .after(remettre),
        );
    }
}

/// Ce que le relevé lit d'une unité.
type EtatAlerte = (
    &'static Unite,
    &'static Mobile,
    Option<&'static Feu>,
    Option<&'static Carburant>,
    Option<&'static Sante>,
    Option<&'static Mordue>,
);
/// Une unité relevée.
type Releve<'a> =
    (&'a Unite, &'a Mobile, Option<&'a Feu>, Option<&'a Carburant>, Option<&'a Sante>, Option<&'a Mordue>);
/// Ce qui mérite une alerte : le numéro de ce qu'elle concerne, son genre, où.
type Fait = (u32, GenreAlerte, Pos);

/// Alertes des constructions : chantiers bloqués, et par tile, la première construction attaquée et
/// la première détruite depuis moins de [`COMBAT`].
fn des_constructions<'a>(
    tick: u64,
    constructions: impl Iterator<Item = &'a Construction>,
    detruites: &Detruites,
) -> Vec<Fait> {
    let mut v = Vec::new();
    let mut par_tile: BTreeMap<(TileId, GenreAlerte), (u32, Pos)> = BTreeMap::new();
    let mut premiere = |genre: GenreAlerte, numero: u32, pos: Pos| {
        let x = par_tile.entry((pos.tile, genre)).or_insert((numero, pos));
        if numero < x.0 {
            *x = (numero, pos);
        }
    };
    for c in constructions {
        if c.drapeaux & C_BLOQUE != 0 {
            v.push((c.numero, GenreAlerte::ChantierBloque, c.pos));
        }
        if c.attaquee > 0 && c.attaquee + COMBAT > tick {
            premiere(GenreAlerte::ConstructionAttaquee, c.numero, c.pos);
        }
    }
    for d in &detruites.0 {
        premiere(GenreAlerte::ConstructionDetruite, d.numero, d.pos);
    }
    v.extend(par_tile.into_iter().map(|((_, genre), (numero, pos))| (numero, genre, pos)));
    v
}

/// Constructions et dépôts en feu : par tile, le premier de chaque.
fn des_objets_en_feu(constructions: &Query<&Construction>, depots: &Depots, feux: &EnFeu) -> Vec<Fait> {
    let (c, d) = feux;
    let brulent = constructions.iter().filter(|x| c.0.contient(x.numero));
    let brulent = brulent.map(|x| (x.numero, GenreAlerte::ConstructionEnFeu, x.pos));
    let stocks = depots.ouverts().filter(|x| d.0.contient(x.numero));
    let stocks = stocks.map(|x| (x.numero, GenreAlerte::DepotEnFeu, x.pos));
    let mut par_tile: BTreeMap<(TileId, GenreAlerte), Fait> = BTreeMap::new();
    for f in brulent.chain(stocks) {
        let x = par_tile.entry((f.2.tile, f.1)).or_insert(f);
        if f.0 < x.0 {
            *x = f;
        }
    }
    par_tile.into_values().collect()
}

/// Fosses communes pleines où des équipes sont encore affectées.
fn des_fosses(depots: &Depots, ordres: &Query<&Ordre>) -> Vec<Fait> {
    let pleine = |d: &Depot| d.construction.filter(|_| d.traites.is_some_and(|x| x.plein())).map(|n| (n, d.pos));
    let pleines: BTreeMap<u32, Pos> = depots.ouverts().filter_map(pleine).collect();
    if pleines.is_empty() {
        return Vec::new();
    }
    let affectees = ordres.iter().filter_map(|o| match o {
        Ordre::TraiterCorps { site, .. } => pleines.get_key_value(site),
        _ => None,
    });
    let attendues: BTreeMap<u32, Pos> = affectees.map(|(n, p)| (*n, *p)).collect();
    attendues.into_iter().map(|(n, p)| (n, GenreAlerte::FossePleine, p)).collect()
}

/// Groupes au combat : une alerte par groupe, sur son membre de plus petit rang ; elle dit si on lui a interdit de tirer.
fn des_groupes(tick: u64, catalogue: &Catalogue, consignes: &ConsignesTir, unites: &[Releve]) -> Vec<Fait> {
    let recent = |dernier: u64| dernier + COMBAT > tick;
    let mut ancres: BTreeMap<u32, (u16, u32, Pos)> = BTreeMap::new();
    let mut au_combat: BTreeSet<u32> = BTreeSet::new();
    for &(u, m, feu, _, _, mordue) in unites {
        let a = ancres.entry(u.formation).or_insert((u.rang, u.numero, m.pos));
        if (u.rang, u.numero) < (a.0, a.1) {
            *a = (u.rang, u.numero, m.pos);
        }
        // Un tir indirect (mission de feu, à des kilomètres) ne met pas le groupe au combat.
        let dotations = catalogue.unite(u.genre).map(|t| t.armes.as_slice()).unwrap_or_default();
        let direct =
            |k: usize| dotations.get(k).and_then(|d| catalogue.arme(d.arme)).is_none_or(|a| a.indirect.is_none());
        let tire =
            feu.is_some_and(|f| f.armes.iter().enumerate().any(|(k, a)| a.total > 0 && recent(a.dernier) && direct(k)));
        if tire || mordue.is_some_and(|x| recent(x.depuis)) {
            au_combat.insert(u.formation);
        }
    }
    let genre = |n| match consignes.de(n).mode {
        ModeTir::CessezLeFeu => GenreAlerte::FeuRetenu,
        ModeTir::Libre | ModeTir::Riposte => GenreAlerte::Attaquee,
    };
    au_combat.iter().map(|g| (ancres[g].1, genre(ancres[g].1), ancres[g].2)).collect()
}

/// Unités qu'un danger surprend : la mer sur l'estran (A-11), le feu (A-06) ; une alerte `genre` par
/// groupe, sur son membre touché de plus petit rang.
fn des_surprises(genre: GenreAlerte, touche: impl Fn(u32) -> bool, unites: &[Releve]) -> Vec<Fait> {
    let mut groupes: BTreeMap<u32, (u16, u32, Pos)> = BTreeMap::new();
    for (u, m, ..) in unites.iter().filter(|x| touche(x.0.numero)) {
        let x = groupes.entry(u.formation).or_insert((u.rang, u.numero, m.pos));
        if (u.rang, u.numero) < (x.0, x.1) {
            *x = (u.rang, u.numero, m.pos);
        }
    }
    groupes.into_values().map(|(_, n, pos)| (n, genre, pos)).collect()
}

/// Alertes propres à une unité : munitions, carburant, véhicule immobilisé, santé.
fn d_une_unite(catalogue: &Catalogue, avaries: &Avaries, &(u, m, feu, carburant, sante, _): &Releve) -> Vec<Fait> {
    let Some(t) = catalogue.unite(u.genre) else { return Vec::new() };
    let munitions = feu.is_some_and(|f| {
        t.armes.iter().zip(&f.armes).any(|(d, e)| (e.restant() as f32) < t.seuil_alerte * d.total() as f32)
    });
    let carburant = match (carburant, t.vehicule.as_ref()) {
        (Some(c), Some(v)) => c.litres < v.seuil_alerte * v.reservoir,
        _ => false,
    };
    let s = sante.zip(catalogue.sante());
    let vrais = [
        (munitions, GenreAlerte::MunitionsBasses),
        (carburant, GenreAlerte::CarburantBas),
        (avaries.immobilise(u.numero) && !avaries.detruit(u.numero), GenreAlerte::VehiculeImmobilise),
        (sante.is_some_and(|s| matches!(s.blessure, Blessure::Grave { .. })), GenreAlerte::BlesseGrave),
        (sante.is_some_and(|s| s.psychique > 0.0), GenreAlerte::BlessePsychique),
        (sante.is_some_and(|s| s.debandade.is_some()), GenreAlerte::Debandade),
        (s.is_some_and(|(s, r)| s.usure >= r.seuil_releve && s.psychique == 0.0), GenreAlerte::Releve),
        (sante.is_some_and(|s| s.malade == Some(0)), GenreAlerte::Malade),
        (s.is_some_and(|(s, r)| s.faim > r.seuil_besoins || s.soif > r.seuil_besoins), GenreAlerte::Vivres),
    ];
    vrais.into_iter().filter(|x| x.0).map(|(_, genre)| (u.numero, genre, m.pos)).collect()
}

/// Ce qui vient d'arriver, montré [`NOUVELLE`] : pont détruit, explosion nucléaire ; et les votes
/// ouverts, jusqu'à leur clôture.
fn nouvelles(tick: u64, votes: &Votes, nucleaires: &Nucleaires, ponts: &Ponts, routes: &Routes) -> Vec<Fait> {
    let recent = |quand: u64| quand <= tick && quand + NOUVELLE > tick;
    let ouverts = votes.liste.iter().filter(|v| v.etat == EtatVote::EnCours).filter_map(|v| {
        let cible = match &v.demande {
            Demande::FrappeNucleaire { cible, .. } => Some(*cible),
            Demande::TirBalistique { cibles, .. } => cibles.first().copied(),
        };
        cible.map(|p| (v.numero, GenreAlerte::Vote, p))
    });
    let mut v: Vec<Fait> = ouverts.collect();
    let explosions = nucleaires.0.iter().enumerate().filter(|(_, x)| recent(x.tick));
    v.extend(explosions.map(|(k, x)| (k as u32, GenreAlerte::ExplosionNucleaire, x.pos)));
    if let Some(r) = routes.0.as_ref() {
        let tombes = ponts.0.iter().filter(|(_, t)| t.perte == u8::MAX && recent(t.detruit));
        v.extend(tombes.filter_map(|(&k, t)| milieu(r, t).map(|p| (k, GenreAlerte::PontDetruit, p.normalized()))));
    }
    v
}

/// Range les alertes dans l'ordre de leur envoi ; s'il y en a trop, les moins pressantes partent.
fn ranger(toutes: &mut Vec<AlerteVue>) {
    if toutes.len() > MAX_ALERTES {
        toutes.sort_unstable_by_key(|a| (Reverse(a.genre.priorite()), a.unite, a.genre));
        toutes.truncate(MAX_ALERTES);
    }
    toutes.sort_unstable_by_key(|a| (a.unite, a.genre));
}

/// Un avion et ce qu'il fait de la piste.
type PisteTenue = (&'static Aeronef, &'static Vol, &'static Avion);

/// Les avions, ce qui descend sous voile, et les aéronefs à entretenir ou à réparer.
type EnLAir<'w, 's> = (Query<'w, 's, PisteTenue>, Res<'w, PlateformesEnVol>, (entretien::Dus<'w, 's>, Touches<'w, 's>));

/// Les navires et les trains à quai, et les navires qui n'ont plus de place pour ceux qui attendent à la grève.
type AQuai<'w> = (Res<'w, Quais>, Res<'w, Combles>);

/// Ceux que le temps retient : sous des nuages trop bas, par mer trop forte.
type ParLeTemps<'w, 's> = (plafond::Retenus<'w, 's>, houle::Retenus<'w, 's>);

/// Les colons, leur dernier recensement, et les navires où ils attendent.
type Colons<'w, 's> = (Res<'w, Colonies>, Res<'w, Recensement>, EnAttente<'w, 's>);

/// Ce que deviennent les formations : sorties d'instruction, communes qu'elles sécurisent.
type Formations<'w> = (Res<'w, Sorties>, Res<'w, Gardes>);

/// Ce qui brûle des constructions et des dépôts.
type EnFeu<'w> = (Res<'w, crate::constructions::feu::EnFeu>, Res<'w, crate::logistique::feu::EnFeu>);

/// Les unités, et la consigne de tir de chacune.
type Unites<'w, 's> = (Query<'w, 's, EtatAlerte>, Res<'w, ConsignesTir>);

/// Relève les alertes, une fois par seconde.
fn relever(
    (tick, catalogue, production, ports): (Res<Tick>, Res<Catalogue>, Res<Production>, Res<Ports>),
    ((unites, consignes), avaries, surprises, flammes): (Unites, Res<Avaries>, Res<Surprises>, Res<Flammes>),
    (constructions, detruites, soutien, depots, en_feu): (
        Query<&Construction>,
        Res<Detruites>,
        Res<Soutien>,
        Depots,
        EnFeu,
    ),
    ((avions, sous_voile, (a_entretenir, touches)), ordres, arrives, a_court, quais, trains): (
        EnLAir,
        Query<&Ordre>,
        Arrives,
        ACourt,
        AQuai,
        Arretes,
    ),
    ((colonies, recensement, en_attente), menaces, poches, (sorties, gardes), courant): (
        Colons,
        Res<Menaces>,
        Res<Poches>,
        Formations,
        Courant,
    ),
    (votes, nucleaires, ponts, routes, meteo): (Res<Votes>, Res<Nucleaires>, Res<Ponts>, Res<Routes>, ParLeTemps),
    mut alertes: ResMut<Alertes>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::ALERTES) {
        return;
    }
    let mut liste: Vec<Releve> = unites.iter().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let mut faits = des_groupes(tick.0, &catalogue, &consignes, &liste);
    faits.extend(des_surprises(GenreAlerte::Maree, |n| surprises.touchent(n), &liste));
    faits.extend(des_surprises(GenreAlerte::Incendie, |n| flammes.touchent(n), &liste));
    faits.extend(des_surprises(GenreAlerte::Fumee, |n| flammes.enfumees.contains(&n), &liste));
    faits.extend(liste.iter().flat_map(|x| d_une_unite(&catalogue, &avaries, x)));
    let bloques = avions.iter().filter(|(_, _, av)| av.bloque);
    faits.extend(bloques.map(|(a, v, _)| (a.numero, GenreAlerte::PisteBloquee, v.pos)));
    faits.extend(meteo.0.alertes().into_iter().chain(meteo.1.alertes()));
    faits.extend(a_court.alertes());
    faits.extend(sous_voile.equipages().map(|(n, p)| (n, GenreAlerte::EquipageEjecte, p)));
    faits.extend(a_entretenir.alertes());
    faits.extend(touches.alertes(tick.0, NOUVELLE));
    faits.extend(trains.alertes());
    faits.extend(arrives.recents(tick.0, NOUVELLE).map(|(n, p)| (n, GenreAlerte::FinDeTraversee, p)));
    faits.extend(quais.1.0.iter().map(|(n, p)| (*n, GenreAlerte::NavirePlein, *p)));
    faits.extend(quais.0.rapatriements(tick.0, NOUVELLE).map(|(n, p)| (n, GenreAlerte::Rapatriement, p)));
    faits.extend(des_constructions(tick.0, constructions.iter(), &detruites));
    faits.extend(des_objets_en_feu(&constructions, &depots, &en_feu));
    faits.extend(des_fosses(&depots, &ordres));
    faits.extend(menaces.0.iter().map(|(commune, p)| (*commune, GenreAlerte::ColonieMenacee, *p)));
    faits.extend(colonies.penuries(tick.0).map(|(commune, p)| (commune, GenreAlerte::ColonieAffamee, p)));
    let trop = catalogue.colons().map_or(1.0, |c| c.alerte_malades);
    faits.extend(recensement.epidemies(trop).map(|(commune, p)| (commune, GenreAlerte::ColonieMalade, p)));
    faits.extend(en_attente.navires().map(|(n, p)| (n, GenreAlerte::ColonsEnAttente, p)));
    faits.extend(gardes.sures(tick.0, NOUVELLE).map(|(commune, p)| (commune, GenreAlerte::CommuneSure, p)));
    faits.extend(gardes.hordes().map(|(commune, p)| (commune, GenreAlerte::HordeTropForte, p)));
    let preavis = catalogue.colons().map_or(0, |c| ticks_de(c.preavis));
    faits.extend(poches.a_bout(tick.0, preavis).map(|(rang, p)| (rang, GenreAlerte::PocheABout, p)));
    faits.extend(sorties.recentes(tick.0).map(|(unite, p)| (unite, GenreAlerte::InstructionFinie, p)));
    faits.extend(courant.demarrees(tick.0, NOUVELLE).map(|(k, p)| (k, GenreAlerte::CentraleEnMarche, p)));
    faits.extend(courant.eteints().map(|(k, p)| (k, GenreAlerte::LieuSansCourant, p)));
    faits.extend(soutien.a_sec().map(|(n, p)| (n, GenreAlerte::GroupeASec, p)));
    let lieux = &courant.tenue.lieux;
    faits.extend(production.arretes(lieux).map(|(k, p)| (k, GenreAlerte::UsineArretee, p)));
    faits.extend(production.en_attente(lieux).map(|(k, p)| (k, GenreAlerte::EnginEnAttente, p)));
    let sortis = production.sorties(lieux, tick.0, NOUVELLE);
    faits.extend(sortis.map(|(k, p)| (k, GenreAlerte::EnginNeuf, p)));
    let arrivages = ports.recents(tick.0, NOUVELLE).filter_map(|k| Some((k, lieux.position(k)?)));
    faits.extend(arrivages.map(|(k, p)| (k, GenreAlerte::Arrivage, p)));
    faits.extend(nouvelles(tick.0, &votes, &nucleaires, &ponts, &routes));
    let avant = &alertes.liste;
    let vue = |(unite, genre, pos): Fait| match avant.binary_search_by_key(&(unite, genre), |a| (a.unite, a.genre)) {
        // Elle garde sa position et son tick d'apparition tant qu'elle dure.
        Ok(k) => avant[k],
        Err(_) => AlerteVue { unite, genre, pos, depuis: tick.0 },
    };
    let mut toutes: Vec<AlerteVue> = faits.into_iter().map(vue).collect();
    ranger(&mut toutes);
    if toutes != alertes.liste {
        alertes.liste = toutes;
        alertes.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trop_d_alertes_les_plus_pressantes_restent() {
        let pos = Pos { tile: TileId { ix: 145, iy: 6838 }, local: [0.0; 2] };
        let a = |unite, genre| AlerteVue { unite, genre, pos, depuis: 20 };
        let mut v: Vec<AlerteVue> = (0..MAX_ALERTES as u32).map(|n| a(n, GenreAlerte::Releve)).collect();
        v.push(a(3, GenreAlerte::MunitionsBasses));
        v.push(a(9000, GenreAlerte::Vote));
        ranger(&mut v);
        assert_eq!(v.len(), MAX_ALERTES);
        assert!(v.windows(2).all(|w| (w[0].unite, w[0].genre) < (w[1].unite, w[1].genre)));
        assert_eq!(v.last().map(|x| x.genre), Some(GenreAlerte::Vote));
        assert!(v.contains(&a(3, GenreAlerte::MunitionsBasses)));
        assert_eq!(v.iter().filter(|x| x.genre == GenreAlerte::Releve).count(), MAX_ALERTES - 2);
    }
}
