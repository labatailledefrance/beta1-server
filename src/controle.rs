//! Vue contrôle (C-02, A-19) et bandeau (D-04) : par commune, les zombies en vie, les
//! cadavres restants et sa mairie reprise ; pour la partie, les zombies éliminés, incinérés
//! et restants. Toutes les 5 s, un état complet publié aux threads des clients, qui n'en
//! envoient que les différences ([`crate::reseau`]).
//!
//! Les communes viennent de la publication : `communes.bin` (codes, mairies) et
//! `fragments.bin` (communes et habitants de chaque tile). Sans eux, pas de vue contrôle.
//!
//! - **Zombies des tiles inertes** : le compteur de chaque tile, réparti entre ses communes
//!   au prorata des habitants (P-07). Le départ se calcule une fois ; ensuite, seules les
//!   tiles dont le compteur a changé sont reprises, comme un journal appliqué à une base.
//! - **Zombies des tiles actives** : chacun dans la commune de sa case de 2 m.
//! - **Cadavres** : chaque case de 10 m de la carte des corps dans la commune de son centre
//!   (carte des communes gardée pour toute tile qui a été active), et les tas de corps.
//! - **Mairie reprise** : le dépôt de mairie de la commune est utilisable.
//! - **Incinérateur** : un incinérateur y est posé, en chantier ou bâti (un par commune).
//! - **Colons** : ceux qui vivent dans ses logements (A-15).
//!
//! Ces totaux informent, rien de plus : ni victoire ni défaite (G-07), le monde tourne jusqu'à
//! sa remise à zéro (H-07).
//!
//! Lecture seule : rien de ce module n'entre dans le hash d'état.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::communes::Communes;
use beta1_common::fragments::{self, Fragments};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Bilan, CASE_CORPS, CASES_CORPS, EtatCommune, Hygiene};
use beta1_common::tile::codes::outre_mer;
use beta1_common::tile::sections;

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::colons::Colonies;
use crate::constructions::Construction;
use crate::corps::Corps;
use crate::logistique::{Depots, Incineres};
use crate::refugies::Partis;
use crate::tiles::{Donnees, TileActive, TilesActives};
use crate::zombies::Zombies;
use crate::zombies::batiments::ZombiesDedans;
use crate::zombies::chasse::Abattus;
use crate::zombies::feu::Pertes;
use crate::zombies::rangees::Rangees;
use crate::zombies::stocks::Stocks;

/// Période du calcul (ticks) : 5 s.
pub const PERIODE: u64 = crate::app::secondes(5);
/// Écart au plus entre un dépôt de mairie et la mairie d'une commune (m).
const PORTEE_MAIRIE: f32 = 60.0;

/// Communes du jeu : codes, point d'ancrage, fragments de chaque tile de l'index.
#[derive(Debug, Default)]
pub struct CommunesJeu {
    /// Codes, croissants.
    pub codes: Vec<u32>,
    /// Point d'ancrage de chaque commune (sa mairie, sinon le centre de sa première tile) :
    /// ce qui en est le plus proche de la vue part d'abord.
    pub ancres: Vec<Pos>,
    /// Par rang de l'index national : (commune, habitants).
    pub fragments: Vec<Vec<(u32, u32)>>,
    /// Zombies des tiles inertes au départ, par commune.
    pub depart: Vec<u64>,
    /// Mairies par tile : (commune, position).
    mairies: BTreeMap<TileId, Vec<(u32, Pos)>>,
    /// Tiles de l'index national, croissantes : le rang d'une tile est sa place ici.
    tiles: Vec<TileId>,
}

