//! Zombies et bâtiments occupés (B-02, ZOMBIES.md).
//!
//! Un bâtiment où des humains sont entrés, ou vivent ([`crate::colons`]), est, pour les zombies, **un seul
//! point devant sa porte** : ses occupants s'y tiennent ([`crate::unites::Dedans`]). Les zombies les y
//! voient par les fenêtres et les y entendent tirer ; un zombie qui arrive à la porte
//! **entre** au lieu de mordre ([`entrer`]) : il quitte la liste de sa tile pour celle
//! du bâtiment ([`ZombiesDedans`]). L'intérieur n'est pas simulé.
//!
//! Le combat à l'intérieur est **auto-résolu** chaque seconde : les occupants tirent
//! d'abord ([`crate::unites::combat::tirer_dedans`] : un coup qui abat écrit
//! [`AbattuDedans`], retiré ici par [`abattre`]), puis chaque zombie encore entré expose un
//! humain avec la chance `morsure_interieur` de son type ([`mordre`]) ; un humain exposé
//! devient zombie au bout du délai, comme dehors, devant la porte : il entre aussitôt
//! s'il reste des humains.
//!
//! Un bâtiment perdu (brûlé ou effondré) emporte les zombies qui y étaient entrés ([`perir`]).
//!
//! Quand un bâtiment n'a plus d'humains (morts, zombifiés ou sortis), ses zombies en
//! **sortent aussitôt**, devant la porte, en chasse ([`sortir`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::rng::{hash3, uniform};

use super::{Etat, ProchainZombie, Zombie, Zombies};
use crate::app::{ScenarioEnCours, Tick};
use crate::batiments::BatimentPerdu;
use crate::catalogue::{Catalogue, IdZombie};
use crate::colons::{ColonExpose, Colonies};
use crate::tiles::terrain;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{Dedans, Mobile, Mordue, Unite};

/// Période du combat intérieur (ticks) : 1 s.
pub const PERIODE: u64 = crate::app::secondes(1);
/// Période où les zombies entrent dans les logements des colons (ticks) : le temps d'un pas.
const PERIODE_LOGEMENTS: u64 = crate::app::fraction(1, 5);

/// Zombies entrés dans chaque bâtiment occupé, par (tile, bâtiment), dans l'ordre d'entrée.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct ZombiesDedans(pub BTreeMap<(TileId, u64), Vec<IdZombie>>);

impl ZombiesDedans {
    /// Zombies entrés dans le bâtiment.
    pub fn nombre(&self, tile: TileId, batiment: u64) -> u32 {
        self.0.get(&(tile, batiment)).map_or(0, |v| v.len() as u32)
    }
}

/// Un occupant a abattu un zombie entré dans son bâtiment (phase Combat).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbattuDedans {
    /// Tile qui possède le bâtiment.
    pub tile: TileId,
    /// Identifiant du bâtiment.
    pub batiment: u64,
    /// Numéro du tireur.
    pub tireur: u32,
}

/// Un bâtiment : la tile qui le possède, son identifiant.
type Cle = (TileId, u64);

/// Bâtiments occupés, par des unités ([`Dedans`]) ou par des colons chez eux (A-15).
#[derive(SystemParam)]
pub struct Occupants<'w, 's> {
    unites: Query<'w, 's, (&'static Unite, &'static Mobile, &'static Dedans)>,
    colonies: Res<'w, Colonies>,
}

impl Occupants<'_, '_> {
    /// Devant la porte du bâtiment `cle`, s'il est occupé.
    fn porte(&self, cle: Cle) -> Option<Pos> {
        let mut unites = self.unites.iter();
        unites.find(|(.., d)| (d.tile, d.batiment) == cle).map(|(_, m, _)| m.pos).or_else(|| self.colonies.porte(cle))
    }

