//! Trains (D-03, UNITS.md) : du matériel électrique trouvé en gare, qui roule d'une gare à l'autre.
//!
//! Le joueur ne choisit que la **gare** : le réseau donne les voies ([`crate::rails::chemin`]). Un train part s'il a
//! à bord une personne à pied et valide pour le conduire, si toutes les régions du trajet ont du courant et si les
//! voies n'y sont pas coupées ; sinon il attend, le dit ([`EtatTrain`]), et part seul quand c'est possible. En route,
//! une coupure ou une panne de courant devant lui l'arrête, et il cherche un autre chemin.
//!
//! Il est réversible : il repart dans l'autre sens sans rien manœuvrer. Dans une gare tenue, on y monte et on en
//! descend ([`crate::quais`]) ; ailleurs, ceux qui sont à pied descendent au bord de la voie. Il porte les stocks
//! d'une gare à l'autre ([`fret`]).
//!
//! Le souffle l'entame comme un véhicule (G-05) : immobilisé, il ne roule plus jamais ; détruit, son fret est perdu,
//! et l'épave reste. En tunnel, il est à l'abri. En marche, il s'entend : les zombies vont vers le bruit.
//!
//! Au départ, certaines gares en ont un, tirées avec la graine du scénario selon la part de chaque type (au
//! catalogue). Encore simplifié : deux trains se croisent sans se gêner, rien sur la voie ne les arrête, et un
//! nouvel ordre les fait stopper avant de repartir.

pub mod fret;

use std::collections::BTreeSet;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{IMMOBILISE, IdTrain, TypeTrain};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Assise, Attache, Consigne, EtatTrain, GenreAlerte, Port, TrainVue};
use beta1_common::rng::{hash3, uniform};

use crate::aeronefs::{BruitRotor, Debarque};
use crate::app::{DT, Phase, ScenarioEnCours, Tick, fraction, secondes};
use crate::calculs::Attente;
use crate::catalogue::Catalogue;
use crate::energie::Courant;
use crate::etat::Inscrire;
use crate::explosions::{Eclair, Effets, Explosion, perte};
use crate::lieux::{Lieux, Tenue};
use crate::quais::{Annonces, Arret, Arrimage, Debarquements, MiseATerre, Passages, TousATerre};
use crate::rails::chemin::{Etape, Obstacle, Voies, chercher};
use crate::rails::{Convoi, Reseau, VoiesCoupees};
use crate::sante::Sante;
use crate::tiles::greve::Greve;
use crate::tiles::{ActiverTile, TileActive, TilesActives};
use crate::unites::numeros::{DemandeNumeros, Numeros, Numerotation};
use crate::unites::{ABord, Mobile, OrdreJoueur, ReceptionOrdres, Unite};

use fret::Wagons;

/// Période du bruit, des quais et des descentes (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Période des décisions (ticks) : 0,2 s ; un itinéraire cherché à chacune, au plus.
const REFLEXION: u64 = fraction(1, 5);
/// Tirage du train de chaque gare au départ.
const DEPART: u64 = 0x7472_6169;
/// Qui demande des numéros pour les trains du départ.
const TRAINS: &str = "trains";

/// Identité d'un train ; ne change pas.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Train {
    /// Numéro (même suite que les unités).
    pub numero: u32,
    /// Type.
    pub genre: IdTrain,
}

/// Où est un train sur les voies, et ce qu'il y fait : mis à jour ensemble.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Roulage {
    /// Voies qu'il couvre, et celles qu'il a devant lui.
    pub convoi: Convoi,
    /// Vitesse (m/s).
    pub vitesse: f32,
    /// Où sa tête s'arrête, sur son parcours (m).
    arret: f32,
    /// Ce qui lui reste de son itinéraire, après cet arrêt.
    etapes: Vec<Etape>,
    /// Il roule la queue devant.
    inverse: bool,
    /// Son milieu : c'est là qu'on le trouve.
    pub milieu: Pos,
    /// Ce qui l'y porte.
    pub assise: Assise,
    /// Gare où il est arrêté.
    pub gare: Option<u32>,
    /// Gare où mène son itinéraire.
    vers: Option<u32>,
    /// Où il en est, tel que le client le voit.
    pub etat: EtatTrain,
    /// État des voies et du courant ([`versions`]) où son itinéraire a été jugé.
    vu: (u64, u64),
    /// La gare d'une recherche sans itinéraire praticable, et l'état des voies alors : inutile d'y revenir avant qu'il
    /// change.
    vaine: Option<(u32, (u64, u64))>,
}

