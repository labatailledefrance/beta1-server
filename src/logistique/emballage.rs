//! Emballage (A-09, D-05) : la part d'un stock ou d'une cargaison en caisses et sur palettes,
//! ce que la manutention y gagne, et les ordres `Emballer`, `Deballer` et `Transvaser`. Les
//! conteneurs, qui mélangent des palettes, sont à part ([`super::conteneurs`]).
//!
//! - Une caisse ou une palette ne porte qu'une ressource : un stock garde son total par
//!   ressource, et à côté sa part emballée ([`Emballe`]), **comprise dans ce total**. Le nombre
//!   de colis s'en déduit ([`beta1_common::catalogue::Emballages`]).
//! - Les unités, les chantiers et les dépôts mobiles puisent dans le vrac, puis dans les
//!   caisses, jamais dans les palettes : il faut d'abord les déballer.
//! - Charger et décharger va plus vite emballé : palettes d'abord, puis caisses, puis vrac
//!   ([`prises`]). Un véhicule ne prend que des palettes entières.
//! - Un contenant vide est pris au dépôt par colis entamé, et rendu au déballage. Sa masse
//!   n'est pas comptée dans la cargaison (hypothèse, D-06).

use bevy::prelude::*;

use beta1_common::catalogue::{Colis, Emballages, Fret, IdRessource, TypeEmballage, TypeRessource};

use super::{Cargaison, Depot, EtapeFinie, Ferme, RAYON_MOBILE, VIDE, a_l_arret, conteneurs, fret};
use crate::app::DT;
use crate::catalogue::Catalogue;
use crate::unites::{EtapeTravail, Mobile, Ordre, Unite};

/// Part d'un tick sous laquelle il est tout employé (arrondis).
const TICK_EMPLOYE: f32 = 1e-4;
/// Part d'un colis que l'arrondi peut lui ôter : il est entier quand même.
pub(super) const ARRONDI: f32 = 1e-3;

/// Part emballée d'une ressource, comprise dans sa quantité totale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Emballe {
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité en caisses.
    pub caisses: f32,
    /// Quantité sur palettes.
    pub palettes: f32,
}

/// Une quantité (ou un débit) d'une ressource, forme par forme.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Parts {
    /// En vrac.
    pub vrac: f32,
    /// En caisses.
    pub caisses: f32,
    /// Sur palettes.
    pub palettes: f32,
}

impl Parts {
    /// Toutes formes réunies.
    pub fn total(&self) -> f32 {
        self.vrac + self.caisses + self.palettes
    }

    /// Ce qui se distribue sans déballer.
    pub fn disponible(&self) -> f32 {
        self.vrac + self.caisses
    }

    /// Ce qu'on prend de ces parts pour en avoir `q` sans rien déballer : le vrac, puis les caisses.
    pub(super) fn a_puiser(&self, q: f32) -> Parts {
        let vrac = q.min(self.vrac).max(0.0);
        Parts { vrac, caisses: (q - vrac).min(self.caisses).max(0.0), palettes: 0.0 }
    }

    /// Parts de `r` dans un total, d'après la liste (triée) de ce qui est emballé.
    pub(super) fn de(total: f32, emballes: &[Emballe], r: IdRessource) -> Parts {
        let Ok(k) = emballes.binary_search_by_key(&r, |e| e.ressource) else {
            return Parts { vrac: total, ..Parts::default() };
        };
        let palettes = emballes[k].palettes.min(total);
        let caisses = emballes[k].caisses.min(total - palettes);
        Parts { vrac: total - palettes - caisses, caisses, palettes }
    }
}