    /// Les bâtiments où des unités sont entrées : devant leur porte.
    fn des_unites(&self) -> BTreeMap<Cle, Pos> {
        self.unites.iter().map(|(_, m, d)| ((d.tile, d.batiment), m.pos)).collect()
    }
}

/// Une porte, dans le repère d'une tile où des zombies peuvent l'atteindre.
type Porte = ([f32; 2], Cle);

/// Bâtiment dont un zombie en `local` atteint la porte, à moins de `rayon` m ; `portes` triées d'ouest en
/// est. De plusieurs, le premier par tile et identifiant.
fn porte_atteinte(portes: &[Porte], local: [f32; 2], rayon: f32) -> Option<Cle> {
    let debut = portes.partition_point(|(p, _)| p[0] < local[0] - rayon);
    portes[debut..]
        .iter()
        .take_while(|(p, _)| p[0] <= local[0] + rayon)
        .filter(|(p, _)| (p[0] - local[0]).hypot(p[1] - local[1]) < rayon)
        .map(|(_, cle)| *cle)
        .min()
}

/// Les zombies arrivés devant la porte d'un bâtiment occupé y entrent, dans l'ordre des tiles puis de
/// leurs listes. Chez les colons, bien plus nombreux, tous les [`PERIODE_LOGEMENTS`] ticks.
pub fn entrer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    actives: Res<TilesActives>,
    occupants: Occupants,
    mut tiles: Query<&mut Zombies>,
    mut dedans: ResMut<ZombiesDedans>,
) {
    let unites = occupants.des_unites();
    let colonies = Some(&*occupants.colonies).filter(|c| tick.0.is_multiple_of(PERIODE_LOGEMENTS) && !c.est_vide());
    if unites.is_empty() && colonies.is_none() {
        return;
    }
    let rayon = catalogue.zombies().iter().map(|z| z.rayon_contact).fold(0.0f32, f32::max);
    for (&t, &e) in &actives.0 {
        let Ok(mut z) = tiles.get_mut(e) else { continue };
        if z.liste.is_empty() {
            continue;
        }
        let centre = Pos { tile: t, local: [0.0; 2] };
        let des_colons = colonies.into_iter().flat_map(|c| c.portes_autour(t));
        let mut portes: Vec<Porte> = unites
            .iter()
            .map(|(cle, p)| (*cle, *p))
            .chain(des_colons)
            .map(|(cle, p)| (centre.vector_to(p), cle))
            .filter(|(p, _)| p.iter().all(|x| x.abs() < 500.0 + rayon))
            .collect();
        if portes.is_empty() {
            continue;
        }
        portes.sort_unstable_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.1.cmp(&b.1)));
        let atteinte =
            |x: &Zombie| porte_atteinte(&portes, x.local, catalogue.zombies()[x.genre.0 as usize].rayon_contact);
        let entres: Vec<(usize, Cle)> =
            z.liste.iter().enumerate().filter_map(|(k, x)| Some((k, atteinte(x)?))).collect();
        for (k, cle) in entres.into_iter().rev() {
            let x = z.liste.remove(k);
            if let Some(c) = terrain::case(x.local) {
                z.occupation[c] = z.occupation[c].saturating_sub(1);
            }
            dedans.0.entry(cle).or_default().push(x.genre);
        }
    }
}

/// Retire les zombies abattus à l'intérieur, dans l'ordre des messages : un corps devant
/// la porte, compté avec les autres abattus.
pub fn abattre(
    occupants: Occupants,
    mut lus: MessageReader<AbattuDedans>,
    mut dedans: ResMut<ZombiesDedans>,
    mut compte: ResMut<super::chasse::Abattus>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
) {
    let abattus: Vec<AbattuDedans> = lus.read().copied().collect();
    if abattus.is_empty() {
        return;
    }
    for a in abattus {
        let Some(liste) = dedans.0.get_mut(&(a.tile, a.batiment)) else { continue };
        if liste.pop().is_none() {
            continue;
        }
        if let Some(pos) = occupants.porte((a.tile, a.batiment)) {
            tombes.write(crate::corps::Tombe { pos, nombre: 1 });
        }
        compte.0 += 1;
    }
}

/// Les zombies entrés dans un bâtiment perdu à ce tick y meurent avec ses occupants : leurs corps
/// sont devant la porte, comptés avec les autres abattus.
pub fn perir(
    occupants: Occupants,
    mut lus: MessageReader<BatimentPerdu>,
    mut dedans: ResMut<ZombiesDedans>,
    mut compte: ResMut<super::chasse::Abattus>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
) {
    let perdus: Vec<(TileId, u64)> = lus.read().map(|b| (b.tile, b.batiment)).collect();
    if perdus.is_empty() || dedans.0.is_empty() {
        return;
    }
    for cle in perdus {
        let Some(liste) = dedans.0.remove(&cle).filter(|l| !l.is_empty()) else { continue };
        if let Some(pos) = occupants.porte(cle) {
            tombes.write(crate::corps::Tombe { pos, nombre: liste.len() as u16 });
        }
        compte.0 += liste.len() as u64;
    }
}