impl CommunesJeu {
    /// Depuis les deux fichiers, l'index national (tiles, rang) et les compteurs de départ.
    pub fn new(communes: &Communes, frags: &Fragments, tiles: &[TileId], stocks: &Stocks) -> CommunesJeu {
        let codes: Vec<u32> = communes.communes().iter().map(|c| c.code).collect();
        let indice = |code: u32| codes.binary_search(&code).ok().map(|k| k as u32);
        let fragments: Vec<Vec<(u32, u32)>> = tiles
            .iter()
            .map(|t| frags.de(*t).iter().filter_map(|f| Some((indice(f.code)?, f.habitants))).collect())
            .collect();
        let mut ancres: Vec<Option<Pos>> = communes.communes().iter().map(|c| c.mairie).collect();
        let mut mairies: BTreeMap<TileId, Vec<(u32, Pos)>> = BTreeMap::new();
        for (k, a) in ancres.iter().enumerate() {
            if let Some(p) = a {
                mairies.entry(p.tile).or_default().push((k as u32, *p));
            }
        }
        for (t, f) in tiles.iter().zip(&fragments) {
            for &(c, _) in f {
                ancres[c as usize].get_or_insert(Pos { tile: *t, local: [0.0, 0.0] });
            }
        }
        let mut depart = vec![0u64; codes.len()];
        for (k, f) in fragments.iter().enumerate() {
            repartir_dans(&mut depart, stocks.au_depart(k), f, 1);
        }
        CommunesJeu {
            ancres: ancres
                .into_iter()
                .map(|a| a.unwrap_or(Pos { tile: TileId { ix: 0, iy: 0 }, local: [0.0, 0.0] }))
                .collect(),
            codes,
            fragments,
            depart,
            mairies,
            tiles: tiles.to_vec(),
        }
    }

    /// Commune où vivent le plus d'habitants de la tile `t` (une tile jamais active, dont
    /// la carte des communes n'est pas connue).
    pub fn principale(&self, t: TileId) -> Option<usize> {
        let k = self.tiles.binary_search(&t).ok()?;
        self.fragments.get(k)?.iter().max_by_key(|x| (x.1, std::cmp::Reverse(x.0))).map(|x| x.0 as usize)
    }

    /// Tiles où la commune de code `code` a des habitants, croissantes.
    pub fn tiles_de(&self, code: u32) -> Vec<TileId> {
        let Some(k) = self.indice(code).map(|k| k as u32) else { return Vec::new() };
        let siennes = self.tiles.iter().zip(&self.fragments).filter(|(_, f)| f.iter().any(|x| x.0 == k));
        siennes.map(|(t, _)| *t).collect()
    }

    /// Zombies de la commune de code `code` dans la tile inerte `t`, comme les compte [`zombies_inertes`].
    pub fn inertes(&self, t: TileId, code: u32, stocks: &Stocks, rangees: &Rangees) -> u32 {
        let (Some(rang), Some(k)) = (self.rang(t), self.indice(code)) else { return 0 };
        let n = stocks.n(rang);
        if n == 0 {
            return 0;
        }
        if let Some((total, siens)) = rangees.de_la_commune(t, code)
            && total == n
        {
            return siens;
        }
        let Some(f) = self.fragments.get(rang) else { return 0 };
        let parts = parts(n, f);
        parts.into_iter().zip(f).find(|(_, x)| x.0 as usize == k).map_or(0, |(part, _)| part)
    }

    /// Rang de la tile `t` dans l'index national (celui de ses zombies dans les compteurs).
    pub fn rang(&self, t: TileId) -> Option<usize> {
        self.tiles.binary_search(&t).ok()
    }

    /// Indice de la commune de code `code`.
    pub fn indice(&self, code: u32) -> Option<usize> {
        self.codes.binary_search(&code).ok()
    }

    /// Commune dont la mairie est à moins de [`PORTEE_MAIRIE`] de `p`.
    pub fn mairie_en(&self, p: Pos) -> Option<usize> {
        let mut proche: Option<(f32, u32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                let t = TileId { ix: p.tile.ix + dx, iy: p.tile.iy + dy };
                for &(c, q) in self.mairies.get(&t).into_iter().flatten() {
                    let d = q.distance(p);
                    if d <= PORTEE_MAIRIE && proche.is_none_or(|(e, _)| d < e) {
                        proche = Some((d, c));
                    }
                }
            }
        }
        proche.map(|(_, c)| c as usize)
    }
}

/// Les `n` zombies d'une tile, répartis entre ses fragments au prorata des habitants.
fn parts(n: u32, f: &[(u32, u32)]) -> Vec<u32> {
    let liste: Vec<fragments::Fragment> =
        f.iter().map(|&(c, habitants)| fragments::Fragment { code: c, habitants }).collect();
    fragments::repartir(n, &liste)
}

/// Ajoute (`signe` 1) ou retire (−1) les `n` zombies d'une tile répartis entre ses fragments.
fn repartir_dans(compte: &mut [u64], n: u32, f: &[(u32, u32)], signe: i64) {
    if n == 0 || f.is_empty() {
        return;
    }
    for (part, &(c, _)) in parts(n, f).into_iter().zip(f) {
        let x = &mut compte[c as usize];
        *x = x.saturating_add_signed(signe * i64::from(part));
    }
}

