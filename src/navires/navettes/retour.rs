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
//! Qui attend et qui part : [`crate::rembarquement`]. Le navire plein, ses engins attendent, et une alerte le dit
//! ([`Combles`]). Les mêmes étapes rapportent les stocks laissés à terre ([`super::reprise`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, EtapeNavette};

use super::super::{Cale, Embarquee, Nage, Navette, Navire, OrdreNavire, PRES_DE_LA_GREVE, Transborde, etrave, houle};
use super::reprise::{self, Reprise};
use super::{A_POSTE, GREVE_INTROUVABLE, PERIODE};
use crate::aeronefs::Aeronef;
use crate::aeronefs::heliportage::Heliportage;
use crate::app::{Tick, a_son_tour, secondes, ticks_de};
use crate::catalogue::Catalogue;
use crate::commandement::Organigramme;
use crate::horaire;
use crate::logistique::Depots;
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navigation::Poste;
use crate::navigation::postes::postes;
use crate::passagers::{Passager, Places, choisir};
use crate::quais::{Arret, Arrimage, Quais};
use crate::rembarquement::{Attente, AuSol, AvecColons, Moyens, PLUS_PERSONNE};
use crate::tiles::greve::Greve;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{ABord, OrdreJoueur, Unite};

/// Un engin attend ceux qu'il a appelés ce nombre de fois la durée d'un chargement, au plus.
const PATIENCE: u64 = 2;
/// Un engin échoué ailleurs quand il reçoit l'ordre a ce temps pour se dégager (ticks) ; ensuite, échoué, il est à la
/// grève.
const SE_DEGAGER: u64 = secondes(15);

/// Navires qui n'ont plus de place pour ceux qui attendent à la grève : où ils sont.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Combles(pub BTreeMap<u32, Pos>);

crate::etat::format::sauver_newtype!(Combles);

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
    organigramme: &'a Organigramme,
    quais: &'a Quais,
    attente: Attente<'a>,
    /// Où en sont ceux qui reprennent des stocks.
    reprises: BTreeMap<u32, Reprise>,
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
    /// Ceux que porte un engin bord à bord et qui ont une place à bord du navire `numero` : tous, sauf si d'autres y sont
    /// montés entre-temps, au port.
    fn montent<'a>(
        &self,
        numero: u32,
        t: &TypeNavire,
        a_bord: impl Iterator<Item = (&'a Unite, &'a ABord)>,
    ) -> Vec<u32> {
        let mut places = self.attente.a_bord_de(numero, t);
        let mut siens: Vec<Passager> = a_bord.map(|(u, _)| self.attente.passager(u, None)).collect();
        siens.sort_unstable();
        siens.into_iter().filter(|p| places.prendre(p)).map(|p| p.numero).collect()
    }

    /// Personne n'attend cet engin : ceux qui sont trop lourds pour lui en attendent un autre. Ou son dépôt est vide.
    fn personne(&self, e: &Engin) -> bool {
        match self.reprises.get(&e.numero) {
            Some(r) => !r.reste,
            None => !self.attente.attendent(e.x.navire).any(|p| Places::de(e.t).prendre(p)),
        }
    }

    /// Le navire n'a plus de place pour ceux qui attendent, ou pour les stocks que reprend cet engin.
    fn comble(&self, e: &Engin, navire: &TypeNavire) -> bool {
        self.reprises.get(&e.numero).map_or_else(|| self.attente.comble(e.x.navire, navire), |r| r.comble)
    }

    /// Le navire `numero` n'a plus de place, et on lui en apporte encore.
    fn plein(&self, numero: u32, t: &TypeNavire) -> bool {
        self.attente.sert(numero) && self.attente.comble(numero, t)
            || self.reprises.values().any(|r| r.navire == numero && r.comble && r.reste)
    }

    /// Ceux que l'engin prend : des formations dont tous ceux qui attendent sont arrivés.
    fn choisis(&self, e: &Engin, navire: &TypeNavire) -> Vec<u32> {
        let (engin, libres) = (Places::de(e.t), self.attente.libres(e.x.navire, navire));
        let places = Places {
            a_pied: engin.a_pied.min(libres.a_pied),
            vehicules: engin.vehicules.min(libres.vehicules),
            masse: engin.masse,
        };
        choisir(&self.attente.arrives(e.x.navire), places, |f| self.organigramme.sommet(f))
    }

    /// Un engin qui n'est pas échoué là où on l'envoie : il n'y a peut-être pas de grève.
    fn echouage(&self, e: &Engin) -> Suite {
        let perdu = !e.nage.echoue && e.nage.pos.distance(e.poste.greve) > GREVE_INTROUVABLE;
        if perdu { Suite::Perdu } else { Suite::Rien }
    }

    /// Un engin à la grève.
    fn a_terre(&self, e: &Engin, navire: &TypeNavire) -> Suite {
        let depuis = self.tick.saturating_sub(e.x.depuis);
        if let Some(r) = self.reprises.get(&e.numero) {
            // Sa charge vient de la logistique ([`reprise::puiser`]).
            let part = r.charge || !r.reste || r.comble;
            return if part { Suite::Etape(EtapeNavette::VersNavire) } else { self.echouage(e) };
        }
        let quai = self.quais.a_quai.get(&e.numero);
        let part = self.attente.charge(e.numero);
        let siens = self.attente.appeles(e.numero);
        if !siens.is_empty() {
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
        if self.personne(e) && depuis >= PLUS_PERSONNE || self.comble(e, navire) {
            return Suite::Etape(EtapeNavette::VersNavire);
        }
        if quai.is_none() {
            return self.echouage(e);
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
            false if !retenu && !self.comble(e, navire) => Suite::Etape(EtapeNavette::VersPlage),
            _ => Suite::Rien,
        }
    }
}

