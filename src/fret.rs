//! Fret (D-03, G-03) : porter les stocks d'un lieu à un autre, par navire ou par train.
//!
//! Un ordre ([`beta1_common::protocol::Consigne::Fret`]) : aller au lieu de chargement, y charger ce que ses dépôts
//! ont, aller au lieu de déchargement, l'y laisser ; une fois, ou sans fin. Déjà chargé, le contenant commence par
//! décharger. Un autre ordre y met fin : la cargaison reste à bord.
//!
//! Toutes les [`PERIODE`] ticks, au débit des dockers ou des manutentionnaires du lieu (au catalogue), il charge **la
//! même part de tout** ([`Stock::part`]) : trop petit pour ce qu'il y a, il emporte un peu de chaque ressource, pas la
//! première venue. Tout voyage tel qu'il est emballé (A-09), et ce qui l'est va plus vite. Les grues du lieu, à côté,
//! lèvent les **conteneurs** pleins, un par un ; là où il n'y en a pas, ils restent à quai, et ceux qui sont à bord y
//! sont ouverts. Un pétrolier n'a de place que pour du liquide en vrac.
//!
//! Ici, les seules règles communes, sans rien écrire : chaque domaine a ses contenants, les y mène
//! ([`crate::navires::fret`], [`crate::trains`]), et range ce qu'ils portent.

use beta1_common::catalogue::{Cargaison, Escale, IdRessource};
use beta1_common::geo::Pos;
use beta1_common::protocol::{EtatFret, Liaison, LiaisonVue, MAX_LOTS, TICKS_PER_SECOND};

use crate::app::secondes;
use crate::catalogue::Catalogue;
use crate::lieux::Lieux;
use crate::logistique::stock::masse;
use crate::logistique::{DemandeDeFret, Depot, Manutention, Parts, Stock, VIDE, reunis};

/// Période du fret et des pleins (ticks) : 10 s.
pub const PERIODE: u64 = secondes(10);

/// Une cargaison : (ressource, quantité), ressources strictement croissantes.
pub type Lots = Vec<(IdRessource, f32)>;

/// Ramène ces lots à `au_plus` kg : la même part de chaque ressource, en quantités entières, au moins une. Un
/// contenant trop petit pour ce qu'il y a emporte un peu de tout.
pub fn reduire(catalogue: &Catalogue, lots: &mut Lots, au_plus: f32) {
    let total = masse(catalogue, lots);
    if total > au_plus {
        let part = (au_plus / total).max(0.0);
        lots.iter_mut().for_each(|(_, q)| *q = (*q * part).ceil().min(*q));
    }
    lots.retain(|(_, q)| *q > VIDE);
}

/// Ce que des manutentionnaires de ce débit (kg/s) manipulent en une période (kg).
pub fn par_periode(debit: f32) -> f32 {
    debit * PERIODE as f32 / TICKS_PER_SECOND as f32
}

/// Ce qu'un lieu a pour charger et décharger un contenant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quai {
    /// Ce que ses manutentionnaires déplacent en vrac (kg/s).
    pub debit: f32,
    /// Un conteneur levé toutes les tant de secondes ; 0 : pas de grue.
    pub levage: f32,
}

impl Quai {
    /// Celui d'une escale, dont la `part` sert à cette heure-ci : au mouillage, des chalands font la navette.
    pub fn de(e: &Escale, part: f32) -> Quai {
        Quai { debit: e.debit * part, levage: if part > 0.0 { e.levage / part } else { 0.0 } }
    }
}