/// Zombies des tiles inertes par commune : le départ, corrigé des tiles dont le compteur a changé,
/// puis des tiles rangées, dont chaque zombie compte dans sa commune (A-19) tant que leur
/// compteur est celui de leur rangée, départs et arrivées compris.
pub fn zombies_inertes(c: &CommunesJeu, stocks: &Stocks, rangees: &Rangees) -> Vec<u64> {
    let mut z = c.depart.clone();
    for k in stocks.ecarts() {
        let Some(f) = c.fragments.get(k) else { continue };
        repartir_dans(&mut z, stocks.au_depart(k), f, -1);
        repartir_dans(&mut z, stocks.n(k), f, 1);
    }
    for (t, total, communes) in rangees.par_commune() {
        let Some(k) = c.rang(t) else { continue };
        let (Some(f), n) = (c.fragments.get(k), stocks.n(k)) else { continue };
        if total != n {
            continue;
        }
        repartir_dans(&mut z, n, f, -1);
        for (code, nb) in communes {
            if let Some(i) = c.indice(code) {
                z[i] += u64::from(nb);
            }
        }
    }
    z
}

/// Commune de chaque case de 10 m d'une tile (indice + 1 ; 0 : aucune).
fn cases_10m(c: &CommunesJeu, communes: &sections::Communes) -> Vec<u32> {
    (0..CASES_CORPS * CASES_CORPS)
        .map(|k| {
            let (i, j) = ((k % CASES_CORPS) as f32, (k / CASES_CORPS) as f32);
            let local = [(i + 0.5) * CASE_CORPS - 500.0, (j + 0.5) * CASE_CORPS - 500.0];
            communes.code_en(local).and_then(|code| c.indice(code)).map_or(0, |x| x as u32 + 1)
        })
        .collect()
}

/// État publié : tick, totaux, et l'état de chaque commune avec son ancre, codes croissants.
#[derive(Debug, Clone, PartialEq)]
pub struct EtatControle {
    pub tick: u64,
    pub bilan: Bilan,
    pub communes: Vec<(EtatCommune, Pos)>,
}

impl EtatControle {
    /// Communes de métropole reprises (ni zombie ni cadavre, mairie reprise : vertes dans la vue contrôle), et
    /// combien elle en compte.
    pub fn reprises(&self) -> (usize, usize) {
        let metropole = self.communes.iter().map(|(e, _)| e).filter(|e| !outre_mer(e.code));
        let (mut reprises, mut total) = (0, 0);
        for e in metropole {
            total += 1;
            reprises += usize::from(e.zombies == 0 && e.corps == 0 && e.mairie);
        }
        (reprises, total)
    }
}

/// Ce que le plugin garde d'un calcul à l'autre.
#[derive(Resource, Default)]
pub struct Controle {
    /// Communes du jeu (absentes : pas de vue contrôle).
    pub communes: Option<Arc<CommunesJeu>>,
    /// Commune de chaque case de 10 m des tiles qui ont été actives.
    cases: BTreeMap<TileId, Arc<Vec<u32>>>,
    /// Dernier état calculé.
    pub etat: Option<Arc<EtatControle>>,
}

/// Calcul de l'état des communes (phase Sortie) : sa publication aux clients vient après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Calcul;

/// Plugin de la vue contrôle.
pub struct ControlePlugin;

impl Plugin for ControlePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Controle>().add_systems(FixedUpdate, calculer.in_set(Phase::Sortie).in_set(Calcul));
    }

    fn finish(&self, app: &mut App) {
        let Some(p) = app.world().resource::<Donnees>().0.clone() else { return };
        let frags = std::fs::read(p.racine.join("fragments.bin")).ok().and_then(|f| Fragments::decode(&f).ok());
        let (Some(communes), Some(frags)) = (p.communes(), frags) else {
            warn!("communes.bin ou fragments.bin absent ou illisible : pas de vue contrôle");
            return;
        };
        let Some(stocks) = app.world().get_resource::<Stocks>() else { return };
        let tiles: Vec<TileId> = p.national.tiles().iter().map(|t| t.tile).collect();
        let debut = std::time::Instant::now();
        let c = CommunesJeu::new(&communes, &frags, &tiles, stocks);
        info!(
            "vue contrôle : {} communes, {} tiles à fragments, en {:.0} ms",
            c.codes.len(),
            c.fragments.iter().filter(|f| !f.is_empty()).count(),
            debut.elapsed().as_secs_f64() * 1000.0
        );
        app.world_mut().resource_mut::<Controle>().communes = Some(Arc::new(c));
    }
}

