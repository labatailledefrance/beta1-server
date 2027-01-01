//! Ordres des joueurs aux unités au sol : un ordre porte sur un groupe, chaque unité y prend sa part.

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, PhaseVol};

use super::{
    Colonne, Dedans, Mobile, Ordre, OrdreJoueur, PRES_DE_LA_PORTE, ProchaineColonne, RAYON_EMBARQUEMENT,
    RAYON_VEHICULE, Unite, colonne, combat, depannage, lances, manutention, postes, praticable, remise, traitement,
};
use crate::aeronefs::{Aeronef, Vol};
use crate::app::Tick;
use crate::catalogue::{Catalogue, IdUnite};
use crate::constructions::Construction;
use crate::constructions::zone::ZoneDeTravail;
use crate::logistique::Depots;
use crate::quais::Quais;
use crate::rampe::Rampe;
use crate::tiles::{TileActive, TilesActives};
use crate::vehicules::Passagers;

/// Où se placer pour monter à bord.
#[derive(Debug, Clone, Copy)]
enum Abord {
    /// Autour d'un aéronef posé ou d'un véhicule : centre et rayon d'un cercle ; la rampe où montent les
    /// véhicules, s'il en a une.
    Cercle(Pos, f32, Option<Rampe>),
    /// Sur la terre ferme d'un port ou d'une gare, devant un navire ou un train.
    Quai(Pos),
    /// Sous un hélicoptère au treuil.
    Treuil(Pos),
}

impl Abord {
    /// Place de l'unité de ce rang parmi `n` : en cercle, ou en `carre` dans le port, là où le sol est `libre`.
    fn place(self, (rang, n): (usize, usize), carre: &mut colonne::Carre, libre: impl Fn(Pos) -> bool) -> Pos {
        match self {
            Abord::Cercle(centre, rayon, _) => {
                let angle = std::f32::consts::TAU * rang as f32 / n as f32;
                centre.offset([rayon * angle.cos(), rayon * angle.sin()])
            }
            Abord::Quai(centre) | Abord::Treuil(centre) => {
                Some(carre.prochaine(centre)).filter(|p| libre(*p)).unwrap_or(centre)
            }
        }
    }

    /// Où y monte le véhicule de ce rang ; `None` : il ne peut pas.
    fn vehicule(self, rang: usize) -> Option<Pos> {
        match self {
            Abord::Cercle(.., rampe) => rampe.map(|r| r.place(rang)),
            Abord::Quai(terre) => Some(terre),
            Abord::Treuil(_) => None,
        }
    }

    /// Au treuil, juste au-dessus du bâtiment dont la porte est en `porte` : on y monte par le toit, sans en sortir.
    fn par_le_toit(self, porte: Pos) -> bool {
        matches!(self, Abord::Treuil(p) if p.distance(porte) < PRES_DE_LA_PORTE)
    }
}

/// Ce qu'on regarde du monde pour donner sa part d'un ordre à chaque unité.
#[derive(SystemParam)]
pub(super) struct Scene<'w, 's> {
    tick: Res<'w, Tick>,
    catalogue: Res<'w, Catalogue>,
    depots: Depots<'w, 's>,
    quais: Res<'w, Quais>,
    actives: Res<'w, TilesActives>,
    terrains: Query<'w, 's, &'static TileActive>,
    constructions: Query<'w, 's, &'static Construction>,
    aeronefs: Query<'w, 's, (&'static Aeronef, &'static Vol)>,
    vehicules: Query<'w, 's, (&'static Unite, &'static Mobile), With<Passagers>>,
}

impl Scene<'_, '_> {
    /// Où monter à bord de l'aéronef, du véhicule, du navire ou du train de ce numéro ; `None` : on ne le peut pas
    /// maintenant.
    fn abord(&self, vehicule: u32) -> Option<Abord> {
        if let Some(q) = self.quais.a_quai.get(&vehicule) {
            return q.terre.map(Abord::Quai);
        }
        let aeronef = self.aeronefs.iter().find(|(a, _)| a.numero == vehicule).and_then(|(a, v)| match v.phase {
            PhaseVol::Pose => {
                // Par la rampe d'une soute, ou à l'élingue.
                let t = self.catalogue.aeronef(a.genre).filter(|t| t.soute.is_some() || t.elingue.is_some());
                Some(Abord::Cercle(v.pos, RAYON_EMBARQUEMENT, t.map(|t| Rampe::de(v.pos, v.cap, t.longueur))))
            }
            PhaseVol::Treuil => Some(Abord::Treuil(v.pos)),
            _ => None,
        });
        let roulant = || self.vehicules.iter().find(|(u, _)| u.numero == vehicule);
        aeronef.or_else(|| roulant().map(|(_, m)| Abord::Cercle(m.pos, RAYON_VEHICULE, None)))
    }