/// Où en est un contenant de sa liaison.
#[derive(Debug, Clone, PartialEq)]
pub struct Voyage {
    /// Son ordre.
    pub liaison: Liaison,
    /// Il va décharger, ou décharge ; sinon, il va charger, ou charge.
    pub decharge: bool,
    /// Il a chargé depuis son dernier déchargement, ou depuis l'ordre.
    pub charge: bool,
    /// Où il en est, tel que le client le voit.
    pub etat: EtatFret,
    /// Mouillage où va un navire ; un train n'en a pas.
    pub mouillage: Option<Pos>,
    /// Temps qu'ont passé les grues sur le conteneur qu'elles lèvent (s).
    pub grue: f32,
    /// Ce que ses manutentionnaires ont déplacé de plus que leur temps (kg de vrac) : une palette ne se coupe pas, ils
    /// le rattrapent aux périodes suivantes.
    pub avance: f32,
}

crate::etat::format::sauver_struct!(Voyage { liaison, decharge, charge, etat, mouillage, grue, avance });

impl Voyage {
    /// Une liaison qui commence ; `plein` : le contenant a déjà une cargaison.
    pub fn nouveau(liaison: Liaison, plein: bool) -> Voyage {
        let decharge = liaison.vers.is_some() && (plein || liaison.de.is_none());
        Voyage { liaison, decharge, charge: false, etat: EtatFret::EnRoute, mouillage: None, grue: 0.0, avance: 0.0 }
    }

    /// Son étape finie, la suivante ; `None` : la liaison l'est aussi.
    pub fn suite(self) -> Option<Voyage> {
        let decharge = !self.decharge;
        let encore = if decharge {
            self.liaison.vers.is_some()
        } else {
            self.liaison.de.is_some() && (self.liaison.navette || !self.charge)
        };
        encore.then_some(Voyage {
            decharge,
            charge: decharge,
            etat: EtatFret::EnRoute,
            mouillage: None,
            grue: 0.0,
            avance: 0.0,
            ..self
        })
    }

    /// Le lieu de son étape ; `None` : la carte ne l'a pas.
    pub fn lieu(&self, lieux: &Lieux) -> Option<u32> {
        self.liaison.port(self.decharge).and_then(|p| lieux.indice(p.categorie, p.rang))
    }

    /// Il est arrivé, le lieu est tenu, et il y charge.
    pub fn a_charger(&self) -> bool {
        !self.decharge && self.etat == EtatFret::AuPort
    }

    /// Une période de plus au `quai` : ce que ses manutentionnaires et ses grues ont le temps de faire.
    fn travailler(&mut self, quai: Quai) -> Manutention {
        let une = par_periode(quai.debit);
        let vrac = (une - self.avance).max(0.0);
        self.avance = (self.avance - une).max(0.0);
        if quai.levage <= 0.0 {
            return Manutention { vrac, conteneurs: 0 };
        }
        self.grue += PERIODE as f32 / TICKS_PER_SECOND as f32;
        Manutention { vrac, conteneurs: (self.grue / quai.levage) as usize }
    }

    /// Dans le `temps` qu'ils avaient, ils ont déplacé ce stock. Le conteneur suivant est entamé, ou il n'y en a plus.
    fn employer(&mut self, catalogue: &Catalogue, quai: Quai, temps: Manutention, deplace: &Stock) {
        let leves = deplace.conteneurs.len();
        self.grue = if leves < temps.conteneurs { 0.0 } else { self.grue - leves as f32 * quai.levage };
        self.avance += (deplace.effort(catalogue) - temps.vrac).max(0.0);
    }

    /// Tel que le client le voit.
    pub fn vue(&self) -> LiaisonVue {
        LiaisonVue { liaison: self.liaison.clone(), decharge: self.decharge, etat: self.etat }
    }
}

