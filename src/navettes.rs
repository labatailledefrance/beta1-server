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
//!    lui, et attend la suite (la marée, ou une place) ; vide, il repart.
//!
//! Comme une file dont le consommateur ne prend que ce qu'il peut traiter : une grève encombrée
//! retient les engins, qui ne reviennent plus charger. Pour la dégager, on envoie les formations
//! débarquées dans les terres : celles qui suivent prennent la consigne de leur formation en
//! touchant terre ([`crate::commandement`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{EtapeNavette, TICKS_PER_SECOND};

use crate::aeronefs::Debarque;
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::commandement::Organigramme;
use crate::logistique::{PORTEE_GREVE, StocksATerre};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::navigation::postes;
use crate::navires::{Cale, Nage, Navette, Navire, OrdreNavire, PRES_DE_LA_GREVE, Transborde, etrave, houle};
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

/// Une unité à bord d'un navire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Passager {
    /// Sa formation (membre direct) : les numéros suivent l'ordre de l'organigramme.
    pub formation: u32,
    /// Son rang dans sa formation.
    pub rang: u16,
    /// Son numéro.
    pub numero: u32,
    /// C'est un véhicule.
    pub vehicule: bool,
    /// Un véhicule, ou quelqu'un d'apte : il débarque ; les blessés gardent leur lit à bord.
    pub valide: bool,
}

impl Passager {
    /// L'unité `u`, telle qu'elle est à bord.
    pub fn de(catalogue: &Catalogue, u: &Unite, sante: Option<&Sante>) -> Passager {
        let (vehicule, valide) = (catalogue.est_vehicule(u.genre), sante.is_none_or(|s| !s.inapte()));
        Passager { formation: u.formation, rang: u.rang, numero: u.numero, vehicule, valide }
    }
}

/// Ceux que porte chaque navire, chaque aéronef et chaque véhicule, par son numéro.
pub fn passagers<'a>(
    catalogue: &Catalogue,
    a_bord: impl Iterator<Item = (&'a Unite, &'a ABord, Option<&'a Sante>)>,
) -> BTreeMap<u32, Vec<Passager>> {
    let mut passagers: BTreeMap<u32, Vec<Passager>> = BTreeMap::new();
    for (u, b, sante) in a_bord {
        passagers.entry(b.vehicule).or_default().push(Passager::de(catalogue, u, sante));
    }
    passagers
}

