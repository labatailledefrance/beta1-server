//! Rembarquement depuis une grève (G-06, ordre `Rembarquer`) : la navette de débarquement ([`super`]) dans l'autre sens.
//! Une force débarquée loin de tout port peut en repartir.
//!
//! Les unités qui en ont l'ordre vont à la grève et y attendent ([`Ordre::Rembarquer`]). Les engins, une fois par
//! seconde ([`mener`]) :
//!
//! 1. **vers la grève** : vides, ils s'y échouent ;
//! 2. **à la grève** : l'engin échoué annonce un **quai** au bord de l'eau ([`annoncer`], [`crate::quais`]), comme un navire
//!    au port, et **appelle** des formations entières arrivées là, dans l'ordre de l'organigramme ([`choisir`]) : elles
//!    reçoivent l'ordre d'embarquer, viennent à sa rampe et y montent à son débit. Tous à bord, il part ; les traînards
//!    attendent le suivant ;
//! 3. **vers le navire**, puis **au navire** : au bout de la durée du catalogue, ils y montent ;
//! 4. plus personne n'attend : il rentre au radier du navire s'il y a une place ([`Embarquee`]), sinon il tient.
//!
//! On n'appelle que ceux que le navire pourra prendre, ceux qui sont en route vers lui comptés. Plein, ses engins attendent,
//! et une alerte le dit ([`Combles`]). Comme le vol retour d'une file de messages : rien ne quitte la grève sans une place
//! réservée à l'arrivée.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, EtapeNavette};

use super::{A_POSTE, GREVE_INTROUVABLE, PERIODE};
use crate::app::{Tick, secondes, ticks_de};
use crate::catalogue::Catalogue;
use crate::commandement::Organigramme;
use crate::logistique::ajouter;
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navigation::Poste;
use crate::navigation::postes::postes;
use crate::navires::{
    Cale, Embarquee, Nage, Navette, Navire, OrdreNavire, PRES_DE_LA_GREVE, Transborde, etrave, houle,
};
use crate::passagers::{Charges, Passager, Places, charges, choisir};
use crate::quais::{Arret, Arrimage, Quais};
use crate::sante::Sante;
use crate::tiles::greve::Greve;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{ABord, Mobile, Ordre, OrdreJoueur, Trajet, Unite};

/// À moins de cela de sa place sur la grève (m), une unité y est : une file de véhicules s'arrête derrière sa tête.
const RASSEMBLEMENT: f32 = 300.0;
/// Un engin attend ceux qu'il a appelés ce nombre de fois la durée d'un chargement, au plus.
const PATIENCE: u64 = 2;
/// Personne n'attend depuis ce temps (ticks) : le rembarquement est fini. Ceux qui descendent d'un véhicule pour venir
/// ont le temps de le faire.
const PLUS_PERSONNE: u64 = secondes(60);
/// Un engin échoué ailleurs quand il reçoit l'ordre a ce temps pour se dégager (ticks) ; ensuite, échoué, il est à la
/// grève.
const SE_DEGAGER: u64 = secondes(15);

/// Navires qui n'ont plus de place pour ceux qui attendent à la grève : où ils sont.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Combles(pub BTreeMap<u32, Pos>);

crate::etat::format::sauver_newtype!(Combles);

/// Une unité au sol, telle qu'un rembarquement la lit.
type AuSolLue = (&'static Unite, &'static Mobile, &'static Ordre, &'static Trajet, Option<&'static Sante>);

/// Un navire à flot.
type AFlot = (Entity, &'static Navire, &'static Nage, &'static mut OrdreNavire, &'static mut Cale);

/// Ce que fait un engin à cette seconde.
#[derive(Debug, Clone, PartialEq)]
enum Suite {
    /// Il continue.
    Rien,
    /// Il passe à cette étape.
    Etape(EtapeNavette),
    /// Il appelle ces unités à sa rampe ; nouvelles, il les attend à partir de maintenant.
    Appeler { unites: Vec<u32>, nouvelles: bool },
    /// Il laisse celles qui ne sont pas venues, et part s'il a du monde à bord.
    Laisser { unites: Vec<u32>, part: bool },
    /// Ceux qu'il porte montent à bord du navire.
    Deposer,
    /// Plus personne n'attend.
    Finir,
    /// Il n'y a pas de grève où on l'envoie.
    Perdu,
}

/// La grève et les navires, tels que les engins les voient à cette seconde.
struct Scene<'a> {
    tick: u64,
    catalogue: &'a Catalogue,
    organigramme: &'a Organigramme,
    quais: &'a Quais,
    /// Ceux qui attendent, par navire, rangés par formation ; et s'ils sont à la grève.
    attendent: BTreeMap<u32, Vec<(Passager, bool)>>,
    /// Ceux qu'un engin a appelés, par engin, et où ils vont.
    appeles: BTreeMap<u32, Vec<(Passager, Pos)>>,
    /// Ce que porte chacun.
    charges: Charges,
    /// Engins de chaque navire.
    engins: BTreeMap<u32, Vec<u32>>,
}

