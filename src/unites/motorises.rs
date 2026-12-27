//! **Marche motorisée** (D-01) : des unités à pied envoyées loin montent d'elles-mêmes dans les véhicules qui vont au même
//! endroit et ont des places libres, et en descendent à l'arrivée. Un ordre à une compagnie sur Griffon est un ordre à la
//! compagnie entière : ses hommes ne partent pas à pied derrière leurs véhicules.
//!
//! Une boucle de réconciliation, une fois par seconde ([`mener`]) :
//!
//! - une unité à pied dont le but est à plus de [`ReglesMarche::a_pied`] cherche un véhicule à portée, qui va au même endroit :
//!   celui de sa formation d'abord, puis le plus proche. Elle est **appelée** : le véhicule s'arrête ([`Motorises::attend`]),
//!   elle reçoit l'ordre `Embarquer`. Trop longue à venir, elle repart à pied et n'en cherche plus pendant un moment ;
//! - **à bord**, elle retient les ordres qu'on lui donne ([`noter`]) : un autre point à rejoindre ne la fait pas descendre ;
//! - elle **descend** quand le véhicule est arrivé, en panne, ou qu'il n'a plus d'ordre de rejoindre un point ou une grève ; ou quand elle a
//!   elle-même autre chose à faire. À terre, elle suit le dernier ordre reçu : sa place autour du but, un chantier, tenir. Aux
//!   étapes d'un parcours, elle reste à bord ; en patrouille, elle n'en descend donc pas.
//!
//! Qui est monté sur un ordre d'embarquer n'est pas des leurs : il descend quand on le lui dit. `Debarquer`, donné au véhicule
//! ou à ceux qu'il emmène, les fait descendre pour de bon.

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::query::QueryItem;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::ReglesMarche;
use beta1_common::codec::{Invalid, Reader, Result, Writer};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;

use super::colonne::Carre;
use super::{ABord, Attelages, AuSol, Mobile, Ordre, OrdreJoueur, Trajet, Unite, trajet_fini};
use crate::app::{Tick, secondes, ticks_de};
use crate::catalogue::{Catalogue, IdUnite};
use crate::commandement::Organigramme;
use crate::commandement::parcours::ParcoursSuivis;
use crate::etat::format::Sauver;
use crate::sante::Sante;
use crate::vehicules::{Avaries, Carburant, Passagers, a_l_arret};

/// Période de la marche motorisée (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Arrêté depuis ce temps près de son but, un véhicule n'ira pas plus loin : il est derrière sa colonne. Plus court, il attend
/// son itinéraire.
const ARRET: u64 = secondes(5);

/// Où en est une unité qu'un véhicule emmène.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Etape {
    /// Elle vient au véhicule, qui l'attend ; à ce tick, elle y renonce.
    Appelee { jusqu_a: u64 },
    /// À bord.
    ABord,
    /// À bord, elle descend dès que le véhicule est à l'arrêt.
    Descend,
}

/// Une unité à pied qu'un véhicule emmène.
#[derive(Debug, Clone, PartialEq)]
struct Emmenee {
    /// Numéro du véhicule.
    vehicule: u32,
    etape: Etape,
    /// Ce qu'elle a à faire une fois à terre.
    consigne: Consigne,
}

/// Unités à pied que des véhicules emmènent (D-01).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Motorises {
    /// Par numéro d'unité.
    emmenees: BTreeMap<u32, Emmenee>,
    /// Celles qui n'ont pas pu monter : tick où elles chercheront de nouveau.
    renonces: BTreeMap<u32, u64>,
    /// Véhicules que quelqu'un fait attendre, pour monter ou descendre.
    attendent: BTreeSet<u32>,
    /// Véhicules à l'arrêt, parmi ceux qui emmènent quelqu'un : depuis quel tick.
    arrets: BTreeMap<u32, u64>,
}

/// Ordres à donner : (destinataires, consigne).
type Sortie = Vec<(Vec<u32>, Consigne)>;