/// Ordre en cours d'un train.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrdreTrain {
    /// Stopper.
    #[default]
    Tenir,
    /// Aller à une gare (indice du lieu).
    Rejoindre {
        /// Elle.
        gare: u32,
    },
    /// Laisser descendre tous ceux qu'il porte ; hors d'une gare tenue, ceux qui sont à pied.
    Debarquer {
        /// Tick de l'ordre.
        depuis: u64,
    },
}

/// Barre de vie perdue par un train, sur 255 (G-05).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Avarie(pub u8);

/// Trains du départ pas encore posés : (gare, type).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct TrainsEnAttente(Vec<(u32, u16)>);

/// Trains qui attendent la recherche de leur itinéraire.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct Recherches(Attente);

crate::etat::format::sauver_struct!(Train { numero, genre });
crate::etat::format::sauver_struct!(Roulage {
    convoi,
    vitesse,
    arret,
    etapes,
    inverse,
    milieu,
    assise,
    gare,
    vers,
    etat,
    vu,
    vaine
});
crate::etat::format::sauver_newtype!(Avarie, TrainsEnAttente, Recherches);

impl crate::etat::Identite for Train {
    fn numero(&self) -> u32 {
        self.numero
    }
}

impl crate::etat::format::Sauver for OrdreTrain {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match self {
            OrdreTrain::Tenir => w.u8(0),
            OrdreTrain::Rejoindre { gare } => {
                w.u8(1);
                gare.ecrire(w);
            }
            OrdreTrain::Debarquer { depuis } => {
                w.u8(2);
                depuis.ecrire(w);
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        use crate::etat::format::Sauver;
        Ok(match r.u8()? {
            0 => OrdreTrain::Tenir,
            1 => OrdreTrain::Rejoindre { gare: Sauver::lire(r)? },
            2 => OrdreTrain::Debarquer { depuis: Sauver::lire(r)? },
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

/// Plugin des trains ; après celui des voies ferrées et des lieux.
pub struct TrainsPlugin;

impl Plugin for TrainsPlugin {
    fn build(&self, app: &mut App) {
        let attente = TrainsEnAttente(tirer(app.world()));
        app.inscrire_entites::<Train>("trains")
            .inscrire_composant::<Train, Roulage>("trains.roulage")
            .inscrire_composant::<Train, OrdreTrain>("trains.ordre")
            .inscrire_composant::<Train, Avarie>("trains.avarie")
            .inscrire_ressource::<TrainsEnAttente>("trains.attente")
            .inscrire_ressource::<Recherches>("trains.recherches");
        app.insert_resource(attente)
            .init_resource::<Recherches>()
            .add_systems(FixedUpdate, ordonner.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                (demander_numeros.before(Numerotation), deployer.after(Numerotation)).in_set(Phase::Tiles),
            )
            .add_systems(FixedUpdate, decider.in_set(Phase::Decision))
            .add_systems(FixedUpdate, rouler.in_set(Phase::Mouvement).after(crate::navires::Navigation))
            .add_systems(FixedUpdate, souffler.in_set(Effets).after(crate::unites::Victimes))
            .add_systems(FixedUpdate, annoncer.in_set(Annonces).after(crate::navires::annoncer))
            .add_systems(
                FixedUpdate,
                (tous_a_terre, descendre, fret::conduire)
                    .chain()
                    .in_set(Debarquements)
                    .after(Passages)
                    .after(crate::navires::fret::conduire),
            );
        fret::brancher(app);
    }
}

/// Les gares qui ont un quai, et qui les tient.
#[derive(SystemParam)]
pub struct Gares<'w> {
    catalogue: Res<'w, Catalogue>,
    reseau: Res<'w, Reseau>,
    /// Qui tient les lieux.
    pub tenue: Tenue<'w>,
}

impl Gares<'_> {
    /// La gare la plus proche de `p`, s'il est à sa portée.
    fn pres_de(&self, p: Pos) -> Option<u32> {
        let lieux = &self.tenue.lieux;
        let a_portee = |&k: &u32| {
            let portee = lieux.genre(&self.catalogue, k)?.escale?.portee;
            let d = lieux.position(k)?.distance(p);
            (d <= portee).then_some((k, d))
        };
        let proches = self.reseau.haltes().keys().filter_map(a_portee);
        proches.min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))).map(|x| x.0)
    }

