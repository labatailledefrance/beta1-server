//! Logistique (SYSTEMES, cargaison et logistique ; G-03, D-03, D-05) : dépôts,
//! cargaisons, prélèvements, chargement et déchargement.
//!
//! - **Dépôts** ([`Depot`]) : un point, un rayon et des stocks par ressource, communs à
//!   tous, sans limite de capacité. Ceux du scénario, et les **dépôts au sol** qu'un
//!   véhicule crée en déchargeant hors d'un dépôt : rayon court, ils disparaissent vides.
//! - **Cargaisons** ([`Cargaison`]) : un véhicule qui a du fret au catalogue porte des
//!   lots sur son plateau (masse et volume limités, emballage compris dans le volume de
//!   la ressource) et un liquide dans sa citerne, s'il en a une.
//! - **Service** : un plugin qui a besoin d'une ressource envoie une [`Demande`] ; le
//!   premier dépôt à portée qui en a la sert (par numéro), puis, à défaut, un **dépôt
//!   mobile** : un véhicule logistique à l'arrêt à moins de [`RAYON_MOBILE`] (D-05). Il
//!   répond par une [`Livraison`]. Comme une file de requêtes traitée dans l'ordre des
//!   numéros des demandeurs : le résultat ne dépend pas de l'ordre d'arrivée.
//! - **Manutention** : l'ordre `Charger` (D-03) passe par quatre étapes, que le plugin
//!   des unités fait avancer ([`crate::unites::Etape`]) ; ici, le chargement au dépôt A
//!   et le déchargement en B, au débit de manutention du véhicule, puis un
//!   [`EtapeFinie`]. Décharger auprès d'une unité, c'est s'arrêter près d'elle : le
//!   véhicule la ravitaille ensuite en dépôt mobile.
//!
//! Viendront l'emballage (caisses, palettes, conteneurs), les ordres permanents
//! (navettes, « tenir ce groupe ravitaillé ») et les mairies comme dépôts par défaut.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{Fret, IdRessource, UniteCompte};
use beta1_common::geo::Pos;
use beta1_common::protocol::Destination;

use crate::app::{Phase, ScenarioEnCours};
use crate::catalogue::Catalogue;
use crate::unites::{Etape, Mobile, Ordre, Unite};
use crate::zombies::DT;

/// Rayon où un véhicule logistique à l'arrêt ravitaille ceux qui l'entourent (m).
pub const RAYON_MOBILE: f32 = 25.0;
/// Rayon d'un dépôt au sol (m).
pub const RAYON_SOL: f32 = 15.0;
/// Sous cette vitesse lissée, un véhicule est à l'arrêt (m/s).
const ARRET: f32 = 0.2;
/// Quantité sous laquelle un lot est vide.
const VIDE: f32 = 1e-4;

/// Dépôt : un stock par ressource, puisé dans un rayon.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Depot {
    /// Numéro : rang dans le scénario, puis [`ProchainDepot`] ; ordre de service et du hash d'état.
    pub numero: u32,
    /// Position.
    pub pos: Pos,
    /// Rayon où l'on y puise (m).
    pub rayon: f32,
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
    /// Dépôt au sol, né d'un déchargement : il disparaît une fois vide.
    pub sol: bool,
}

impl Depot {
    /// Quantité de `r`.
    pub fn quantite(&self, r: IdRessource) -> f32 {
        quantite(&self.stocks, r)
    }
}

/// Numéro du prochain dépôt (au sol).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProchainDepot(pub u32);

/// Cargaison d'un véhicule logistique.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Cargaison {
    /// Plateau : (ressource, quantité), ressources strictement croissantes.
    pub lots: Vec<(IdRessource, f32)>,
    /// Citerne : un liquide à la fois.
    pub citerne: Option<(IdRessource, f32)>,
    /// Manutention en cours : (tick de l'ordre, quantité déjà chargée ou déchargée).
    pub transfert: (u64, f32),
}

impl Cargaison {
    /// Quantité de `r`, plateau et citerne.
    pub fn quantite(&self, r: IdRessource) -> f32 {
        quantite(&self.lots, r) + self.citerne.filter(|c| c.0 == r).map_or(0.0, |c| c.1)
    }

    /// Masse (kg), citerne comprise.
    pub fn masse(&self, catalogue: &Catalogue) -> f32 {
        let m = |&(r, q): &(IdRessource, f32)| catalogue.ressource(r).map_or(0.0, |t| t.masse * q);
        self.lots.iter().map(m).sum::<f32>() + self.citerne.as_ref().map_or(0.0, m)
    }

    /// Volume du plateau (L).
    pub fn volume(&self, catalogue: &Catalogue) -> f32 {
        self.lots.iter().map(|&(r, q)| catalogue.ressource(r).map_or(0.0, |t| t.volume * q)).sum()
    }

