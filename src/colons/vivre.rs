//! La vie des colons (A-15) : la faim, la soif, le froid, la maladie, et ce qu'ils prennent à la mairie de
//! leur commune.
//!
//! Un logement est examiné toutes les [`PERIODE`] ticks : les jauges de chacun avancent de l'intervalle
//! exact écoulé depuis sa dernière mise à jour, les morts sont retirés, puis ce qui manque est demandé
//! ([`examiner`]). Au même tick, ce que la mairie a donné est partagé, les plus pressés d'abord
//! ([`recevoir`]). La faim et la soif ne tuent pas seules : elles rendent malade, et empêchent de guérir. Qui a
//! grand soif boit de l'eau non potable s'il n'y en a pas d'autre, au risque d'en tomber malade.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IdRessource, ReglesColons, ReglesSante};
use beta1_common::geo::Pos;
use beta1_common::protocol::Hygiene;
use beta1_common::rng::{hash3, uniform};

use super::{Cle, Colonies, Dossier, Foyer, Leve, Mairies, Morts, PERIODE, Poste, Recensement, phase};
use crate::app::{ScenarioEnCours, Tick, secondes, ticks_de};
use crate::catalogue::Catalogue;
use crate::corps::Corps;
use crate::energie::Courant;
use crate::logistique::{Demande, Demandeur, Livraison};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::ressenti::{COUVERTURE, VETEMENTS, boire, chaleur_brute, chauffe_jusqua, froid_brut, porter};

/// Ticks d'une heure : les taux du catalogue sont par heure.
const PAR_HEURE: f32 = secondes(3600) as f32;
/// Demi-côté du carré où des corps rendent malades ceux d'un logement (m) : les cases de 100 m de la carte
/// de risque des soldats.
const PORTEE_CORPS: f32 = 50.0;
/// Part d'un besoin qui vaut le tout : les parts partagées s'arrondissent.
const PRESQUE: f32 = 0.999;
/// Sel du hasard des colons, à côté de celui des soldats.
const SEL: u64 = 0x0063_6f6c_6f6e;

/// Tirage d'un colon qui boit de l'eau non potable ; les premiers sont ceux de [`Colon::vivre`].
const EAU: u64 = 4;

/// Aléa uniforme dans [0, 1[ du colon `numero` au tick `t`, tirage `sel`.
fn tirage(graine: u64, numero: u32, t: u64, sel: u64) -> f32 {
    uniform(hash3(graine ^ SEL ^ u64::from(numero) << 32, t, sel))
}

/// Un colon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colon {
    /// Numéro, à lui seul.
    pub numero: u32,
    /// Tick où ses jauges ont été mises à jour.
    pub maj: u64,
    /// Faim, dans [0, 1].
    pub faim: f32,
    /// Soif, dans [0, 1].
    pub soif: f32,
    /// Malade : `Some(0)` sans remède, `Some(t)` soigné et guéri au tick `t`.
    pub malade: Option<u64>,
    /// Ce qu'il porte contre le froid ([`VETEMENTS`], [`COUVERTURE`]).
    pub equipement: u8,
    /// La dernière eau qu'il a bue n'était pas potable.
    pub eau_douteuse: bool,
    /// Son travail.
    pub poste: Option<Poste>,
    /// Son expérience du travail, dans [0, 1] (A-18).
    pub experience: f32,
}

crate::etat::format::sauver_struct!(Colon {
    numero,
    maj,
    faim,
    soif,
    malade,
    equipement,
    eau_douteuse,
    poste,
    experience
});

/// Ce qui ne dépend pas du logement examiné.
struct Examen<'a> {
    r: &'a ReglesSante,
    c: &'a ReglesColons,
    t: u64,
    graine: u64,
}

/// Ce que l'on subit dans un logement.
struct Milieu {
    /// Froid et chaleur du dehors ([`froid_brut`], [`chaleur_brute`]).
    froid: f32,
    chaleur: f32,
    /// Risque sanitaire.
    risque: f32,
    /// Le logement est chauffé jusqu'à ce tick.
    chauffe: u64,
    /// L'eau arrive au robinet : personne n'y a soif.
    eau: bool,
}

impl Colon {
    /// Un colon qui arrive, parti au tick `depuis` : le ventre plein, sans rien contre le froid.
    pub(super) fn neuf(numero: u32, depuis: u64) -> Colon {
        Colon {
            numero,
            maj: depuis,
            faim: 0.0,
            soif: 0.0,
            malade: None,
            equipement: 0,
            eau_douteuse: false,
            poste: None,
            experience: 0.0,
        }
    }

