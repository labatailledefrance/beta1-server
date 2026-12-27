//! **Réflexe de repli** (D-02) : un véhicule ouvert n'abrite pas ses occupants. Celui qui tient sa place, chargé par plus
//! de zombies que n'en tiennent ses tireurs, roule jusqu'à la place la plus proche loin de tous les zombies, et y reste :
//! la horde est là d'où il vient. S'ils le suivent, il recommence.
//!
//! - Combien de zombies, et à quelle distance : le [seuil d'abri](beta1_common::catalogue::Abri) de son type, par homme
//!   armé à bord ; sans personne pour tirer, un seul suffit.
//! - Il ne part pas sans ses camarades à pied : tant qu'il y en a près de lui, il les attend.
//! - Sans conducteur, sans carburant, immobilisé ou remorqué, il ne va nulle part. Entouré de zombies à perte de vue, il
//!   reste aussi : autant tirer.
//!
//! Un véhicule fermé n'a rien à craindre d'eux, il tient sa place.

use std::collections::{BTreeMap, VecDeque};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;

use super::conduite::SansConducteur;
use super::depannage::Attelages;
use super::refuge::{self, Autour, Groupes, Menacee};
use super::trajet::Trajet;
use super::{ABord, Feu, Mobile, Mordue, Ordre, Unite, en_place, morsures, passage};
use crate::app::{Tick, secondes};
use crate::catalogue::Catalogue;
use crate::commandement::{Cible, OrdreRecu};
use crate::sante::Sante;
use crate::tiles::terrain::a_pied;
use crate::tiles::{TileActive, TilesActives};
use crate::vehicules::{Avaries, Carburant, a_l_arret};
use crate::zombies::{Etat, Zombies};

/// Période du réflexe (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Rayon de la recherche d'une place loin des zombies (m).
const RAYON: f32 = 300.0;
/// Côté des mailles où l'on compte les distances aux zombies (m).
const MAILLE: f32 = 10.0;
/// Il cherche d'abord une place à tant de fois la distance où les zombies le menacent, puis à cette distance.
const ECARTS: [f32; 2] = [2.0, 1.0];

/// Les zombies autour d'un point : à combien de mailles est le plus proche de chacune.
struct Carte {
    centre: Pos,
    /// Mailles d'un côté.
    cote: i32,
    distances: Vec<u16>,
}

impl Carte {
    /// Les `zombies` à moins de `demi` m de `centre`, sur chaque axe.
    fn new(centre: Pos, demi: f32, zombies: impl Iterator<Item = Pos>) -> Carte {
        let cote = 2 * (demi / MAILLE).ceil() as i32 + 1;
        let mut carte = Carte { centre, cote, distances: vec![u16::MAX; (cote * cote) as usize] };
        let mut file = VecDeque::new();
        let occupees: Vec<usize> = zombies.filter_map(|p| carte.maille(p)).collect();
        for k in occupees {
            if carte.distances[k] != 0 {
                carte.distances[k] = 0;
                file.push_back(k);
            }
        }
        while let Some(k) = file.pop_front() {
            let (i, j) = (k as i32 % cote, k as i32 / cote);
            for (x, y) in (-1..=1).flat_map(|b| (-1..=1).map(move |a| (i + a, j + b))) {
                if (0..cote).contains(&x) && (0..cote).contains(&y) {
                    let v = (y * cote + x) as usize;
                    if carte.distances[v] == u16::MAX {
                        carte.distances[v] = carte.distances[k] + 1;
                        file.push_back(v);
                    }
                }
            }
        }
        carte
    }

    fn maille(&self, p: Pos) -> Option<usize> {
        let [i, j] = self.centre.vector_to(p).map(|x| (x / MAILLE).round() as i32 + self.cote / 2);
        let dedans = (0..self.cote).contains(&i) && (0..self.cote).contains(&j);
        dedans.then_some((j * self.cote + i) as usize)
    }

    /// Distance (m) de `p` au zombie le plus proche, à une maille près ; 0 hors de la carte.
    fn distance(&self, p: Pos) -> f32 {
        self.maille(p).map_or(0.0, |k| f32::from(self.distances[k]) * MAILLE)
    }

    /// La ligne droite du centre à `p` ne traverse aucun zombie, ceux qui y sont déjà à part.
    fn degagee(&self, p: Pos) -> bool {
        let v = self.centre.vector_to(p);
        let n = (v[0].hypot(v[1]) / MAILLE).ceil().max(1.0) as u32;
        let en = |k: u32| self.centre.offset([v[0] * k as f32 / n as f32, v[1] * k as f32 / n as f32]);
        (0..=n).map(|k| self.distance(en(k))).skip_while(|d| *d < MAILLE).all(|d| d >= MAILLE)
    }
}

