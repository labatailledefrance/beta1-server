//! Où se réfugient les unités qu'un danger chasse de leur place, la mer ([`super::maree`]) ou le feu
//! ([`super::flammes`]) : la place libre la plus proche qui convient, chacune la sienne, la même
//! recherche pour toutes celles d'un voisinage.

use std::collections::BTreeMap;

use beta1_common::geo::{Pos, TileId};

use super::trajet::Trajet;
use super::{Ordre, ecart, trajet_fini};
use crate::catalogue::{Catalogue, IdUnite};
use crate::sante::Sante;

/// Pas de la recherche d'une place (m).
const PAS: f32 = 4.0;
/// Côté des carrés dont toutes les unités partagent un même refuge (m) : une troupe entière surprise
/// ne cherche qu'une fois où aller.
const VOISINAGE: f32 = 50.0;

/// Une unité que le danger va rattraper.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Menacee {
    pub pos: Pos,
    pub genre: IdUnite,
    /// Le but qu'elle n'a pas pu atteindre, faute de chemin.
    pub sans_chemin: Option<Pos>,
}

/// Unités menacées, par groupe puis par numéro.
pub(super) type Groupes = BTreeMap<u32, BTreeMap<u32, Menacee>>;

/// Une unité qui tient sa place : en route, au travail ou en débandade, elle a autre chose à faire.
pub(super) struct Tenue {
    /// Le but qu'elle n'a pas pu atteindre, faute de chemin.
    pub sans_chemin: Option<Pos>,
}

impl Tenue {
    /// L'unité tient-elle sa place ?
    pub fn de(ordre: &Ordre, trajet: &Trajet, sante: Option<&Sante>) -> Option<Tenue> {
        if sante.is_some_and(|s| s.debandade.is_some()) {
            return None;
        }
        match *ordre {
            // Celle qui arrose le feu ou s'instruit, sur place, n'est pas en route.
            Ordre::Tenir | Ordre::Eteindre { but: None, .. } | Ordre::Instruire { .. } => {
                Some(Tenue { sans_chemin: None })
            }
            // Celle qui attend un engin sur une grève aussi : la mer y monte.
            Ordre::Rejoindre { but } | Ordre::Rembarquer { but, .. } => {
                trajet_fini(trajet, but).then_some(Tenue { sans_chemin: trajet.echec.then_some(but) })
            }
            _ => None,
        }
    }
}

/// Places regardées autour d'un point : leurs décalages (en pas), des plus proches aux plus lointains.
pub(super) struct Autour(Vec<(i32, i32)>);

impl Autour {
    /// Jusqu'à `rayon` m.
    pub fn new(rayon: f32) -> Autour {
        Autour(beta1_common::formation::cases(beta1_common::formation::NORD, (rayon / PAS) as i32))
    }

    /// La place la plus proche de `centre` qui convient, et son rang parmi celles qu'on regarde ; les
    /// `passees` premières sont déjà vues.
    fn place(&self, centre: Pos, passees: usize, convient: impl Fn(Pos) -> bool) -> Option<(usize, Pos)> {
        let en = |&(i, j): &(i32, i32)| centre.offset([i as f32 * PAS, j as f32 * PAS]).normalized();
        self.0.iter().map(en).enumerate().skip(passees).find(|(_, p)| convient(*p))
    }
}

/// Un refuge, que se partagent les unités d'un voisinage.
struct Refuge<C> {
    /// Une place y convient.
    convient: C,
    /// Sa place la plus proche du danger ; `None` : rien à portée.
    centre: Option<Pos>,
    /// Places déjà vues autour du centre, par écart entre unités (cm) : prises ou refusées, elles le
    /// restent.
    vues: BTreeMap<u32, usize>,
}

impl<C: Fn(Pos) -> bool> Refuge<C> {
    /// Le refuge le plus proche de `p`.
    fn depuis(p: Pos, autour: &Autour, convient: C) -> Refuge<C> {
        let centre = autour.place(p, 0, &convient).map(|x| x.1);
        Refuge { convient, centre, vues: BTreeMap::new() }
    }

    /// Une place libre à `ecart` m au moins de celles déjà données.
    fn place(&mut self, autour: &Autour, ecart: f32, donnees: &BTreeMap<u32, Pos>) -> Option<Pos> {
        let vues = self.vues.entry((ecart * 100.0) as u32).or_default();
        let libre = |p: Pos| (self.convient)(p) && donnees.values().all(|q| q.distance(p) >= ecart);
        let trouvee = autour.place(self.centre?, *vues, libre);
        *vues = trouvee.map_or(autour.0.len(), |x| x.0 + 1);
        trouvee.map(|x| x.1)
    }
}

/// Donne à chaque unité de `groupes` une place (ajoutée à `places`) où `critere`, calculé là où est la
/// première unité de son voisinage, est vrai. Rend celles qui n'en ont pas : rien à portée, ou aucun
/// chemin pour y aller.
pub(super) fn repartir<C: Fn(Pos) -> bool>(
    catalogue: &Catalogue,
    autour: &Autour,
    groupes: &Groupes,
    critere: impl Fn(Pos) -> C,
    places: &mut BTreeMap<u32, Pos>,
) -> Groupes {
    let mut restent = Groupes::new();
    let mut refuges: BTreeMap<(TileId, [i32; 2]), Refuge<C>> = BTreeMap::new();
    for (&groupe, membres) in groupes {
        let Some((_, premiere)) = membres.first_key_value() else { continue };
        let p = premiere.pos;
        let voisinage = (p.tile, p.local.map(|x| (x / VOISINAGE).floor() as i32));
        let refuge = refuges.entry(voisinage).or_insert_with(|| Refuge::depuis(p, autour, critere(p)));
        for (&n, x) in membres {
            // La même place qu'à la recherche d'avant, et toujours aucun chemin : elle n'ira nulle part.
            match refuge.place(autour, ecart(catalogue, x.genre), places) {
                Some(p) if x.sans_chemin.is_none_or(|b| b.distance(p) >= PAS) => {
                    places.insert(n, p);
                }
                _ => {
                    restent.entry(groupe).or_default().insert(n, *x);
                }
            }
        }
    }
    restent
}

/// Numéros des unités de `groupes`.
pub(super) fn numeros(groupes: &Groupes) -> impl Iterator<Item = u32> {
    groupes.values().flat_map(|m| m.keys().copied())
}
