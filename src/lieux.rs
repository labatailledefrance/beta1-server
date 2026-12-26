//! Lieux de la carte (LOCATIONS, règles communes) : ce qu'est chacun, et la garnison sans laquelle il ne
//! s'utilise pas.
//!
//! - Le type d'un lieu vient du catalogue, d'après sa catégorie et son nom ([`Catalogue::type_lieu`]) : sans
//!   type, ou en outre-mer, il s'utilise sans garnison.
//! - Les unités comptent les gardes ([`Garnisons`]) ; [`Tenue`] dit aux autres domaines si un lieu est tenu.
//!   Des zombies n'y changent rien ; sous l'effectif, il ferme aussitôt.
//! - Ce domaine ne connaît que la carte : rien de l'état du monde n'est ici.

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{Catalogue as Contenu, Scenario, TypeLieu};
use beta1_common::geo::{Pos, TileId};
use beta1_common::lieux::{Lieu, Lieux as Carte};
use beta1_common::protocol::{GarnisonVue, MAX_GARNISONS};

use crate::app::ScenarioEnCours;
use crate::catalogue::Catalogue;
use crate::tiles::Donnees;
use crate::unites::Garnisons;

/// Ce qu'il faut à un lieu pour servir.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Regle {
    /// Rang de son type au catalogue.
    genre: usize,
    /// Personnes qu'il lui faut ; 0 en outre-mer.
    garnison: u16,
    /// Rayon de son emprise (m).
    rayon: f32,
}

/// Lieux de la publication, désignés par leur indice dans `lieux.bin`.
#[derive(Resource, Debug, Clone, Default)]
pub struct Lieux {
    carte: Carte,
    /// Nom de chaque catégorie, celles des mods comprises.
    categories: Vec<String>,
    /// Règle de chacun ; `None` : il est sans type.
    regles: Vec<Option<Regle>>,
    /// Lieux qui ont un type, par tile que touche leur emprise.
    emprises: BTreeMap<TileId, Vec<u32>>,
}

impl Lieux {
    /// Les lieux de `carte` et leurs types au catalogue.
    pub fn new(catalogue: &Contenu, carte: Carte) -> Lieux {
        let regle = |l: &Lieu| {
            let t = catalogue.type_lieu(l)?;
            let genre = catalogue.lieux().iter().position(|x| x.id == t.id)?;
            Some(Regle { genre, garnison: if l.d_office() { 0 } else { t.garnison }, rayon: t.rayon })
        };
        let regles: Vec<Option<Regle>> = carte.lieux().iter().map(regle).collect();
        let mut emprises: BTreeMap<TileId, Vec<u32>> = BTreeMap::new();
        for (k, (l, r)) in carte.lieux().iter().zip(&regles).enumerate() {
            let Some(r) = r else { continue };
            let coin = |x: f32| l.pos.offset([x, x]).tile;
            let (a, b) = (coin(-r.rayon), coin(r.rayon));
            for iy in a.iy..=b.iy {
                for ix in a.ix..=b.ix {
                    emprises.entry(TileId { ix, iy }).or_default().push(k as u32);
                }
            }
        }
        Lieux { carte, categories: catalogue.categories_lieux().map(String::from).collect(), regles, emprises }
    }

    fn lieu(&self, k: u32) -> Option<&Lieu> {
        self.carte.lieux().get(k as usize)
    }

    fn regle(&self, k: u32) -> Option<Regle> {
        self.regles.get(k as usize).copied().flatten()
    }

    /// Nom de la catégorie de code `code` ; vide : aucune.
    pub fn categorie(&self, code: u8) -> &str {
        self.categories.get(usize::from(code)).map_or("", String::as_str)
    }