/// Un engin et son type, à la place que lui donne sa navette.
#[derive(Clone, Copy)]
struct Engin<'a> {
    numero: u32,
    nage: &'a Nage,
    t: &'a TypeNavire,
    x: Navette,
    poste: &'a Poste,
}

/// La navette d'un engin qui rembarque.
fn retour(ordre: &OrdreNavire) -> Option<Navette> {
    match *ordre {
        OrdreNavire::Navette(x) if x.retour => Some(x),
        _ => None,
    }
}

impl Scene<'_> {
    /// Il a du monde à bord.
    fn charge(&self, numero: u32) -> bool {
        self.charges.get(&numero).is_some_and(|c| c.0 + c.1 > 0)
    }

    /// Ce que le navire `numero` peut encore prendre, une fois à bord tous ceux qui vont à lui.
    fn libres(&self, numero: u32, t: &TypeNavire) -> Places {
        let charge = |n: &u32| self.charges.get(n).copied().unwrap_or_default();
        let engins = self.engins.get(&numero).map(Vec::as_slice).unwrap_or_default();
        let (mut a_pied, mut vehicules) = charge(&numero);
        for e in engins {
            let c = charge(e);
            (a_pied, vehicules) = (a_pied + c.0, vehicules + c.1);
        }
        let mut places = Places {
            a_pied: usize::from(t.passagers).saturating_sub(a_pied),
            vehicules: usize::from(t.vehicules).saturating_sub(vehicules),
            masse: u32::MAX,
        };
        for (p, _) in engins.iter().filter_map(|e| self.appeles.get(e)).flatten() {
            places.prendre(p);
        }
        places
    }

    /// Ceux que porte un engin bord à bord et qui ont une place à bord du navire `numero` : tous, sauf si d'autres y sont
    /// montés entre-temps, au port.
    fn montent<'a>(
        &self,
        numero: u32,
        t: &TypeNavire,
        a_bord: impl Iterator<Item = (&'a Unite, &'a ABord)>,
    ) -> Vec<u32> {
        let (a_pied, vehicules) = self.charges.get(&numero).copied().unwrap_or_default();
        let mut places = Places {
            a_pied: usize::from(t.passagers).saturating_sub(a_pied),
            vehicules: usize::from(t.vehicules).saturating_sub(vehicules),
            masse: u32::MAX,
        };
        let mut siens: Vec<Passager> = a_bord.map(|(u, _)| self.passager(u, None)).collect();
        siens.sort_unstable();
        siens.into_iter().filter(|p| places.prendre(p)).map(|p| p.numero).collect()
    }

    /// L'unité `u`, avec ceux qu'elle porte.
    fn passager(&self, u: &Unite, sante: Option<&Sante>) -> Passager {
        let dedans = self.charges.get(&u.numero).map_or(0, |c| c.0 as u16);
        Passager { dedans, ..Passager::de(self.catalogue, u, sante) }
    }

    /// Personne n'attend cet engin : ceux qui sont trop lourds pour lui en attendent un autre.
    fn personne(&self, e: &Engin) -> bool {
        let attendent = self.attendent.get(&e.x.navire).into_iter().flatten();
        !attendent.copied().any(|(p, _)| Places::de(e.t).prendre(&p))
    }

    /// Aucun de ceux qui attendent n'a de place à bord du navire `numero`.
    fn comble(&self, numero: u32, t: &TypeNavire) -> bool {
        let libres = self.libres(numero, t);
        let tient = |p: &Passager| {
            let mut places = libres;
            places.prendre(p)
        };
        let attendent = self.attendent.get(&numero).filter(|v| !v.is_empty());
        attendent.is_some_and(|v| !v.iter().any(|(p, _)| tient(p)))
    }

    /// Ceux que l'engin prend : des formations dont tous ceux qui attendent sont arrivés.
    fn choisis(&self, e: &Engin, navire: &TypeNavire) -> Vec<u32> {
        let Some(v) = self.attendent.get(&e.x.navire) else { return Vec::new() };
        let la = |f: &&[(Passager, bool)]| f.iter().all(|x| x.1);
        let entieres = v.chunk_by(|a, b| a.0.formation == b.0.formation).filter(la).flatten();
        let (engin, libres) = (Places::de(e.t), self.libres(e.x.navire, navire));
        let places = Places {
            a_pied: engin.a_pied.min(libres.a_pied),
            vehicules: engin.vehicules.min(libres.vehicules),
            masse: engin.masse,
        };
        choisir(&entieres.map(|x| x.0).collect::<Vec<_>>(), places, |f| self.organigramme.sommet(f))
    }

    /// Un engin à la grève.
    fn a_terre(&self, e: &Engin, navire: &TypeNavire) -> Suite {
        let depuis = self.tick.saturating_sub(e.x.depuis);
        let quai = self.quais.a_quai.get(&e.numero);
        let part = self.charge(e.numero);
        if let Some(siens) = self.appeles.get(&e.numero) {
            if depuis >= PATIENCE * ticks_de(e.t.chargement) {
                return Suite::Laisser { unites: siens.iter().map(|x| x.0.numero).collect(), part };
            }
            // La marée a déplacé le bord de l'eau : ils le suivent.
            let loin = |x: &&(Passager, Pos)| quai.is_some_and(|q| x.1.distance(q.centre) > q.rayon);
            let unites: Vec<u32> = siens.iter().filter(loin).map(|x| x.0.numero).collect();
            return if unites.is_empty() { Suite::Rien } else { Suite::Appeler { unites, nouvelles: false } };
        }
        if part {
            // Le dernier arrivé a encore l'eau à traverser.
            let gue = quai.map_or(0, |q| Greve::a_gue(q.centre.distance(etrave(e.nage, e.t))));
            return if depuis >= gue { Suite::Etape(EtapeNavette::VersNavire) } else { Suite::Rien };
        }
        if self.personne(e) && depuis >= PLUS_PERSONNE || self.comble(e.x.navire, navire) {
            return Suite::Etape(EtapeNavette::VersNavire);
        }
        if quai.is_none() {
            let perdu = !e.nage.echoue && e.nage.pos.distance(e.poste.greve) > GREVE_INTROUVABLE;
            return if perdu { Suite::Perdu } else { Suite::Rien };
        }
        let unites = self.choisis(e, navire);
        if unites.is_empty() { Suite::Rien } else { Suite::Appeler { unites, nouvelles: true } }
    }

    /// Un engin bord à bord du navire ; `plein` : il porte quelque chose ; `retenu` : la mer est trop forte à la grève.
    fn au_navire(&self, e: &Engin, navire: &TypeNavire, (plein, retenu): (bool, bool)) -> Suite {
        let depuis = self.tick.saturating_sub(e.x.depuis);
        if plein {
            return if depuis >= ticks_de(e.t.chargement) { Suite::Deposer } else { Suite::Rien };
        }
        match self.personne(e) {
            true if depuis >= PLUS_PERSONNE => Suite::Finir,
            false if !retenu && !self.comble(e.x.navire, navire) => Suite::Etape(EtapeNavette::VersPlage),
            _ => Suite::Rien,
        }
    }
}