/// Fixe la part emballée de `r`, bornée par son `total` ; rien d'emballé : pas de ligne.
pub(super) fn fixer(emballes: &mut Vec<Emballe>, r: IdRessource, total: f32, caisses: f32, palettes: f32) {
    let net = |q: f32, max: f32| if q.min(max) > VIDE { q.min(max) } else { 0.0 };
    let palettes = net(palettes, total);
    let e = Emballe { ressource: r, caisses: net(caisses, total - palettes), palettes };
    let vide = e.caisses == 0.0 && e.palettes == 0.0;
    match emballes.binary_search_by_key(&r, |x| x.ressource) {
        Ok(k) if vide => {
            emballes.remove(k);
        }
        Ok(k) => emballes[k] = e,
        Err(_) if vide => {}
        Err(k) => emballes.insert(k, e),
    }
}

impl Depot {
    /// Quantité de `r`, forme par forme.
    pub fn parts(&self, r: IdRessource) -> Parts {
        self.stock.parts(r)
    }

    /// Quantité de `r` qui se distribue sans déballer.
    pub fn disponible(&self, r: IdRessource) -> f32 {
        self.parts(r).disponible()
    }

    /// Stocks qui se distribuent sans déballer, ressources strictement croissantes.
    pub fn disponibles(&self) -> Vec<(IdRessource, f32)> {
        self.stock.lots.iter().map(|&(r, _)| (r, self.disponible(r))).collect()
    }

    /// Prend jusqu'à `q` de `r`, le vrac puis les caisses ; rend ce qui a été pris.
    pub fn puiser(&mut self, r: IdRessource, q: f32) -> f32 {
        let pris = self.parts(r).a_puiser(q);
        self.retirer_parts(r, pris);
        pris.total()
    }

    /// Ajoute `q` de `r`, en vrac.
    pub fn ajouter(&mut self, r: IdRessource, q: f32) {
        super::ajouter(&mut self.stock.lots, r, q);
    }

    /// Ajoute `x` de `r`, chaque forme à la sienne.
    pub fn ajouter_parts(&mut self, r: IdRessource, x: Parts) {
        self.stock.ajouter_parts(r, x);
    }

    /// Retire `x` de `r`, qu'il a.
    pub fn retirer_parts(&mut self, r: IdRessource, x: Parts) {
        self.stock.retirer_parts(r, x);
        if x.total() > 0.0 {
            self.garder_la_ligne(r);
        }
    }

    /// Donne de `voulu` ce qu'il a ([`Stock::ceder`]).
    ///
    /// [`Stock::ceder`]: super::Stock::ceder
    pub(super) fn ceder(&mut self, voulu: &mut super::Stock) -> super::Stock {
        let pris = self.stock.ceder(voulu);
        pris.lots.iter().for_each(|x| self.garder_la_ligne(x.0));
        pris
    }

    /// Un dépôt qui n'est pas au sol garde la ligne d'une ressource épuisée : le client la voit à 0.
    fn garder_la_ligne(&mut self, r: IdRessource) {
        if !self.sol && self.quantite(r) == 0.0 {
            self.ajouter(r, 0.0);
        }
    }
}

impl Cargaison {
    /// Quantité de `r`, forme par forme ; la citerne est du vrac.
    pub fn parts(&self, r: IdRessource) -> Parts {
        Parts::de(self.quantite(r), &self.emballes, r)
    }

    /// Quantité de `r` qui se distribue sans déballer.
    pub fn disponible(&self, r: IdRessource) -> f32 {
        self.parts(r).disponible()
    }

    /// Prend jusqu'à `q` de `r` sans toucher aux palettes ; rend ce qui a été pris.
    pub fn puiser(&mut self, r: IdRessource, q: f32) -> f32 {
        self.retirer(r, q.min(self.disponible(r)))
    }

    /// Ajoute `x` de `r`, chaque forme à la sienne ; un liquide versé en citerne est du vrac.
    pub fn ajouter_parts(&mut self, catalogue: &Catalogue, f: &Fret, r: IdRessource, x: Parts) {
        let p = self.parts(r);
        self.ajouter(catalogue, f, r, x.total());
        self.fixer(r, p.caisses + x.caisses, p.palettes + x.palettes);
    }

