//! Stock rangé (A-09, D-05) : ce qu'il y a de chaque ressource, la part qui en est en caisses et sur palettes, et les
//! conteneurs pleins, à part. C'est ce que garde un dépôt, ce que portent les cales d'un navire et les wagons d'un
//! train, et ce qui passe des uns aux autres sans perdre son emballage.
//!
//! Deux gestes suffisent à le déplacer : [`Stock::part`] dit ce qu'on en prend, selon la place et le temps qu'on a, et
//! [`Stock::ceder`] le donne. Comme une réservation, puis son retrait : entre les deux, rien n'a bougé.

use beta1_common::catalogue::{Catalogue, Colis, IdRessource};

use super::conteneurs::Conteneur;
use super::emballage::{ARRONDI, Emballe, Parts, fixer};
use super::{VIDE, ajouter, quantite, retirer};

/// Des ressources et leur emballage.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stock {
    /// (ressource, quantité), ressources strictement croissantes, hors des conteneurs.
    pub lots: Vec<(IdRessource, f32)>,
    /// Part emballée de ces lots, ressources strictement croissantes.
    pub emballes: Vec<Emballe>,
    /// Conteneurs pleins, à part de ces lots : rien ne s'y puise.
    pub conteneurs: Vec<Conteneur>,
}

crate::etat::format::sauver_struct!(Stock { lots, emballes, conteneurs });

/// Tout en vrac ; ressources strictement croissantes.
impl From<Vec<(IdRessource, f32)>> for Stock {
    fn from(lots: Vec<(IdRessource, f32)>) -> Stock {
        Stock { lots, ..Stock::default() }
    }
}

/// Ce que des manutentionnaires ont le temps de faire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Manutention {
    /// Ce qu'ils déplacent en vrac (kg) ; en caisses et sur palettes, ils vont plus vite
    /// ([`beta1_common::catalogue::TypeEmballage::rapidite`]).
    pub vrac: f32,
    /// Conteneurs que lèvent leurs grues.
    pub conteneurs: usize,
}

impl Manutention {
    /// Tout le temps qu'il faut, mais pas de grue.
    pub const SANS_GRUE: Manutention = Manutention { vrac: f32::INFINITY, conteneurs: 0 };
}

/// Une ressource d'un stock sous une forme : vrac, caisses ou palettes.
struct Forme {
    ressource: IdRessource,
    /// `None` : en vrac.
    colis: Option<Colis>,
    quantite: f32,
    /// Ce que le contenant en a déjà.
    deja: f32,
    /// Ce qui se prend d'un coup : une palette, ou une unité.
    entier: f32,
    /// Masse d'une unité (kg).
    masse: f32,
    /// Combien de fois plus vite que le vrac on la déplace.
    rapidite: f32,
}

impl Forme {
    /// Sa masse (kg).
    fn kilos(&self) -> f32 {
        self.masse * self.quantite
    }

    /// Ce qu'il faut en prendre pour en avoir la part `x`, ce qui est déjà pris compris.
    fn du(&self, x: f32) -> f32 {
        (x * (self.quantite + self.deja) - self.deja).clamp(0.0, self.quantite)
    }
}

/// Masse (kg) de ces lots.
pub fn masse(catalogue: &Catalogue, lots: &[(IdRessource, f32)]) -> f32 {
    lots.iter().map(|&(r, q)| catalogue.ressource(r).map_or(0.0, |t| t.masse * q)).sum()
}

impl Stock {
    /// Quantité de `r`, emballée ou non, hors des conteneurs.
    pub fn quantite(&self, r: IdRessource) -> f32 {
        quantite(&self.lots, r)
    }

    /// Quantité de `r`, forme par forme.
    pub fn parts(&self, r: IdRessource) -> Parts {
        Parts::de(self.quantite(r), &self.emballes, r)
    }