/// Toutes les 5 s : l'état de chaque commune et les totaux.
#[allow(clippy::too_many_arguments)]
fn calculer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (stocks, rangees, abattus, pertes): (Res<Stocks>, Res<Rangees>, Res<Abattus>, Res<Pertes>),
    actives: Res<TilesActives>,
    tiles: Query<(&TileActive, &Zombies)>,
    dedans: Res<ZombiesDedans>,
    (corps, colonies): (Res<Corps>, Res<Colonies>),
    (scenario, partis): (Res<ScenarioEnCours>, Res<Partis>),
    (depots, constructions, incineres): (Depots, Query<&Construction>, Res<Incineres>),
    mut controle: ResMut<Controle>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let Some(c) = controle.communes.clone() else { return };
    let n = c.codes.len();
    let mut zombies = zombies_inertes(&c, &stocks, &rangees);
    let mut restants = stocks.total();
    // Tiles actives : chaque zombie dans la commune de sa case ; sans place ou pas encore
    // placé, au premier fragment.
    for (id, &e) in &actives.0 {
        let Ok((t, z)) = tiles.get(e) else { continue };
        restants += u64::from(z.total());
        let Some(com) = t.terrain.communes.as_ref() else { continue };
        if !controle.cases.contains_key(id) {
            let cases = Arc::new(cases_10m(&c, com));
            controle.cases.insert(*id, cases);
        }
        for zombie in &z.liste {
            if let Some(k) = com.code_en(zombie.local).and_then(|code| c.indice(code)) {
                zombies[k] += 1;
            }
        }
        if let Some(k) = com.fragments.first().and_then(|f| c.indice(f.code)) {
            zombies[k] += u64::from(z.total()) - z.liste.len() as u64;
        }
    }
    // Zombies dans les bâtiments : dans la commune de la porte.
    for (&(tile, batiment), liste) in &dedans.0 {
        restants += liste.len() as u64;
        let Some(t) = actives.0.get(&tile).and_then(|&e| tiles.get(e).ok()) else { continue };
        let (Some(b), Some(com)) = (t.0.terrain.batiment(batiment), t.0.terrain.communes.as_ref()) else { continue };
        if let Some(k) = com.code_en(b.porte).and_then(|code| c.indice(code)) {
            zombies[k] += liste.len() as u64;
        }
    }
    // Cadavres : chaque case de 10 m dans sa commune (tile jamais active : sa commune principale).
    let mut cadavres = vec![0u64; n];
    let premiere = |t: TileId| c.principale(t);
    for (t, ct) in &corps.tiles {
        match controle.cases.get(t) {
            Some(cases) => {
                for (&k, &nb) in &ct.cases {
                    if let Some(&x) = cases.get(usize::from(k))
                        && x > 0
                    {
                        cadavres[x as usize - 1] += u64::from(nb);
                    }
                }
            }
            None => {
                if let Some(k) = premiere(*t) {
                    cadavres[k] += ct.total();
                }
            }
        }
    }
    // Tas de corps (dépôts) et mairies reprises.
    let id_corps = catalogue.sante().map(|r| r.corps);
    let mut mairies = vec![false; n];
    for d in depots.tous() {
        if let Some(r) = id_corps {
            let q = d.quantite(r);
            if q > 0.0 {
                let k = controle
                    .cases
                    .get(&d.pos.tile)
                    .and_then(|cases| cases.get(usize::from(crate::corps::case(d.pos.local)?)).copied())
                    .filter(|&x| x > 0)
                    .map(|x| x as usize - 1)
                    .or_else(|| premiere(d.pos.tile));
                if let Some(k) = k {
                    cadavres[k] += q.round() as u64;
                }
            }
        }
    }
    for k in depots.ouverts().filter(|d| d.mairie).filter_map(|d| c.mairie_en(d.pos)) {
        mairies[k] = true;
    }
    let incinerateurs: std::collections::BTreeSet<u32> = constructions
        .iter()
        .filter(|x| catalogue.construction(x.genre).is_some_and(crate::constructions::est_incinerateur))
        .filter_map(|x| x.commune)
        .collect();
    // Colons, malades, au travail ; ce qui les rend malades.
    let mut colons = vec![([0u32; 3], Hygiene::default()); n];
    for f in colonies.tiles().flat_map(|(_, h)| h.foyers.values()) {
        if let Some(k) = c.indice(f.commune) {
            let (combien, hygiene) = &mut colons[k];
            for (x, y) in combien.iter_mut().zip([f.presents, f.malades, f.travaillent]) {
                *x += y;
            }
            *hygiene = hygiene.avec(f.hygiene);
        }
    }
    let communes = (0..n)
        .map(|k| {
            let ([colons, malades, travaillent], hygiene) = colons[k];
            let e = EtatCommune {
                colons,
                malades,
                travaillent,
                hygiene,
                code: c.codes[k],
                zombies: zombies[k].min(u64::from(u32::MAX)) as u32,
                corps: cadavres[k].min(u64::from(u32::MAX)) as u32,
                mairie: mairies[k],
                incinerateur: incinerateurs.contains(&c.codes[k]),
            };
            (e, c.ancres[k])
        })
        .collect();
    let elimines = abattus.0 + pertes.souffle + pertes.brules;
    let refugies = partis.restants(scenario.0.as_ref());
    let bilan = Bilan { elimines, incineres: incineres.0, restants, refugies };
    controle.etat = Some(Arc::new(EtatControle { tick: tick.0, bilan, communes }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::communes::Commune;
    use beta1_common::fragments::Fragment;
    use beta1_common::index::{NationalIndex, TileInfo};
    use beta1_common::protocol::Depart;

    const ROSCANVEL: u32 = 29_240;
    const CROZON: u32 = 29_042;

    fn tile(ix: i32) -> TileId {
        TileId { ix, iy: 6828 }
    }

    /// Trois tiles de 300 habitants chacune ; la tile 140 est partagée entre Crozon (100) et
    /// Roscanvel (200) ; densité 1 : 300 zombies par tile.
    fn monde() -> (CommunesJeu, Stocks) {
        let infos =
            (139..142).map(|ix| TileInfo { tile: tile(ix), flags: 1, built_share: 0, inhabitants: 300 }).collect();
        let index = NationalIndex::new(infos).unwrap_or_default();
        let depart = Depart { publication: "0".into(), densite: 1.0, zones: 1, sans_zombie: Vec::new() };
        let stocks = Stocks::depart(&index, &depart);
        let commune = |code, ix, voisines: &[u32]| Commune {
            code,
            nom: String::new(),
            mairie: Some(Pos { tile: tile(ix), local: [10.0, 10.0] }),
            centrale: None,
            usine: None,
            voisines: voisines.to_vec(),
        };
        let communes =
            Communes::new(vec![], vec![], vec![commune(ROSCANVEL, 141, &[CROZON]), commune(CROZON, 139, &[ROSCANVEL])])
                .unwrap_or_default();
        let f = |code, habitants| Fragment { code, habitants };
        let frags = Fragments::new(vec![
            (tile(139), vec![f(CROZON, 300)]),
            (tile(140), vec![f(CROZON, 100), f(ROSCANVEL, 200)]),
            (tile(141), vec![f(ROSCANVEL, 300)]),
        ])
        .unwrap_or_default();
        let tiles: Vec<TileId> = index.tiles().iter().map(|t| t.tile).collect();
        (CommunesJeu::new(&communes, &frags, &tiles, &stocks), stocks)
    }

    #[test]
    fn zombies_des_tiles_inertes_au_prorata_des_habitants() {
        let (c, mut stocks) = monde();
        let (r, cr) = (c.indice(ROSCANVEL).unwrap(), c.indice(CROZON).unwrap());
        assert_eq!(c.depart[r], 500);
        assert_eq!(c.depart[cr], 400);
        assert_eq!(zombies_inertes(&c, &stocks, &Rangees::default()), c.depart);
        // La tile partagée s'active (son compteur tombe à zéro), puis en reverse 30.
        assert_eq!(stocks.prendre(1), 300);
        let z = zombies_inertes(&c, &stocks, &Rangees::default());
        assert_eq!((z[r], z[cr]), (300, 300));
        stocks.poser(1, 30);
        let z = zombies_inertes(&c, &stocks, &Rangees::default());
        assert_eq!((z[r], z[cr]), (320, 310));
        // Commune principale d'une tile, mairies.
        assert_eq!(c.principale(tile(140)), Some(r));
        assert_eq!(c.principale(tile(500)), None);
        assert_eq!(c.mairie_en(Pos { tile: tile(141), local: [30.0, 10.0] }), Some(r));
        assert_eq!(c.mairie_en(Pos { tile: tile(141), local: [300.0, 10.0] }), None);
    }
}