    /// Ce lieu est une gare où un train s'arrête.
    fn dessert(&self, k: u32) -> bool {
        self.reseau.haltes().contains_key(&k)
    }
}

/// Le train de chaque gare au départ : (gare, type).
fn tirer(world: &World) -> Vec<(u32, u16)> {
    let (reseau, catalogue) = (world.resource::<Reseau>(), world.resource::<Catalogue>());
    let Some(graine) = world.resource::<ScenarioEnCours>().0.as_ref().map(|s| s.graine) else { return Vec::new() };
    let mut trains = Vec::new();
    for (&gare, &halte) in reseau.haltes() {
        let mut tirage = uniform(hash3(graine, u64::from(gare), DEPART));
        let ici = catalogue.trains().iter().position(|t| {
            let sien = tirage < t.part_des_gares;
            tirage -= t.part_des_gares;
            sien
        });
        let Some(genre) = ici else { continue };
        if reseau.poser(halte, catalogue.trains()[genre].longueur()).is_some() {
            trains.push((gare, genre as u16));
        }
    }
    trains
}

/// Demande leurs numéros aux unités, pour les trains du départ.
fn demander_numeros(attente: Res<TrainsEnAttente>, mut demandes: MessageWriter<DemandeNumeros>) {
    if !attente.0.is_empty() {
        demandes.write(DemandeNumeros { pour: TRAINS, nombre: attente.0.len() as u32 });
    }
}

/// Pose les trains du départ dans leurs gares.
fn deployer(
    (catalogue, reseau): (Res<Catalogue>, Res<Reseau>),
    mut numeros: MessageReader<Numeros>,
    mut attente: ResMut<TrainsEnAttente>,
    mut commands: Commands,
) {
    let Some(premier) = numeros.read().filter(|n| n.pour == TRAINS).map(|n| n.premier).last() else { return };
    let trains = std::mem::take(&mut attente.0);
    info!("{} trains en gare", trains.len());
    for (numero, (gare, genre)) in (premier..).zip(trains) {
        let genre = IdTrain(genre);
        let Some(t) = catalogue.train(genre) else { continue };
        let convoi = reseau.haltes().get(&gare).and_then(|h| reseau.poser(*h, t.longueur()));
        let Some(convoi) = convoi else { continue };
        let roulage = Roulage::en_gare(&reseau, t, convoi, gare);
        commands.spawn((Train { numero, genre }, roulage, OrdreTrain::Tenir, Wagons::default(), Avarie::default()));
    }
}

/// Applique les ordres reçus aux trains, dans l'ordre de réception. Tout ordre qu'un train comprend met fin à sa
/// liaison de fret ; il ignore les autres.
fn ordonner(
    (tick, catalogue, gares): (Res<Tick>, Res<Catalogue>, Gares),
    mut lus: MessageReader<OrdreJoueur>,
    mut trains: Query<(&Train, &mut OrdreTrain, &mut Wagons)>,
) {
    for o in lus.read() {
        for (n, mut ordre, mut wagons) in trains.iter_mut().filter(|(n, ..)| o.unites.contains(&n.numero)) {
            let mut voyage = None;
            let nouveau = match &o.consigne {
                Consigne::Tenir => OrdreTrain::Tenir,
                Consigne::Rejoindre { but } => match gares.pres_de(*but) {
                    Some(gare) => OrdreTrain::Rejoindre { gare },
                    None => continue,
                },
                Consigne::Debarquer => OrdreTrain::Debarquer { depuis: tick.0 },
                Consigne::Fret(liaison) => {
                    voyage = wagons.liaison(&catalogue, n.genre, liaison);
                    OrdreTrain::Tenir
                }
                _ => continue,
            };
            ordre.set_if_neq(nouveau);
            if wagons.voyage != voyage {
                wagons.voyage = voyage;
            }
        }
    }
}

/// Ce dont dépend un itinéraire, en plus du réseau : quand les voies ont été coupées ou réparées, et le courant donné
/// ou perdu.
fn versions(coupees: &VoiesCoupees, courant: &Courant) -> (u64, u64) {
    (coupees.version(), courant.version())
}

/// Où est le milieu d'un train de type `t` posé sur les voies de `convoi`, et ce qui l'y porte.
fn milieu(reseau: &Reseau, convoi: &Convoi, t: &TypeTrain) -> (Pos, Assise) {
    let (pos, assise) = reseau.sur(&convoi.parcours, convoi.tete - t.longueur() / 2.0);
    (pos.normalized(), assise)
}

