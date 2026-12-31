//! Travaux des constructions (phase Logistique, après le service des dépôts) : bâtir un chantier,
//! réparer une construction endommagée, en démonter une ([`Ouvrage`]). Les trois avancent de la
//! même façon : assez de bâtisseurs à pied d'œuvre, tous les matériaux, d'autant plus vite qu'ils
//! sont nombreux, jusqu'au double du minimum.
//!
//! - **Bâtir** : l'emprise doit être libre et l'élément du dessous bâti ; bâtie, elle ferme ses
//!   cases.
//! - **Réparer** : à l'arrivée de ses bâtisseurs, une tranche est fixée ([`Reparation`]) : les
//!   dégâts du moment, leurs matériaux et leur travail au prorata. La barre de vie remonte à
//!   mesure du travail ; les dégâts subis entre-temps font la tranche suivante.
//! - **Démonter** : le travail du chantier se défait, plus vite qu'il ne s'est fait
//!   (`solidite.demontage`) ; dès le premier, elle n'est plus bâtie et rouvre ses cases ; à zéro,
//!   elle disparaît et laisse une part de ses matériaux ([`retirer`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{IdConstruction, IdRessource, Remise, TypeConstruction};
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{ATTENTE_BLOQUE, C_BATISSEURS, C_BLOQUE, C_DEMONTAGE, C_MATERIAUX, C_OCCUPEE, INTACTE};

use super::{
    Batisseur, Construction, Degager, EMPILE, Ouvrage, PORTEE_TRAVAIL, Reparation, au_tour_des_chantiers, fermetures,
    parts, rendre, rouvrir,
};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::corps::Corps;
use crate::logistique::{Demandeur, Livraison, StocksATerre};
use crate::mairies::Ruines;
use crate::tiles::terrain::centre_de_case;
use crate::tiles::{Bloquer, Debloquer, TilesActives};
use crate::vehicules::AuTravail;
use crate::zombies::Zombies;

/// Place d'un élément dans sa pile, au début du tick.
struct Etage {
    genre: IdConstruction,
    cap: u8,
    niveau: u8,
    pos: Pos,
    batie: bool,
}

impl Etage {
    fn de(c: &Construction) -> Etage {
        Etage { genre: c.genre, cap: c.cap, niveau: c.niveau, pos: c.pos, batie: c.batie() }
    }

    /// Dans la pile de `c`, au niveau `niveau`.
    fn en(&self, c: &Construction, niveau: u8) -> bool {
        self.niveau == niveau && self.genre == c.genre && self.cap == c.cap && self.pos.distance(c.pos) < EMPILE
    }
}

/// L'`ouvrage` de `c` peut-il avancer, vu sa pile ? On bâtit sur l'élément du dessous, on démonte par le haut. Sans son
/// tour, un chantier attend sans que son emprise soit occupée.
fn a_son_tour(c: &Construction, ouvrage: Ouvrage, etages: &[Etage]) -> bool {
    match ouvrage {
        Ouvrage::Batir => c.niveau == 0 || etages.iter().any(|e| e.batie && e.en(c, c.niveau - 1)),
        Ouvrage::Reparer => true,
        Ouvrage::Demonter => !etages.iter().any(|e| e.en(c, c.niveau + 1)),
    }
}

impl Construction {
    /// Reçoit des matériaux livrés.
    fn recevoir(&mut self, livres: Vec<(IdRessource, f32)>) {
        for (ressource, q) in livres {
            if let Some(k) = self.manque.iter().position(|(m, _)| *m == ressource) {
                self.manque[k].1 -= q;
                if self.manque[k].1 <= 1e-3 {
                    self.manque.remove(k);
                }
            }
        }
    }

    /// Fixe une tranche de réparation : tout ce qui manque à sa barre de vie.
    fn entamer_reparation(&mut self, t: &TypeConstruction) {
        let part = 1.0 - self.vie;
        let duree = ((self.duree as f32 * part).ceil() as u32).max(1);
        self.reparation = Some(Reparation { part, travail: 0, duree });
        self.manque = t.cout.iter().map(|&(r, q)| (r, q * part)).filter(|x| x.1 > 1e-3).collect();
    }