    /// Ni lots, ni conteneurs.
    pub fn est_vide(&self) -> bool {
        self.conteneurs.is_empty() && self.lots.iter().all(|x| x.1 <= VIDE)
    }

    /// Masse (kg), conteneurs et leur tare compris.
    pub fn masse(&self, catalogue: &Catalogue) -> f32 {
        masse(catalogue, &self.lots) + self.conteneurs.iter().map(|k| k.porte(catalogue).masse).sum::<f32>()
    }

    /// Ajoute `x` de `r`, chaque forme à la sienne.
    pub fn ajouter_parts(&mut self, r: IdRessource, x: Parts) {
        let p = self.parts(r);
        ajouter(&mut self.lots, r, x.total());
        self.fixer(r, p.caisses + x.caisses, p.palettes + x.palettes);
    }

    /// Retire `x` de `r`, qu'il a.
    pub fn retirer_parts(&mut self, r: IdRessource, x: Parts) {
        let p = self.parts(r);
        retirer(&mut self.lots, r, x.total());
        self.fixer(r, p.caisses - x.caisses, p.palettes - x.palettes);
    }

    /// Retire jusqu'à `q` de `r`, les palettes en dernier ; rend ce qui a été retiré.
    pub fn retirer(&mut self, r: IdRessource, q: f32) -> f32 {
        let pris = retirer(&mut self.lots, r, q);
        let p = self.parts(r);
        self.fixer(r, p.caisses, p.palettes);
        pris
    }

    /// Fixe la part emballée de `r`, bornée par son total.
    pub(super) fn fixer(&mut self, r: IdRessource, caisses: f32, palettes: f32) {
        let total = self.quantite(r);
        fixer(&mut self.emballes, r, total, caisses, palettes);
    }

    /// Prend jusqu'à `q` de `r` sans rien déballer, le vrac puis les caisses ; rend ce qui a été pris.
    pub fn puiser(&mut self, r: IdRessource, q: f32) -> f32 {
        let pris = self.parts(r).a_puiser(q);
        self.retirer_parts(r, pris);
        pris.total()
    }

    /// Y range un autre stock, tel qu'il est emballé.
    pub fn absorber(&mut self, x: Stock) {
        for &(r, _) in x.lots.iter().filter(|x| x.1 > 0.0) {
            self.ajouter_parts(r, x.parts(r));
        }
        self.conteneurs.extend(x.conteneurs);
    }

    /// Ouvre ses conteneurs l'un après l'autre tant que le reste pèse moins de `kg` : là où rien ne les lève, on les
    /// vide à bord.
    pub fn ouvrir(&mut self, catalogue: &Catalogue, kg: f32) {
        let Some(vide) = catalogue.emballages().and_then(|e| e.vide(Colis::Conteneur)) else { return };
        while !self.conteneurs.is_empty() && masse(catalogue, &self.lots) < kg {
            self.ouvrir_le_premier(vide);
        }
    }

    /// Ouvre son premier conteneur, qu'il a : les palettes et le conteneur `vide` vont avec le reste.
    pub(super) fn ouvrir_le_premier(&mut self, vide: IdRessource) {
        for (r, palettes) in self.conteneurs.remove(0).contenu {
            self.ajouter_parts(r, Parts { palettes, ..Parts::default() });
        }
        ajouter(&mut self.lots, vide, 1.0);
    }