impl Roulage {
    /// Un train de type `t`, arrêté dans la gare `gare`, sur les voies de `convoi`.
    fn en_gare(reseau: &Reseau, t: &TypeTrain, convoi: Convoi, gare: u32) -> Roulage {
        let (milieu, assise) = milieu(reseau, &convoi, t);
        Roulage {
            arret: convoi.tete,
            convoi,
            vitesse: 0.0,
            etapes: Vec::new(),
            inverse: false,
            milieu,
            assise,
            gare: Some(gare),
            vers: None,
            etat: EtatTrain::Arrete,
            vu: (0, 0),
            vaine: None,
        }
    }

    /// Relève où est son milieu.
    fn situer(&mut self, reseau: &Reseau, t: &TypeTrain) {
        (self.milieu, self.assise) = milieu(reseau, &self.convoi, t);
    }

    /// À l'arrêt, sans rien devant lui.
    fn arrete(&self) -> bool {
        self.vitesse == 0.0 && self.etapes.is_empty() && self.convoi.tete >= self.arret
    }

    /// Renonce à son itinéraire : il freine, puis s'arrête où il est.
    fn freiner(&mut self, t: &TypeTrain) {
        let distance = self.vitesse * self.vitesse / (2.0 * t.acceleration);
        self.arret = self.arret.min(self.convoi.tete + distance);
        self.etapes.clear();
        self.vers = None;
    }

    /// Ce qu'il lui reste à parcourir est libre.
    fn libre(&self, voies: &Voies) -> bool {
        let r = voies.reseau;
        let mut debut = 0.0;
        for p in &self.convoi.parcours {
            let l = r.longueur(p.voie);
            let (de, a) = ((self.convoi.tete - debut).max(0.0), (self.arret - debut).min(l));
            if de < a && voies.obstacle(*p, de, a).is_some() {
                return false;
            }
            debut += l;
        }
        self.etapes.iter().all(|e| {
            let Some((dernier, avant)) = e.suite.split_last() else { return true };
            avant.iter().all(|p| voies.libre(*p)) && voies.obstacle(*dernier, 0.0, e.arret).is_none()
        })
    }

    /// Ce que fait ce tick un train de type `t` et de cet `ordre` : il freine, attend ou roule. `Some` : la gare
    /// dont il lui faut l'itinéraire.
    fn decider(
        &mut self,
        t: &TypeTrain,
        ordre: OrdreTrain,
        conduit: bool,
        voies: &Voies,
        v: (u64, u64),
    ) -> Option<u32> {
        let OrdreTrain::Rejoindre { gare } = ordre else {
            self.freiner(t);
            self.etat = EtatTrain::Arrete;
            return None;
        };
        if !conduit {
            self.freiner(t);
            self.etat = EtatTrain::SansConducteur;
            return None;
        }
        if self.vers == Some(gare) {
            if self.vu != v {
                self.vu = v;
                if !self.libre(voies) {
                    self.freiner(t);
                }
            }
            return None;
        }
        self.freiner(t);
        (self.arrete() && self.vaine != Some((gare, v))).then_some(gare)
    }

    /// Prend l'itinéraire trouvé vers `gare`, ou attend.
    fn partir(&mut self, gare: u32, trouve: Option<crate::rails::chemin::Chemin>, v: (u64, u64)) {
        let empeche = match &trouve {
            None => Some(EtatTrain::SansVoie),
            Some(c) => c.obstacle.map(|o| match o {
                Obstacle::Courant => EtatTrain::SansCourant,
                Obstacle::Coupure => EtatTrain::VoieCoupee,
            }),
        };
        self.vaine = empeche.map(|_| (gare, v));
        self.etat = empeche.unwrap_or(EtatTrain::EnRoute);
        if let Some(c) = trouve.filter(|_| empeche.is_none()) {
            (self.etapes, self.vers, self.vu) = (c.etapes, Some(gare), v);
        }
    }