/// Un véhicule qui prend des passagers.
struct Transport {
    formation: u32,
    pos: Pos,
    /// Le point qu'il rejoint ; `None` : il a un autre ordre.
    but: Option<Pos>,
    a_l_arret: bool,
    /// Immobilisé, à sec ou remorqué.
    en_panne: bool,
    /// Il est au bout de sa route, ou arrêté assez près pour finir à pied.
    arrive: bool,
    /// Places que personne n'a ni ne rejoint.
    libres: usize,
}

impl Transport {
    /// Il a encore du chemin à faire, et le fera.
    fn en_route(&self) -> bool {
        self.but.is_some() && !self.en_panne && !self.arrive
    }
}

/// Où mène l'ordre d'une unité en route : un point, ou la grève où un engin de débarquement la prendra.
fn destination(ordre: &Ordre) -> Option<Pos> {
    match *ordre {
        Ordre::Rejoindre { but } | Ordre::Rembarquer { but, .. } => Some(but),
        _ => None,
    }
}

/// Ce qu'une unité a à faire à terre, d'après l'ordre `ordre` qu'on lui a donné, une fois en `place`.
fn a_terre(ordre: &Consigne, place: Pos) -> Option<Consigne> {
    match *ordre {
        Consigne::Rejoindre { .. } => Some(Consigne::Rejoindre { but: place }),
        Consigne::Rembarquer { navire, .. } => Some(Consigne::Rembarquer { navire, plage: place }),
        _ => None,
    }
}

/// Une unité à pied qui a loin à aller.
struct Marcheuse {
    numero: u32,
    formation: u32,
    rang: u16,
    pos: Pos,
    but: Pos,
    consigne: Consigne,
}

/// Le monde, tel que la marche motorisée le lit à cette seconde.
struct Scene {
    tick: u64,
    regles: ReglesMarche,
    transports: BTreeMap<u32, Transport>,
    /// Véhicules par tile.
    par_tile: BTreeMap<TileId, Vec<u32>>,
    /// Ordre des unités à pied qui sont au sol.
    a_terre: BTreeMap<u32, Ordre>,
    /// Véhicule de celles qui sont à bord.
    a_bord: BTreeMap<u32, u32>,
}

impl Scene {
    /// Le véhicule qui emmènera `m` : parmi ceux de sa formation, ou parmi tous, le plus proche.
    fn pour(&self, m: &Marcheuse, de_sa_formation: bool) -> Option<u32> {
        let voisins = crate::tiles::autour(m.pos.normalized().tile).filter_map(|t| self.par_tile.get(&t)).flatten();
        let convient = |t: &Transport| {
            let meme_but = t
                .but
                .is_some_and(|b| b.distance(m.but) <= self.regles.a_pied && t.pos.distance(b) > self.regles.a_pied);
            meme_but && t.en_route() && t.libres > 0 && (!de_sa_formation || t.formation == m.formation)
        };
        voisins
            .filter_map(|n| self.transports.get(n).filter(|t| convient(t)).map(|t| (t.pos.distance(m.pos), *n)))
            .filter(|x| x.0 <= self.regles.rayon)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|x| x.1)
    }
}

impl Motorises {
    /// Le véhicule `numero` ne roule pas : quelqu'un monte à son bord, ou doit en descendre.
    pub fn attend(&self, numero: u32) -> bool {
        self.attendent.contains(&numero)
    }

    /// Appelle à bord celles des `marcheuses` qui trouvent une place : chaque formation remplit d'abord ses véhicules, puis
    /// qui n'en a pas prend les places qui restent.
    fn appeler(&mut self, s: &mut Scene, mut marcheuses: Vec<Marcheuse>) {
        marcheuses.sort_unstable_by_key(|m| (m.formation, m.rang, m.numero));
        let jusqu_a = s.tick + ticks_de(s.regles.attente);
        for de_sa_formation in [true, false] {
            marcheuses.retain(|m| {
                let Some(vehicule) = s.pour(m, de_sa_formation) else { return true };
                if let Some(t) = s.transports.get_mut(&vehicule) {
                    t.libres -= 1;
                }
                let consigne = m.consigne.clone();
                self.emmenees.insert(m.numero, Emmenee { vehicule, etape: Etape::Appelee { jusqu_a }, consigne });
                false
            });
        }
    }