/// Ce qu'un engin de `places` (à pied, véhicules) charge parmi `a_bord`, rangés par formation
/// puis par rang : la première formation, entière si elle tient, sinon ce qui en tient (un
/// peloton de chars sur un engin à un char) ; puis, dans la place qui reste, les formations
/// entières du même ensemble (`sommet` : le régiment), dans l'ordre.
pub fn choisir(a_bord: &[Passager], places: (u16, u16), sommet: impl Fn(u32) -> u32) -> Vec<u32> {
    let (mut a_pied, mut vehicules) = (usize::from(places.0), usize::from(places.1));
    let mut pris: Vec<u32> = Vec::new();
    let mut regiment = None;
    for groupe in a_bord.chunk_by(|a, b| a.formation == b.formation) {
        if a_pied == 0 && vehicules == 0 {
            break;
        }
        let s = sommet(groupe[0].formation);
        if regiment.is_some_and(|r| r != s) {
            continue;
        }
        let v = groupe.iter().filter(|p| p.vehicule).count();
        let entier = v <= vehicules && groupe.len() - v <= a_pied;
        if !entier && regiment.is_some() {
            continue;
        }
        for p in groupe {
            let place = if p.vehicule { &mut vehicules } else { &mut a_pied };
            if *place > 0 {
                *place -= 1;
                pris.push(p.numero);
            }
        }
        // Rien n'en tient (des véhicules seuls, sur un engin qui n'en porte pas) : la suivante.
        if !pris.is_empty() {
            regiment = Some(s);
        }
    }
    pris
}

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
            EtapeNavette::VersNavire | EtapeNavette::Chargement if !vide && !retenue => {
                *liste[k].2 = vers(EtapeNavette::VersPlage);
            }
            EtapeNavette::VersNavire if nage.pos.distance(poste.bord) <= A_POSTE => {
                *liste[k].2 = vers(EtapeNavette::Chargement);
            }
            EtapeNavette::Chargement if nage.pos.distance(poste.bord) > 2.0 * A_POSTE => {
                // Le navire a bougé : elle le rattrape.
                *liste[k].2 = vers(EtapeNavette::VersNavire);
            }
            EtapeNavette::Chargement if retenue => {}
            EtapeNavette::Chargement => {
                let duree = (t.chargement * TICKS_PER_SECOND as f32) as u64;
                if tick.0.saturating_sub(x.depuis) < duree {
                    continue;
                }
                let restants = passagers.entry(x.navire).or_default();
                restants.retain(|p| p.valide);
                restants.sort_unstable();
                let choisis = choisir(restants, (t.passagers, t.vehicules), |f| organigramme.sommet(f));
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
                *liste[k].2 = vers(EtapeNavette::Dechargement);
            }
            EtapeNavette::Dechargement if vide => *liste[k].2 = vers(EtapeNavette::VersNavire),
            EtapeNavette::Dechargement if nage.echoue => {
                let avant = etrave(&nage, t);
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
            EtapeNavette::Dechargement if nage.pos.distance(poste.greve) > GREVE_INTROUVABLE => {
                warn!(numero = n.numero, "navette : pas de grève près du point visé");
                *liste[k].2 = OrdreNavire::Tenir;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Formations de (à pied, véhicules), dans l'ordre ; les unités sont numérotées à la suite.
    fn a_bord(formations: &[(u32, u32)]) -> Vec<Passager> {
        let mut v = Vec::new();
        for (f, &(a_pied, vehicules)) in formations.iter().enumerate() {
            for rang in 0..a_pied + vehicules {
                v.push(Passager {
                    formation: f as u32,
                    rang: rang as u16,
                    numero: v.len() as u32,
                    vehicule: rang >= a_pied,
                    valide: true,
                });
            }
        }
        v
    }

    #[test]
    fn formations_entieres_dans_l_ordre() {
        // Trois groupes de neuf et leur VBCI, sur un EDA-R (deux véhicules) : les deux premiers.
        let b = a_bord(&[(9, 1), (9, 1), (9, 1)]);
        assert_eq!(choisir(&b, (120, 2), |_| 0), (0..20).collect::<Vec<_>>());
        // Sur un EDA-S (un véhicule) : un groupe par voyage.
        assert_eq!(choisir(&b, (60, 1), |_| 0), (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn la_place_qui_reste_au_meme_regiment() {
        // Le groupe du VBCI ne laisse pas de place à un autre véhicule : le commandement à pied
        // du même régiment monte, pas celui du suivant.
        let b = a_bord(&[(9, 1), (9, 1), (6, 0), (6, 0)]);
        let regiment = |f: u32| if f == 3 { 1 } else { 0 };
        assert_eq!(choisir(&b, (60, 1), regiment), (0..10).chain(20..26).collect::<Vec<_>>());
    }

    #[test]
    fn une_formation_trop_grande_se_coupe() {
        // Un peloton de quatre chars : un par voyage ; rien ne monte avec, faute de place.
        let b = a_bord(&[(0, 4), (3, 0)]);
        assert_eq!(choisir(&b, (0, 1), |_| 0), vec![0]);
        // Aucune place pour un véhicule : la formation suivante.
        assert_eq!(choisir(&b, (10, 0), |_| 0), vec![4, 5, 6]);
        assert!(choisir(&[], (10, 2), |_| 0).is_empty());
        assert!(choisir(&b, (0, 0), |_| 0).is_empty());
    }
}