    /// Retire `x` de `r`, qu'elle a.
    pub fn retirer_parts(&mut self, r: IdRessource, x: Parts) {
        let p = self.parts(r);
        self.retirer(r, x.total());
        self.fixer(r, p.caisses - x.caisses, p.palettes - x.palettes);
    }

    /// Fixe la part emballée de `r`, bornée par ce que porte le plateau.
    pub(super) fn fixer(&mut self, r: IdRessource, caisses: f32, palettes: f32) {
        fixer(&mut self.emballes, r, super::quantite(&self.lots, r), caisses, palettes);
    }
}

/// Débit de manutention de `r` en un tick, forme par forme, par un fret : dans l'unité de
/// compte de la ressource.
pub fn debits(catalogue: &Catalogue, f: &Fret, r: IdRessource) -> Parts {
    let masse = catalogue.ressource(r).map_or(0.0, |t| t.masse);
    let vrac = if masse > 0.0 { f.debit * DT / masse } else { f32::INFINITY };
    let fois = |c: Colis| vrac * catalogue.emballages().and_then(|e| e.de(c)).map_or(1.0, |x| x.rapidite);
    Parts { vrac, caisses: fois(Colis::Caisse), palettes: fois(Colis::Palette) }
}

/// Ce qu'un tick de manutention déplace de `contenu`, `voulu` au plus : palettes, puis caisses,
/// puis vrac, chaque forme à son débit ; et la part du tick restée sans emploi (0 : aucune),
/// faute de contenu ou parce que `voulu` est atteint.
pub fn prises(contenu: Parts, debits: Parts, voulu: f32) -> (Parts, f32) {
    let (mut tick, mut reste) = (1.0f32, voulu);
    let mut prendre = |q: f32, debit: f32| {
        let pris = q.min(debit * tick).min(reste).max(0.0);
        reste -= pris;
        tick -= if debit.is_finite() { pris / debit } else { 0.0 };
        if tick < TICK_EMPLOYE {
            tick = 0.0;
        }
        pris
    };
    let palettes = prendre(contenu.palettes, debits.palettes);
    let caisses = prendre(contenu.caisses, debits.caisses);
    let vrac = prendre(contenu.vrac, debits.vrac);
    (Parts { vrac, caisses, palettes }, tick)
}

/// Ce que peut prendre d'un `contenu` de `r` un porteur qui a déjà `a_bord` et encore `place` :
/// ses palettes seulement tant qu'elles y tiennent entières.
pub fn chargeable(catalogue: &Catalogue, r: IdRessource, contenu: Parts, a_bord: Parts, place: f32) -> Parts {
    let par = match (catalogue.emballages(), catalogue.ressource(r)) {
        (Some(e), Some(t)) => e.palette.par_colis(t),
        _ => 0.0,
    };
    if par <= 0.0 || contenu.palettes <= 0.0 {
        return contenu;
    }
    let entieres = ((a_bord.palettes + place) / par + ARRONDI).floor() * par;
    Parts { palettes: contenu.palettes.min(entieres - a_bord.palettes).max(0.0), ..contenu }
}

