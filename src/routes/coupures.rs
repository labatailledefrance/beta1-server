//! Coupures du réseau routier (A-07, B-05) : ponts endommagés ou détruits, cratères, gravats, constructions.
//!
//! Chaque **cause** ([`Cause`]) coupe des arêtes pour certaines classes d'itinéraire : un bit par
//! classe, dans l'ordre du catalogue (un cratère n'arrête que les roues trop larges pour passer
//! à côté, un pont détruit, des gravats ou un mur tout le monde). Les coupures voulues s'appliquent au
//! réseau en **tâche de fond** : une nouvelle version du réseau est calculée à partir de celle en
//! service (personnalisation partielle, poids en pages copiées sur écriture), et prend sa place au tick
//! fixé [`DELAI`] après le lancement, que la simulation attend si besoin (A-12). Une seule à la
//! fois : ce qui change pendant ce temps part au lancement suivant. Analogie : un déploiement
//! bleu-vert de la table de routage, basculé à une heure fixée d'avance.
//!
//! Les itinéraires en cours de calcul gardent la version qu'ils ont prise ; à la bascule, le
//! message [`ReseauModifie`] donne les arêtes qu'elle vient de couper, et fait refaire les
//! trajets qui y passent.
//!
//! Avant la mise en service du réseau (la première minute de la partie), une explosion ne coupe
//! aucune route : les arêtes ne sont pas encore connues. Les gravats et les constructions, retenus par
//! tile, les coupent à ce moment ([`super::gravats`], [`super::barrages`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::geo::TileId;
use beta1_common::graph::RoadGraph;

use super::{Reseau, Routes};
use crate::app::Tick;
use crate::catalogue::{Catalogue, ClasseItineraire};
use crate::explosions::Eclair;

/// Délai entre le lancement d'une application des coupures et sa bascule : 1 s.
pub const DELAI: u64 = crate::app::secondes(1);

/// Distance au-delà du rayon d'un cratère où chercher les chaussées qu'il touche (m) : la
/// demi-largeur des plus larges.
const DEMI_CHAUSSEE_MAX: f64 = 15.0;

/// Ce qui coupe des routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cause {
    /// Pont (traversée) endommagé ou détruit, désigné par sa plus petite arête.
    Pont(u32),
    /// Cratère, désigné par l'identifiant de son explosion.
    Cratere(u64),
    /// Gravats des bâtiments effondrés, sur les cases de cette tile.
    Gravats(TileId),
    /// Constructions bâties, sur les cases de cette tile.
    Barrage(TileId),
    /// Épaves en travers des routes de cette tile.
    Epaves(TileId),
}

/// Le réseau en service vient de changer : les trajets qui passent par une arête qu'il vient de
/// couper sont refaits.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct ReseauModifie {
    /// Arêtes nouvellement coupées, croissantes, et les classes d'itinéraire (bits) qu'elles
    /// arrêtent désormais ; une arête rouverte n'y est pas.
    pub coupees: Vec<(u32, u64)>,
}

/// Coupures voulues, et leur application au réseau.
#[derive(Resource, Default)]
pub struct Coupures {
    /// Par cause : (arête, classes coupées), arêtes croissantes, classes jamais vides.
    causes: BTreeMap<Cause, Vec<(u32, u64)>>,
    /// Classes coupées de chaque arête dans le réseau en service.
    appliquees: BTreeMap<u32, u64>,
    /// Application en cours : tick de bascule, (arête, classes coupées) visées.
    en_cours: Option<(u64, Vec<(u32, u64)>)>,
    /// Son calcul (pas dans l'instantané : relancé à la reprise).
    tache: Option<Task<Reseau>>,
    /// Les causes ont changé depuis la dernière comparaison avec le réseau.
    a_revoir: bool,
}