    /// Fait avancer chacune de celles qu'on emmène, et met leurs ordres dans `sortie`.
    fn avancer(&mut self, s: &Scene, sortie: &mut Sortie) {
        let mut appels: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let mut descendent = Vec::new();
        for (numero, mut x) in std::mem::take(&mut self.emmenees) {
            let transport = s.transports.get(&x.vehicule);
            let en_route = transport.is_some_and(Transport::en_route);
            if s.a_bord.get(&numero) == Some(&x.vehicule) {
                let reste = en_route && matches!(x.consigne, Consigne::Rejoindre { .. } | Consigne::Rembarquer { .. });
                x.etape = if reste { Etape::ABord } else { Etape::Descend };
                if !reste {
                    descendent.push(numero);
                }
                self.emmenees.insert(numero, x);
                continue;
            }
            // Perdue, ou montée ailleurs : on l'oublie.
            let Some(ordre) = s.a_terre.get(&numero) else { continue };
            match x.etape {
                Etape::Appelee { jusqu_a } if en_route && s.tick < jusqu_a => {
                    let en_chemin = matches!(ordre, Ordre::Embarquer { vehicule, .. } if *vehicule == x.vehicule);
                    if !en_chemin && transport.is_some_and(|t| t.a_l_arret) {
                        appels.entry(x.vehicule).or_default().push(numero);
                    }
                    self.emmenees.insert(numero, x);
                }
                etape => {
                    if matches!(etape, Etape::Appelee { jusqu_a } if s.tick >= jusqu_a) {
                        self.renonces.insert(numero, s.tick + ticks_de(s.regles.renoncement));
                    }
                    sortie.push((vec![numero], x.consigne));
                }
            }
        }
        sortie.extend(appels.into_iter().map(|(vehicule, unites)| (unites, Consigne::Embarquer { vehicule })));
        if !descendent.is_empty() {
            sortie.push((descendent, Consigne::Debarquer));
        }
    }

    /// Relève les véhicules qui attendent quelqu'un.
    fn relever(&mut self) {
        let attendues = self.emmenees.values().filter(|x| x.etape != Etape::ABord);
        self.attendent = attendues.map(|x| x.vehicule).collect();
    }

    /// Note depuis quand sont arrêtés les véhicules qui emmènent quelqu'un.
    fn chronometrer(&mut self, s: &Scene) {
        let emmenent: BTreeSet<u32> = self.emmenees.values().map(|x| x.vehicule).collect();
        let arretes = emmenent.into_iter().filter(|n| s.transports.get(n).is_some_and(|t| t.a_l_arret));
        self.arrets = arretes.map(|n| (n, self.arrets.get(&n).copied().unwrap_or(s.tick))).collect();
    }

    /// Une unité reçoit `consigne`. Appelée, elle ne vient plus, sauf si c'est l'appel ; à bord, elle la suivra à terre.
    fn recevoir(&mut self, numero: u32, consigne: &Consigne) {
        let Some(x) = self.emmenees.get_mut(&numero) else { return };
        match (x.etape, consigne) {
            (Etape::Appelee { .. }, Consigne::Embarquer { vehicule }) if *vehicule == x.vehicule => {}
            (Etape::Descend, Consigne::Debarquer) => {}
            (Etape::Appelee { .. }, _) | (_, Consigne::Debarquer) => {
                self.emmenees.remove(&numero);
            }
            _ => x.consigne = consigne.clone(),
        }
    }

    /// Les véhicules `numeros` reçoivent l'ordre de débarquer : ceux qui sont à leur bord en descendent pour de bon.
    fn vider(&mut self, numeros: &[u32]) {
        self.emmenees.retain(|_, x| x.etape != Etape::ABord || !numeros.contains(&x.vehicule));
    }
}