    /// Porte du bâtiment `batiment` de la tile `tile`, si elle est active et l'a.
    fn porte(&self, tile: TileId, batiment: u64) -> Option<Pos> {
        let t = self.terrains.get(*self.actives.0.get(&tile)?).ok()?;
        Some(Pos { tile, local: t.terrain.batiment(batiment)?.porte })
    }

    /// On marche en `p`.
    fn libre(&self, p: Pos) -> bool {
        praticable(&self.actives, &self.terrains, p)
    }
}

/// Le groupe à qui un joueur donne un ordre.
struct Groupe<'a> {
    consigne: &'a Consigne,
    /// Où monter à bord, pour un ordre d'embarquement.
    abord: Option<Abord>,
    /// Rang de chaque unité parmi les véhicules du groupe, si elle en est un.
    vehicules: Vec<Option<usize>>,
    /// Places des unités à pied envoyées au même point.
    carre: colonne::Carre,
    /// Zone des chantiers à bâtir ou à approvisionner.
    zone: Option<ZoneDeTravail>,
    /// Groupe permanent de chaque unité au sol (ordre Ravitailler).
    formations: &'a BTreeMap<u32, u32>,
}

/// Une unité du groupe.
struct Membre<'a> {
    rang: usize,
    unite: &'a Unite,
    pos: Pos,
    /// L'ordre qu'elle suivait.
    actuel: Ordre,
}