    /// Avance d'un tick, sans dépasser son arrêt : il freine à temps.
    fn avancer(&mut self, reseau: &Reseau, t: &TypeTrain) {
        let longueur = t.longueur();
        let reste = self.arret - self.convoi.tete;
        if reste > 0.0 {
            let freinage = (2.0 * t.acceleration * reste).sqrt();
            self.vitesse = (self.vitesse + t.acceleration * DT).min(t.vitesse).min(freinage);
            let avant = self.convoi.tete + (self.vitesse * DT).min(reste);
            self.convoi.tete = avant;
            if avant >= self.arret {
                (self.convoi.tete, self.vitesse) = (self.arret, 0.0);
            }
            let tete = self.convoi.tete;
            reseau.avancer(&mut self.convoi, longueur);
            self.arret -= tete - self.convoi.tete;
            if self.vitesse == 0.0 {
                self.arret = self.convoi.tete;
            }
            self.situer(reseau, t);
            return;
        }
        self.vitesse = 0.0;
        if self.etapes.is_empty() {
            self.gare = self.vers.take();
            return;
        }
        let e = self.etapes.remove(0);
        self.gare = None;
        self.convoi = if e.demi_tour {
            self.inverse = !self.inverse;
            reseau.retourner(&self.convoi, longueur)
        } else {
            reseau.resserrer(std::mem::take(&mut self.convoi), longueur)
        };
        self.convoi.parcours.extend(e.suite);
        let avant = self.convoi.parcours.split_last().map_or(&[][..], |x| x.1);
        self.arret = avant.iter().map(|p| reseau.longueur(p.voie)).sum::<f32>() + e.arret;
    }

    /// Ses attelages, de la tête à la queue du train (sa locomotive, dans quelque sens qu'il roule).
    pub fn attaches(&self, reseau: &Reseau, t: &TypeTrain) -> Vec<Attache> {
        let ou = |depuis_la_tete: f32| {
            let recul = if self.inverse { t.longueur() - depuis_la_tete } else { depuis_la_tete };
            let (pos, assise) = reseau.sur(&self.convoi.parcours, self.convoi.tete - recul);
            Attache { pos: pos.normalized(), assise }
        };
        let mut d = 0.0;
        let mut v = vec![ou(0.0)];
        v.extend(t.voitures.iter().map(|x| {
            d += x.longueur;
            ou(d)
        }));
        v
    }
}

/// Donne un itinéraire aux trains qui ont une gare à rejoindre, et arrête ceux qui ne peuvent plus la rejoindre. Une
/// recherche au plus à chaque passage : la demande la plus ancienne d'abord.
fn decider(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (reseau, coupees, courant): (Res<Reseau>, Res<VoiesCoupees>, Courant),
    mut trains: Query<(&Train, &mut Roulage, &mut OrdreTrain, &Avarie)>,
    a_bord: Query<(&Unite, &ABord, &Sante)>,
    mut recherches: ResMut<Recherches>,
) {
    if !tick.0.is_multiple_of(REFLEXION) {
        return;
    }
    let mut liste: Vec<_> = trains.iter_mut().filter(|(_, r, o, _)| **o != OrdreTrain::Tenir || !r.arrete()).collect();
    if liste.is_empty() {
        if !recherches.0.0.is_empty() {
            recherches.0.0.clear();
        }
        return;
    }
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let conduits: BTreeSet<u32> = a_bord.iter().filter(|(.., s)| !s.inapte()).map(|(_, b, _)| b.vehicule).collect();
    let voies = Voies {
        reseau: &reseau,
        coupees: &coupees,
        courant: reseau.sources().iter().map(|s| courant.donne(*s)).collect(),
    };
    let v = versions(&coupees, &courant);
    let mut demandes = Vec::new();
    for (k, (n, r, ordre, avarie)) in liste.iter_mut().enumerate() {
        let Some(t) = catalogue.train(n.genre) else { continue };
        if avarie.0 >= IMMOBILISE {
            continue;
        }
        if matches!(**ordre, OrdreTrain::Rejoindre { gare } if r.gare == Some(gare)) {
            **ordre = OrdreTrain::Tenir;
        }
        if let Some(gare) = r.decider(t, **ordre, conduits.contains(&n.numero), &voies, v) {
            demandes.push((n.numero, (k, gare)));
        }
    }
    let mut place = 1;
    let servies = recherches.0.servir(tick.0, demandes, |_| std::mem::replace(&mut place, 0) == 1);
    for (numero, (k, gare)) in servies {
        let (n, r, ..) = &mut liste[k];
        let (Some(t), Some(&halte)) = (catalogue.train(n.genre), reseau.haltes().get(&gare)) else { continue };
        let trouve = chercher(&voies, &r.convoi, t.longueur(), halte);
        r.partir(gare, trouve, v);
        info!(numero, "train vers {gare} : {:?}", r.etat);
    }
}