/// Une unité au sol, telle que la marche motorisée la lit.
type AuSolLue = (
    &'static Unite,
    &'static Mobile,
    &'static Ordre,
    &'static Trajet,
    Option<&'static Sante>,
    Option<(&'static Passagers, &'static Carburant)>,
);

/// Ce que la marche motorisée lit du monde.
#[derive(SystemParam)]
pub(super) struct Lecture<'w, 's> {
    catalogue: Res<'w, Catalogue>,
    avaries: Res<'w, Avaries>,
    attelages: Res<'w, Attelages>,
    suivis: Res<'w, ParcoursSuivis>,
    organigramme: Res<'w, Organigramme>,
    au_sol: Query<'w, 's, AuSolLue, AuSol>,
    a_bord: Query<'w, 's, (&'static Unite, &'static ABord)>,
}

impl Lecture<'_, '_> {
    /// Celles qui ont loin à aller à pied, et que rien ne retient.
    fn marcheuses(&self, m: &Motorises, tick: u64, a_pied: f32) -> Vec<Marcheuse> {
        let loin = |(u, p, o, _, sante, transport): QueryItem<'_, '_, AuSolLue>| {
            let but = destination(o)?;
            let consigne = match *o {
                Ordre::Rembarquer { navire, .. } => Consigne::Rembarquer { navire, plage: but },
                _ => Consigne::Rejoindre { but },
            };
            let valide = sante.is_none_or(|s| s.vitesse > 0.0 && s.debandade.is_none());
            let attend = m.renonces.get(&u.numero).is_some_and(|t| *t > tick) || m.emmenees.contains_key(&u.numero);
            let pieton = transport.is_none() && self.catalogue.unite(u.genre).is_some_and(|t| t.a_pied() && !t.civil);
            (pieton && valide && !attend && p.pos.distance(but) > a_pied).then_some(Marcheuse {
                numero: u.numero,
                formation: u.formation,
                rang: u.rang,
                pos: p.pos,
                but,
                consigne,
            })
        };
        self.au_sol.iter().filter_map(loin).collect()
    }

    /// Les véhicules, et où sont les unités à pied.
    fn scene(&self, m: &Motorises, tick: u64, regles: ReglesMarche) -> Scene {
        let mut s = Scene {
            tick,
            regles,
            transports: BTreeMap::new(),
            par_tile: BTreeMap::new(),
            a_terre: BTreeMap::new(),
            a_bord: self.a_bord.iter().map(|(u, b)| (u.numero, b.vehicule)).collect(),
        };
        for (u, p, ordre, trajet, _, transport) in &self.au_sol {
            let Some((passagers, carburant)) = transport else {
                s.a_terre.insert(u.numero, *ordre);
                continue;
            };
            let places = self.catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).map_or(0, |v| v.places);
            if places == 0 {
                continue;
            }
            let but = destination(ordre);
            let etape = self.suivis.continue_apres(&self.organigramme, u.numero, u.formation);
            let arrete = a_l_arret(p);
            let depuis = m.arrets.get(&u.numero).filter(|_| arrete);
            let pose = depuis.is_some_and(|d| tick - d >= ARRET);
            let au_bout = |b: Pos| trajet_fini(trajet, b) || (pose && p.pos.distance(b) <= regles.a_pied);
            s.transports.insert(
                u.numero,
                Transport {
                    formation: u.formation,
                    pos: p.pos,
                    but,
                    a_l_arret: arrete,
                    en_panne: self.avaries.immobilise(u.numero)
                        || carburant.litres <= 0.0
                        || self.attelages.est_remorquee(u.numero),
                    arrive: !etape && but.is_some_and(au_bout),
                    libres: usize::from(places).saturating_sub(passagers.liste.len()),
                },
            );
            s.par_tile.entry(p.pos.normalized().tile).or_default().push(u.numero);
        }
        for x in m.emmenees.values().filter(|x| matches!(x.etape, Etape::Appelee { .. })) {
            if let Some(t) = s.transports.get_mut(&x.vehicule) {
                t.libres = t.libres.saturating_sub(1);
            }
        }
        s
    }
}