    /// Il peut être mobilisé : un malade ne travaille pas (A-17).
    pub(super) fn valide(&self) -> bool {
        self.malade.is_none()
    }

    /// Il se lève pour devenir une unité (A-18), devant sa `porte`.
    pub(super) fn leve(&self, porte: Pos) -> Leve {
        Leve { porte, faim: self.faim, soif: self.soif, equipement: self.equipement, experience: self.experience }
    }

    /// Sa vie depuis sa dernière mise à jour ; rend s'il est encore en vie.
    fn vivre(&mut self, e: &Examen, m: &Milieu) -> bool {
        let (r, depuis) = (e.r, std::mem::replace(&mut self.maj, e.t));
        let heures = e.t.saturating_sub(depuis) as f32 / PAR_HEURE;
        let alea = |sel: u64| tirage(e.graine, self.numero, e.t, sel);
        let tirages = [alea(0), alea(1)];
        let (tombe_malade, meurt) = (alea(2), alea(3));
        let abri = if m.chauffe > depuis { r.protection_chauffage } else { r.protection_abri };
        let froid = porter(r, m.froid * (1.0 - abri), &mut self.equipement, tirages, heures);
        let chaleur = m.chaleur * (1.0 - r.protection_abri);
        self.faim = (self.faim + r.faim_par_heure * heures).min(1.0);
        let soif = self.soif + r.soif_par_heure * (1.0 + r.soif_chaleur * chaleur) * heures;
        self.soif = if m.eau { 0.0 } else { soif.min(1.0) };
        self.eau_douteuse &= !m.eau;
        if self.travaille(depuis) {
            self.experience = (self.experience + r.xp_travail_par_heure * heures).min(1.0);
        }
        let privation = privation(r, e.c, self.faim.max(self.soif));
        match self.malade {
            None => {
                let p = r.maladie_par_heure * heures * m.risque * (1.0 + froid) * (1.0 + self.faim) * privation;
                if tombe_malade < p {
                    (self.malade, self.poste) = (Some(0), None);
                }
            }
            Some(0) => return meurt >= r.mortalite_par_heure * heures * privation,
            Some(fin) if e.t >= fin => self.malade = None,
            Some(_) => {}
        }
        true
    }
}

/// Ce que mange et boit un colon par heure, hors canicule : les vivres, puis l'eau. Il se sert chaque fois
/// que sa faim, ou sa soif, passe `seuil_vivres` ([`manquer`]).
pub fn besoins_par_heure(r: &ReglesSante, c: &ReglesColons) -> [(IdRessource, f32); 2] {
    let prises = |par_heure: f32| par_heure / r.seuil_vivres.max(f32::EPSILON);
    [(c.vivres, c.repas * prises(r.faim_par_heure)), (r.eau, r.eau_par_prise * prises(r.soif_par_heure))]
}

/// Ce que la faim ou la soif (`manque`) multiplie du risque de tomber malade, et d'en mourir : rien tant que
/// le besoin n'est pas pressant, `1 + privation` à son comble.
fn privation(r: &ReglesSante, c: &ReglesColons, manque: f32) -> f32 {
    1.0 + c.privation * ((manque - r.seuil_besoins) / (1.0 - r.seuil_besoins).max(0.01)).max(0.0)
}

/// Risque sanitaire d'un logement (A-17) : partout le même fond, plus les corps d'alentour, les eaux usées de ses
/// voisins sans eau courante (`sans_egout`), et le nombre de ses colons s'il en a plus que de places.
fn risque(r: &ReglesSante, c: &ReglesColons, foyer: &Foyer, corps: f32, sans_egout: u32) -> f32 {
    let serres = foyer.surnombre() as f32 / foyer.places.max(1) as f32;
    r.risque_fond
        + r.risque_corps * corps
        + r.risque_eaux_usees * sans_egout as f32
        + c.risque_entassement * serres.min(c.entassement)
}

/// Ce qui manque à un colon, ou à son logement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Manque {
    Repas,
    Eau,
    Remede,
    Vetements,
    Couverture,
    /// Le bois d'une heure, pour tout le logement.
    Bois,
}

/// Un besoin, demandé à la mairie de la commune.
#[derive(Debug, Clone, Copy)]
struct Besoin {
    commune: u32,
    manque: Manque,
    ressource: IdRessource,
    quantite: f32,
    /// Les plus pressés sont servis d'abord.
    urgence: f32,
    cle: Cle,
    /// Rang du colon dans son logement.
    rang: usize,
}