/// Fait rouler les trains ; une fois par seconde, ceux qui roulent s'entendent.
fn rouler(
    (tick, catalogue, reseau): (Res<Tick>, Res<Catalogue>, Res<Reseau>),
    mut trains: Query<(&Train, &mut Roulage)>,
    mut bruit: MessageWriter<BruitRotor>,
) {
    let mut bruits = Vec::new();
    for (n, mut r) in &mut trains {
        if r.arrete() && r.vers.is_none() {
            continue;
        }
        let Some(t) = catalogue.train(n.genre) else { continue };
        r.avancer(&reseau, t);
        if r.vitesse > 0.0 && tick.0.is_multiple_of(PERIODE) && t.portee_bruit > 0.0 {
            bruits.push((n.numero, BruitRotor { de: r.milieu, portee: t.portee_bruit }));
        }
    }
    bruits.sort_unstable_by_key(|x| x.0);
    bruit.write_batch(bruits.into_iter().map(|x| x.1));
}

/// Le souffle des explosions de ce tick entame les trains, sauf leurs voitures en tunnel : le pire de ce que
/// reçoivent leurs attelages. Un train détruit perd son fret.
fn souffler(
    (catalogue, reseau): (Res<Catalogue>, Res<Reseau>),
    mut eclairs: MessageReader<Eclair>,
    mut trains: Query<(&Train, &mut Roulage, &mut Avarie, &mut Wagons)>,
) {
    let explosions: Vec<Explosion> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    for (n, mut r, mut avarie, mut wagons) in &mut trains {
        let Some(t) = catalogue.train(n.genre) else { continue };
        let portee = |x: &Explosion| x.portee(0.5 * t.seuils[0]) + t.longueur();
        if avarie.0 == u8::MAX || explosions.iter().all(|x| x.pos.distance(r.milieu) > portee(x)) {
            continue;
        }
        let exposees: Vec<Pos> =
            r.attaches(&reseau, t).iter().filter(|a| a.assise != Assise::Tunnel).map(|a| a.pos).collect();
        let pire = |x: &Explosion| exposees.iter().map(|p| perte(x.effets_en(*p).1, t.seuils)).max().unwrap_or(0);
        let apres = explosions.iter().fold(avarie.0, |p, x| p.saturating_add(pire(x)));
        if apres == avarie.0 {
            continue;
        }
        avarie.0 = apres;
        info!(numero = n.numero, "train touché par le souffle : {apres}/255 de sa barre de vie perdue");
        if apres >= IMMOBILISE {
            r.freiner(t);
            r.etat = EtatTrain::Immobilise;
            wagons.voyage = None;
        }
        if apres == u8::MAX {
            wagons.stocks.clear();
        }
    }
}

/// Annonce aux quais les trains arrêtés dans une gare tenue ([`crate::quais`]).
fn annoncer(
    (tick, catalogue, gares): (Res<Tick>, Res<Catalogue>, Gares),
    trains: Query<(&Train, &Roulage, &OrdreTrain)>,
    mut arrets: MessageWriter<Arret>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    arrets.write_batch(trains.iter().filter_map(|(n, r, ordre)| {
        let gare = r.gare.filter(|&k| r.arrete() && gares.tenue.tenu(k))?;
        let t = catalogue.train(n.genre)?;
        Some(Arret {
            contenant: n.numero,
            pos: r.milieu,
            ou: Arrimage::AuLieu(gare),
            navire: None,
            places: (t.passagers, t.vehicules),
            debarque: matches!(ordre, OrdreTrain::Debarquer { .. }),
        })
    }));
}

/// Un train qui a laissé tout son monde en gare tient.
fn tous_a_terre(mut finis: MessageReader<TousATerre>, mut trains: Query<(&Train, &mut OrdreTrain)>) {
    for f in finis.read() {
        for (_, mut ordre) in trains.iter_mut().filter(|(n, _)| n.numero == f.contenant) {
            if matches!(*ordre, OrdreTrain::Debarquer { .. }) {
                *ordre = OrdreTrain::Tenir;
            }
        }
    }
}