/// Fait avancer les rembarquements, une fois par seconde, par numéro d'engin (phase Entrees, avant les ordres des
/// joueurs : au même tick, le leur l'emporte).
#[allow(clippy::too_many_arguments)]
pub fn mener(
    (tick, catalogue, horloge, meteo): (Res<Tick>, Res<Catalogue>, Res<Horloge>, Res<Meteo>),
    (organigramme, quais): (Res<Organigramme>, Res<Quais>),
    (au_sol, a_bord): (Query<AuSolLue>, Query<(&Unite, &ABord)>),
    embarquees: Query<&Embarquee>,
    mut navires: Query<AFlot>,
    mut combles: ResMut<Combles>,
    (mut ordres, mut transbordes): (MessageWriter<OrdreJoueur>, MessageWriter<Transborde>),
    mut commands: Commands,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    if navires.iter().all(|(_, _, _, o, _)| retour(o).is_none()) {
        combles.set_if_neq(Combles::default());
        return;
    }
    let postes = postes(&catalogue, navires.iter().map(|(_, n, x, o, _)| (n, x, o)));
    let types: BTreeMap<u32, (&TypeNavire, Pos)> =
        navires.iter().filter_map(|(_, n, x, ..)| Some((n.numero, (catalogue.navire(n.genre)?, x.pos)))).collect();
    let mut scene = Scene {
        tick: tick.0,
        catalogue: &catalogue,
        organigramme: &organigramme,
        quais: &quais,
        attendent: BTreeMap::new(),
        appeles: BTreeMap::new(),
        charges: charges(&catalogue, a_bord.iter()),
        engins: BTreeMap::new(),
    };
    for (_, n, _, o, _) in &navires {
        if let Some(x) = retour(o) {
            scene.engins.entry(x.navire).or_default().push(n.numero);
        }
    }
    relever(&mut scene, &au_sol);
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let mut radiers: BTreeMap<u32, usize> = BTreeMap::new();
    for e in &embarquees {
        *radiers.entry(e.0).or_default() += 1;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|x| x.1.numero);
    let rang: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, x)| (x.1.numero, k)).collect();
    for k in 0..liste.len() {
        let (entite, n, nage, ordre, cale) = &liste[k];
        let (entite, numero, nage) = (*entite, n.numero, **nage);
        let Some(x) = retour(ordre) else { continue };
        let engin = catalogue.navire(n.genre).zip(postes.get(&numero)).zip(types.get(&x.navire));
        let Some(((t, poste), &(navire, _))) = engin else {
            // Le navire n'est plus à flot.
            *liste[k].3 = OrdreNavire::Tenir;
            continue;
        };
        let e = Engin { numero, nage: &nage, t, x, poste };
        let plein = scene.charge(numero) || !cale.stocks.is_empty();
        let retenu = houle::retient(&ciel, t, &nage, ordre);
        let au_poste = nage.pos.distance(poste.bord);
        let degage = tick.0.saturating_sub(x.depuis) >= SE_DEGAGER;
        let suite = match x.etape {
            EtapeNavette::VersPlage if nage.echoue && degage || nage.pos.distance(poste.greve) < PRES_DE_LA_GREVE => {
                Suite::Etape(EtapeNavette::ATerre)
            }
            EtapeNavette::ATerre => scene.a_terre(&e, navire),
            EtapeNavette::VersNavire if au_poste <= A_POSTE => Suite::Etape(EtapeNavette::AuNavire),
            // Le navire a bougé : il le rattrape.
            EtapeNavette::AuNavire if au_poste > 2.0 * A_POSTE => Suite::Etape(EtapeNavette::VersNavire),
            EtapeNavette::AuNavire => scene.au_navire(&e, navire, (plein, retenu)),
            _ => Suite::Rien,
        };
        let vers = |etape| OrdreNavire::Navette(Navette { etape, depuis: tick.0, ..x });
        let mut dire = |unites: Vec<u32>, consigne| {
            ordres.write(OrdreJoueur { origine: 0, unites, consigne });
        };
        match suite {
            Suite::Rien => {}
            Suite::Etape(etape) => *liste[k].3 = vers(etape),
            Suite::Appeler { unites, nouvelles } => {
                if nouvelles {
                    info!(numero, "rembarquement : {} unités appelées pour le navire {}", unites.len(), x.navire);
                    scene.appeler(numero, x.navire, &unites);
                    *liste[k].3 = vers(EtapeNavette::ATerre);
                }
                dire(unites, Consigne::Embarquer { vehicule: numero });
            }
            Suite::Laisser { unites, part } => {
                info!(numero, "rembarquement : {} unités ne sont pas venues", unites.len());
                // Seules à se faire attendre, elles ne viendront pas : elles tiennent.
                let consigne = match part {
                    true => Consigne::Rembarquer { navire: x.navire, plage: x.plage },
                    false => Consigne::Tenir,
                };
                dire(unites, consigne);
                *liste[k].3 = vers(if part { EtapeNavette::VersNavire } else { EtapeNavette::ATerre });
            }
            Suite::Deposer => {
                let stocks = std::mem::take(&mut liste[k].4.stocks);
                if let Some(&i) = rang.get(&x.navire) {
                    stocks.into_iter().for_each(|(r, q)| ajouter(&mut liste[i].4.stocks, r, q));
                }
                let siens = scene.montent(x.navire, navire, a_bord.iter().filter(|(_, b)| b.vehicule == numero));
                info!(numero, "rembarquement : {} unités à bord du navire {}", siens.len(), x.navire);
                transbordes.write_batch(siens.into_iter().map(|unite| Transborde { unite, navire: x.navire }));
            }
            Suite::Finir => {
                *liste[k].3 = OrdreNavire::Tenir;
                let occupes = radiers.entry(x.navire).or_default();
                if *occupes < usize::from(navire.embarcations) {
                    *occupes += 1;
                    commands.entity(entite).remove::<Nage>().insert(Embarquee(x.navire));
                }
                info!(numero, "rembarquement fini : plus personne n'attend le navire {}", x.navire);
            }
            Suite::Perdu => {
                warn!(numero, "rembarquement : pas de grève près du point visé");
                *liste[k].3 = OrdreNavire::Tenir;
            }
        }
    }
    let pleins = types.iter().filter(|(n, (t, _))| scene.engins.contains_key(n) && scene.comble(**n, t));
    combles.set_if_neq(Combles(pleins.map(|(n, (_, p))| (*n, *p)).collect()));
}