/// Un contenant qui a `a_bord` est arrivé au lieu de son étape, `tenu` ou non : rend où il en est, et, s'il y laisse
/// quelque chose pendant cette période, ce qui lui reste et ce qu'il laisse. Sans grue, il ouvre ses conteneurs.
pub fn au_lieu(
    catalogue: &Catalogue,
    v: Voyage,
    (tenu, quai): (bool, Quai),
    a_bord: &Stock,
) -> (Option<Voyage>, Option<(Stock, Stock)>) {
    if !tenu {
        return (Some(Voyage { etat: EtatFret::SansGarnison, ..v }), None);
    }
    let mut v = Voyage { etat: EtatFret::AuPort, ..v };
    if !v.decharge {
        return (Some(v), None);
    }
    let (temps, mut reste) = (v.travailler(quai), a_bord.clone());
    if quai.levage <= 0.0 {
        let rapidite = catalogue.emballages().map_or(1.0, |e| e.palette.rapidite);
        reste.ouvrir(catalogue, temps.vrac * rapidite);
    }
    let mut voulu = reste.part(catalogue, &Stock::default(), f32::INFINITY, temps);
    v.employer(catalogue, quai, temps, &voulu);
    let laisse = reste.ceder(&mut voulu);
    let suite = if reste.est_vide() { v.suite() } else { Some(v) };
    (suite, (!laisse.est_vide()).then_some((reste, laisse)))
}

/// Un contenant qui charge.
#[derive(Debug, Clone, Copy)]
pub struct Contenant<'a> {
    /// Numéro.
    pub numero: u32,
    /// Ce qu'il a à bord.
    pub stock: &'a Stock,
    /// Charge utile (kg).
    pub charge: f32,
    /// Ce qu'il prend : un pétrolier n'emporte pas d'acier (G-03).
    pub cargaison: Cargaison,
    /// Ce que le lieu a pour le charger.
    pub quai: Quai,
}

/// Ce que demande aux dépôts du lieu un contenant qui y charge ([`Voyage::a_charger`]), et où il en est ; aucune demande :
/// il attend que ce qui se charge soit à bord. `Err` : il est plein, ou le lieu n'a plus rien pour lui, et voici
/// où il en est ; sans rien à bord ni rien à charger, il attend.
pub fn remplir<'a>(
    (catalogue, lieux): (&Catalogue, &Lieux),
    depots: impl Iterator<Item = &'a Depot>,
    v: &Voyage,
    c: Contenant,
) -> Result<(Voyage, Option<DemandeDeFret>), Option<Voyage>> {
    let ici = v.lieu(lieux).and_then(|k| Some((lieux.position(k)?, lieux.genre(catalogue, k)?)));
    let Some((pos, genre)) = ici else { return Err(None) };
    let la = trier(catalogue, &reunis(depots, pos, genre.rayon), &v.liaison, &c);
    let place = c.charge - c.stock.masse(catalogue);
    let mut v = v.clone();
    let temps = v.travailler(c.quai);
    let stock = la.part(catalogue, c.stock, place, temps);
    v.employer(catalogue, c.quai, temps, &stock);
    // Un conteneur se lève, ou le dernier colis n'est pas fini d'être chargé.
    let un_se_leve = la.conteneurs.iter().any(|k| k.porte(catalogue).masse <= place);
    let occupes = un_se_leve || c.quai.debit > 0.0 && temps.vrac <= 0.0;
    match (stock.est_vide(), occupes) {
        (false, _) => Ok((v, Some(DemandeDeFret { contenant: c.numero, pos, portee: genre.rayon, stock }))),
        (true, true) => Ok((v, None)),
        (true, false) if c.stock.est_vide() => Err(Some(Voyage { etat: EtatFret::RienACharger, ..v })),
        (true, false) => Err(v.suite()),
    }
}