impl<'a> Groupe<'a> {
    fn new(
        consigne: &'a Consigne,
        abord: Option<Abord>,
        genres: &[IdUnite],
        formations: &'a BTreeMap<u32, u32>,
        s: &Scene,
    ) -> Groupe<'a> {
        let (roulants, a_pied): (Vec<IdUnite>, Vec<IdUnite>) =
            genres.iter().partition(|g| s.catalogue.est_vehicule(**g));
        let mut rang = 0..;
        let vehicules = genres.iter().map(|g| if s.catalogue.est_vehicule(*g) { rang.next() } else { None }).collect();
        Groupe {
            consigne,
            abord,
            vehicules,
            carre: colonne::Carre::new(&s.catalogue, &a_pied, &roulants),
            zone: ZoneDeTravail::de(consigne, &s.catalogue, &s.constructions),
            formations,
        }
    }

    /// Plusieurs véhicules envoyés au même point s'y suivent.
    fn en_colonne(&self) -> bool {
        matches!(self.consigne, Consigne::Rejoindre { .. } | Consigne::Rembarquer { .. })
            && self.vehicules.iter().flatten().count() > 1
    }

    /// La part de l'ordre qui revient à `m` ; `None` : il ne la concerne pas, elle garde le sien.
    fn part(&mut self, s: &Scene, m: &Membre) -> Option<Ordre> {
        let (catalogue, genre, depuis) = (&*s.catalogue, m.unite.genre, s.tick.0);
        let vehicule = self.vehicules[m.rang];
        let a_pied = vehicule.is_none();
        match *self.consigne {
            Consigne::Tenir => Some(Ordre::Tenir),
            Consigne::Rejoindre { but } => {
                Some(Ordre::Rejoindre { but: if a_pied { self.carre.prochaine(but) } else { but } })
            }
            Consigne::Rembarquer { navire, plage } => {
                Some(Ordre::Rembarquer { navire, but: if a_pied { self.carre.prochaine(plage) } else { plage } })
            }
            Consigne::Embarquer { vehicule: porteur } => {
                let abord = self.abord?;
                let en_cercle = (m.rang, self.vehicules.len());
                let but = vehicule.and_then(|rang| abord.vehicule(rang));
                let but = but.unwrap_or_else(|| abord.place(en_cercle, &mut self.carre, |p| s.libre(p)));
                Some(Ordre::Embarquer { vehicule: porteur, but })
            }
            Consigne::Construire { .. } | Consigne::Batir { .. } | Consigne::Demonter { .. } => {
                let z = self.zone.as_ref().filter(|z| z.emploie(catalogue, genre))?;
                Some(Ordre::Batir { zone: z.centre, rayon: z.rayon, chantier: None, but: None })
            }
            Consigne::Decontaminer { zone } => a_pied.then_some(Ordre::Decontaminer { zone, but: None }),
            Consigne::TraiterCorps { site } => traitement::affecter(site, catalogue.unite(genre), m.actuel, depuis),
            Consigne::Approvisionner { .. }
            | Consigne::Ravitailler { .. }
            | Consigne::Charger { .. }
            | Consigne::Decharger { .. }
            | Consigne::Emballer { .. }
            | Consigne::Deballer { .. }
            | Consigne::Transvaser { .. } => {
                let (zone, groupes) = (self.zone.as_ref(), self.formations);
                manutention::ordre(self.consigne, zone, catalogue, m.unite, groupes, &s.depots, depuis)
            }
            Consigne::Depanner { .. } | Consigne::Deteler | Consigne::RemettreEnRoute { .. } => {
                let remorque = || depannage::ordre(self.consigne, catalogue, m.unite, depuis);
                remise::ordre(self.consigne, !a_pied).or_else(remorque)
            }
            Consigne::Eteindre { zone } => {
                lances::lance(catalogue, genre).map(|_| Ordre::Eteindre { zone, but: None })
            }
            Consigne::Entrer { tile, batiment } if a_pied => {
                Some(Ordre::Entrer { tile, batiment, but: s.porte(tile, batiment)? })
            }
            Consigne::Poster { construction } if a_pied => {
                let but = postes::pied(construction, m.pos, (catalogue, &s.constructions), |p| s.libre(p))?;
                Some(Ordre::Poster { construction, but })
            }
            Consigne::MissionDeFeu { centre, rayon, coups, obus } => {
                combat::a_portee_de_mission(catalogue, genre, (m.pos, centre), obus)
                    .then_some(Ordre::MissionDeFeu { centre, rayon: f32::from(rayon), coups, depuis, obus })
            }
            Consigne::Entrer { .. }
            | Consigne::Poster { .. }
            | Consigne::Debarquer
            | Consigne::Patrouiller(_)
            | Consigne::Parcourir(_)
            | Consigne::Frapper { .. }
            | Consigne::Larguer { .. }
            | Consigne::Detacher
            // Le chef en a fait des ordres à chacune ([`crate::commandement`]).
            | Consigne::Former { .. }
            | Consigne::Monter
            | Consigne::Tirer(_)
            | Consigne::Grouper(_)
            | Consigne::Rattacher { .. }
            | Consigne::NavetteLargage { .. }
            | Consigne::Transborder { .. }
            | Consigne::Reprendre { .. }
            | Consigne::Fret(_)
            | Consigne::Installer { .. }
            | Consigne::ChercherColons { .. }
            | Consigne::Securiser { .. }
            | Consigne::Mobiliser { .. }
            | Consigne::Produire { .. }
            // Le camp en juge ([`super::instruction`]).
            | Consigne::Instruire { .. }
            | Consigne::Armer { .. } => None,
        }
    }
}

/// L'ordre d'une unité entrée dans le bâtiment `d`, quand elle reçoit `nouveau` à la place d'`ancien` :
/// tenir, entrer dans ce même bâtiment, ou embarquer `par_le_toit`, c'est y rester ; `None` : elle en sort.
fn rester(d: &Dedans, ancien: Ordre, nouveau: Ordre, par_le_toit: bool) -> Option<Ordre> {
    let ici = |o: Ordre| matches!(o, Ordre::Entrer { tile, batiment, .. } if (tile, batiment) == (d.tile, d.batiment));
    match nouveau {
        Ordre::Tenir if ici(ancien) => Some(ancien),
        Ordre::Tenir => Some(Ordre::Tenir),
        Ordre::Embarquer { .. } if par_le_toit => Some(nouveau),
        _ => ici(nouveau).then_some(nouveau),
    }
}

/// Donne l'ordre `nouveau` à une unité (à bord `par_le_toit` ?) : elle sort du bâtiment où elle est, sauf s'il l'y laisse
/// ([`rester`]), et quitte sa colonne pour la `colonne`, s'il y en a une.
fn donner(
    commands: &mut Commands,
    (e, ordre, dedans): (Entity, &mut Mut<Ordre>, Option<&Dedans>),
    (nouveau, par_le_toit): (Ordre, bool),
    colonne: Option<u32>,
) {
    let reste = dedans.map(|d| rester(d, **ordre, nouveau, par_le_toit));
    if reste == Some(None) {
        commands.entity(e).remove::<Dedans>();
    }
    match colonne {
        Some(numero) => commands.entity(e).insert(Colonne { numero, rang: colonne::NON_RANGE }),
        None => commands.entity(e).remove::<Colonne>(),
    };
    ordre.set_if_neq(reste.flatten().unwrap_or(nouveau));
}

