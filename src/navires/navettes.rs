//! Navettes de débarquement (G-06) : les engins de débarquement vident les navires de la force
//! d'invasion sur une grève.
//!
//! Un ordre permanent (`Transborder`, comme la navette d'un camion, D-03), en quatre étapes que
//! ce module enchaîne une fois par seconde ; [`super::marche::naviguer`] fait naviguer l'engin d'un poste
//! à l'autre :
//!
//! 1. **vers le navire** : il vient se ranger le long de sa coque, à sa place parmi les autres
//!    navettes du même navire ; déjà chargé, il commence par la grève ;
//! 2. **chargement** : au bout de la durée du catalogue, et si la mer permet de débarquer ([`houle`]), il prend des **formations entières**,
//!    dans l'ordre de l'organigramme ([`choisir`]), sans les blessés ; plus d'unité valide à bord du navire, il prend une
//!    part de ses stocks ; plus rien, la navette est finie ;
//! 3. **vers la grève** : il y va, jusqu'à toucher le fond ;
//! 4. **déchargement** : échoué, il met à terre ce qui tient sur les cases découvertes devant
//!    lui, le temps d'y aller à gué, et attend la suite (la marée, ou une place) ; vide, il repart.
//!
//! Ce qu'il porte se compte en places, et en masse pour les véhicules ([`Places`]). Dans l'autre sens, le rembarquement
//! ([`retour`]) et la reprise des stocks laissés à terre ([`reprise`]) passent par les mêmes étapes.
//!
//! Comme une file dont le consommateur ne prend que ce qu'il peut traiter : une grève encombrée
//! retient les engins, qui ne reviennent plus charger. Pour la dégager, on envoie les formations
//! débarquées dans les terres : celles qui suivent prennent la consigne de leur formation en
//! touchant terre ([`crate::commandement`]).

pub mod reprise;
pub mod retour;

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::protocol::EtapeNavette;

use super::{Cale, Nage, Navette, Navire, OrdreNavire, PRES_DE_LA_GREVE, Transborde, etrave, houle};
use crate::app::{Tick, a_son_tour, ticks_de};
use crate::catalogue::Catalogue;
use crate::commandement::Organigramme;
use crate::descente::{Descente, Occupees};
use crate::horaire;
use crate::logistique::{PORTEE_GREVE, Stock, StocksATerre};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navigation::postes;
use crate::passagers::{Passager, Places, choisir, passagers};
use crate::sante::Sante;
use crate::tiles::greve::Greve;
use crate::unites::{ABord, Unite};

/// Période des navettes (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);
/// Bord à bord : à moins de cela de sa place le long du navire (m).
const A_POSTE: f32 = 12.0;
/// Une navette qui ne trouve pas le fond à moins de cela du point visé (m) s'arrête : ce
/// n'était pas une grève.
const GREVE_INTROUVABLE: f32 = 2000.0;

/// Ce qu'une navette prend au navire qu'elle vide.
enum Charge {
    /// Des unités, par numéro.
    Unites(Vec<u32>),
    /// Une part de ses stocks.
    Stocks(Stock),
    /// Il n'y reste rien à débarquer.
    Rien,
}

/// Charge d'un engin du type `t` : des formations entières parmi ceux qui sont `a_bord` du navire, sans les blessés, dans
/// l'ordre de l'organigramme ; plus d'unité valide, la part de ses stocks que donne `cale`.
fn charger(
    organigramme: &Organigramme,
    t: &TypeNavire,
    a_bord: &mut Vec<Passager>,
    cale: impl FnOnce() -> Stock,
) -> Charge {
    a_bord.retain(|p| p.valide);
    a_bord.sort_unstable();
    let choisis = choisir(a_bord, Places::de(t), |f| organigramme.sommet(f));
    if !choisis.is_empty() {
        let partis: BTreeSet<u32> = choisis.iter().copied().collect();
        a_bord.retain(|p| !partis.contains(&p.numero));
        return Charge::Unites(choisis);
    }
    let stock = cale();
    if stock.est_vide() || t.charge <= 0.0 { Charge::Rien } else { Charge::Stocks(stock) }
}