/// Hors d'une gare tenue, ceux qui sont à pied descendent au bord de la voie, au milieu du train ; ni sur un pont, ni
/// en tunnel. Tous descendus, le train tient ; ses véhicules y restent.
#[allow(clippy::type_complexity)]
fn descendre(
    (tick, catalogue, gares): (Res<Tick>, Res<Catalogue>, Gares),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    mut trains: Query<(&Train, &Roulage, &mut OrdreTrain)>,
    (a_bord, au_sol): (Query<(&Unite, &ABord)>, Query<(&Unite, &Mobile)>),
    (mut sortie, mut a_terre): (MessageWriter<Debarque>, MessageWriter<MiseATerre>),
    mut activer: MessageWriter<ActiverTile>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let ici = |r: &Roulage| r.arrete() && !r.gare.is_some_and(|k| gares.tenue.tenu(k));
    let mut liste: Vec<_> =
        trains.iter_mut().filter(|(_, r, o)| matches!(**o, OrdreTrain::Debarquer { .. }) && ici(r)).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let vehicule = |u: &Unite| catalogue.est_vehicule(u.genre);
    let greve = Greve { actives: &actives, tiles: &tiles };
    let mut pris: Vec<(Pos, bool)> = au_sol.iter().map(|(u, m)| (m.pos, vehicule(u))).collect();
    for (n, r, ordre) in &mut liste {
        let mut a_pied: Vec<(u32, bool)> = a_bord
            .iter()
            .filter(|(u, b)| b.vehicule == n.numero && !vehicule(u))
            .map(|(u, _)| (u.numero, false))
            .collect();
        if a_pied.is_empty() || r.assise != Assise::Sol {
            **ordre = OrdreTrain::Tenir;
            continue;
        }
        activer.write(ActiverTile(r.milieu.tile));
        if greve.case_de(r.milieu).is_none() {
            continue;
        }
        a_pied.sort_unstable();
        let places = greve.places(r.milieu, 0.0, &a_pied, &pris);
        info!(numero = n.numero, "train : {} personnes descendent sur {}", places.len(), a_pied.len());
        if places.is_empty() {
            **ordre = OrdreTrain::Tenir;
        }
        for (unite, pos) in places {
            pris.push((pos, false));
            sortie.write(Debarque { unite, pos });
            a_terre.write(MiseATerre { unite });
        }
    }
}

/// Les trains qui attendent, et ceux qu'un souffle a immobilisés alors qu'ils servaient.
#[derive(SystemParam)]
pub struct Arretes<'w, 's> {
    trains: Query<'w, 's, (&'static Train, &'static Roulage, &'static OrdreTrain, &'static Wagons)>,
}

impl Arretes<'_, '_> {
    /// L'alerte de chacun ([`GenreAlerte::TrainArrete`]) : son numéro, où il est.
    pub fn alertes(&self) -> impl Iterator<Item = (u32, GenreAlerte, Pos)> + '_ {
        let arretes = self.trains.iter().filter(|(_, r, ordre, wagons)| match r.etat {
            EtatTrain::Arrete | EtatTrain::EnRoute => false,
            EtatTrain::Immobilise => **ordre != OrdreTrain::Tenir || !wagons.stocks.is_empty(),
            _ => true,
        });
        arretes.map(|(n, r, ..)| (n.numero, GenreAlerte::TrainArrete, r.milieu))
    }
}

/// Un train et tout ce qu'en montre le client.
pub type VueTrain = (&'static Train, &'static Roulage, &'static OrdreTrain, &'static Wagons, &'static Avarie);

/// Train vu par le client ; `attaches` : ses attelages ([`Roulage::attaches`]), `unites` : ce qu'il a à bord.
pub fn train_vu(
    (catalogue, lieux): (&Catalogue, &Lieux),
    (n, r, ordre, wagons, avarie): (&Train, &Roulage, &OrdreTrain, &Wagons, &Avarie),
    (attaches, unites): (Vec<Attache>, u32),
) -> TrainVue {
    let port = |gare: u32| lieux.rang(gare).map(|(categorie, rang)| Port { categorie, rang });
    let vers = match *ordre {
        OrdreTrain::Rejoindre { gare } => port(gare),
        _ => None,
    };
    TrainVue {
        numero: n.numero,
        genre: n.genre.0,
        attaches,
        vitesse: r.vitesse.round().clamp(0.0, 255.0) as u8,
        etat: r.etat,
        a_quai: r.gare.filter(|_| r.arrete()).and_then(port),
        vers,
        unites: unites.min(u32::from(u16::MAX)) as u16,
        tonnes: wagons.tonnes(catalogue),
        perte: avarie.0,
    }
}