impl Besoin {
    /// C'est de l'eau, et sa soif est telle qu'il en boira de non potable.
    fn toute_eau(&self, r: &ReglesSante) -> bool {
        self.manque == Manque::Eau && self.urgence > r.seuil_besoins
    }
}

/// Besoins des logements examinés à ce tick : posés par [`examiner`], servis par [`recevoir`].
#[derive(Resource, Debug, Default)]
pub(super) struct Besoins(Vec<Besoin>);

/// Examine les logements dont c'est le tour, puis demande à chaque mairie ce qui leur manque.
pub(super) fn examiner(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    (meteo, horloge, corps): (Res<Meteo>, Res<Horloge>, Res<Corps>),
    (mairies, courant, recensement): (Res<Mairies>, Courant, Res<Recensement>),
    mut colonies: ResMut<Colonies>,
    mut besoins: ResMut<Besoins>,
    (mut demandes, mut deuil): (MessageWriter<Demande>, Morts),
) {
    let t = tick.0;
    let tour = (t % PERIODE) as usize;
    if colonies.phases[tour].is_empty() {
        return;
    }
    let (Some(r), Some(c)) = (catalogue.sante(), catalogue.colons()) else { return };
    let e = Examen { r, c, t, graine: scenario.0.as_ref().map_or(0, |s| s.graine) };
    let ciel = Ciel::new(t, &horloge, &meteo);
    let mut endeuilles: Vec<Cle> = Vec::new();
    let Colonies { phases, tiles, .. } = &mut *colonies;
    for (&cle, dossier) in &mut phases[tour] {
        let Some(foyer) = tiles.get_mut(&cle.0).and_then(|h| h.foyers.get_mut(&cle.1)) else { continue };
        let porte = Pos { tile: cle.0, local: foyer.porte };
        let temps = ciel.meteo(porte);
        let eau = courant.eau(foyer.commune);
        let sans_egout = if eau { 0 } else { recensement.sans_egout(porte) };
        let m = Milieu {
            froid: froid_brut(r, temps),
            chaleur: chaleur_brute(r, temps),
            risque: risque(r, c, foyer, corps.alentour(porte, PORTEE_CORPS) as f32, sans_egout),
            chauffe: dossier.chauffe,
            eau,
        };
        let avant = dossier.colons.len();
        dossier.colons.retain_mut(|x| x.vivre(&e, &m));
        let morts = avant - dossier.colons.len();
        if morts > 0 {
            deuil.mourir(porte, morts);
            endeuilles.push(cle);
        }
        [foyer.malades, foyer.travaillent] = dossier.bilan(t);
        foyer.hygiene = Hygiene {
            eaux_usees: !eau,
            eau_douteuse: dossier.colons.iter().any(|x| x.eau_douteuse),
            entasses: foyer.surnombre() > 0,
        };
        manquer(&e, (cle, foyer.commune), dossier, m.froid > 0.0, &mut besoins.0);
    }
    for cle in endeuilles {
        colonies.recompter(cle, t);
    }
    // À part, et d'abord : ce que boivent ceux qui prendront n'importe quelle eau.
    let mut totaux: BTreeMap<(u32, IdRessource, bool), f32> = BTreeMap::new();
    for b in &besoins.0 {
        *totaux.entry((b.commune, b.ressource, !b.toute_eau(r))).or_insert(0.0) += b.quantite;
    }
    demandes.write_batch(totaux.into_iter().filter_map(|((commune, ressource, difficiles), quantite)| {
        let (demandeur, pos) = (Demandeur::Commune(commune), *mairies.0.get(&commune)?);
        let secours = (!difficiles).then_some(r.eau_douteuse);
        Some(Demande { demandeur, pos, ressource, secours, quantite, portee: 0.0 })
    }));
}