    /// Avance l'ouvrage de `gain` parts de travail.
    fn avancer(&mut self, ouvrage: Ouvrage, gain: u32, t: &TypeConstruction) {
        match ouvrage {
            Ouvrage::Batir => self.travail = (self.travail + gain).min(self.duree.max(self.travail + 1)),
            Ouvrage::Reparer => {
                let Some(r) = &mut self.reparation else { return };
                let fait = gain.min(r.duree - r.travail);
                r.travail += fait;
                self.vie = (self.vie + r.part * fait as f32 / r.duree as f32).min(1.0);
                if r.travail >= r.duree {
                    self.reparation = None;
                }
                // Intacte à la vue : elle l'est, sans reste d'arrondi.
                if self.vie_vue() == INTACTE {
                    (self.vie, self.reparation) = (1.0, None);
                }
            }
            Ouvrage::Demonter => {
                let defait = ((gain as f32 / t.solidite.demontage).round() as u32).max(1);
                self.travail = self.travail.saturating_sub(defait);
            }
        }
    }
}

/// Ceux qui sont à pied d'œuvre autour d'un ouvrage.
#[derive(Debug, Default)]
struct Equipe {
    /// Personnes.
    hommes: u16,
    /// Leur bonus moyen.
    bonus: f32,
    /// Bras de leurs engins.
    bras: u16,
    /// Numéros de ces engins, dans l'ordre où ils sont annoncés.
    engins: Vec<u32>,
}

impl Equipe {
    /// Bâtisseurs du type `t` à pied d'œuvre autour de l'emprise.
    fn autour(t: &TypeConstruction, emprise: &Emprise, annonces: &[Batisseur]) -> Equipe {
        let mut e = Equipe::default();
        for b in annonces.iter().filter(|b| t.batie_par(b.genre, b.regiment)) {
            let d = emprise.distance(b.pos);
            match b.engin {
                Some(x) if d <= PORTEE_TRAVAIL + x.demi => {
                    e.bras = e.bras.saturating_add(x.bras);
                    e.engins.push(x.numero);
                }
                None if d <= PORTEE_TRAVAIL => {
                    e.hommes = e.hommes.saturating_add(1);
                    e.bonus += b.bonus;
                }
                _ => {}
            }
        }
        e.bonus /= f32::from(e.hommes.max(1));
        e
    }

    /// Bâtisseurs, bras des engins compris.
    fn presents(&self) -> u16 {
        self.hommes.saturating_add(self.bras)
    }

    /// De quoi faire cet ouvrage à un élément du type `t` : assez de bras, et une grue s'il en faut une.
    fn suffit(&self, t: &TypeConstruction, ouvrage: Ouvrage) -> bool {
        self.presents() >= t.batisseurs_min && (!self.engins.is_empty() || !ouvrage.leve(t))
    }

    /// Travail fait en un tick (parts), selon le `tirage` dans [0, 1[ : les parts d'un tick de plus, avec la chance du
    /// bonus moyen.
    fn travail(&self, t: &TypeConstruction, tirage: f32) -> u32 {
        parts(t, self.hommes, self.bras) + if tirage < self.bonus { u32::from(t.batisseurs_min) } else { 0 }
    }
}

/// Ce qui peut occuper l'emprise d'un ouvrage : des unités, des zombies, des corps.
struct Occupants<'a, 'w, 's> {
    /// L'emprise est examinée à ce tick, une fois par seconde ; entre deux, le dernier constat vaut.
    examen: bool,
    /// Chantiers où sont des unités ([`Degager`]).
    unites: BTreeSet<u32>,
    actives: &'a TilesActives,
    zombies: &'a Query<'w, 's, &'static Zombies>,
    corps: &'a Corps,
    ruines: &'a Ruines,
}

impl Occupants<'_, '_, '_> {
    /// L'emprise de `c`, où l'on fait cet `ouvrage`, est occupée : il attend.
    fn genent(&self, c: &Construction, t: &TypeConstruction, (ouvrage, emprise): (Ouvrage, &Emprise)) -> bool {
        if !c.a_vider(t) {
            return false;
        }
        if !self.examen {
            return c.drapeaux & C_OCCUPEE != 0;
        }
        self.unites.contains(&c.numero) || (ouvrage == Ouvrage::Batir && self.dans_l_emprise(t, emprise))
    }

    /// Des zombies ou des corps (à évacuer avant de bâtir, A-16) sont dans l'emprise. Les corps pris
    /// sous des gravats ou une épave n'arrêtent pas leur déblaiement, ni la reconstruction d'une mairie : personne ne
    /// peut les y ramasser avant. Celle-ci attend aussi que les zombies quittent sa ruine, où ses murs les prendraient.
    /// Sous un pont du génie, les zombies marchent au fond et les corps y restent : ils ne gênent pas.
    fn dans_l_emprise(&self, t: &TypeConstruction, emprise: &Emprise) -> bool {
        if t.pont.is_some() {
            return false;
        }
        let zombie = |(id, k): (TileId, usize)| {
            let z = self.actives.0.get(&id).and_then(|&e| self.zombies.get(e).ok());
            z.and_then(|z| z.occupation.get(k)).is_some_and(|n| *n > 0)
        };
        let corps_genants = !matches!(t.remise, Some(Remise::Gravats | Remise::Epaves | Remise::Mairie));
        let ruine = self.ruines.sous(emprise).filter(|_| t.remise == Some(Remise::Mairie));
        let murs = ruine.and_then(|n| self.ruines.mairies.get(&n)).into_iter().flat_map(|r| &r.murs);
        let mut dans_les_murs = murs.flat_map(|(id, cases)| cases.iter().map(|k| (*id, *k as usize)));
        let corps = |(id, k)| corps_genants && self.corps.en(centre_de_case(id, k)) > 0;
        emprise.cases().into_iter().any(|c| zombie(c) || corps(c)) || dans_les_murs.any(zombie)
    }
}