/// Applique les ordres reçus, dans l'ordre de réception ; numéros inconnus ignorés,
/// unités à bord aussi. Plusieurs unités à pied envoyées au même point s'y placent
/// en formation, par numéro croissant : en carré, le premier au centre du premier
/// rang (vers le nord). Plusieurs véhicules y vont en colonne, la tête au point
/// visé ([`colonne`]) ; l'infanterie qui les accompagne se forme alors au sud, à
/// l'écart de la colonne. Pour embarquer, sous l'hélicoptère au treuil, en cercle autour de l'aéronef posé ou
/// du véhicule, ou dans le port d'un navire, la gare d'un train ([`Abord`]) ; un véhicule n'embarque que là, ou par la
/// rampe d'un avion.
/// Une unité qui reçoit un ordre quitte sa colonne.
#[allow(clippy::type_complexity)]
pub(super) fn appliquer(
    scene: Scene,
    mut lus: MessageReader<OrdreJoueur>,
    mut unites: Query<(Entity, &Unite, &mut Ordre, Option<&Dedans>, &Mobile)>,
    mut colonnes: ResMut<ProchaineColonne>,
    mut commands: Commands,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<(Entity, &Unite, Mut<Ordre>, Option<&Dedans>, &Mobile)> = unites.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (_, u, ..))| (u.numero, k)).collect();
    let formations: BTreeMap<u32, u32> = liste.iter().map(|(_, u, ..)| (u.numero, u.formation)).collect();
    for o in ordres {
        let abord = match o.consigne {
            Consigne::Embarquer { vehicule } => scene.abord(vehicule),
            _ => None,
        };
        let mut connues: Vec<usize> = o.unites.iter().filter_map(|n| index.get(n).copied()).collect();
        // Un véhicule ne monte que sur un navire ou un train, à quai, ou dans un avion qui a une soute pour lui.
        if abord.is_some_and(|x| x.vehicule(0).is_none()) {
            connues.retain(|&k| !scene.catalogue.est_vehicule(liste[k].1.genre));
        }
        let genres: Vec<IdUnite> = connues.iter().map(|&k| liste[k].1.genre).collect();
        let mut groupe = Groupe::new(&o.consigne, abord, &genres, &formations, &scene);
        let colonne = groupe.en_colonne().then(|| {
            colonnes.0 += 1;
            colonnes.0
        });
        for (rang, k) in connues.into_iter().enumerate() {
            let (e, unite, ordre, dedans, m) = &mut liste[k];
            let membre = Membre { rang, unite, pos: m.pos, actuel: **ordre };
            let Some(nouveau) = groupe.part(&scene, &membre) else { continue };
            let par_le_toit = abord.is_some_and(|x| x.par_le_toit(m.pos));
            let colonne = colonne.filter(|_| groupe.vehicules[rang].is_some());
            donner(&mut commands, (*e, ordre, *dedans), (nouveau, par_le_toit), colonne);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entree_elle_reste_ou_sort() {
        let d = Dedans { tile: TileId { ix: 1, iy: 2 }, batiment: 7 };
        let but = Pos { tile: d.tile, local: [0.0; 2] };
        let entrer = |batiment| Ordre::Entrer { tile: d.tile, batiment, but };
        assert_eq!(rester(&d, entrer(7), Ordre::Tenir, false), Some(entrer(7)));
        assert_eq!(rester(&d, Ordre::Tenir, Ordre::Tenir, false), Some(Ordre::Tenir));
        assert_eq!(rester(&d, Ordre::Tenir, entrer(7), false), Some(entrer(7)));
        assert_eq!(rester(&d, entrer(7), entrer(8), false), None);
        assert_eq!(rester(&d, entrer(7), Ordre::Rejoindre { but }, false), None);
        // Par le toit, elle attend dedans ; vers un hélicoptère posé, elle sort.
        let monter = Ordre::Embarquer { vehicule: 3, but };
        assert_eq!(rester(&d, entrer(7), monter, true), Some(monter));
        assert_eq!(rester(&d, entrer(7), monter, false), None);
    }
}