/// Ce que le réflexe lit d'un véhicule.
type Vehicule =
    (&'static Unite, &'static Mobile, &'static Ordre, &'static Trajet, &'static Carburant, Option<&'static Feu>);

/// Une fois par seconde, les véhicules ouverts trop menacés s'éloignent, comme sur un ordre.
pub(super) fn replier(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (actives, terrains, zombies): (Res<TilesActives>, Query<&TileActive>, Query<&'static Zombies>),
    (avaries, sans_conducteur, attelages): (Res<Avaries>, Res<SansConducteur>, Res<Attelages>),
    vehicules: Query<Vehicule>,
    a_bord: Query<(&Unite, &ABord, &Feu, Option<&Sante>)>,
    a_terre: Query<(&Unite, &Mobile), Without<Mordue>>,
    mut ordres: MessageWriter<OrdreRecu>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let peut_rouler = |u: &Unite, c: &Carburant| {
        let en_panne = avaries.immobilise(u.numero) || sans_conducteur.0.contains(&u.numero);
        !c.immobile() && !en_panne && !attelages.est_remorquee(u.numero)
    };
    let mut hordes = Hordes { actives: &actives, zombies: &zombies, en_chasse: BTreeMap::new() };
    // Par distance où les zombies menacent (cm) : la même recherche pour tous.
    let mut menaces: BTreeMap<u32, Groupes> = BTreeMap::new();
    for (u, m, o, trajet, carburant, feu) in &vehicules {
        let Some((t, ouvert)) = catalogue.unite(u.genre).zip(morsures::ouvert(&catalogue, u.genre)) else { continue };
        if !en_place(o, trajet) || !a_l_arret(m) || !peut_rouler(u, carburant) {
            continue;
        }
        let rayon = t.abri.rayon_menace;
        let en_chasse = hordes.menacent(m.pos, rayon);
        if en_chasse == 0 {
            continue;
        }
        // Ceux qui tirent d'ici : l'équipage, s'il a une arme de bord chargée, et les passagers armés, autant que le type
        // en laisse tirer.
        let equipage = if arme(feu) { u32::from(ouvert.equipage) } else { 0 };
        let places = t.vehicule.as_ref().map_or(0, |v| usize::from(v.tireurs));
        let passagers = a_bord
            .iter()
            .filter(|(_, b, f, s)| b.vehicule == u.numero && arme(Some(f)) && s.is_none_or(Sante::peut_tirer));
        let tireurs = equipage + passagers.take(places).count() as u32;
        let camarade = |(x, p): (&Unite, &Mobile)| !catalogue.est_vehicule(x.genre) && p.pos.distance(m.pos) < rayon;
        if t.abri.decide(tireurs, tireurs, en_chasse) && !a_terre.iter().any(camarade) {
            let sans_chemin = match *o {
                Ordre::Rejoindre { but } if trajet.echec => Some(but),
                _ => None,
            };
            let x = Menacee { pos: m.pos, genre: u.genre, sans_chemin };
            let groupes = menaces.entry((rayon * 100.0) as u32).or_default();
            groupes.entry(u.formation).or_default().insert(u.numero, x);
        }
    }
    if menaces.is_empty() {
        return;
    }
    let places = places(&catalogue, (&actives, &terrains), &hordes, menaces);
    for (numero, but) in places {
        info!(numero, "véhicule ouvert chargé par les zombies : il se replie");
        // Un réflexe : ordre propre au véhicule, que son chef ne remplace pas (D-01).
        let cible = Cible::Unites(vec![numero]);
        ordres.write(OrdreRecu { origine: 0, cible, consigne: Consigne::Rejoindre { but } });
    }
}

/// Où va chacun des véhicules `menaces`, par distance où les zombies les menacent (cm) : la place la plus proche loin de
/// tous, où l'on va sans en traverser. Absent : il n'y en a pas.
fn places(
    catalogue: &Catalogue,
    (actives, terrains): (&TilesActives, &Query<&TileActive>),
    hordes: &Hordes,
    menaces: BTreeMap<u32, Groupes>,
) -> BTreeMap<u32, Pos> {
    let autour = Autour::new(RAYON);
    let mut places: BTreeMap<u32, Pos> = BTreeMap::new();
    for (rayon, mut groupes) in menaces {
        for ecart in ECARTS.map(|k| k * rayon as f32 / 100.0) {
            let loin = move |p: Pos| {
                let demi = RAYON + ecart;
                let carte = Carte::new(p, demi, hordes.autour(p, demi));
                let roule = move |q: Pos| passage(actives, terrains, q).is_some_and(a_pied);
                move |q: Pos| carte.distance(q) >= ecart && roule(q) && carte.degagee(q)
            };
            groupes = refuge::repartir(catalogue, &autour, &groupes, loin, &mut places);
        }
    }
    places
}

/// Il reste des munitions.
fn arme(feu: Option<&Feu>) -> bool {
    feu.is_some_and(|f| f.munitions() > 0)
}

/// Les zombies des tiles actives.
struct Hordes<'a, 'w, 's> {
    actives: &'a TilesActives,
    zombies: &'a Query<'w, 's, &'static Zombies>,
    /// Ceux qui courent, par tile, relevés à la première demande.
    en_chasse: BTreeMap<TileId, Vec<Pos>>,
}