/// Où en est un ouvrage à la fin d'un tick : ce qui l'arrête, et depuis quand.
struct Avancee {
    /// Il a ses bâtisseurs, et leur grue s'il lui en faut une.
    assez: bool,
    /// Il lui manque des matériaux qu'aucun dépôt à portée n'a.
    materiaux: bool,
    /// Son emprise est occupée.
    occupee: bool,
    /// Ticks passés sans avancer, bâtisseurs présents.
    attente: u32,
}

impl Avancee {
    /// Ce que les clients en voient ; rien une fois l'ouvrage fini.
    fn drapeaux(&self, c: &Construction) -> u8 {
        if c.ouvrage().is_none() {
            return 0;
        }
        let causes = [
            (!self.assez, C_BATISSEURS),
            (self.materiaux, C_MATERIAUX),
            (self.occupee, C_OCCUPEE),
            (self.attente >= ATTENTE_BLOQUE, C_BLOQUE),
            (c.demontage, C_DEMONTAGE),
        ];
        causes.into_iter().filter(|x| x.0).fold(0, |d, x| d | x.1)
    }

    /// La note dans la construction, qui ne change que si elle change.
    fn noter(self, c: &mut Mut<Construction>) {
        if c.attente != self.attente {
            c.attente = self.attente;
        }
        let drapeaux = self.drapeaux(c);
        if c.drapeaux != drapeaux {
            if drapeaux & C_BLOQUE != 0 && c.drapeaux & C_BLOQUE == 0 {
                info!(numero = c.numero, "chantier bloqué ({drapeaux:#x})");
            }
            c.drapeaux = drapeaux;
        }
    }
}

/// Rien à faire à cette construction : ni bâtisseurs, ni drapeaux.
fn au_repos(c: &mut Mut<Construction>) {
    if c.presents != 0 || c.attente != 0 || c.drapeaux != 0 {
        (c.presents, c.attente, c.drapeaux) = (0, 0, 0);
    }
}