impl Coupures {
    /// Pose les coupures d'une cause (remplace les précédentes) ; aucune : la retire.
    pub fn poser(&mut self, cause: Cause, mut aretes: Vec<(u32, u64)>) {
        aretes.retain(|x| x.1 != 0);
        aretes.sort_unstable();
        let avant = if aretes.is_empty() { self.causes.remove(&cause) } else { self.causes.insert(cause, aretes) };
        if avant.as_ref() != self.causes.get(&cause) {
            self.a_revoir = true;
        }
    }

    /// Coupures d'une cause.
    pub fn de(&self, cause: Cause) -> &[(u32, u64)] {
        self.causes.get(&cause).map_or(&[], Vec::as_slice)
    }

    /// Classes coupées de chaque arête dans le réseau en service.
    pub fn appliquees(&self) -> &BTreeMap<u32, u64> {
        &self.appliquees
    }

    /// Application en cours : tick de bascule, (arête, classes coupées) visées.
    pub fn en_cours(&self) -> Option<&(u64, Vec<(u32, u64)>)> {
        self.en_cours.as_ref()
    }

    /// Ce qu'il faut changer au réseau pour qu'il suive les causes, une fois l'application en
    /// cours faite : (arête, classes coupées), arêtes croissantes ; `0` rouvre.
    fn a_changer(&self) -> Vec<(u32, u64)> {
        let mut voulues: BTreeMap<u32, u64> = BTreeMap::new();
        for &(e, m) in self.causes.values().flatten() {
            *voulues.entry(e).or_default() |= m;
        }
        let mut actuelles = self.appliquees.clone();
        for &(e, m) in self.en_cours.iter().flat_map(|x| &x.1) {
            actuelles.insert(e, m);
        }
        let mut v: Vec<(u32, u64)> =
            voulues.iter().filter(|(e, m)| actuelles.get(e) != Some(m)).map(|(&e, &m)| (e, m)).collect();
        v.extend(actuelles.iter().filter(|(e, m)| **m != 0 && !voulues.contains_key(e)).map(|(&e, _)| (e, 0)));
        v.sort_unstable();
        v
    }

    /// Lance l'application de `changes` sur le réseau `base`, basculée au tick `pret_au`.
    fn lancer(&mut self, base: Arc<Reseau>, changes: Vec<(u32, u64)>, pret_au: u64) {
        let liste = changes.clone();
        self.tache = Some(AsyncComputeTaskPool::get().spawn(async move {
            let debut = std::time::Instant::now();
            let mut r = (*base).clone();
            let repris = r.couper(&liste);
            info!(
                "coupures : {} arêtes, {repris} nœuds de la hiérarchie repris en {:.1} ms",
                liste.len(),
                debut.elapsed().as_secs_f64() * 1000.0
            );
            r
        }));
        self.en_cours = Some((pret_au, changes));
    }

    /// Mise en service du réseau `r`, chargé sans coupure : les coupures déjà appliquées avant
    /// l'arrêt (reprise d'un instantané) y sont reportées ; une application qui était en cours
    /// est relancée pour le même tick.
    pub fn mettre_en_service(&mut self, mut r: Reseau) -> Arc<Reseau> {
        let deja: Vec<(u32, u64)> = self.appliquees.iter().map(|(&e, &m)| (e, m)).collect();
        if !deja.is_empty() {
            let repris = r.couper(&deja);
            info!("coupures reprises : {} arêtes, {repris} nœuds de la hiérarchie", deja.len());
        }
        let r = Arc::new(r);
        if let Some((pret_au, changes)) = self.en_cours.take() {
            self.lancer(r.clone(), changes, pret_au);
        }
        // Les causes posées depuis sont comparées de nouveau.
        self.a_revoir = true;
        r
    }
}