/// De ce qu'il y a au lieu (`la`), ce que le contenant `c` peut prendre et que sa `liaison` demande, jamais les corps ;
/// [`MAX_LOTS`] ressources à bord au plus, celles qui y sont déjà d'abord. Un conteneur part entier dès qu'il contient de
/// ce qui est demandé.
fn trier(catalogue: &Catalogue, la: &Stock, liaison: &Liaison, c: &Contenant) -> Stock {
    let corps = catalogue.sante().map(|s| s.corps);
    let liste = &liaison.ressources;
    let voulue = |r: IdRessource| Some(r) != corps && (liste.is_empty() || liste.binary_search(&r.0).is_ok());
    let deja = |r: IdRessource| c.stock.lots.iter().any(|x| x.0 == r);
    let mut nouvelles = MAX_LOTS.saturating_sub(c.stock.lots.len());
    let mut v = Stock::default();
    for &(r, _) in la.lots.iter().filter(|x| voulue(x.0)) {
        let p = la.parts(r);
        let en_vrac = catalogue.ressource(r).is_some_and(|t| c.cargaison.prend(t.unite));
        let emballe = if c.cargaison.emballages() { p } else { Parts::default() };
        let x = Parts { vrac: if en_vrac { p.vrac } else { 0.0 }, ..emballe };
        if x.total() <= VIDE || (!deja(r) && nouvelles == 0) {
            continue;
        }
        nouvelles -= usize::from(!deja(r));
        v.ajouter_parts(r, x);
    }
    if c.cargaison.emballages() && c.quai.levage > 0.0 {
        let part = |contenu: &[(IdRessource, f32)]| {
            contenu.iter().any(|x| voulue(x.0)) && contenu.iter().all(|x| Some(x.0) != corps)
        };
        v.conteneurs = la.conteneurs.iter().filter(|k| part(&k.contenu)).cloned().collect();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logistique::Conteneur;
    use beta1_common::protocol::Port;

    fn liaison(de: bool, vers: bool, navette: bool) -> Liaison {
        let port = |rang| Port { categorie: 6, rang };
        Liaison { de: de.then(|| port(1)), vers: vers.then(|| port(2)), ressources: vec![], navette }
    }

    /// Étapes d'une liaison, jusqu'à six : vrai, il décharge.
    fn etapes(l: Liaison, plein: bool) -> Vec<bool> {
        std::iter::successors(Some(Voyage::nouveau(l, plein)), |v| v.clone().suite())
            .map(|v| v.decharge)
            .take(6)
            .collect()
    }

    #[test]
    fn chaque_ordre_a_ses_etapes() {
        assert_eq!(etapes(liaison(true, false, false), false), [false]);
        assert_eq!(etapes(liaison(true, false, false), true), [false], "il complète sa cargaison");
        assert_eq!(etapes(liaison(false, true, false), true), [true]);
        assert_eq!(etapes(liaison(true, true, false), false), [false, true]);
        assert_eq!(etapes(liaison(true, true, true), false), [false, true, false, true, false, true]);
        // Déjà chargé, il décharge d'abord, puis fait la liaison demandée.
        assert_eq!(etapes(liaison(true, true, false), true), [true, false, true]);
        assert_eq!(etapes(liaison(true, true, true), true), [true, false, true, false, true, false]);
    }

    /// Un quai qui a tout son temps ; `levage` : un conteneur toutes les tant de secondes.
    fn quai(levage: f32) -> Quai {
        Quai { debit: 1e6, levage }
    }

    fn cale(stock: &Stock, cargaison: Cargaison, levage: f32) -> Contenant<'_> {
        Contenant { numero: 1, stock, charge: 1e6, cargaison, quai: quai(levage) }
    }

    #[test]
    fn on_ne_prend_que_ce_qui_est_demande() {
        let c = crate::logistique::stock::tests::base();
        let r = |nom| c.id_ressource(nom).unwrap();
        let conteneur = |nom| Conteneur { contenu: vec![(r(nom), 10.0)] };
        let mut lots = vec![(r("acier"), 3000.0), (r("cuivre"), 1000.0), (r("gazole-routier"), 500.0)];
        lots.sort_unstable_by_key(|x| x.0);
        let la = Stock { conteneurs: vec![conteneur("acier"), conteneur("cuivre")], ..Stock::from(lots.clone()) };
        let vide = Stock::default();

        let tout = liaison(true, true, false);
        assert_eq!(trier(&c, &la, &tout, &cale(&vide, Cargaison::Mixte, 10.0)), la);
        // Sans grue, les conteneurs restent ; un pétrolier n'a de place que pour du liquide en vrac.
        assert_eq!(trier(&c, &la, &tout, &cale(&vide, Cargaison::Mixte, 0.0)), Stock::from(lots.clone()));
        let du_gazole = Stock::from(vec![(r("gazole-routier"), 500.0)]);
        assert_eq!(trier(&c, &la, &tout, &cale(&vide, Cargaison::Liquide, 10.0)), du_gazole);
        // Un conteneur part s'il contient de ce qui est demandé.
        let cuivre = Liaison { ressources: vec![r("cuivre").0], ..tout.clone() };
        let du_cuivre = Stock { conteneurs: vec![conteneur("cuivre")], ..Stock::from(vec![(r("cuivre"), 1000.0)]) };
        assert_eq!(trier(&c, &la, &cuivre, &cale(&vide, Cargaison::Mixte, 10.0)), du_cuivre);

        // Les cales ont déjà trop de ressources différentes : seules celles-ci se complètent.
        let autres = (0..).map(IdRessource).filter(|x| lots.iter().all(|y| y.0 != *x));
        let mut a_bord: Vec<(IdRessource, f32)> = autres.take(MAX_LOTS - 1).map(|x| (x, 1.0)).collect();
        a_bord.push((r("cuivre"), 1.0));
        a_bord.sort_unstable_by_key(|x| x.0);
        let pleine = trier(&c, &la, &tout, &cale(&Stock::from(a_bord), Cargaison::Mixte, 0.0));
        assert_eq!(pleine, Stock::from(vec![(r("cuivre"), 1000.0)]));
    }

    #[test]
    fn les_grues_levent_un_conteneur_a_la_fois() {
        let c = crate::logistique::stock::tests::base();
        let r = |nom| c.id_ressource(nom).unwrap();
        let deux = vec![Conteneur { contenu: vec![(r("acier"), 10.0)] }; 2];
        let a_bord = Stock { conteneurs: deux, ..Stock::default() };
        // Une grue lève un conteneur en 25 s, une période en dure 10 : le premier part à la troisième.
        let mut v = Voyage::nouveau(liaison(false, true, false), true);
        for _ in 0..2 {
            let (suite, laisse) = au_lieu(&c, v, (true, quai(25.0)), &a_bord);
            assert_eq!(laisse, None);
            v = suite.unwrap();
        }
        let (suite, laisse) = au_lieu(&c, v, (true, quai(25.0)), &a_bord);
        let (reste, laisse) = laisse.unwrap();
        assert_eq!((reste.conteneurs.len(), laisse.conteneurs.len()), (1, 1));
        // Le temps passé sur le suivant est gardé : il part à la cinquième.
        assert!((suite.as_ref().unwrap().grue - 5.0).abs() < 1e-3);
        let (suite, laisse) = au_lieu(&c, suite.unwrap(), (true, quai(25.0)), &reste);
        assert_eq!(laisse, None);
        let (suite, laisse) = au_lieu(&c, suite.unwrap(), (true, quai(25.0)), &reste);
        assert_eq!(laisse.unwrap().1.conteneurs.len(), 1);
        assert_eq!(suite, None, "tout est à terre");
        // Sans grue, ils sont ouverts à bord : l'acier et les conteneurs vides descendent.
        let v = Voyage::nouveau(liaison(false, true, false), true);
        let (suite, laisse) = au_lieu(&c, v, (true, quai(0.0)), &a_bord);
        let laisse = laisse.unwrap().1;
        assert_eq!((suite, laisse.conteneurs.len(), laisse.quantite(r("acier"))), (None, 0, 20.0));
        assert_eq!(laisse.quantite(r("conteneurs-maritimes-20-pieds")), 2.0);
    }
}