impl Hordes<'_, '_, '_> {
    fn de(&self, tile: TileId) -> Option<&Zombies> {
        self.actives.0.get(&tile).and_then(|&e| self.zombies.get(e).ok())
    }

    /// Zombies qui courent à moins de `rayon` m de `p`.
    fn menacent(&mut self, p: Pos, rayon: f32) -> u32 {
        let mut n = 0;
        for tile in tiles(p, rayon) {
            if !self.en_chasse.contains_key(&tile) {
                let courent = |z: &Zombies| {
                    let l = z.liste.iter().filter(|z| z.etat != Etat::Errance);
                    l.map(|z| Pos { tile, local: z.local }).collect()
                };
                let l = self.de(tile).map(courent).unwrap_or_default();
                self.en_chasse.insert(tile, l);
            }
            n += self.en_chasse[&tile].iter().filter(|q| q.distance(p) < rayon).count() as u32;
        }
        n
    }

    /// Tous ceux des tiles à moins de `demi` m de `p` sur chaque axe.
    fn autour(&self, p: Pos, demi: f32) -> impl Iterator<Item = Pos> {
        let de = move |tile| self.de(tile).into_iter().flat_map(move |z| z.liste.iter().map(move |z| (tile, z.local)));
        tiles(p, demi).flat_map(de).map(|(tile, local)| Pos { tile, local })
    }
}

/// Les tiles à moins de `demi` m de `p` sur chaque axe.
fn tiles(p: Pos, demi: f32) -> impl Iterator<Item = TileId> {
    let (a, b) = (p.offset([-demi, -demi]).tile, p.offset([demi, demi]).tile);
    (a.iy..=b.iy).flat_map(move |iy| (a.ix..=b.ix).map(move |ix| TileId { ix, iy }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICI: Pos = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [480.0, 0.0] };

    #[test]
    fn la_carte_dit_ou_sont_les_zombies() {
        let carte = Carte::new(ICI, 200.0, [ICI.offset([100.0, 0.0])].into_iter());
        assert_eq!(carte.distance(ICI), 100.0);
        assert_eq!(carte.distance(ICI.offset([-50.0, 0.0])), 150.0);
        assert_eq!(carte.distance(ICI.offset([100.0, 3.0])), 0.0);
        assert_eq!(carte.distance(ICI.offset([900.0, 0.0])), 0.0, "hors de la carte, on ne sait pas");
        assert!(!carte.degagee(ICI.offset([180.0, 0.0])), "le zombie est en travers");
        assert!(carte.degagee(ICI.offset([-180.0, 0.0])) && carte.degagee(ICI.offset([100.0, 100.0])));
        // Entouré de zombies au contact, il peut en sortir du côté libre.
        let carte = Carte::new(ICI, 200.0, [ICI.offset([2.0, 0.0]), ICI.offset([0.0, 40.0])].into_iter());
        assert!(carte.degagee(ICI.offset([-100.0, 0.0])) && !carte.degagee(ICI.offset([0.0, 90.0])));
    }

    #[test]
    fn les_tiles_autour_d_un_point() {
        let l = |demi| tiles(ICI, demi).map(|t| (t.ix, t.iy)).collect::<Vec<_>>();
        assert_eq!(l(10.0), [(146, 6837)]);
        assert_eq!(l(60.0), [(146, 6837), (147, 6837)]);
    }
}