/// Une fois par seconde, appelle à bord qui a loin à aller, et fait descendre qui est arrivé. Avant les ordres des joueurs et
/// des chefs (phase Entrees) : au même tick, le leur l'emporte.
pub(super) fn mener(
    tick: Res<Tick>,
    monde: Lecture,
    mut motorises: ResMut<Motorises>,
    mut ordres: MessageWriter<OrdreJoueur>,
) {
    let Some(regles) = monde.catalogue.marche().copied().filter(|_| tick.0.is_multiple_of(PERIODE)) else { return };
    if motorises.renonces.values().any(|t| *t <= tick.0) {
        motorises.renonces.retain(|_, t| *t > tick.0);
    }
    let marcheuses = monde.marcheuses(&motorises, tick.0, regles.a_pied);
    if marcheuses.is_empty() && motorises.emmenees.is_empty() {
        return;
    }
    let mut scene = monde.scene(&motorises, tick.0, regles);
    let mut sortie = Sortie::new();
    let mut suite = motorises.clone();
    suite.appeler(&mut scene, marcheuses);
    suite.avancer(&scene, &mut sortie);
    suite.relever();
    suite.chronometrer(&scene);
    motorises.set_if_neq(suite);
    ordres.write_batch(sortie.into_iter().map(|(unites, consigne)| OrdreJoueur { origine: 0, unites, consigne }));
}

/// Les ordres de ce tick à celles qu'on emmène (phase Entrees, après leur réception). À bord, une unité n'en suit aucun : elle
/// prend sa place autour du nouveau but, ou ce qu'elle fera à terre.
pub(super) fn noter(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    unites: Query<&Unite>,
    mut motorises: ResMut<Motorises>,
) {
    if motorises.emmenees.is_empty() {
        lus.clear();
        return;
    }
    let mut genres: BTreeMap<u32, IdUnite> = BTreeMap::new();
    for o in lus.read() {
        if o.consigne == Consigne::Debarquer {
            motorises.vider(&o.unites);
        }
        if !o.unites.iter().any(|n| motorises.emmenees.contains_key(n)) {
            continue;
        }
        let (Consigne::Rejoindre { but } | Consigne::Rembarquer { plage: but, .. }) = o.consigne else {
            o.unites.iter().for_each(|n| motorises.recevoir(*n, &o.consigne));
            continue;
        };
        if genres.is_empty() {
            genres = unites.iter().map(|u| (u.numero, u.genre)).collect();
        }
        // Le même carré que celles qui sont au sol ([`super::ordres::appliquer`]), chacune à son rang.
        let (roulants, a_pied): (Vec<_>, Vec<_>) =
            o.unites.iter().filter_map(|n| Some((*n, *genres.get(n)?))).partition(|(_, g)| catalogue.est_vehicule(*g));
        let types = |v: &[(u32, IdUnite)]| v.iter().map(|x| x.1).collect::<Vec<_>>();
        let mut carre = Carre::new(&catalogue, &types(&a_pied), &types(&roulants));
        for (n, _) in a_pied {
            if let Some(consigne) = a_terre(&o.consigne, carre.prochaine(but)) {
                motorises.recevoir(n, &consigne);
            }
        }
    }
    let mut suite = motorises.clone();
    suite.relever();
    motorises.set_if_neq(suite);
}

impl Sauver for Etape {
    fn ecrire(&self, w: &mut Writer) {
        match self {
            Etape::Appelee { jusqu_a } => {
                w.u8(0);
                jusqu_a.ecrire(w);
            }
            Etape::ABord => w.u8(1),
            Etape::Descend => w.u8(2),
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        match r.u8()? {
            0 => Ok(Etape::Appelee { jusqu_a: Sauver::lire(r)? }),
            1 => Ok(Etape::ABord),
            2 => Ok(Etape::Descend),
            _ => Err(Invalid),
        }
    }
}

crate::etat::format::sauver_struct!(Emmenee { vehicule, etape, consigne });
crate::etat::format::sauver_struct!(Motorises { emmenees, renonces, attendent, arrets });

#[cfg(test)]
mod tests {
    use super::*;