/// Un tick d'emballage (`colis`) ou de déballage (`None`) de `r` au dépôt `d`, `voulu` au plus ;
/// rend la quantité traitée : 0, il n'y a plus rien à faire, ou plus de contenant vide.
fn traiter(d: &mut Depot, e: &Emballages, t: &TypeRessource, r: IdRessource, colis: Option<Colis>, voulu: f32) -> f32 {
    let debit = |x: &TypeEmballage| if t.masse > 0.0 { x.debit * DT / t.masse } else { f32::INFINITY };
    let mut p = d.parts(r);
    let Some(genre) = colis else {
        // Les palettes d'abord ; leurs contenants vides reviennent au dépôt.
        let (x, plein) = if p.palettes > 0.0 { (&e.palette, &mut p.palettes) } else { (&e.caisse, &mut p.caisses) };
        let q = plein.min(debit(x)).min(voulu);
        let avant = x.colis(t, *plein);
        // Un reste d'arrondi ne garde pas de contenant.
        *plein = if *plein - q > VIDE { *plein - q } else { 0.0 };
        let rendus = avant - x.colis(t, *plein);
        d.stock.fixer(r, p.caisses, p.palettes);
        if let Some(v) = x.contenant.filter(|_| rendus > 0) {
            d.ajouter(v, rendus as f32);
        }
        return q;
    };
    let Some(x) = e.de(genre) else { return 0.0 };
    let par = x.par_colis(t);
    if par <= 0.0 || x.contenant == Some(r) {
        return 0.0;
    }
    // Les caisses se mettent sur palettes, après le vrac.
    let en_caisses = genre == Colis::Caisse;
    let (source, deja) = if en_caisses { (p.vrac, p.caisses) } else { (p.disponible(), p.palettes) };
    let mut q = source.min(debit(x)).min(voulu);
    if let Some(v) = x.contenant {
        let ouverts = x.colis(t, deja);
        let vides = (d.disponible(v) + ARRONDI).floor();
        q = q.min((ouverts as f32 + vides) * par - deja).max(0.0);
        d.puiser(v, (x.colis(t, deja + q) - ouverts) as f32);
    }
    if en_caisses {
        p.caisses += q;
    } else {
        p.caisses -= (q - p.vrac).max(0.0);
        p.palettes += q;
    }
    d.stock.fixer(r, p.caisses, p.palettes);
    q
}

/// Les véhicules au travail d'un ordre `Emballer` ou `Deballer` (D-05), au débit du genre de
/// colis, par numéro croissant ; [`EtapeFinie`] une fois la quantité voulue atteinte, ou quand
/// il n'y a plus rien à emballer, à déballer, ou plus de contenant vide. Déballer la ressource
/// des conteneurs vides, c'est ouvrir les pleins.
pub(super) fn emballer(
    catalogue: Res<Catalogue>,
    mut vehicules: Query<(&Unite, &Mobile, &Ordre, &mut Cargaison)>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
    mut finies: MessageWriter<EtapeFinie>,
) {
    let mut liste: Vec<_> = vehicules
        .iter_mut()
        .filter(|(_, _, o, _)| matches!(o, Ordre::Emballer { etape: EtapeTravail::Travail, .. }))
        .collect();
    liste.sort_by_key(|(u, ..)| u.numero);
    for (u, m, o, c) in &mut liste {
        let Ordre::Emballer { depot, ressource, quantite, colis, depuis, .. } = **o else { continue };
        c.commencer(depuis);
        let voulu = if quantite > 0.0 { quantite - c.transfert.1 } else { f32::INFINITY };
        let ici = depots.iter_mut().find(|d| d.numero == depot && m.pos.distance(d.pos) <= d.rayon);
        let fini = match (ici, catalogue.emballages(), catalogue.ressource(ressource)) {
            (Some(mut d), Some(e), _) if colis.is_none() && e.vide(Colis::Conteneur) == Some(ressource) => {
                conteneurs::ouvrir(&mut d, c, &catalogue, ressource, quantite)
            }
            (Some(mut d), Some(e), Some(t)) => {
                let fait = if colis == Some(Colis::Conteneur) {
                    conteneurs::remplir(&mut d, &catalogue, e, ressource, voulu)
                } else {
                    traiter(&mut d, e, t, ressource, colis, voulu)
                };
                c.transfert.1 += fait;
                fait <= VIDE || voulu - fait <= VIDE
            }
            _ => true,
        };
        if fini {
            let quoi = if colis.is_some() { "emballés" } else { "déballés" };
            info!(numero = u.numero, "véhicule : {:.1} {quoi} au dépôt {depot}", c.transfert.1);
            finies.write(EtapeFinie { unite: u.numero, depuis });
        }
    }
}