/// Relève ceux qui attendent sur une grève et ceux qui vont à la rampe d'un engin, dans l'ordre de l'organigramme. Une
/// unité sans chemin, à terre ou en fuite ne retient pas les siens.
fn relever(scene: &mut Scene, au_sol: &Query<AuSolLue>) {
    let engins: BTreeSet<u32> = scene.engins.values().flatten().copied().collect();
    for (u, m, ordre, trajet, sante) in au_sol {
        let (Ordre::Rembarquer { but, .. } | Ordre::Embarquer { but, .. }) = *ordre else { continue };
        let vient = sante.is_none_or(|s| s.vitesse > 0.0 && s.debandade.is_none());
        let sans_chemin = trajet.echec && trajet.pour == Some(but);
        let p = scene.passager(u, sante);
        match *ordre {
            Ordre::Rembarquer { navire, .. } if vient => {
                let la = m.pos.distance(but) <= RASSEMBLEMENT;
                if la || !sans_chemin {
                    scene.attendent.entry(navire).or_default().push((p, la));
                }
            }
            Ordre::Embarquer { vehicule, .. } if engins.contains(&vehicule) => {
                scene.appeles.entry(vehicule).or_default().push((p, but));
            }
            _ => {}
        }
    }
    scene.attendent.values_mut().for_each(|v| v.sort_unstable());
    scene.appeles.values_mut().for_each(|v| v.sort_unstable_by_key(|x| x.0));
}