/// Ajoute à `besoins` ce qui manque à un logement et à ses colons ; `froid` : il fait froid dehors.
fn manquer(e: &Examen, (cle, commune): (Cle, u32), d: &Dossier, froid: bool, besoins: &mut Vec<Besoin>) {
    let (r, c) = (e.r, e.c);
    let mut ajouter = |rang: usize, manque: Manque, ressource: IdRessource, quantite: f32, urgence: f32| {
        if quantite > 0.0 {
            besoins.push(Besoin { commune, manque, ressource, quantite, urgence, cle, rang });
        }
    };
    for (k, x) in d.colons.iter().enumerate() {
        if x.faim > r.seuil_vivres {
            ajouter(k, Manque::Repas, c.vivres, c.repas, x.faim);
        }
        if x.soif > r.seuil_vivres {
            ajouter(k, Manque::Eau, r.eau, r.eau_par_prise, x.soif);
        }
        if x.malade == Some(0) {
            ajouter(k, Manque::Remede, r.medicaments, r.medicaments_maladie, x.faim.max(x.soif));
        }
        if froid && x.equipement & VETEMENTS == 0 {
            ajouter(k, Manque::Vetements, r.vetements, 1.0, 0.0);
        }
        if froid && x.equipement & COUVERTURE == 0 {
            ajouter(k, Manque::Couverture, r.couvertures, 1.0, 0.0);
        }
    }
    if froid && d.chauffe <= e.t && !d.colons.is_empty() {
        ajouter(0, Manque::Bois, r.bois, r.bois_par_heure * d.colons.len() as f32, 0.0);
    }
}

