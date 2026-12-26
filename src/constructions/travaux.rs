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
    Batisseur, Construction, Degager, EMPILE, Ouvrage, PERIODE, PORTEE_TRAVAIL, Reparation, cases_fermees, parts,
    rendre, rouvrir,
};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::corps::Corps;
use crate::logistique::{Demandeur, Livraison, StocksATerre};
use crate::mairies::Ruines;
use crate::tiles::terrain::centre_de_case;
use crate::tiles::{Bloquer, Debloquer, Fermeture, TilesActives};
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
}

/// Des zombies ou des corps (à évacuer avant de bâtir, A-16) sont dans l'emprise. Les corps pris
/// sous des gravats ou une épave n'arrêtent pas leur déblaiement, ni la reconstruction d'une mairie : personne ne peut les
/// y ramasser avant. Celle-ci attend aussi que les zombies quittent sa ruine, où ses murs les prendraient. Sous un pont
/// du génie, les zombies marchent au fond et les corps y restent : ils ne gênent pas.
fn emprise_occupee(
    t: &TypeConstruction,
    emprise: &Emprise,
    (actives, zombies): (&TilesActives, &Query<&Zombies>),
    corps: &Corps,
    ruines: &Ruines,
) -> bool {
    if t.pont.is_some() {
        return false;
    }
    let zombie = |(id, k): (TileId, usize)| {
        let z = actives.0.get(&id).and_then(|&e| zombies.get(e).ok());
        z.and_then(|z| z.occupation.get(k)).is_some_and(|n| *n > 0)
    };
    let corps_genants = !matches!(t.remise, Some(Remise::Gravats | Remise::Epaves | Remise::Mairie));
    let ruine = ruines.sous(emprise).filter(|_| t.remise == Some(Remise::Mairie));
    let murs = ruine.and_then(|n| ruines.mairies.get(&n)).into_iter().flat_map(|r| &r.murs);
    let mut dans_les_murs = murs.flat_map(|(id, cases)| cases.iter().map(|k| (*id, *k as usize)));
    emprise.cases().into_iter().any(|c| zombie(c) || (corps_genants && corps.en(centre_de_case(c.0, c.1)) > 0))
        || dans_les_murs.any(zombie)
}

/// Reçoit les matériaux, compte les bâtisseurs ([`Batisseur`]), fait avancer les ouvrages ; une
/// construction qui s'achève ferme ses cases, une construction qu'on commence à démonter les
/// rouvre. Une fois par seconde, l'emprise d'un chantier est examinée : des unités ([`Degager`]),
/// des zombies ou des corps l'occupent, il attend.
#[allow(clippy::too_many_arguments)]
pub(super) fn travailler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<Livraison>,
    actives: Res<TilesActives>,
    (zombies, corps, ruines): (Query<&Zombies>, Res<Corps>, Res<Ruines>),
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
    let occupes: BTreeSet<u32> = occupes.read().map(|d| d.chantier).collect();
    let graine = catalogue.hash_court();
    let examen = tick.0.is_multiple_of(PERIODE);
    let mut liste: Vec<Mut<Construction>> = constructions.iter_mut().collect();
    liste.sort_unstable_by_key(|c| c.numero);
    let etages: Vec<Etage> = liste.iter().map(|c| Etage::de(c)).collect();
    let mut a_bloquer: BTreeMap<(TileId, Fermeture), Vec<u32>> = BTreeMap::new();
    let mut entamees: Vec<Construction> = Vec::new();
    for c in liste.iter_mut() {
        let Some(ouvrage) = c.ouvrage() else {
            // Rien à y faire : ni bâtisseurs, ni drapeaux.
            if c.presents != 0 || c.attente != 0 || c.drapeaux != 0 {
                (c.presents, c.attente, c.drapeaux) = (0, 0, 0);
            }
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
        let assez = presents >= t.batisseurs_min;
        if ouvrage == Ouvrage::Reparer && assez && c.reparation.is_none() {
            c.entamer_reparation(t);
        }
        // Emprise d'un chantier occupée (unités, zombies, corps) : examinée une fois par seconde.
        let occupee = c.a_vider(t)
            && if examen {
                occupes.contains(&c.numero)
                    || (ouvrage == Ouvrage::Batir
                        && emprise_occupee(t, &emprise, (&actives, &zombies), &corps, &ruines))
            } else {
                c.drapeaux & C_OCCUPEE != 0
            };
        // Sans l'élément du dessous, le chantier attend aussi, sans que son emprise soit occupée ;
        // on démonte une pile par le haut. Cherché seulement s'il est prêt : un plan a des milliers
        // d'éléments.
        let a_son_tour = || match ouvrage {
            Ouvrage::Batir => c.niveau == 0 || etages.iter().any(|e| e.batie && e.en(c, c.niveau - 1)),
            Ouvrage::Reparer => true,
            Ouvrage::Demonter => !etages.iter().any(|e| e.en(c, c.niveau + 1)),
        };
        let etait_batie = c.batie();
        let pret = assez && c.manque.is_empty() && !occupee && a_son_tour();
        if pret {
            // Rendement : les parts d'un tick de plus, avec la chance du bonus moyen.
            let x = beta1_common::rng::uniform(beta1_common::rng::hash3(graine, u64::from(c.numero), tick.0));
            let gain =
                parts(t, equipe.hommes, equipe.bras) + if x < equipe.bonus { u32::from(t.batisseurs_min) } else { 0 };
            c.avancer(ouvrage, gain, t);
            au_travail.write_batch(equipe.engins.into_iter().map(|unite| AuTravail { unite }));
        }
        // Sans avancer, ses bâtisseurs là (pas en route) : le temps compte, vers le blocage.
        let attente = if pret || presents == 0 { 0 } else { c.attente.saturating_add(1) };
        if c.attente != attente {
            c.attente = attente;
        }
        // Matériaux : il en manque après la demande de ses bâtisseurs (aucun dépôt à portée ne les a).
        let materiaux = !c.manque.is_empty()
            && if examen { avaient_demande } else { c.drapeaux & C_MATERIAUX != 0 && presents > 0 };
        let drapeaux = if c.ouvrage().is_none() {
            0
        } else {
            (if assez { 0 } else { C_BATISSEURS })
                | (if materiaux { C_MATERIAUX } else { 0 })
                | (if occupee { C_OCCUPEE } else { 0 })
                | (if attente >= ATTENTE_BLOQUE { C_BLOQUE } else { 0 })
                | (if c.demontage { C_DEMONTAGE } else { 0 })
        };
        if c.drapeaux != drapeaux {
            if drapeaux & C_BLOQUE != 0 && c.drapeaux & C_BLOQUE == 0 {
                info!(numero = c.numero, "chantier bloqué ({drapeaux:#x})");
            }
            c.drapeaux = drapeaux;
        }
        if !etait_batie && c.batie() {
            info!(numero = c.numero, "construction bâtie : {} niveau {}", t.id, c.niveau);
            for (par, (id, k)) in cases_fermees(c, t).into_iter().flat_map(|(p, l)| l.into_iter().map(move |x| (p, x)))
            {
                a_bloquer.entry((id, par)).or_default().push(k as u32);
            }
        } else if etait_batie && !c.batie() {
            info!(numero = c.numero, "construction : démontage commencé");
            entamees.push((**c).clone());
        }
    }
    rouvrir(&catalogue, &entamees, liste.iter().map(|c| &**c), &mut debloquer, &mut bloquer);
    bloquer.write_batch(a_bloquer.into_iter().map(|((tile, par), cases)| Bloquer { tile, cases, par }));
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