    /// Chaque ressource, forme par forme, pour un contenant qui a `deja`.
    fn formes(&self, catalogue: &Catalogue, deja: &Stock) -> Vec<Forme> {
        let emballages = catalogue.emballages();
        let forme = |(r, colis, quantite, deja): (IdRessource, Option<Colis>, f32, f32)| {
            let t = catalogue.ressource(r)?;
            let genre = colis.and_then(|c| emballages?.de(c));
            let entier = genre.filter(|_| colis == Some(Colis::Palette)).map_or(1.0, |x| x.par_colis(t));
            Some(Forme {
                ressource: r,
                colis,
                quantite,
                deja,
                entier: if entier > 0.0 { entier } else { 1.0 },
                masse: t.masse,
                rapidite: genre.map_or(1.0, |x| x.rapidite),
            })
        };
        let de = |&(r, _): &(IdRessource, f32)| {
            let (p, d) = (self.parts(r), deja.parts(r));
            [
                (r, Some(Colis::Palette), p.palettes, d.palettes),
                (r, Some(Colis::Caisse), p.caisses, d.caisses),
                (r, None, p.vrac, d.vrac),
            ]
        };
        self.lots.iter().flat_map(de).filter(|x| x.2 > VIDE).filter_map(forme).collect()
    }

    /// Ce que `temps` laisse prendre de ce stock à un contenant qui a `deja` et encore `place` kg : des conteneurs
    /// entiers, et **la même part de tout le reste**, en palettes entières. Trop petit pour ce qu'il y a, il emporte un
    /// peu de chaque ressource, pas la première venue. Vide : rien n'y tient.
    pub fn part(&self, catalogue: &Catalogue, deja: &Stock, place: f32, temps: Manutention) -> Stock {
        let (mut pris, mut place) = (Stock::default(), place);
        for k in &self.conteneurs {
            let masse = k.porte(catalogue).masse;
            if pris.conteneurs.len() < temps.conteneurs && masse <= place {
                place -= masse;
                pris.conteneurs.push(k.clone());
            }
        }
        let formes = self.formes(catalogue, deja);
        for (f, q) in formes.iter().zip(partager(&formes, place, temps.vrac)).filter(|x| x.1 > 0.0) {
            let x = match f.colis {
                Some(Colis::Palette) => Parts { palettes: q, ..Parts::default() },
                Some(_) => Parts { caisses: q, ..Parts::default() },
                None => Parts { vrac: q, ..Parts::default() },
            };
            pris.ajouter_parts(f.ressource, x);
        }
        pris
    }

    /// Le temps qu'il faut pour le déplacer, hors conteneurs : la masse (kg) de vrac qui en demande autant.
    pub fn effort(&self, catalogue: &Catalogue) -> f32 {
        effort(&self.formes(catalogue, &Stock::default()))
    }

    /// Donne de `voulu` ce qu'il a, tel qu'il est emballé, et l'en ôte : ce qui y reste, un autre stock le donnera.
    pub fn ceder(&mut self, voulu: &mut Stock) -> Stock {
        let mut pris = Stock::default();
        voulu.conteneurs.retain(|k| match self.conteneurs.iter().position(|x| x == k) {
            Some(i) => {
                pris.conteneurs.push(self.conteneurs.remove(i));
                false
            }
            None => true,
        });
        for (r, _) in voulu.lots.clone() {
            let (a, v) = (self.parts(r), voulu.parts(r));
            let x = Parts {
                vrac: a.vrac.min(v.vrac),
                caisses: a.caisses.min(v.caisses),
                palettes: a.palettes.min(v.palettes),
            };
            if x.total() > 0.0 {
                self.retirer_parts(r, x);
                voulu.retirer_parts(r, x);
                pris.ajouter_parts(r, x);
            }
        }
        pris
    }
}

/// Temps qu'il faut pour les déplacer toutes, en kg de vrac.
fn effort(formes: &[Forme]) -> f32 {
    formes.iter().map(|f| f.kilos() / f.rapidite).sum()
}