    /// Lieux de la catégorie `categorie` : indice et position, dans l'ordre du fichier.
    pub fn de(&self, categorie: &str) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let c = self.categories.iter().position(|c| c == categorie).map(|c| c as u8);
        let debut = c.and_then(|c| self.carte.indice(c, 0)).unwrap_or(self.carte.lieux().len());
        let suite = self.carte.lieux().iter().enumerate().skip(debut);
        suite.take_while(move |(_, l)| Some(l.categorie) == c).map(|(k, l)| (k as u32, l.pos))
    }

    /// Où est un lieu.
    pub fn position(&self, k: u32) -> Option<Pos> {
        self.lieu(k).map(|l| l.pos)
    }

    /// Sa catégorie et son rang dans celle-ci : c'est ainsi que le client connaît un lieu.
    pub fn rang(&self, k: u32) -> Option<(u8, u32)> {
        self.carte.rang(k as usize)
    }

    /// Le lieu que le client désigne ainsi : l'inverse de [`Self::rang`].
    pub fn indice(&self, categorie: u8, rang: u32) -> Option<u32> {
        self.carte.indice(categorie, rang).map(|k| k as u32)
    }

    /// Tous les lieux qui ont un type, et celui-ci.
    pub fn types<'a>(&'a self, catalogue: &'a Catalogue) -> impl Iterator<Item = (u32, &'a TypeLieu)> + 'a {
        let genre = move |(k, r): (usize, &Option<Regle>)| Some((k as u32, catalogue.lieux().get(r.as_ref()?.genre)?));
        self.regles.iter().enumerate().filter_map(genre)
    }

    /// Nom d'un lieu, pour le journal.
    pub fn nom(&self, k: u32) -> &str {
        self.lieu(k).map_or("", |l| &l.nom)
    }

    /// Indice du type d'un lieu dans le catalogue, s'il en a un.
    pub fn indice_du_genre(&self, k: u32) -> Option<usize> {
        self.regle(k).map(|r| r.genre)
    }

    /// Type d'un lieu, s'il en a un.
    pub fn genre<'a>(&self, catalogue: &'a Catalogue, k: u32) -> Option<&'a TypeLieu> {
        catalogue.lieux().get(self.indice_du_genre(k)?)
    }

    /// Garnison qu'il faut à un lieu ; 0 : il s'utilise sans.
    pub fn exigee(&self, k: u32) -> u16 {
        self.regle(k).map_or(0, |r| r.garnison)
    }

    /// Lieux qui ont un type et dont l'emprise couvre `p`, et à quelle distance ils en sont.
    pub fn autour(&self, p: Pos) -> impl Iterator<Item = (u32, f32)> + '_ {
        let ici = self.emprises.get(&p.normalized().tile).into_iter().flatten();
        ici.filter_map(move |&k| {
            let d = self.lieu(k)?.pos.distance(p);
            (d <= self.regle(k)?.rayon).then_some((k, d))
        })
    }

    /// Le plus proche de ceux-là qui est de la catégorie `categorie`.
    pub fn autour_de(&self, p: Pos, categorie: &str) -> Option<u32> {
        let de = |k: u32| self.lieu(k).is_some_and(|l| self.categorie(l.categorie) == categorie);
        self.autour(p).filter(|(k, _)| de(*k)).min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))).map(|(k, _)| k)
    }

    /// Prévient des types reconnus à leur nom que la carte n'a pas : un nom mal écrit, ou une publication qui a
    /// changé.
    fn prevenir(&self, catalogue: &Catalogue) {
        for t in catalogue.lieux().iter().filter(|t| !t.noms.is_empty()) {
            let trouves = |n: &&String| self.carte.lieux().iter().any(|l| l.nom.to_lowercase().contains(n.as_str()));
            let absents: Vec<&String> = t.noms.iter().filter(|n| !trouves(n)).collect();
            if !absents.is_empty() {
                warn!("lieux « {} » : aucun lieu de la carte n'a dans son nom {absents:?}", t.id);
            }
        }
    }
}

/// Qui tient les lieux : ce que les autres domaines en lisent.
#[derive(SystemParam)]
pub struct Tenue<'w> {
    /// Les lieux de la carte.
    pub lieux: Res<'w, Lieux>,
    garnisons: Res<'w, Garnisons>,
}

impl Tenue<'_> {
    /// Personnes qui gardent un lieu.
    pub fn garnison(&self, k: u32) -> u16 {
        self.garnisons.nombres.get(&k).copied().unwrap_or(0)
    }

    /// Le lieu a sa garnison, ou s'en passe.
    pub fn tenu(&self, k: u32) -> bool {
        self.garnison(k) >= self.lieux.exigee(k)
    }

    /// Change quand une garnison change.
    pub fn version(&self) -> u64 {
        self.garnisons.version
    }

    /// Les garnisons, comme le client les reçoit.
    pub fn vue(&self) -> Vec<GarnisonVue> {
        let vue = |(&k, &nombre): (&u32, &u16)| {
            let (categorie, rang) = self.lieux.rang(k)?;
            Some(GarnisonVue { categorie, rang, nombre })
        };
        self.garnisons.nombres.iter().filter_map(vue).take(MAX_GARNISONS).collect()
    }
}