    /// Quantité de `r` qu'on peut encore y mettre.
    pub fn place(&self, catalogue: &Catalogue, fret: &Fret, r: IdRessource) -> f32 {
        let Some(t) = catalogue.ressource(r) else { return 0.0 };
        let par_masse = if t.masse > 0.0 { (fret.masse - self.masse(catalogue)) / t.masse } else { f32::INFINITY };
        let lieu = if self.en_citerne(catalogue, fret, r) {
            fret.citerne - self.citerne.map_or(0.0, |c| c.1)
        } else if t.volume > 0.0 {
            (fret.volume - self.volume(catalogue)) / t.volume
        } else {
            f32::INFINITY
        };
        par_masse.min(lieu).max(0.0)
    }

    /// `r` va dans la citerne : un liquide, une citerne vide ou qui en a déjà.
    fn en_citerne(&self, catalogue: &Catalogue, fret: &Fret, r: IdRessource) -> bool {
        fret.citerne > 0.0
            && catalogue.ressource(r).is_some_and(|t| t.unite == UniteCompte::Litre)
            && self.citerne.is_none_or(|c| c.0 == r)
    }

    /// Ajoute `q` de `r` (sans contrôle de place).
    pub fn ajouter(&mut self, catalogue: &Catalogue, fret: &Fret, r: IdRessource, q: f32) {
        if self.en_citerne(catalogue, fret, r) {
            let avant = self.citerne.map_or(0.0, |c| c.1);
            self.citerne = Some((r, avant + q));
        } else {
            ajouter(&mut self.lots, r, q);
        }
    }

    /// Retire jusqu'à `q` de `r`, la citerne d'abord ; rend ce qui a été retiré.
    pub fn retirer(&mut self, r: IdRessource, q: f32) -> f32 {
        let mut reste = q;
        if let Some((c, v)) = self.citerne
            && c == r
        {
            let pris = v.min(reste);
            reste -= pris;
            self.citerne = (v - pris > VIDE).then_some((c, v - pris));
        }
        reste -= retirer(&mut self.lots, r, reste);
        q - reste
    }

    /// Lots, plateau et citerne réunis, ressources strictement croissantes.
    pub fn tout(&self) -> Vec<(IdRessource, f32)> {
        let mut v = self.lots.clone();
        if let Some((r, q)) = self.citerne {
            ajouter(&mut v, r, q);
        }
        v
    }
}

/// Quantité de `r` dans une liste triée.
fn quantite(liste: &[(IdRessource, f32)], r: IdRessource) -> f32 {
    liste.binary_search_by_key(&r, |x| x.0).map_or(0.0, |k| liste[k].1)
}

/// Ajoute `q` de `r` à une liste triée.
fn ajouter(liste: &mut Vec<(IdRessource, f32)>, r: IdRessource, q: f32) {
    match liste.binary_search_by_key(&r, |x| x.0) {
        Ok(k) => liste[k].1 += q,
        Err(k) => liste.insert(k, (r, q)),
    }
}

/// Retire jusqu'à `q` de `r` d'une liste triée (un lot vide disparaît) ; rend ce qui a été retiré.
fn retirer(liste: &mut Vec<(IdRessource, f32)>, r: IdRessource, q: f32) -> f32 {
    let Ok(k) = liste.binary_search_by_key(&r, |x| x.0) else { return 0.0 };
    let pris = liste[k].1.min(q).max(0.0);
    liste[k].1 -= pris;
    if liste[k].1 <= VIDE {
        liste.remove(k);
    }
    pris
}

/// Demande d'une ressource (phase Logistique, avant [`Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Demande {
    /// Numéro du demandeur : unité, aéronef, ou chantier.
    pub demandeur: u32,
    /// Le demandeur est un chantier (leurs numéros sont une autre suite).
    pub chantier: bool,
    /// Où il est.
    pub pos: Pos,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité voulue.
    pub quantite: f32,
}

/// Ce qu'un dépôt a donné (phase Logistique, après [`Service`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Livraison {
    /// Numéro du demandeur.
    pub demandeur: u32,
    /// Le demandeur est un chantier.
    pub chantier: bool,
    /// Ressource donnée (celle de la demande).
    pub ressource: IdRessource,
    /// Quantité donnée, plus de zéro.
    pub quantite: f32,
}

/// Livraisons de ce tick aux unités et aéronefs (pas aux chantiers), par (demandeur, ressource).
pub fn livrees<'a>(livraisons: impl Iterator<Item = &'a Livraison>) -> BTreeMap<(u32, IdRessource), f32> {
    livraisons.filter(|l| !l.chantier).fold(BTreeMap::new(), |mut m, l| {
        *m.entry((l.demandeur, l.ressource)).or_insert(0.0) += l.quantite;
        m
    })
}