/// Combien prendre de chacune de ces formes : la même part de toutes, celle que permettent `place` (kg) et `temps`
/// (kg de vrac), en colis entiers. Ce que l'arrondi laisse va aux colis les plus entamés d'abord, tant qu'ils
/// tiennent : d'une fois à l'autre, chaque forme garde sa part à un colis près.
fn partager(formes: &[Forme], place: f32, temps: f32) -> Vec<f32> {
    let total: f32 = formes.iter().map(Forme::kilos).sum();
    let permise = |permis: f32, voulu: f32| if voulu > permis { (permis / voulu).max(0.0) } else { 1.0 };
    let part = permise(place, total).min(permise(temps, effort(formes)));
    if part >= 1.0 {
        return formes.iter().map(|f| f.quantite).collect();
    }
    let cible = total * part;
    let niveau = niveau(formes, cible);
    let colis: Vec<f32> = formes.iter().map(|f| f.du(niveau) / f.entier).collect();
    let mut pris: Vec<f32> =
        formes.iter().zip(&colis).map(|(f, n)| ((n + ARRONDI).floor() * f.entier).min(f.quantite)).collect();
    let deja: f32 = formes.iter().zip(&pris).map(|(f, q)| f.masse * q).sum();
    let (mut place, mut reste) = (place - deja, cible - deja);
    // Ce que les flottants arrondissent n'est pas un colis de plus.
    let bruit = 1e-5 * cible;
    let mut ordre: Vec<usize> = (0..formes.len()).collect();
    ordre.sort_by(|&a, &b| colis[b].fract().total_cmp(&colis[a].fract()).then(a.cmp(&b)));
    for i in ordre {
        let un = formes[i].entier.min(formes[i].quantite - pris[i]);
        let masse = un * formes[i].masse;
        if reste > bruit && un > 0.0 && masse <= place {
            pris[i] += un;
            (place, reste) = (place - masse, reste - masse);
        }
    }
    pris
}