    const REGLES: ReglesMarche = ReglesMarche { a_pied: 500.0, rayon: 200.0, attente: 10.0, renoncement: 60.0 };
    const GRIFFON: u32 = 9;

    fn en(x: f32) -> Pos {
        Pos { tile: TileId { ix: 146, iy: 6837 }, local: [x, 0.0] }
    }

    /// Un véhicule arrêté en `x`, qui va à 3 km, avec `libres` places.
    fn transport(formation: u32, x: f32, libres: usize) -> Transport {
        let but = Some(en(3000.0));
        Transport { formation, pos: en(x), but, a_l_arret: true, en_panne: false, arrive: false, libres }
    }

    fn scene(transports: Vec<(u32, Transport)>) -> Scene {
        let par_tile = BTreeMap::from([(en(0.0).tile, transports.iter().map(|t| t.0).collect())]);
        let transports = transports.into_iter().collect();
        Scene { tick: 0, regles: REGLES, transports, par_tile, a_terre: BTreeMap::new(), a_bord: BTreeMap::new() }
    }

    fn marcheuse(numero: u32, formation: u32) -> Marcheuse {
        let but = en(3000.0);
        let consigne = Consigne::Rejoindre { but };
        Marcheuse { numero, formation, rang: numero as u16, pos: en(0.0), but, consigne }
    }

    /// Celle du véhicule où va chacune, par numéro.
    fn places(m: &Motorises) -> Vec<(u32, u32)> {
        m.emmenees.iter().map(|(n, x)| (*n, x.vehicule)).collect()
    }

    /// Chaque groupe remplit d'abord son véhicule, même plus loin ; le commandement de la section, numéroté avant eux,
    /// prend les places qui restent ; qui n'en a pas marche.
    #[test]
    fn chacun_dans_le_sien() {
        let mut s = scene(vec![(GRIFFON, transport(1, 90.0, 3)), (10, transport(2, 10.0, 2))]);
        let mut m = Motorises::default();
        let mut marcheuses: Vec<Marcheuse> = [(1, 1), (2, 1), (3, 2)].map(|(n, f)| marcheuse(n, f)).into();
        marcheuses.extend([20, 21, 22].map(|n| marcheuse(n, 0)));
        m.appeler(&mut s, marcheuses);
        // Les deux du premier groupe, celle du second, puis deux du commandement.
        assert_eq!(places(&m), [(1, GRIFFON), (2, GRIFFON), (3, 10), (20, 10), (21, GRIFFON)]);
        m.relever();
        assert!(m.attend(GRIFFON) && m.attend(10) && !m.attend(3));
    }

    /// Ni un véhicule qui va ailleurs, ni un véhicule en panne, trop loin, ou presque arrivé.
    #[test]
    fn on_ne_monte_pas_dans_n_importe_lequel() {
        let ailleurs = Transport { but: Some(en(-3000.0)), ..transport(0, 10.0, 8) };
        let tenu = Transport { but: None, ..transport(0, 10.0, 8) };
        let en_panne = Transport { en_panne: true, ..transport(0, 10.0, 8) };
        let presque = Transport { pos: en(150.0), but: Some(en(600.0)), ..transport(0, 0.0, 8) };
        let loin = en(3000.0);
        for (t, but) in [
            (ailleurs, loin),
            (tenu, loin),
            (en_panne, loin),
            (transport(0, 250.0, 8), loin),
            (transport(0, 10.0, 0), loin),
            (presque, en(600.0)),
        ] {
            let mut s = scene(vec![(GRIFFON, t)]);
            let mut m = Motorises::default();
            m.appeler(&mut s, vec![Marcheuse { but, ..marcheuse(1, 0) }]);
            assert!(m.emmenees.is_empty());
        }
    }