/// Reçoit les matériaux, compte les bâtisseurs ([`Batisseur`]), fait avancer les ouvrages ; une
/// construction qui s'achève ferme ses cases, une construction qu'on commence à démonter les
/// rouvre. Une fois par seconde, l'emprise d'un chantier est examinée ([`Occupants`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn travailler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<Livraison>,
    actives: Res<TilesActives>,
    (zombies, corps, ruines): (Query<&'static Zombies>, Res<Corps>, Res<Ruines>),
    (mut lus, mut occupes): (MessageReader<Batisseur>, MessageReader<Degager>),
    mut constructions: Query<&mut Construction>,
    (mut debloquer, mut bloquer): (MessageWriter<Debloquer>, MessageWriter<Bloquer>),
    mut au_travail: MessageWriter<AuTravail>,
) {
    let mut recues: BTreeMap<u32, Vec<(IdRessource, f32)>> = BTreeMap::new();
    for l in livraisons.read() {
        if let Demandeur::Chantier(n) = l.demandeur {
            recues.entry(n).or_default().push((l.ressource, l.quantite));
        }
    }
    // Bâtisseurs à pied d'œuvre, par chantier, dans l'ordre où le plugin des unités les annonce.
    let mut batisseurs: BTreeMap<u32, Vec<Batisseur>> = BTreeMap::new();
    for b in lus.read() {
        batisseurs.entry(b.chantier).or_default().push(*b);
    }
    let examen = au_tour_des_chantiers(tick.0);
    let unites = occupes.read().map(|d| d.chantier).collect();
    let occupants = Occupants { examen, unites, actives: &actives, zombies: &zombies, corps: &corps, ruines: &ruines };
    let graine = catalogue.hash_court();
    let mut liste: Vec<Mut<Construction>> = constructions.iter_mut().collect();
    liste.sort_unstable_by_key(|c| c.numero);
    let etages: Vec<Etage> = liste.iter().map(|c| Etage::de(c)).collect();
    let (mut finies, mut entamees): (Vec<Construction>, Vec<Construction>) = (Vec::new(), Vec::new());
    for c in liste.iter_mut() {
        let Some(ouvrage) = c.ouvrage() else {
            au_repos(c);
            continue;
        };
        let Some(t) = catalogue.construction(c.genre) else { continue };
        let emprise = Emprise::de(t, c.pos, c.cap);
        if let Some(r) = recues.remove(&c.numero) {
            c.recevoir(r);
        }
        let equipe = Equipe::autour(t, &emprise, batisseurs.get(&c.numero).map(Vec::as_slice).unwrap_or_default());
        let presents = equipe.presents();
        // Au tick d'examen, les bâtisseurs du tick d'avant ont demandé les matériaux (et ont été servis).
        let avaient_demande = c.presents > 0 && !c.manque.is_empty();
        if c.presents != presents {
            c.presents = presents;
        }
        let assez = equipe.suffit(t, ouvrage);
        if ouvrage == Ouvrage::Reparer && assez && c.reparation.is_none() {
            c.entamer_reparation(t);
        }
        let occupee = occupants.genent(c, t, (ouvrage, &emprise));
        let etait_batie = c.batie();
        // La pile n'est parcourue que si le reste est prêt : un plan a des milliers d'éléments.
        let pret = assez && c.manque.is_empty() && !occupee && a_son_tour(c, ouvrage, &etages);
        if pret {
            let tirage = beta1_common::rng::uniform(beta1_common::rng::hash3(graine, u64::from(c.numero), tick.0));
            c.avancer(ouvrage, equipe.travail(t, tirage), t);
            au_travail.write_batch(equipe.engins.into_iter().map(|unite| AuTravail { unite }));
        }
        // Sans avancer, ses bâtisseurs là (pas en route) : le temps compte, vers le blocage.
        let attente = if pret || presents == 0 { 0 } else { c.attente.saturating_add(1) };
        // Matériaux : il en manque après la demande de ses bâtisseurs (aucun dépôt à portée ne les a).
        let deja = c.drapeaux & C_MATERIAUX != 0 && presents > 0;
        let materiaux = !c.manque.is_empty() && if examen { avaient_demande } else { deja };
        Avancee { assez, materiaux, occupee, attente }.noter(c);
        if !etait_batie && c.batie() {
            info!(numero = c.numero, "construction bâtie : {} niveau {}", t.id, c.niveau);
            finies.push((**c).clone());
        } else if etait_batie && !c.batie() {
            info!(numero = c.numero, "construction : démontage commencé");
            entamees.push((**c).clone());
        }
    }
    rouvrir(&catalogue, &entamees, liste.iter().map(|c| &**c), &mut debloquer, &mut bloquer);
    bloquer.write_batch(fermetures(&catalogue, finies.iter(), |_| true));
}

/// Les constructions démontées disparaissent et laissent une part de leurs matériaux : où elles étaient, ou aux pieds
/// de qui a replié un pont du génie, qui ne les laisse pas dans l'eau.
pub(super) fn retirer(
    catalogue: Res<Catalogue>,
    constructions: Query<(Entity, &Construction)>,
    mut lus: MessageReader<Batisseur>,
    mut rendus: MessageWriter<StocksATerre>,
    mut commands: Commands,
) {
    let batisseurs: Vec<&Batisseur> = lus.read().collect();
    let mut finies: Vec<(Entity, &Construction)> =
        constructions.iter().filter(|(_, c)| c.demontage && c.travail == 0).collect();
    finies.sort_unstable_by_key(|(_, c)| c.numero);
    for (e, c) in finies {
        if let Some(t) = catalogue.construction(c.genre) {
            info!(numero = c.numero, "construction démontée : {} niveau {}", t.id, c.niveau);
            let la = t.pont.and_then(|_| batisseurs.iter().find(|b| b.chantier == c.numero));
            rendre(
                la.map_or(c.pos, |b| b.pos),
                t.cout.iter().map(|&(r, q)| (r, q * t.solidite.recuperation)),
                &mut rendus,
            );
        }
        commands.entity(e).despawn();
    }
}