/// La part de tout, entre 0 et 1, qui fait prendre `cible` kg de ces formes ([`Forme::du`]) : par dichotomie, car ce qui
/// est déjà en avance n'en prend pas.
fn niveau(formes: &[Forme], cible: f32) -> f32 {
    let (mut bas, mut haut) = (0.0f32, 1.0f32);
    for _ in 0..f32::MANTISSA_DIGITS {
        let x = 0.5 * (bas + haut);
        if formes.iter().map(|f| f.masse * f.du(x)).sum::<f32>() < cible {
            bas = x;
        } else {
            haut = x;
        }
    }
    haut
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Le catalogue du mod de base.
    pub(crate) fn base() -> crate::catalogue::Catalogue {
        let mods = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods"));
        crate::catalogue::charger(mods, &["base".to_owned()]).unwrap()
    }

    /// Ces ressources, forme par forme : vrac, caisses, palettes.
    fn stock(c: &Catalogue, lignes: &[(&str, [f32; 3])]) -> Stock {
        let mut s = Stock::default();
        for &(nom, [vrac, caisses, palettes]) in lignes {
            s.ajouter_parts(c.id_ressource(nom).unwrap(), Parts { vrac, caisses, palettes });
        }
        s
    }

    fn temps(vrac: f32) -> Manutention {
        Manutention { vrac, conteneurs: 0 }
    }

    #[test]
    fn trop_petit_il_prend_un_peu_de_tout() {
        let c = base();
        let r = |nom| c.id_ressource(nom).unwrap();
        let la = stock(&c, &[("acier", [3000.0, 0.0, 0.0]), ("cuivre", [1000.0, 0.0, 0.0])]);
        // Deux tonnes sur quatre : la moitié de chacune. Assez de place : tout.
        let moitie = la.part(&c, &Stock::default(), 2000.0, Manutention::SANS_GRUE);
        assert!((moitie.masse(&c) - 2000.0).abs() < 2.0, "{moitie:?}");
        assert!((moitie.quantite(r("acier")) - 1500.0).abs() < 2.0, "{moitie:?}");
        assert_eq!(la.part(&c, &Stock::default(), 1e6, Manutention::SANS_GRUE), la);
        assert!(la.part(&c, &Stock::default(), 0.0, Manutention::SANS_GRUE).est_vide());
        // Il a déjà sa part d'acier : le cuivre la rattrape d'abord.
        let deja = stock(&c, &[("acier", [3000.0, 0.0, 0.0])]);
        let suite = la.part(&c, &deja, 500.0, Manutention::SANS_GRUE);
        assert!((suite.quantite(r("cuivre")) - 500.0).abs() < 2.0, "{suite:?}");
    }

    #[test]
    fn les_palettes_restent_entieres_et_vont_plus_vite() {
        let c = base();
        let acier = c.id_ressource("acier").unwrap();
        // Une palette porte une tonne d'acier.
        let la = stock(&c, &[("acier", [0.0, 0.0, 10_000.0])]);
        let pris = la.part(&c, &Stock::default(), 3500.0, Manutention::SANS_GRUE);
        assert_eq!(pris.parts(acier), Parts { palettes: 3000.0, ..Parts::default() });
        // Moins d'une palette de place : rien n'y tient.
        assert!(la.part(&c, &Stock::default(), 900.0, Manutention::SANS_GRUE).est_vide());
        // Le temps d'une tonne de vrac en charge cinq sur palettes.
        let pris = la.part(&c, &Stock::default(), 1e6, temps(1000.0));
        assert_eq!(pris.parts(acier).palettes, 5000.0);
        assert!((pris.effort(&c) - 1000.0).abs() < 1.0);
        // Trop peu de temps pour une : ils la finissent quand même.
        assert_eq!(la.part(&c, &Stock::default(), 1e6, temps(20.0)).parts(acier).palettes, 1000.0);
        assert!(la.part(&c, &Stock::default(), 1e6, temps(0.0)).est_vide());
    }

    /// De période en période, une ressource rare sur palettes embarque à son tour.
    #[test]
    fn une_ressource_rare_n_attend_pas_la_fin() {
        let c = base();
        let cuivre = c.id_ressource("cuivre").unwrap();
        let mut la = stock(&c, &[("acier", [0.0, 0.0, 90_000.0]), ("cuivre", [0.0, 0.0, 10_000.0])]);
        let mut a_bord = Stock::default();
        for _ in 0..50 {
            let mut voulu = la.part(&c, &a_bord, 1e6, temps(200.0));
            a_bord.absorber(la.ceder(&mut voulu));
        }
        assert!((a_bord.masse(&c) - 50_000.0).abs() < 1.0, "{a_bord:?}");
        assert!((a_bord.quantite(cuivre) - 5000.0).abs() <= 1000.0, "{a_bord:?}");
    }

    #[test]
    fn un_conteneur_part_entier_ou_s_ouvre() {
        let c = base();
        let r = |nom| c.id_ressource(nom).unwrap();
        let plein = Conteneur { contenu: vec![(r("acier"), 2000.0)] };
        let mut la = Stock { conteneurs: vec![plein.clone(); 2], ..stock(&c, &[("cuivre", [100.0, 0.0, 0.0])]) };
        let masse = plein.porte(&c).masse;
        // De la place pour un et demi : un seul monte, et le cuivre.
        let grues = Manutention { vrac: f32::INFINITY, conteneurs: 5 };
        let mut voulu = la.part(&c, &Stock::default(), masse * 1.5, grues);
        assert_eq!((voulu.conteneurs.len(), voulu.quantite(r("cuivre"))), (1, 100.0));
        let pris = la.ceder(&mut voulu);
        assert!(voulu.est_vide());
        assert_eq!((pris.conteneurs.len(), la.conteneurs.len(), la.quantite(r("cuivre"))), (1, 1, 0.0));
        // Sans grue, on ouvre celui qui reste : ses palettes et le conteneur vide.
        la.ouvrir(&c, 1.0);
        assert!(la.conteneurs.is_empty());
        assert_eq!(la.parts(r("acier")).palettes, 2000.0);
        assert_eq!(la.quantite(r("conteneurs-maritimes-20-pieds")), 1.0);
    }
}