/// Une fois par seconde, chaque zombie entré expose un humain du bâtiment, avec la chance
/// `morsure_interieur` de son type ; la victime est tirée parmi les unités pas encore mordues et les
/// colons. Le hasard est un hachage de (graine, bâtiment, tick, rang du zombie).
pub fn mordre(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    dedans: Res<ZombiesDedans>,
    occupants: Query<(&Unite, &Dedans), Without<Mordue>>,
    colonies: Res<Colonies>,
    mut morsures: MessageWriter<super::chasse::Morsure>,
    mut exposes: MessageWriter<ColonExpose>,
) {
    if !tick.0.is_multiple_of(PERIODE) || dedans.0.is_empty() {
        return;
    }
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut par_batiment: BTreeMap<Cle, Vec<u32>> = BTreeMap::new();
    for (u, d) in &occupants {
        par_batiment.entry((d.tile, d.batiment)).or_default().push(u.numero);
    }
    for (&(t, b), zombies) in &dedans.0 {
        let mut unites = par_batiment.remove(&(t, b)).unwrap_or_default();
        unites.sort_unstable();
        let mut colons = colonies.presents((t, b));
        let cle = hash3(b, t.ix as u32 as u64, t.iy as u32 as u64);
        for (k, g) in zombies.iter().enumerate() {
            let victimes = unites.len() + colons as usize;
            if victimes == 0 {
                break;
            }
            let p = catalogue.zombie(*g).map_or(0.0, |z| z.morsure_interieur);
            let tirage = hash3(graine ^ 0xB0_7E, cle, tick.0.wrapping_mul(1 << 20) ^ k as u64);
            if uniform(tirage) >= p {
                continue;
            }
            let i = ((uniform(hash3(tirage, 1, 0)) * victimes as f32) as usize).min(victimes - 1);
            if i < unites.len() {
                morsures.write(super::chasse::Morsure { unite: unites.remove(i), genre: *g });
            } else {
                colons -= 1;
                exposes.write(ColonExpose { cle: (t, b), genre: *g });
            }
        }
    }
}

/// Les zombies d'un bâtiment qui n'a plus d'humains en sortent, devant sa porte, en chasse.
#[allow(clippy::too_many_arguments)]
pub fn sortir(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    terrains: Query<&TileActive>,
    (occupants, colonies): (Query<&Dedans>, Res<Colonies>),
    mut dedans: ResMut<ZombiesDedans>,
    mut prochain: ResMut<ProchainZombie>,
    mut tiles: Query<&mut Zombies>,
) {
    if dedans.0.is_empty() {
        return;
    }
    let occupes: BTreeSet<Cle> = occupants.iter().map(|d| (d.tile, d.batiment)).collect();
    let vide = |k: &&Cle| !occupes.contains(*k) && colonies.presents(**k) == 0;
    let vides: Vec<Cle> = dedans.0.keys().filter(vide).copied().collect();
    for (t, b) in vides {
        let Some(zombies) = dedans.0.remove(&(t, b)) else { continue };
        let Some(&e) = actives.0.get(&t) else { continue };
        let Some(porte) = terrains.get(e).ok().and_then(|x| x.terrain.batiment(b).map(|b| b.porte)) else { continue };
        let Ok(mut zs) = tiles.get_mut(e) else { continue };
        let Some(c) = terrain::case(porte) else { continue };
        for g in zombies {
            let tz = &catalogue.zombies()[g.0 as usize];
            let id = prochain.0;
            prochain.0 = prochain.0.wrapping_add(1);
            zs.occupation[c] = zs.occupation[c].saturating_add(1);
            let mut z = Zombie::new(id, g, porte, 0.0);
            (z.etat, z.but, z.alerte, z.fin) =
                (Etat::Chasse, Pos { tile: t, local: porte }, tick.0, tick.0 + u64::from(tz.memoire_proie));
            zs.liste.push(z);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_porte_atteinte() {
        let t = TileId { ix: 146, iy: 6837 };
        let portes = [([0.0, 0.0], (t, 9)), ([1.0, 0.0], (t, 4)), ([1.0, 30.0], (t, 2)), ([50.0, 0.0], (t, 1))];
        let ici = |x: f32, y: f32| porte_atteinte(&portes, [x, y], 2.0).map(|c| c.1);
        // De deux portes à portée, la première par identifiant ; celle d'en face est trop loin.
        assert_eq!(ici(0.5, 0.0), Some(4));
        assert_eq!(ici(-1.5, 0.0), Some(9));
        assert_eq!(ici(1.0, 29.0), Some(2));
        assert_eq!([ici(48.0, 0.0), ici(10.0, 0.0), ici(-500.0, 0.0)], [None; 3]);
    }
}