/// Les véhicules au travail d'un ordre `Transvaser` (D-05) passent leur cargaison, colis
/// compris, au véhicule visé, à l'arrêt près d'eux, tant qu'il a de la place, au débit de leur
/// fret, par numéro croissant ; [`EtapeFinie`] une fois vides, ou quand plus rien n'y tient. Un
/// conteneur ne se transvase pas. Un véhicule qui transvase lui-même ne reçoit rien : deux
/// camions ne se renvoient pas leur charge.
pub(super) fn transvaser(
    catalogue: Res<Catalogue>,
    mut vehicules: Query<(&Unite, &Mobile, &Ordre, &mut Cargaison)>,
    mut finies: MessageWriter<EtapeFinie>,
) {
    let au_travail = |o: &Ordre| matches!(o, Ordre::Transvaser { etape: EtapeTravail::Travail, .. });
    if !vehicules.iter().any(|(_, _, o, _)| au_travail(o)) {
        return;
    }
    let mut liste: Vec<_> = vehicules.iter_mut().collect();
    liste.sort_by_key(|(u, ..)| u.numero);
    for i in 0..liste.len() {
        let (u, m, o, _) = &liste[i];
        let Ordre::Transvaser { vers, depuis, etape: EtapeTravail::Travail, .. } = **o else { continue };
        let fin = EtapeFinie { unite: u.numero, depuis };
        let cible = liste.binary_search_by_key(&vers, |x| x.0.numero).ok();
        let cible = cible.filter(|&j| !matches!(liste[j].2, Ordre::Transvaser { .. }));
        let frets = cible.and_then(|j| Some((j, fret(&catalogue, u)?, fret(&catalogue, liste[j].0)?)));
        let Some((j, f, recoit)) = frets else {
            finies.write(fin);
            continue;
        };
        // Pas encore là, ou reparti : il attend, ou le rejoint (plugin des unités).
        if !a_l_arret(liste[j].1) || m.pos.distance(liste[j].1.pos) > RAYON_MOBILE {
            continue;
        }
        let mut c = std::mem::take(&mut *liste[i].3);
        let vers = &mut liste[j].3;
        let suivante = c.tout().into_iter().find_map(|(r, _)| {
            let place = vers.place(&catalogue, &recoit, r);
            let contenu = chargeable(&catalogue, r, c.parts(r), vers.parts(r), place);
            let (pris, _) = prises(contenu, debits(&catalogue, &f, r), place);
            (pris.total() > VIDE).then_some((r, pris))
        });
        match suivante {
            Some((r, pris)) => {
                c.retirer_parts(r, pris);
                vers.ajouter_parts(&catalogue, &recoit, r, pris);
            }
            None => {
                info!(numero = fin.unite, "véhicule : cargaison passée, reste {:?}", c.tout());
                finies.write(fin);
            }
        }
        *liste[i].3 = c;
    }
}