impl Scene<'_> {
    /// Ces unités n'attendent plus : elles vont à la rampe de l'engin `numero`.
    fn appeler(&mut self, numero: u32, navire: u32, unites: &[u32]) {
        let Some(v) = self.attendent.get_mut(&navire) else { return };
        let (vont, restent) = std::mem::take(v).into_iter().partition(|(p, _)| unites.contains(&p.numero));
        *v = restent;
        let vont: Vec<(Passager, bool)> = vont;
        // Où elles vont ne compte qu'à la seconde suivante, une fois l'ordre reçu.
        let appeles = self.appeles.entry(numero).or_default();
        appeles.extend(vont.into_iter().filter_map(|(p, _)| Some((p, self.quais.a_quai.get(&numero)?.centre))));
    }
}

/// Annonce aux quais les engins échoués qui viennent chercher du monde (phase Logistique) : on monte à leur rampe, au bord
/// de l'eau, au débit qui les remplit pendant la durée de leur chargement.
pub fn annoncer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    navires: Query<(&Navire, &Nage, &OrdreNavire)>,
    mut arrets: MessageWriter<Arret>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let greve = Greve { actives: &actives, tiles: &tiles };
    arrets.write_batch(navires.iter().filter_map(|(n, nage, ordre)| {
        retour(ordre).filter(|x| x.etape == EtapeNavette::ATerre && nage.echoue)?;
        let t = catalogue.navire(n.genre)?;
        let (bord, _) = greve.rivage(etrave(nage, t), nage.cap)?;
        let places = (t.passagers, t.vehicules);
        let passages = f32::from(places.0 + places.1) * 60.0 / t.chargement.max(1.0);
        Some(Arret {
            contenant: n.numero,
            pos: nage.pos,
            ou: Arrimage::ALaGreve { bord, passages },
            navire: Some(n.genre),
            places,
            debarque: false,
        })
    }));
}