/// Fait avancer les navettes d'une étape à l'autre, une fois par seconde, par numéro.
#[allow(clippy::type_complexity)]
pub fn navetter(
    tick: Res<Tick>,
    (catalogue, horloge, meteo): (Res<Catalogue>, Res<Horloge>, Res<Meteo>),
    organigramme: Res<Organigramme>,
    mut navires: Query<(&Navire, &Nage, &mut OrdreNavire, &mut Cale)>,
    a_bord: Query<(&Unite, &ABord, Option<&Sante>)>,
    mut descente: Descente,
    (mut transbordes, mut stocks_a_terre): (MessageWriter<Transborde>, MessageWriter<StocksATerre>),
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS)
        || !navires.iter().any(|(_, _, o, _)| matches!(o, OrdreNavire::Navette(_)))
    {
        return;
    }
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let mut passagers = passagers(&catalogue, a_bord.iter());
    let postes = postes(&catalogue, navires.iter().map(|(n, x, o, _)| (n, x, o)));
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let rang: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (n, ..))| (n.numero, k)).collect();
    let mut occupees = Occupees::default();
    for k in 0..liste.len() {
        let (n, nage, ordre, cale) = &liste[k];
        let (n, nage) = (**n, **nage);
        let OrdreNavire::Navette(x) = **ordre else { continue };
        if x.retour {
            continue;
        }
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let vide = cale.stock.est_vide() && passagers.get(&n.numero).is_none_or(Vec::is_empty);
        let Some(poste) = postes.get(&n.numero) else {
            // Le navire n'est plus à flot (ou ne l'a jamais été).
            *liste[k].2 = OrdreNavire::Tenir;
            continue;
        };
        let vers = |etape| OrdreNavire::Navette(Navette { etape, depuis: tick.0, ..x });
        let passe = |duree: u64| tick.0.saturating_sub(x.depuis) >= duree;
        let retenue = houle::retient(&ciel, t, &nage, &OrdreNavire::Navette(x));
        match x.etape {
            // Déjà chargée : à la grève, dès que la mer le permet.
            EtapeNavette::VersNavire | EtapeNavette::AuNavire if !vide && !retenue => {
                *liste[k].2 = vers(EtapeNavette::VersPlage);
            }
            EtapeNavette::VersNavire if nage.pos.distance(poste.bord) <= A_POSTE => {
                *liste[k].2 = vers(EtapeNavette::AuNavire);
            }
            EtapeNavette::AuNavire if nage.pos.distance(poste.bord) > 2.0 * A_POSTE => {
                // Le navire a bougé : elle le rattrape.
                *liste[k].2 = vers(EtapeNavette::VersNavire);
            }
            EtapeNavette::AuNavire if !retenue && passe(ticks_de(t.chargement)) => {
                let restants = passagers.entry(x.navire).or_default();
                let source = rang.get(&x.navire).copied();
                let cale = || source.map(|i| liste[i].3.prendre(&catalogue, t.charge)).unwrap_or_default();
                let charge = charger(&organigramme, t, restants, cale);
                *liste[k].2 = vers(EtapeNavette::VersPlage);
                match charge {
                    Charge::Unites(v) => {
                        info!(numero = n.numero, "navette : {} unités prises au navire {}", v.len(), x.navire);
                        transbordes.write_batch(v.into_iter().map(|unite| Transborde { unite, navire: n.numero }));
                    }
                    Charge::Stocks(stock) => {
                        info!(numero = n.numero, "navette : stocks pris au navire {}", x.navire);
                        liste[k].3.stock = stock;
                    }
                    Charge::Rien => {
                        info!(numero = n.numero, "navette finie : plus rien à débarquer du navire {}", x.navire);
                        *liste[k].2 = OrdreNavire::Tenir;
                    }
                }
            }
            EtapeNavette::VersPlage if nage.echoue || nage.pos.distance(poste.greve) < PRES_DE_LA_GREVE => {
                *liste[k].2 = vers(EtapeNavette::ATerre);
            }
            EtapeNavette::ATerre if vide => *liste[k].2 = vers(EtapeNavette::VersNavire),
            EtapeNavette::ATerre if nage.echoue => {
                let bord = (etrave(&nage, t), nage.cap);
                // On gagne la terre à gué.
                if !passe(descente.greve().rivage(bord.0, bord.1).map_or(0, |x| Greve::a_gue(x.1))) {
                    continue;
                }
                let siens = passagers.get(&n.numero).into_iter().flatten();
                let unites: Vec<(u32, bool)> = siens.map(|p| (p.numero, p.vehicule)).collect();
                let places = descente.descendre(bord, &unites, &mut occupees);
                if !places.is_empty() {
                    info!(numero = n.numero, "navette : {} unités à terre sur {}", places.len(), unites.len());
                }
                if !liste[k].3.stock.est_vide()
                    && let Some(pos) = descente.greve().place_stocks(bord.0, bord.1)
                {
                    let stock = std::mem::take(&mut liste[k].3.stock);
                    info!(numero = n.numero, "navette : stocks à terre");
                    stocks_a_terre.write(StocksATerre { pos, portee: PORTEE_GREVE, stock });
                }
            }
            EtapeNavette::ATerre if nage.pos.distance(poste.greve) > GREVE_INTROUVABLE => {
                warn!(numero = n.numero, "navette : pas de grève près du point visé");
                *liste[k].2 = OrdreNavire::Tenir;
            }
            _ => {}
        }
    }
}