/// Une étape de manutention finie (phase Logistique) : le plugin des unités passe à la suivante.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtapeFinie {
    /// Véhicule.
    pub unite: u32,
    /// Tick de son ordre : une étape d'un ordre remplacé depuis ne compte pas.
    pub depuis: u64,
}

/// Service des demandes : les demandeurs se rangent avant, les livraisons se lisent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Service;

/// Plugin de la logistique.
pub struct LogistiquePlugin;

impl Plugin for LogistiquePlugin {
    fn build(&self, app: &mut App) {
        let depots: Vec<Depot> = app
            .world()
            .resource::<ScenarioEnCours>()
            .0
            .as_ref()
            .map(|s| {
                s.depots
                    .iter()
                    .enumerate()
                    .map(|(k, d)| Depot {
                        numero: k as u32,
                        pos: d.position,
                        rayon: d.rayon,
                        stocks: d.stocks.clone(),
                        sol: false,
                    })
                    .collect()
            })
            .unwrap_or_default();
        app.insert_resource(ProchainDepot(depots.len() as u32));
        for d in depots {
            app.world_mut().spawn(d);
        }
        app.add_message::<Demande>()
            .add_message::<Livraison>()
            .add_message::<EtapeFinie>()
            .add_systems(FixedUpdate, equiper.in_set(Phase::Tiles).after(crate::unites::Deploiement))
            .add_systems(FixedUpdate, servir.in_set(Phase::Logistique).in_set(Service))
            .add_systems(FixedUpdate, manutentionner.in_set(Phase::Logistique).after(Service))
            .add_systems(FixedUpdate, retirer_vides.in_set(Phase::Nettoyage));
    }
}

/// Fret du type d'une unité, si c'est un véhicule logistique.
pub fn fret(catalogue: &Catalogue, u: &Unite) -> Option<Fret> {
    catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).and_then(|v| v.fret)
}

/// Une cargaison vide aux véhicules logistiques qui viennent d'être déployés.
fn equiper(catalogue: Res<Catalogue>, nouveaux: Query<(Entity, &Unite), Without<Cargaison>>, mut commands: Commands) {
    for (e, u) in &nouveaux {
        if fret(&catalogue, u).is_some() {
            commands.entity(e).insert(Cargaison::default());
        }
    }
}

/// À l'arrêt.
fn a_l_arret(m: &Mobile) -> bool {
    m.vitesse[0].hypot(m.vitesse[1]) < ARRET
}

/// Sert les demandes par numéro de demandeur croissant : au premier dépôt à portée qui a la
/// ressource, sinon au premier véhicule logistique à l'arrêt à portée qui en porte.
fn servir(
    mut lues: MessageReader<Demande>,
    mut depots: Query<&mut Depot>,
    mut mobiles: Query<(&Unite, &Mobile, &mut Cargaison)>,
    mut livraisons: MessageWriter<Livraison>,
) {
    let mut demandes: Vec<&Demande> = lues.read().collect();
    if demandes.is_empty() {
        return;
    }
    demandes.sort_by_key(|d| (d.chantier, d.demandeur));
    let mut liste: Vec<Mut<Depot>> = depots.iter_mut().collect();
    liste.sort_by_key(|d| d.numero);
    let mut vehicules: Vec<_> = mobiles.iter_mut().filter(|(_, m, _)| a_l_arret(m)).collect();
    vehicules.sort_by_key(|(u, ..)| u.numero);
    for d in demandes {
        if d.quantite.is_nan() || d.quantite <= 0.0 {
            continue;
        }
        let mut donne = 0.0;
        for depot in liste.iter_mut() {
            if depot.pos.distance(d.pos) > depot.rayon || depot.quantite(d.ressource) <= 0.0 {
                continue;
            }
            donne = retirer(&mut depot.stocks, d.ressource, d.quantite);
            // Un dépôt du scénario garde la ligne d'une ressource épuisée (le client la voit à 0).
            if !depot.sol && depot.quantite(d.ressource) == 0.0 && donne > 0.0 {
                ajouter(&mut depot.stocks, d.ressource, 0.0);
            }
            break;
        }
        if donne == 0.0 {
            for (u, m, c) in vehicules.iter_mut() {
                let soi = !d.chantier && u.numero == d.demandeur;
                if soi || m.pos.distance(d.pos) > RAYON_MOBILE || c.quantite(d.ressource) <= 0.0 {
                    continue;
                }
                donne = c.retirer(d.ressource, d.quantite);
                break;
            }
        }
        if donne > 0.0 {
            livraisons.write(Livraison {
                demandeur: d.demandeur,
                chantier: d.chantier,
                ressource: d.ressource,
                quantite: donne,
            });
        }
    }
}