    /// Appelée, montée, descendue à l'arrivée : elle prend la place que son ordre lui donnait.
    #[test]
    fn de_l_appel_a_l_arrivee() {
        let mut m = Motorises::default();
        let mut s = scene(vec![(GRIFFON, transport(0, 10.0, 8))]);
        m.appeler(&mut s, vec![marcheuse(1, 0)]);
        s.a_terre.insert(1, Ordre::Rejoindre { but: en(3000.0) });
        let mut avancer = |s: &Scene| {
            let mut sortie = Sortie::new();
            m.avancer(s, &mut sortie);
            m.relever();
            (sortie, m.attend(GRIFFON))
        };
        assert_eq!(avancer(&s), (vec![(vec![1], Consigne::Embarquer { vehicule: GRIFFON })], true));
        // En chemin, on ne l'appelle plus.
        s.a_terre.insert(1, Ordre::Embarquer { vehicule: GRIFFON, but: en(10.0) });
        assert_eq!(avancer(&s), (vec![], true));
        // À bord, le véhicule part.
        s.a_terre.clear();
        s.a_bord.insert(1, GRIFFON);
        assert_eq!(avancer(&s), (vec![], false));
        // Arrivé, il attend qu'elle descende.
        s.transports.get_mut(&GRIFFON).unwrap().arrive = true;
        assert_eq!(avancer(&s), (vec![(vec![1], Consigne::Debarquer)], true));
        s.a_bord.clear();
        s.a_terre.insert(1, Ordre::Tenir);
        assert_eq!(avancer(&s), (vec![(vec![1], Consigne::Rejoindre { but: en(3000.0) })], false));
        assert_eq!(avancer(&s), (vec![], false));
    }

    /// Trop longue à venir, elle part à pied et n'en cherche plus ; le véhicule ne l'attend plus.
    #[test]
    fn on_n_attend_pas_sans_fin() {
        let mut m = Motorises::default();
        let mut s = scene(vec![(GRIFFON, transport(0, 10.0, 8))]);
        m.appeler(&mut s, vec![marcheuse(1, 0)]);
        s.a_terre.insert(1, Ordre::Embarquer { vehicule: GRIFFON, but: en(10.0) });
        s.tick = ticks_de(REGLES.attente);
        let mut sortie = Sortie::new();
        m.avancer(&s, &mut sortie);
        m.relever();
        assert_eq!(sortie, [(vec![1], Consigne::Rejoindre { but: en(3000.0) })]);
        assert!(!m.attend(GRIFFON) && m.renonces.get(&1).is_some_and(|t| *t > s.tick));
    }

    /// À bord, elle retient ses ordres : un autre point ne la fait pas descendre, un chantier si ; `Debarquer` l'oublie.
    #[test]
    fn les_ordres_recus_a_bord() {
        let mut m = Motorises::default();
        let mut s = scene(vec![(GRIFFON, transport(0, 10.0, 8))]);
        m.appeler(&mut s, vec![marcheuse(1, 0), marcheuse(2, 0)]);
        // Un autre ordre avant de monter : elle ne vient plus.
        m.recevoir(2, &Consigne::Embarquer { vehicule: GRIFFON });
        assert!(m.emmenees.contains_key(&2));
        m.recevoir(2, &Consigne::Tenir);
        assert!(!m.emmenees.contains_key(&2));
        s.a_bord.insert(1, GRIFFON);
        let mut sortie = Sortie::new();
        m.avancer(&s, &mut sortie);
        m.recevoir(1, &Consigne::Rejoindre { but: en(9000.0) });
        m.avancer(&s, &mut sortie);
        assert!(sortie.is_empty());
        let chantier = Consigne::Batir { zone: en(100.0) };
        m.recevoir(1, &chantier);
        m.avancer(&s, &mut sortie);
        assert_eq!(sortie, [(vec![1], Consigne::Debarquer)]);
        // Son propre débarquement ne lui fait pas oublier ce qu'elle a à faire ; celui d'un joueur, si.
        m.recevoir(1, &Consigne::Debarquer);
        assert_eq!(m.emmenees.get(&1).map(|x| &x.consigne), Some(&chantier));
        m.recevoir(1, &Consigne::Rejoindre { but: en(9000.0) });
        m.avancer(&s, &mut sortie);
        m.vider(&[GRIFFON]);
        assert!(m.emmenees.is_empty());
    }
}