crate::etat::format::sauver_struct!(Emballe { ressource, caisses, palettes });

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::catalogue::UniteCompte;
    use beta1_common::geo::{Pos, TileId};

    const R: IdRessource = IdRessource(3);
    const PALETTES: IdRessource = IdRessource(7);

    fn depot(q: f32, palettes: f32) -> Depot {
        let pos = Pos { tile: TileId { ix: 0, iy: 0 }, local: [0.0; 2] };
        Depot::fixe(0, pos, 50.0, vec![(R, q), (PALETTES, palettes)])
    }

    fn emballages() -> Emballages {
        let x = TypeEmballage { masse: 40.0, volume: 60.0, contenant: None, rapidite: 2.0, debit: 200.0 };
        Emballages {
            caisse: x,
            palette: TypeEmballage { masse: 1000.0, volume: 1500.0, contenant: Some(PALETTES), rapidite: 5.0, ..x },
            conteneur: None,
        }
    }

    /// Ressource de 10 kg à la pièce : 4 par caisse, 100 par palette, une par tick au débit.
    fn piece() -> TypeRessource {
        TypeRessource { id: "x".into(), unite: UniteCompte::Piece, masse: 10.0, volume: 1.0, feu: 0.0 }
    }

    /// Répète le traitement jusqu'à ce qu'il ne fasse plus rien ; rend la quantité traitée.
    fn finir(d: &mut Depot, colis: Option<Colis>) -> f32 {
        let mut total = 0.0;
        for _ in 0..10_000 {
            let q = traiter(d, &emballages(), &piece(), R, colis, f32::INFINITY);
            if q <= VIDE {
                return total;
            }
            total += q;
        }
        panic!("sans fin");
    }

    #[test]
    fn emballer_puis_deballer_rend_tout() {
        let mut d = depot(250.0, 5.0);
        assert_eq!(finir(&mut d, Some(Colis::Caisse)), 250.0);
        assert_eq!(d.parts(R), Parts { vrac: 0.0, caisses: 250.0, palettes: 0.0 });
        // Trois palettes, la dernière entamée ; le total ne change jamais.
        assert_eq!(finir(&mut d, Some(Colis::Palette)), 250.0);
        assert_eq!(d.parts(R), Parts { vrac: 0.0, caisses: 0.0, palettes: 250.0 });
        assert_eq!((d.quantite(R), d.quantite(PALETTES)), (250.0, 2.0));
        assert_eq!(d.disponible(R), 0.0);
        assert_eq!(d.puiser(R, 10.0), 0.0, "rien ne se distribue depuis une palette");
        assert_eq!(finir(&mut d, None), 250.0);
        assert_eq!((d.parts(R).vrac, d.quantite(PALETTES)), (250.0, 5.0));
        assert!(d.stock.emballes.is_empty());
    }

    #[test]
    fn pas_plus_de_palettes_que_de_contenants() {
        let mut d = depot(500.0, 2.0);
        assert_eq!(finir(&mut d, Some(Colis::Palette)), 200.0);
        assert_eq!((d.parts(R).palettes, d.disponible(R), d.quantite(PALETTES)), (200.0, 300.0, 0.0));
    }

    #[test]
    fn puiser_prend_le_vrac_puis_les_caisses() {
        let mut d = depot(100.0, 0.0);
        d.ajouter_parts(R, Parts { vrac: 0.0, caisses: 50.0, palettes: 30.0 });
        assert_eq!(d.puiser(R, 120.0), 120.0);
        assert_eq!(d.parts(R), Parts { vrac: 0.0, caisses: 30.0, palettes: 30.0 });
        assert_eq!(d.puiser(R, 120.0), 30.0);
        assert_eq!(d.parts(R), Parts { vrac: 0.0, caisses: 0.0, palettes: 30.0 });
    }

    #[test]
    fn un_tick_prend_palettes_caisses_et_vrac_a_leur_debit() {
        let debits = Parts { vrac: 1.0, caisses: 2.0, palettes: 5.0 };
        let contenu = Parts { vrac: 100.0, caisses: 1.0, palettes: 1.0 };
        // Un cinquième de tick pour la palette, un demi pour la caisse, le reste pour le vrac.
        let (p, reste) = prises(contenu, debits, f32::INFINITY);
        assert!((p.palettes, p.caisses) == (1.0, 1.0) && (p.vrac - 0.3).abs() < 1e-6, "{p:?}");
        assert_eq!(reste, 0.0);
        // La quantité voulue atteinte avant la fin du tick.
        let (p, reste) = prises(contenu, debits, 1.0);
        assert!(p == Parts { palettes: 1.0, ..Parts::default() } && reste > 0.7, "{p:?} {reste}");
        // Une ressource sans masse part d'un coup.
        let libre = Parts { vrac: f32::INFINITY, caisses: f32::INFINITY, palettes: f32::INFINITY };
        assert_eq!(prises(contenu, libre, f32::INFINITY), (contenu, 1.0));
    }
}