/// Fait avancer les rembarquements, une fois par seconde, par numéro d'engin (phase Entrees, avant les ordres des
/// joueurs : au même tick, le leur l'emporte).
#[allow(clippy::too_many_arguments)]
pub fn mener(
    (tick, catalogue, horloge, meteo): (Res<Tick>, Res<Catalogue>, Res<Horloge>, Res<Meteo>),
    (organigramme, quais, depots): (Res<Organigramme>, Res<Quais>, Depots),
    (au_sol, a_bord, colons): (Query<AuSol>, Query<(&Unite, &ABord)>, Query<AvecColons>),
    (embarquees, helicos): (Query<&Embarquee>, Query<(&Aeronef, &Heliportage)>),
    mut navires: Query<AFlot>,
    mut combles: ResMut<Combles>,
    (mut ordres, mut transbordes): (MessageWriter<OrdreJoueur>, MessageWriter<Transborde>),
    mut commands: Commands,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) {
        return;
    }
    let en_vol = || helicos.iter().filter_map(|(a, h)| Some((h.0.filter(|r| r.retour)?.navire, a.numero)));
    if navires.iter().all(|(_, _, _, o, _)| retour(o).is_none()) && en_vol().next().is_none() {
        combles.set_if_neq(Combles::default());
        return;
    }
    let postes = postes(&catalogue, navires.iter().map(|(_, n, x, o, _)| (n, x, o)));
    let types: BTreeMap<u32, (&TypeNavire, Pos)> =
        navires.iter().filter_map(|(_, n, x, ..)| Some((n.numero, (catalogue.navire(n.genre)?, x.pos)))).collect();
    // Les hélicoptères du navire prennent aussi des places à son bord.
    let mut moyens: Moyens = BTreeMap::new();
    let engins = navires.iter().filter_map(|(_, n, _, o, _)| {
        let x = retour(o).filter(Navette::rembarque)?;
        Some((x.navire, n.numero))
    });
    engins.chain(en_vol()).for_each(|(navire, moyen)| moyens.entry(navire).or_default().push(moyen));
    let mut scene = Scene {
        tick: tick.0,
        organigramme: &organigramme,
        quais: &quais,
        attente: Attente::relever(&catalogue, moyens, a_bord.iter(), &colons, &au_sol),
        reprises: reprise::relever(&catalogue, &depots, navires.iter().map(|(_, n, _, o, c)| (n, o, c)).collect()),
    };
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
        let plein = scene.attente.charge(numero) || !cale.stock.est_vide();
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
                    // Où elles vont ne compte qu'à la seconde suivante, une fois l'ordre reçu.
                    scene.attente.appeler((numero, x.navire), &unites, nage.pos);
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
                let stock = std::mem::take(&mut liste[k].4.stock);
                if let Some(&i) = rang.get(&x.navire) {
                    liste[i].4.stock.absorber(stock);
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
    let pleins = types.iter().filter(|(n, (t, _))| scene.plein(**n, t));
    combles.set_if_neq(Combles(pleins.map(|(n, (_, p))| (*n, *p)).collect()));
}

/// Annonce aux quais les engins échoués qui viennent chercher du monde (phase Logistique) : on monte à leur rampe, au bord
/// de l'eau, au débit qui les remplit pendant la durée de leur chargement.
pub fn annoncer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    navires: Query<(&Navire, &Nage, &OrdreNavire)>,
    mut arrets: MessageWriter<Arret>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) {
        return;
    }
    let greve = Greve { actives: &actives, tiles: &tiles };
    arrets.write_batch(navires.iter().filter_map(|(n, nage, ordre)| {
        retour(ordre).filter(|x| x.rembarque() && x.etape == EtapeNavette::ATerre && nage.echoue)?;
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