/// Bascule l'application des coupures arrivée à son tick, puis lance la suivante s'il y a lieu.
pub fn appliquer(
    tick: Res<Tick>,
    mut coupures: ResMut<Coupures>,
    mut routes: ResMut<Routes>,
    mut modifie: MessageWriter<ReseauModifie>,
) {
    if let Some((pret_au, _)) = &coupures.en_cours
        && *pret_au <= tick.0
        && let Some(base) = routes.0.clone()
    {
        let (_, changes) = coupures.en_cours.take().unwrap_or_default();
        let r = match coupures.tache.take() {
            Some(t) => crate::telemetrie::attendre("coupures", t),
            // Pas de calcul (ne devrait pas arriver) : fait sur place, même résultat.
            None => {
                let mut r = (*base).clone();
                r.couper(&changes);
                r
            }
        };
        routes.0 = Some(Arc::new(r));
        let mut coupees = Vec::new();
        for (e, m) in changes {
            let avant = if m == 0 { coupures.appliquees.remove(&e) } else { coupures.appliquees.insert(e, m) };
            let nouvelles = m & !avant.unwrap_or(0);
            if nouvelles != 0 {
                coupees.push((e, nouvelles));
            }
        }
        modifie.write(ReseauModifie { coupees });
    }
    if coupures.en_cours.is_some() || !coupures.a_revoir {
        return;
    }
    let Some(base) = routes.0.clone() else { return };
    coupures.a_revoir = false;
    let changes = coupures.a_changer();
    if !changes.is_empty() {
        coupures.lancer(base, changes, tick.0 + DELAI);
    }
}

/// Toutes les classes d'itinéraire (bits).
pub(super) fn toutes_classes(catalogue: &Catalogue) -> u64 {
    (0..catalogue.itineraires().len().min(64)).fold(0, |m, k| m | 1 << k)
}

/// L'arête `e` est une chaussée au sol : ni sur un ouvrage, ni en tunnel.
pub(super) fn au_sol(g: &RoadGraph, e: u32) -> bool {
    g.structure_of[e as usize].is_none() && g.attrs[e as usize].level == 0
}

/// Classes d'itinéraire (bits) qu'un cratère de rayon `rayon` (m), à `d` m de l'axe d'une
/// chaussée de largeur `largeur` (m), arrête : les roues plus larges que la plus large bande
/// restée libre d'un côté ou de l'autre ; les chenillés et les piétons passent (B-05).
pub fn classes_arretees(classes: &[ClasseItineraire], largeur: f64, d: f64, rayon: f64) -> u64 {
    let h = largeur / 2.0;
    if d - rayon >= h {
        return 0;
    }
    let libre = (d - rayon + h).max(h - d - rayon).max(0.0);
    classes
        .iter()
        .take(64)
        .enumerate()
        .filter(|(_, c)| !c.chenille && f64::from(c.largeur_dm) / 10.0 > libre)
        .fold(0, |m, (k, _)| m | 1 << k)
}

/// Les cratères des explosions de ce tick coupent les chaussées au sol qu'ils rendent trop
/// étroites aux roues, jusqu'à ce que le génie les comble (B-05). Un tablier n'est pas le sol :
/// le souffle l'endommage, et sa barre de vie le coupe ([`super::ponts::souffler`]) ; une route
/// en tunnel passe dessous.
pub fn creuser(
    catalogue: Res<Catalogue>,
    routes: Res<Routes>,
    mut eclairs: MessageReader<Eclair>,
    mut coupures: ResMut<Coupures>,
) {
    for Eclair(x) in eclairs.read() {
        let (Some(rayon), Some(r)) = (x.cratere(), routes.0.as_ref()) else { continue };
        let rayon = f64::from(rayon);
        let g = r.graphe();
        let aretes = r
            .aretes_pres(x.pos, rayon + DEMI_CHAUSSEE_MAX)
            .into_iter()
            .filter(|&(e, _)| au_sol(g, e))
            .map(|(e, d)| {
                let largeur = super::classes::largeur(&g.attrs[e as usize]);
                (e, classes_arretees(catalogue.itineraires(), largeur, d, rayon))
            })
            .collect();
        coupures.poser(Cause::Cratere(x.id), aretes);
    }
}