/// Chargement au dépôt A et déchargement en B des véhicules qui en sont à cette étape, à
/// leur débit, par numéro croissant ; une étape finie s'annonce par un [`EtapeFinie`].
fn manutentionner(
    catalogue: Res<Catalogue>,
    mut prochain: ResMut<ProchainDepot>,
    mut vehicules: Query<(&Unite, &Mobile, &Ordre, &mut Cargaison)>,
    mut depots: Query<&mut Depot>,
    mut finies: MessageWriter<EtapeFinie>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> = vehicules
        .iter_mut()
        .filter(|(_, _, o, _)| matches!(o, Ordre::Charger { etape: Etape::Chargement | Etape::Dechargement, .. }))
        .collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_by_key(|(u, ..)| u.numero);
    let mut stocks: Vec<Mut<Depot>> = depots.iter_mut().collect();
    stocks.sort_by_key(|d| d.numero);
    for (u, m, ordre, c) in liste.iter_mut() {
        let Ordre::Charger { depot, ressource, quantite, vers, etape, depuis, .. } = **ordre else { continue };
        let Some(f) = fret(&catalogue, u) else { continue };
        let Some(t) = catalogue.ressource(ressource) else { continue };
        if c.transfert.0 != depuis {
            c.transfert = (depuis, 0.0);
        }
        // Ce que le débit permet en un tick, dans l'unité de compte de la ressource.
        let debit = if t.masse > 0.0 { f.debit * DT / t.masse } else { f32::INFINITY };
        let fin = EtapeFinie { unite: u.numero, depuis };
        match etape {
            Etape::Chargement => {
                let voulu = if quantite > 0.0 { quantite - c.transfert.1 } else { f32::INFINITY };
                let place = c.place(&catalogue, &f, ressource);
                let Some(d) = stocks.iter_mut().find(|d| d.numero == depot) else {
                    finies.write(fin);
                    continue;
                };
                let pris = if m.pos.distance(d.pos) <= d.rayon {
                    retirer(&mut d.stocks, ressource, debit.min(voulu).min(place))
                } else {
                    0.0
                };
                if !d.sol && pris > 0.0 && d.quantite(ressource) == 0.0 {
                    ajouter(&mut d.stocks, ressource, 0.0);
                }
                c.ajouter(&catalogue, &f, ressource, pris);
                c.transfert.1 += pris;
                // Fini : la quantité voulue, le plein, ou plus rien à prendre.
                if pris < debit.min(voulu) || voulu - pris <= VIDE {
                    info!("véhicule {} : {:.1} chargés au dépôt {depot}", u.numero, c.transfert.1);
                    finies.write(fin);
                }
            }
            Etape::Dechargement => {
                let pose = match vers {
                    // Auprès d'une unité : il reste là, dépôt mobile.
                    Destination::Unite(_) => {
                        finies.write(fin);
                        continue;
                    }
                    Destination::Depot(n) => Some(n),
                    Destination::Point(_) => None,
                };
                let donne = c.retirer(ressource, debit);
                c.transfert.1 += donne;
                if donne > 0.0 {
                    let cible = match pose {
                        Some(n) => stocks.iter_mut().find(|d| d.numero == n),
                        // En un point : dans le dépôt où il se trouve, s'il y en a un.
                        None => stocks.iter_mut().find(|d| d.pos.distance(m.pos) <= d.rayon),
                    };
                    match cible {
                        Some(d) => ajouter(&mut d.stocks, ressource, donne),
                        // Hors d'un dépôt (ou le dépôt visé a disparu) : un dépôt au sol
                        // naît sous le véhicule.
                        None => {
                            let numero = prochain.0;
                            prochain.0 += 1;
                            info!("dépôt au sol {numero} posé par le véhicule {}", u.numero);
                            commands.spawn(Depot {
                                numero,
                                pos: m.pos,
                                rayon: RAYON_SOL,
                                stocks: vec![(ressource, donne)],
                                sol: true,
                            });
                        }
                    }
                }
                if c.quantite(ressource) <= VIDE {
                    info!("véhicule {} : {:.1} déchargés", u.numero, c.transfert.1);
                    finies.write(fin);
                }
            }
            Etape::VersA | Etape::VersB => {}
        }
    }
}

/// Les dépôts au sol vides disparaissent.
fn retirer_vides(depots: Query<(Entity, &Depot)>, mut commands: Commands) {
    for (e, d) in &depots {
        if d.sol && d.stocks.iter().all(|(_, q)| *q <= VIDE) {
            commands.entity(e).despawn();
        }
    }
}

crate::sauvegarde::format::sauver_struct!(Depot { numero, pos, rayon, stocks, sol });
crate::sauvegarde::format::sauver_struct!(Cargaison { lots, citerne, transfert });
