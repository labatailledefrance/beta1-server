//! Navettes de débarquement (G-06) : les engins de débarquement vident les navires de la force
//! d'invasion sur une grève.
//!
//! Un ordre permanent (`Transborder`, comme la navette d'un camion, D-03), en quatre étapes que
//! ce plugin enchaîne une fois par seconde ; [`crate::navires`] fait naviguer l'engin d'un poste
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

use beta1_common::geo::Pos;
use beta1_common::protocol::EtapeNavette;

use crate::aeronefs::Debarque;
use crate::app::{Tick, ticks_de};
use crate::catalogue::Catalogue;
use crate::commandement::Organigramme;
use crate::logistique::{PORTEE_GREVE, StocksATerre};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navigation::postes;
use crate::navires::{Cale, Nage, Navette, Navire, OrdreNavire, PRES_DE_LA_GREVE, Transborde, etrave, houle};
use crate::passagers::{Places, choisir, passagers};
use crate::quais::MiseATerre;
use crate::sante::Sante;
use crate::tiles::greve::Greve;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{ABord, Mobile, Unite};

/// Période des navettes (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);
/// Bord à bord : à moins de cela de sa place le long du navire (m).
const A_POSTE: f32 = 12.0;
/// Une navette qui ne trouve pas le fond à moins de cela du point visé (m) s'arrête : ce
/// n'était pas une grève.
const GREVE_INTROUVABLE: f32 = 2000.0;

/// Fait avancer les navettes d'une étape à l'autre, une fois par seconde, par numéro.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn navetter(
    tick: Res<Tick>,
    (catalogue, horloge, meteo): (Res<Catalogue>, Res<Horloge>, Res<Meteo>),
    organigramme: Res<Organigramme>,
    actives: Res<TilesActives>,
    tiles: Query<&'static TileActive>,
    mut navires: Query<(&Navire, &Nage, &mut OrdreNavire, &mut Cale)>,
    a_bord: Query<(&Unite, &ABord, Option<&Sante>)>,
    au_sol: Query<(&Unite, &Mobile)>,
    (mut transbordes, mut debarques, mut a_terre, mut stocks_a_terre): (
        MessageWriter<Transborde>,
        MessageWriter<Debarque>,
        MessageWriter<MiseATerre>,
        MessageWriter<StocksATerre>,
    ),
) {
    if !tick.0.is_multiple_of(PERIODE) || !navires.iter().any(|(_, _, o, _)| matches!(o, OrdreNavire::Navette(_))) {
        return;
    }
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let vehicule = |u: &Unite| catalogue.est_vehicule(u.genre);
    let mut passagers = passagers(&catalogue, a_bord.iter());
    let postes = postes(&catalogue, navires.iter().map(|(n, x, o, _)| (n, x, o)));
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let rang: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (n, ..))| (n.numero, k)).collect();
    let greve = Greve { actives: &actives, tiles: &tiles };
    let mut pris: Option<Vec<(Pos, bool)>> = None;
    for k in 0..liste.len() {
        let (n, nage, ordre, cale) = &liste[k];
        let (n, nage) = (**n, **nage);
        let OrdreNavire::Navette(x) = **ordre else { continue };
        if x.retour {
            continue;
        }
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let vide = cale.stocks.is_empty() && passagers.get(&n.numero).is_none_or(Vec::is_empty);
        let Some(poste) = postes.get(&n.numero) else {
            // Le navire n'est plus à flot (ou ne l'a jamais été).
            *liste[k].2 = OrdreNavire::Tenir;
            continue;
        };
        let vers = |etape| OrdreNavire::Navette(Navette { etape, depuis: tick.0, ..x });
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
            EtapeNavette::AuNavire if retenue => {}
            EtapeNavette::AuNavire => {
                if tick.0.saturating_sub(x.depuis) < ticks_de(t.chargement) {
                    continue;
                }
                let restants = passagers.entry(x.navire).or_default();
                restants.retain(|p| p.valide);
                restants.sort_unstable();
                let choisis = choisir(restants, Places::de(t), |f| organigramme.sommet(f));
                if !choisis.is_empty() {
                    info!(numero = n.numero, "navette : {} unités prises au navire {}", choisis.len(), x.navire);
                    let c: BTreeSet<u32> = choisis.iter().copied().collect();
                    restants.retain(|p| !c.contains(&p.numero));
                    transbordes.write_batch(choisis.into_iter().map(|unite| Transborde { unite, navire: n.numero }));
                    *liste[k].2 = vers(EtapeNavette::VersPlage);
                    continue;
                }
                let source = rang.get(&x.navire).map(|&i| liste[i].3.prendre(&catalogue, t.charge)).unwrap_or_default();
                if source.is_empty() || t.charge <= 0.0 {
                    info!(numero = n.numero, "navette finie : plus rien à débarquer du navire {}", x.navire);
                    *liste[k].2 = OrdreNavire::Tenir;
                    continue;
                }
                info!(numero = n.numero, "navette : stocks pris au navire {}", x.navire);
                liste[k].3.stocks = source;
                *liste[k].2 = vers(EtapeNavette::VersPlage);
            }
            EtapeNavette::VersPlage if nage.echoue || nage.pos.distance(poste.greve) < PRES_DE_LA_GREVE => {
                *liste[k].2 = vers(EtapeNavette::ATerre);
            }
            EtapeNavette::ATerre if vide => *liste[k].2 = vers(EtapeNavette::VersNavire),
            EtapeNavette::ATerre if nage.echoue => {
                let avant = etrave(&nage, t);
                // On gagne la terre à gué.
                let gue = greve.rivage(avant, nage.cap).map_or(0, |x| Greve::a_gue(x.1));
                if tick.0.saturating_sub(x.depuis) < gue {
                    continue;
                }
                let unites: Vec<(u32, bool)> = passagers
                    .get(&n.numero)
                    .map(|v| v.iter().map(|p| (p.numero, p.vehicule)).collect())
                    .unwrap_or_default();
                if !unites.is_empty() {
                    let pris = pris.get_or_insert_with(|| au_sol.iter().map(|(u, m)| (m.pos, vehicule(u))).collect());
                    let places = greve.places(avant, nage.cap, &unites, pris);
                    if !places.is_empty() {
                        info!(numero = n.numero, "navette : {} unités à terre sur {}", places.len(), unites.len());
                    }
                    for (unite, pos) in places {
                        let v = unites.iter().any(|&(u, v)| u == unite && v);
                        // La navette d'à côté ne prend pas la même place.
                        pris.push((pos, v));
                        debarques.write(Debarque { unite, pos });
                        a_terre.write(MiseATerre { unite });
                    }
                }
                if !liste[k].3.stocks.is_empty()
                    && let Some(pos) = greve.place_stocks(avant, nage.cap)
                {
                    let stocks = std::mem::take(&mut liste[k].3.stocks);
                    info!(numero = n.numero, "navette : stocks à terre");
                    stocks_a_terre.write(StocksATerre { pos, portee: PORTEE_GREVE, stocks });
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