// Instantané : les causes, ce qui est appliqué, l'application en cours (relancée à la reprise).
impl crate::etat::format::Sauver for Cause {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match *self {
            Cause::Pont(e) => {
                w.u8(0);
                w.u32(e);
            }
            Cause::Cratere(id) => {
                w.u8(1);
                w.u64(id);
            }
            Cause::Gravats(t) => {
                w.u8(2);
                t.ecrire(w);
            }
            Cause::Barrage(t) => {
                w.u8(3);
                t.ecrire(w);
            }
            Cause::Epaves(t) => {
                w.u8(4);
                t.ecrire(w);
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        match r.u8()? {
            0 => Ok(Cause::Pont(r.u32()?)),
            1 => Ok(Cause::Cratere(r.u64()?)),
            2 => Ok(Cause::Gravats(TileId::lire(r)?)),
            3 => Ok(Cause::Barrage(TileId::lire(r)?)),
            4 => Ok(Cause::Epaves(TileId::lire(r)?)),
            _ => Err(beta1_common::codec::Invalid),
        }
    }
}

/// Le calcul en cours est relancé à la mise en service du réseau.
impl crate::etat::format::Sauver for Coupures {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        self.causes.ecrire(w);
        self.appliquees.ecrire(w);
        self.en_cours.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let (causes, appliquees) = (BTreeMap::lire(r)?, BTreeMap::lire(r)?);
        Ok(Coupures { causes, appliquees, en_cours: Option::lire(r)?, tache: None, a_revoir: true })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classe(id: &str, largeur_dm: u16, chenille: bool) -> ClasseItineraire {
        let (pluie, neige) = (1.0, 1.0);
        ClasseItineraire {
            id: id.into(),
            masse_t: 10,
            largeur_dm,
            hauteur_dm: 30,
            chenille,
            vmax: [50; 7],
            pluie,
            neige,
        }
    }

    #[test]
    fn un_cratere_n_arrete_que_les_roues_trop_larges() {
        let c = [classe("camion", 26, false), classe("char", 37, true), classe("vl", 22, false)];
        // Chaussée de 7 m, cratère de 1,7 m au milieu : 1,8 m de chaque côté, tous arrêtés sauf le char.
        assert_eq!(classes_arretees(&c, 7.0, 0.0, 1.7), 0b101);
        // Au bord : 3,6 m libres de l'autre côté, tout passe.
        assert_eq!(classes_arretees(&c, 7.0, 3.0, 1.7), 0);
        // Hors de la chaussée.
        assert_eq!(classes_arretees(&c, 7.0, 6.0, 1.7), 0);
        // Cratère d'une bombe, plus large que la chaussée.
        assert_eq!(classes_arretees(&c, 7.0, 1.0, 4.5), 0b101);
        // 2,4 m libres d'un côté, 2,2 m de l'autre : le VL passe, le camion non.
        assert_eq!(classes_arretees(&c, 7.0, 0.1, 1.2), 0b001);
    }

    #[test]
    fn a_changer_suit_les_causes() {
        let mut c = Coupures::default();
        c.poser(Cause::Cratere(1), vec![(5, 0b01), (3, 0b10), (9, 0)]);
        c.poser(Cause::Pont(5), vec![(5, 0b10)]);
        assert_eq!(c.de(Cause::Cratere(1)), &[(3, 0b10), (5, 0b01)]);
        assert_eq!(c.a_changer(), vec![(3, 0b10), (5, 0b11)]);
        c.appliquees = [(3, 0b10), (5, 0b11), (7, 0b1)].into();
        assert_eq!(c.a_changer(), vec![(7, 0)]);
        c.poser(Cause::Pont(5), vec![]);
        c.en_cours = Some((10, vec![(7, 0)]));
        assert_eq!(c.a_changer(), vec![(5, 0b01)]);
    }
}