/// Les lieux de la publication et ceux du scénario, comme le client les réunit : un lieu se désigne par son rang, qui
/// doit être le même des deux côtés.
fn reunir(carte: Carte, scenario: Option<&Scenario>) -> Carte {
    let Some(s) = scenario else { return carte };
    carte.clone().avec_scenario(s.lieux()).unwrap_or_else(|_| {
        warn!("lieux du scénario refusés : ceux de la publication restent");
        carte
    })
}

/// Plugin des lieux : lit ceux de la publication, juste après elle.
pub struct LieuxPlugin;

impl Plugin for LieuxPlugin {
    fn build(&self, app: &mut App) {
        let publication = app.world().get_resource::<Donnees>().and_then(|d| d.0.clone());
        let publiee = publication.is_some();
        let carte = publication.map(|p| p.tous_les_lieux()).unwrap_or_default();
        let carte = reunir(carte, app.world().resource::<ScenarioEnCours>().0.as_ref());
        let catalogue = app.world().resource::<Catalogue>();
        let lieux = Lieux::new(catalogue, carte);
        if lieux.carte.lieux().is_empty() {
            if publiee {
                warn!("lieux.bin absent ou illisible : ni lieu à tenir, ni stock dans les lieux");
            }
        } else {
            let gardes = lieux.regles.iter().flatten().filter(|r| r.garnison > 0).count();
            info!("{} lieux, dont {gardes} à garder", lieux.carte.lieux().len());
            lieux.prevenir(catalogue);
        }
        app.insert_resource(lieux);
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::lieux::CATEGORIES;

    use super::*;

    fn base() -> Catalogue {
        let mods = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods"));
        crate::catalogue::charger(mods, &["base".to_owned()]).unwrap()
    }

    fn en(x: f32, y: f32) -> Pos {
        Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] }.offset([x, y])
    }

    fn lieu(categorie: &str, pos: Pos, nom: &str) -> Lieu {
        let categorie = CATEGORIES.iter().position(|c| *c == categorie).unwrap() as u8;
        Lieu { categorie, pos, nom: nom.into() }
    }

    #[test]
    fn les_lieux_se_retrouvent_par_categorie_et_par_emprise() {
        let catalogue = base();
        let carte = Carte::new(vec![
            lieu("ctm", en(0.0, 0.0), "CTM de Rosnay"),
            lieu("ports", en(480.0, 0.0), "Port de pêche"),
            lieu("ports", en(480.0, 2000.0), "Port de commerce de Brest"),
            lieu("mairies", en(300.0, 0.0), "Mairie"),
        ])
        .unwrap();
        let l = Lieux::new(&catalogue, carte);
        assert_eq!(l.de("ports").count(), 2);
        assert_eq!(l.de("hopitaux").count(), 0);
        assert_eq!(l.de("inconnue").count(), 0);
        let mut ports: Vec<(&str, u16)> = l.de("ports").map(|(k, _)| (l.nom(k), l.exigee(k))).collect();
        ports.sort_unstable();
        assert_eq!(ports, [("Port de commerce de Brest", 100), ("Port de pêche", 10)]);
        let (mairie, _) = l.de("mairies").next().unwrap();
        assert_eq!(l.exigee(mairie), 0, "une mairie s'utilise sans garnison");
        // De la tile voisine, dans l'emprise du port de pêche et hors de celle du CTM.
        let p = en(700.0, 0.0);
        let port = l.autour_de(p, "ports").unwrap();
        assert_eq!(l.nom(port), "Port de pêche");
        assert_eq!(l.autour(p).count(), 1);
        assert_eq!(l.autour_de(p, "ctm"), None);
    }

    #[test]
    fn l_outre_mer_est_tenu_d_office() {
        let catalogue = base();
        let ailleurs = Pos { tile: TileId::from_zone(1, 715, 1617).unwrap(), local: [0.0; 2] };
        let l = Lieux::new(&catalogue, Carte::new(vec![lieu("ports", ailleurs, "Port")]).unwrap());
        let (k, _) = l.de("ports").next().unwrap();
        assert_eq!((l.exigee(k), l.genre(&catalogue, k).unwrap().id.as_str()), (0, "port"));
    }
}