/// Partage ce que les mairies ont donné à ce tick, les plus pressés d'abord ; note les communes où l'on
/// manque encore de vivres ou d'eau.
pub(super) fn recevoir(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    mut livraisons: MessageReader<Livraison>,
    mut besoins: ResMut<Besoins>,
    mut colonies: ResMut<Colonies>,
) {
    let mut recus: BTreeMap<(u32, IdRessource), f32> = BTreeMap::new();
    for l in livraisons.read() {
        if let Demandeur::Commune(commune) = l.demandeur {
            *recus.entry((commune, l.ressource)).or_insert(0.0) += l.quantite;
        }
    }
    if besoins.0.is_empty() {
        return;
    }
    let mut liste = std::mem::take(&mut besoins.0);
    let Some(r) = catalogue.sante() else { return };
    liste.sort_by(|a, b| b.urgence.total_cmp(&a.urgence).then(a.cle.cmp(&b.cle)).then(a.rang.cmp(&b.rang)));
    let colonies = &mut *colonies;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut prendre = |commune: u32, ressource: IdRessource, quantite: f32| {
        let reste = recus.entry((commune, ressource)).or_insert(0.0);
        let pris = reste.min(quantite);
        *reste -= pris;
        pris
    };
    for b in liste {
        let pris = prendre(b.commune, b.ressource, b.quantite);
        let part = pris / b.quantite;
        let Some(d) = colonies.phases[phase(b.cle)].get_mut(&b.cle) else { continue };
        if b.manque == Manque::Bois {
            if pris > 0.0 {
                d.chauffe = chauffe_jusqua(r, tick.0, pris / d.colons.len().max(1) as f32);
            }
            continue;
        }
        let Some(x) = d.colons.get_mut(b.rang) else { continue };
        let entier = part > PRESQUE;
        let penurie = match b.manque {
            // Un repas à moitié servi apaise la moitié de la faim.
            Manque::Repas => {
                x.faim *= 1.0 - part;
                x.faim > r.seuil_besoins
            }
            Manque::Eau => {
                x.soif *= 1.0 - part;
                let douteuse = if b.toute_eau(r) { prendre(b.commune, r.eau_douteuse, b.quantite - pris) } else { 0.0 };
                if pris + douteuse > 0.0 {
                    x.eau_douteuse = douteuse > 0.0;
                }
                if douteuse > 0.0 && boire(r, &mut x.soif, douteuse, tirage(graine, x.numero, tick.0, EAU)) {
                    x.malade.get_or_insert(0);
                }
                x.soif > r.seuil_besoins
            }
            Manque::Remede if entier => {
                x.malade = Some(tick.0 + ticks_de(r.duree_guerison));
                false
            }
            Manque::Vetements if entier => {
                x.equipement |= VETEMENTS;
                false
            }
            Manque::Couverture if entier => {
                x.equipement |= COUVERTURE;
                false
            }
            Manque::Remede | Manque::Vetements | Manque::Couverture | Manque::Bois => false,
        };
        if penurie && let Some(ou) = colonies.porte(b.cle) {
            colonies.penuries.insert(b.commune, (tick.0, ou));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regles() -> (ReglesSante, ReglesColons) {
        let uni = IdRessource(0);
        let r = ReglesSante {
            faim_par_heure: 0.02,
            soif_par_heure: 0.05,
            soif_chaleur: 0.0,
            seuil_vivres: 0.5,
            seuil_besoins: 0.7,
            maladie_par_heure: 0.0,
            protection_abri: 0.5,
            protection_chauffage: 1.0,
            usure_vetements_par_heure: 0.0,
            ..ReglesSante::uniformes(uni, 0.5)
        };
        let c = ReglesColons {
            vivres: uni,
            repas: 2.0,
            surface: 35.0,
            rayon: 1000.0,
            debit: 20.0,
            marche: 1.0,
            detour: 1.0,
            privation: 20.0,
            secours: 40.0,
            preavis: 0.0,
            entassement: 3.0,
            risque_entassement: 0.5,
            alerte_malades: 0.1,
            embauche: 3000.0,
            novice: 0.5,
            plein_emploi: 4.0,
            journee: None,
        };
        (r, c)
    }

    const DEHORS: Milieu = Milieu { froid: 0.0, chaleur: 0.0, risque: 1.0, chauffe: 0, eau: false };

    #[test]
    fn les_jauges_ne_dependent_pas_du_decoupage() {
        let (r, c) = regles();
        let vie = |pas: u64| {
            let mut x = Colon::neuf(7, 0);
            for k in 1..=secondes(7200) / pas {
                assert!(x.vivre(&Examen { r: &r, c: &c, t: k * pas, graine: 1 }, &DEHORS));
            }
            x
        };
        let (fin, gros) = (vie(secondes(10)), vie(secondes(3600)));
        assert_eq!(fin.maj, gros.maj);
        assert!((fin.faim - gros.faim).abs() < 1e-3 && (gros.faim - 0.04).abs() < 1e-4);
        assert!((fin.soif - gros.soif).abs() < 1e-3 && (gros.soif - 0.1).abs() < 1e-4);
    }

    #[test]
    fn l_eau_du_robinet_eteint_la_soif() {
        let (r, c) = regles();
        let mut x = Colon { soif: 0.9, ..Colon::neuf(7, 0) };
        let e = Examen { r: &r, c: &c, t: secondes(3600), graine: 1 };
        assert!(x.vivre(&e, &Milieu { eau: true, ..DEHORS }));
        assert_eq!(x.soif, 0.0);
        assert!(x.faim > 0.0, "elle ne nourrit pas");
    }

    #[test]
    fn la_privation_ne_pese_que_passe_le_seuil() {
        let (r, c) = regles();
        assert_eq!([0.0, 0.5, 0.7].map(|m| privation(&r, &c, m)), [1.0; 3]);
        assert!((privation(&r, &c, 1.0) - 21.0).abs() < 1e-3);
    }

    #[test]
    fn un_logement_plein_ou_sans_egout_rend_malade() {
        let (r, c) = regles();
        let r = ReglesSante { risque_fond: 0.1, risque_corps: 0.01, risque_eaux_usees: 0.001, ..r };
        let logement = super::super::Logement {
            cle: (beta1_common::geo::TileId { ix: 146, iy: 6837 }, 3),
            porte: [0.0; 2],
            commune: 1,
            places: 4,
        };
        let r_de = |presents, corps, sans_egout| {
            let x = risque(&r, &c, &Foyer { presents, ..Foyer::neuf(&logement) }, corps, sans_egout);
            (x * 1000.0).round() / 1000.0
        };
        assert_eq!(r_de(4, 0.0, 0), 0.1, "à l'aise");
        assert_eq!(r_de(4, 5.0, 200), 0.35, "des corps, et les eaux usées de deux cents voisins");
        assert_eq!(r_de(8, 0.0, 0), 0.6, "deux par place");
        assert_eq!(r_de(100, 0.0, 0), 1.6, "au-delà de ce qu'on s'y serre, rien de plus");
    }

    #[test]
    fn un_malade_affame_meurt_plus_vite() {
        let (mut r, c) = regles();
        r.mortalite_par_heure = 0.02;
        let survivants = |faim: f32| {
            let vit = |n: u32| {
                let mut x = Colon { faim, malade: Some(0), ..Colon::neuf(n, 0) };
                x.vivre(&Examen { r: &r, c: &c, t: secondes(3600), graine: 3 }, &DEHORS)
            };
            (0..1000).filter(|&n| vit(n)).count()
        };
        let (repu, affame) = (survivants(0.0), survivants(1.0));
        assert!((950..1000).contains(&repu), "{repu}");
        assert!((500..660).contains(&affame), "{affame}");
    }
}
