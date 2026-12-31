//! Vue des unités au sol et des itinéraires ([`VueUnites`]), tenue **par différences** : d'un
//! passage de l'état au suivant, seules les unités dont quelque chose a changé sont revues, les
//! autres gardent leur vue d'avant. Comme un cache invalidé par événement : le système ne tourne
//! qu'aux ticks de l'état, et la détection de changement de Bevy lui dit ce qui a changé depuis le
//! passage précédent.
//!
//! Une unité est revue quand :
//! - elle n'était pas dans la vue (débarquée, posée, nouvelle) ;
//! - l'un des composants lus a changé (position, ordre, intention, morsure, feu, carburant,
//!   passagers, trajet, santé) ;
//! - l'un de ses composants facultatifs est apparu ou a disparu : un retrait ne laisse pas de
//!   marque de changement, d'où le masque de présence gardé avec la vue ;
//! - son tir a changé (le feu n'est pas marqué changé quand seule sa recherche de cible avance,
//!   [`Feu::recherche_seule`]) : seuls ses coups, ses munitions et sa tourelle sont alors revus,
//!   et à chaque passage pour une unité qui tirait au précédent ([`U_TIRE`] tient au tick du
//!   dernier coup) ;
//! - c'est un véhicule dont la barre de vie ou l'attelage n'est plus celui de sa vue, un mécanicien qui prend ou quitte un
//!   travail.
//!
//! Une unité sortie de la requête (morte, embarquée) sort de la vue. Son itinéraire n'est revu que
//! si son ordre, son trajet ou sa santé ont changé. La vue et les itinéraires sont partagés avec
//! l'instantané (`Arc`) : ils ne sont copiés que quand ils changent, et la vue n'est refaite (triée
//! par numéro) que quand une unité arrive ou part.

use std::sync::Arc;

use bevy::ecs::query::QueryItem;
use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{ARMES_VUES, EtatVehicule, Tache, U_EN_MARCHE, U_MORDUE, U_TIRE, UniteVue, cap_octet};

use super::super::Itineraires;
use super::super::itineraires::{Cache, ItineraireInst};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::mecaniciens::Mecaniciens;
use crate::navigation::RouteMer;
use crate::navires::traversee::Traversee;
use crate::navires::{Navire, OrdreNavire, but_de_route};
use crate::sante::Sante;
use crate::unites::{
    Attelages, Binomes, Etape, EtapeCorps, Feu, Intention, Mobile, Mordue, Motorises, Ordre, SansConducteur, Trajet,
    Unite,
};
use crate::vehicules::{Avaries, Carburant, Passagers};

/// Unités au sol, numéros croissants, et itinéraires des unités et des navires.
#[derive(Resource, Debug, Default)]
pub struct VueUnites {
    /// Unités.
    unites: Arc<Vec<UniteVue>>,
    /// Itinéraires.
    itineraires: Arc<Itineraires>,
    /// Composants facultatifs présents ([`presence`]) de chaque unité de `unites`, même ordre.
    presences: Vec<u8>,
    /// Place dans `unites` de chaque unité de la requête, dans l'ordre où elle les a rendues au
    /// passage précédent (`usize::MAX` : inconnue). Tant qu'aucune unité n'arrive ni ne part, la
    /// requête les rend dans le même ordre : une lecture vérifie la place, sans la chercher.
    places: Vec<usize>,
    /// Navires dont l'itinéraire est dans `itineraires`, croissants.
    navires: Vec<u32>,
    /// Unités dont la vue a changé au dernier passage, nouvelles comprises.
    revues: usize,
}

impl VueUnites {
    /// Unités au sol, numéros croissants.
    pub fn unites(&self) -> &Arc<Vec<UniteVue>> {
        &self.unites
    }
    /// Itinéraires des unités et des navires.
    pub fn itineraires(&self) -> &Arc<Itineraires> {
        &self.itineraires
    }
    /// Unités dont la vue a changé au dernier passage, nouvelles comprises.
    pub fn revues(&self) -> usize {
        self.revues
    }
}

/// Ce que la vue lit d'une unité au sol, avec les marques de changement (en clair dans la
/// signature de [`voir_unites`], que lit l'outil d'analyse).
type Lue = (
    &'static Unite,
    Ref<'static, Mobile>,
    Ref<'static, Ordre>,
    Ref<'static, Intention>,
    Option<Ref<'static, Mordue>>,
    Option<Ref<'static, Feu>>,
    Option<(Ref<'static, Carburant>, Ref<'static, Passagers>)>,
    Ref<'static, Trajet>,
    Option<Ref<'static, Sante>>,
);

/// Composants facultatifs présents : un bit chacun.
const MORDUE: u8 = 1;
const FEU: u8 = 2;
const VEHICULE: u8 = 4;
const SANTE: u8 = 8;

/// Masque des composants facultatifs présents.
fn presence(mordue: bool, feu: bool, vehicule: bool, sante: bool) -> u8 {
    [(mordue, MORDUE), (feu, FEU), (vehicule, VEHICULE), (sante, SANTE)]
        .into_iter()
        .filter(|x| x.0)
        .fold(0, |m, x| m | x.1)
}

/// Une unité, telle que la vue la lit.
struct Lecture<'a> {
    unite: &'a Unite,
    mobile: &'a Mobile,
    ordre: &'a Ordre,
    intention: &'a Intention,
    mordue: bool,
    feu: Option<&'a Feu>,
    vehicule: Option<(&'a Carburant, &'a Passagers)>,
    sante: Option<&'a Sante>,
}

/// Ce que la vue d'une unité lit hors d'elle-même.
struct Contexte<'a> {
    catalogue: &'a Catalogue,
    avaries: &'a Avaries,
    attelages: &'a Attelages,
    sans_conducteur: &'a SansConducteur,
    motorises: &'a Motorises,
    binomes: &'a Binomes,
    mecaniciens: &'a Mecaniciens,
    /// Les avaries, les attelages, les conducteurs ou ceux qu'on attend ont changé depuis le passage précédent.
    vehicules_changes: bool,
    tick: u64,
}

impl Contexte<'_> {
    /// La barre de vie, l'attelage ou l'attente du véhicule `numero` n'est plus celui de sa vue (`v`, `tache`).
    fn a_change(&self, numero: u32, v: &EtatVehicule, tache: Tache) -> bool {
        self.vehicules_changes
            && ((tache == Tache::AttendrePassagers) != self.motorises.attend(numero)
                || v.perte != self.avaries.perte(numero)
                || v.attelage != self.attelages.etat(numero)
                || v.sans_conducteur != self.sans_conducteur.0.contains(&numero))
    }

    /// Ce que fait l'unité `numero`, dont la tâche était `avant` et l'ordre n'a pas changé : un mécanicien qui tient sa
    /// position se met au travail, ou le quitte.
    fn tache(&self, numero: u32, avant: Tache) -> Tache {
        match avant {
            Tache::Tenir | Tache::Reparer if self.mecaniciens.au_travail.contains_key(&numero) => Tache::Reparer,
            Tache::Reparer => Tache::Tenir,
            _ => avant,
        }
    }
}

/// Unités au sol et itinéraires, par différences avec le passage précédent.
#[allow(clippy::type_complexity)]
pub(super) fn voir_unites(
    tick: Res<Tick>,
    (catalogue, avaries, mecaniciens): (Res<Catalogue>, Res<Avaries>, Res<Mecaniciens>),
    (attelages, sans_conducteur, motorises, binomes): (
        Res<Attelages>,
        Res<SansConducteur>,
        Res<Motorises>,
        Res<Binomes>,
    ),
    unites: Query<(
        &Unite,
        Ref<Mobile>,
        Ref<Ordre>,
        Ref<Intention>,
        Option<Ref<Mordue>>,
        Option<Ref<Feu>>,
        Option<(Ref<Carburant>, Ref<Passagers>)>,
        Ref<Trajet>,
        Option<Ref<Sante>>,
    )>,
    routes_mer: Query<(&Navire, Ref<OrdreNavire>, Ref<Traversee>, Ref<RouteMer>)>,
    mut cache: Local<Cache>,
    mut vue: ResMut<VueUnites>,
) {
    let vue = &mut *vue;
    let c = Contexte {
        catalogue: &catalogue,
        avaries: &avaries,
        attelages: &attelages,
        sans_conducteur: &sans_conducteur,
        motorises: &motorises,
        binomes: &binomes,
        mecaniciens: &mecaniciens,
        vehicules_changes: avaries.is_changed()
            || attelages.is_changed()
            || sans_conducteur.is_changed()
            || motorises.is_changed(),
        tick: tick.0,
    };
    let mut changees: Vec<Changee> = Vec::new();
    // Unités de la vue précédente encore dans la requête, à leur place.
    let mut restees = vec![false; vue.unites.len()];
    let mut chemins: Vec<(u32, ItineraireInst)> = Vec::new();
    let capacite = vue.places.len();
    let avant = std::mem::replace(&mut vue.places, Vec::with_capacity(capacite));
    for (i, x) in unites.iter().enumerate() {
        let n = x.0.numero;
        let place = avant
            .get(i)
            .copied()
            .filter(|&k| vue.unites.get(k).is_some_and(|v| v.numero == n))
            .or_else(|| vue.unites.binary_search_by_key(&n, |v| v.numero).ok());
        vue.places.push(place.unwrap_or(usize::MAX));
        let ancienne = place.map(|k| (vue.unites[k], vue.presences[k]));
        let (w, pres, chemin) = revoir(&c, &x, ancienne);
        if let Some(k) = place {
            restees[k] = true;
        }
        if ancienne != Some((w, pres)) {
            changees.push(Changee { place, vue: w, presence: pres });
        }
        if let Some(but) = chemin {
            let it = cache.itineraire(n, but, &x.7);
            if vue.itineraires.get(&n) != Some(&it) {
                chemins.push((n, it));
            }
        }
    }
    let mut parties: Vec<u32> = vue.unites.iter().zip(&restees).filter(|x| !*x.1).map(|x| x.0.numero).collect();
    vue.revues = changees.iter().filter(|x| x.place.is_none_or(|k| vue.unites[k] != x.vue)).count();
    appliquer(vue, changees, &restees);
    // Routes des navires, montrées comme les itinéraires des unités.
    let mut navires: Vec<u32> = Vec::with_capacity(routes_mer.iter().len());
    for (n, o, traversee, route) in &routes_mer {
        navires.push(n.numero);
        let change = o.is_changed() || traversee.is_changed() || route.is_changed();
        if change || vue.navires.binary_search(&n.numero).is_err() {
            let but = but_de_route(&o, &traversee, &route.0);
            let it = cache.itineraire(n.numero, but, &route.0);
            if vue.itineraires.get(&n.numero) != Some(&it) {
                chemins.push((n.numero, it));
            }
        }
    }
    navires.sort_unstable();
    parties.extend(sorties(vue.navires.iter().copied(), navires.iter().copied()));
    if !chemins.is_empty() || !parties.is_empty() {
        let it = Arc::make_mut(&mut vue.itineraires);
        for n in parties {
            it.remove(&n);
            cache.oublier(n);
        }
        it.extend(chemins);
    }
    vue.navires = navires;
}

/// Une unité dont la vue ou le masque de présence a changé à ce passage.
struct Changee {
    /// Sa place dans la vue précédente ; `None` si elle n'y était pas.
    place: Option<usize>,
    vue: UniteVue,
    presence: u8,
}

/// Porte les changements dans la vue ; `restees` : unités de la vue précédente encore là. Mêmes
/// unités qu'au passage précédent : chacune prend sa place, et la vue n'est copiée (`Arc` partagé
/// avec l'instantané) que si l'une a changé. Sinon, elle est refaite, numéros croissants.
fn appliquer(vue: &mut VueUnites, changees: Vec<Changee>, restees: &[bool]) {
    if changees.iter().all(|x| x.place.is_some()) && restees.iter().all(|&r| r) {
        if changees.iter().any(|x| x.place.is_some_and(|k| vue.unites[k] != x.vue)) {
            let unites = Arc::make_mut(&mut vue.unites);
            for x in &changees {
                if let Some(k) = x.place {
                    unites[k] = x.vue;
                }
            }
        }
        for x in changees {
            if let Some(k) = x.place {
                vue.presences[k] = x.presence;
            }
        }
        return;
    }
    // Les places changent : elles seront cherchées au passage suivant.
    vue.places.clear();
    let mut toutes: Vec<(UniteVue, u8)> = vue.unites.iter().copied().zip(vue.presences.iter().copied()).collect();
    let mut arrivees = Vec::new();
    for x in changees {
        match x.place {
            Some(k) => toutes[k] = (x.vue, x.presence),
            None => arrivees.push((x.vue, x.presence)),
        }
    }
    let mut toutes: Vec<_> =
        toutes.into_iter().zip(restees).filter_map(|(x, &r)| r.then_some(x)).chain(arrivees).collect();
    toutes.sort_unstable_by_key(|x| x.0.numero);
    vue.unites = Arc::new(toutes.iter().map(|x| x.0).collect());
    vue.presences = toutes.into_iter().map(|x| x.1).collect();
}

/// Vue d'une unité à ce passage, d'après celle du précédent (`ancienne`, avec son masque de
/// présence) ; rend aussi son masque de présence, et son but quand son itinéraire est à revoir.
fn revoir(
    c: &Contexte,
    x: &QueryItem<'_, '_, Lue>,
    ancienne: Option<(UniteVue, u8)>,
) -> (UniteVue, u8, Option<Option<Pos>>) {
    let (u, m, o, i, mordue, feu, vehicule, trajet, sante) = x;
    let pres = presence(mordue.is_some(), feu.is_some(), vehicule.is_some(), sante.is_some());
    let autre = m.is_changed()
        || i.is_changed()
        || o.is_changed()
        || trajet.is_changed()
        || mordue.as_ref().is_some_and(|x| x.is_changed())
        || vehicule.as_ref().is_some_and(|(c, p)| c.is_changed() || p.is_changed());
    if let Some((v, p)) = ancienne
        && !autre
        && p == pres
        && !v.vehicule.is_some_and(|e| c.a_change(u.numero, &e, v.tache))
    {
        // Seuls le feu et la santé ont pu changer, ce que font ceux d'une unité qui tire à chaque
        // coup et d'une personne à chaque seconde (faim, soif, fatigue) : seul ce que la vue en
        // montre est revu.
        let mut w = v;
        w.secondee = c.binomes.0.contains_key(&u.numero);
        w.tache = c.tache(u.numero, v.tache);
        if feu.as_ref().is_some_and(|x| x.is_changed()) || v.drapeaux & U_TIRE != 0 {
            w = avec_tir(w, c.catalogue, c.tick, u, feu.as_deref());
        }
        let mut chemin = None;
        if let Some(s) = sante.as_ref().filter(|s| s.is_changed()) {
            w.sante = Some(s.vue(&crate::sante::plein(c.catalogue.unite(u.genre))));
            w.but = crate::unites::but_voulu(o, Some(s));
            chemin = (w.but != v.but).then_some(w.but);
        }
        return (w, pres, chemin);
    }
    let but = crate::unites::but_voulu(o, sante.as_deref());
    let lue = Lecture {
        unite: u,
        mobile: m,
        ordre: o,
        intention: i,
        mordue: mordue.is_some(),
        feu: feu.as_deref(),
        vehicule: vehicule.as_ref().map(|(c, p)| (&**c, &**p)),
        sante: sante.as_deref(),
    };
    let w = unite_vue(c, &lue, but);
    let chemin = (ancienne.is_none_or(|a| a.0.but != but) || o.is_changed() || trajet.is_changed()).then_some(but);
    (w, pres, chemin)
}

/// Numéros de `avant` absents de `apres` (deux suites croissantes).
fn sorties(avant: impl Iterator<Item = u32>, apres: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut apres = apres.peekable();
    let mut parties = Vec::new();
    for n in avant {
        while apres.next_if(|&m| m < n).is_some() {}
        if apres.next_if_eq(&n).is_none() {
            parties.push(n);
        }
    }
    parties
}

/// Ce que la vue montre du tir d'une unité : tire-t-elle (un coup depuis le passage précédent),
/// munitions de chaque arme en 1/255 de sa dotation, cap de sa tourelle si elle en a une.
fn tir(catalogue: &Catalogue, tick: u64, u: &Unite, feu: Option<&Feu>) -> (bool, [Option<u8>; ARMES_VUES], Option<u8>) {
    let ty = catalogue.unite(u.genre);
    let tire = feu.is_some_and(|f| f.armes.iter().any(|a| a.dernier + 2 > tick && a.total > 0));
    let mut munitions = [None; ARMES_VUES];
    if let (Some(f), Some(ty)) = (feu, ty) {
        for ((m, d), a) in munitions.iter_mut().zip(&ty.armes).zip(&f.armes) {
            let part = if d.total() > 0 { a.restant() as f32 / d.total() as f32 } else { 0.0 };
            *m = Some((part * 255.0).round().clamp(0.0, 255.0) as u8);
        }
    }
    let tourelle = feu
        .filter(|_| ty.and_then(|t| t.vehicule.as_ref()).is_some_and(|v| v.vitesse_tourelle > 0.0))
        .map(|f| cap_octet(f.tourelle));
    (tire, munitions, tourelle)
}

/// `v` avec le tir revu ([`tir`]), le reste inchangé.
fn avec_tir(mut v: UniteVue, catalogue: &Catalogue, tick: u64, u: &Unite, feu: Option<&Feu>) -> UniteVue {
    let (tire, munitions, tourelle) = tir(catalogue, tick, u, feu);
    v.drapeaux = (v.drapeaux & !U_TIRE) | if tire { U_TIRE } else { 0 };
    v.munitions = munitions;
    v.tourelle = tourelle;
    v
}

/// Ce que fait une unité qui suit l'ordre `o`, à l'étape où elle en est.
fn tache(o: &Ordre) -> Tache {
    match o {
        Ordre::Tenir => Tache::Tenir,
        Ordre::Rejoindre { .. } => Tache::Rejoindre,
        Ordre::Embarquer { .. } => Tache::Embarquer,
        Ordre::Rembarquer { .. } => Tache::Rembarquer,
        Ordre::Entrer { .. } => Tache::Entrer,
        Ordre::Batir { .. } => Tache::Batir,
        Ordre::Charger { etape: Etape::VersA | Etape::Chargement, .. } => Tache::Charger,
        Ordre::Charger { .. } | Ordre::Decharger { .. } => Tache::Livrer,
        Ordre::Decontaminer { .. } => Tache::Decontaminer,
        Ordre::MissionDeFeu { .. } => Tache::MissionDeFeu,
        Ordre::TraiterCorps { etape: EtapeCorps::Porte, .. } => Tache::PorterCorps,
        Ordre::TraiterCorps { .. } => Tache::TraiterCorps,
        Ordre::Approvisionner { .. } => Tache::Approvisionner,
        Ordre::Ravitailler { .. } => Tache::Ravitailler,
        Ordre::Emballer { .. } => Tache::Emballer,
        Ordre::Transvaser { .. } => Tache::Transvaser,
        Ordre::Eteindre { .. } => Tache::Eteindre,
        Ordre::Instruire { .. } => Tache::Instruire,
        Ordre::Depanner { .. } => Tache::Depanner,
        Ordre::RemettreEnRoute { .. } => Tache::RemettreEnRoute,
        Ordre::Poster { .. } => Tache::Poster,
        Ordre::SeRavitailler { .. } => Tache::SeRavitailler,
    }
}

/// Une unité au sol telle que le client la voit, qui veut aller à `but`.
fn unite_vue(c: &Contexte, x: &Lecture, but: Option<Pos>) -> UniteVue {
    let (u, m, i, catalogue) = (x.unite, x.mobile, x.intention, c.catalogue);
    let (tire, munitions, tourelle) = tir(catalogue, c.tick, u, x.feu);
    let mut drapeaux = 0;
    if x.mordue {
        drapeaux |= U_MORDUE;
    }
    if i.vitesse != [0.0; 2] {
        drapeaux |= U_EN_MARCHE;
    }
    if tire {
        drapeaux |= U_TIRE;
    }
    let vehicule = x.vehicule.map(|(carburant, p)| {
        let plein = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()).map_or(1.0, |v| v.reservoir);
        EtatVehicule {
            carburant: (carburant.litres / plein * 255.0).round().clamp(0.0, 255.0) as u8,
            passagers: p.liste.len().min(255) as u8,
            perte: c.avaries.perte(u.numero),
            attelage: c.attelages.etat(u.numero),
            sans_conducteur: c.sans_conducteur.0.contains(&u.numero),
        }
    });
    UniteVue {
        numero: u.numero,
        genre: u.genre.0,
        pos: m.pos,
        cap: cap_octet(m.cap),
        drapeaux,
        tache: if c.motorises.attend(u.numero) { Tache::AttendrePassagers } else { c.tache(u.numero, tache(x.ordre)) },
        but,
        vehicule,
        munitions,
        secondee: c.binomes.0.contains_key(&u.numero),
        tourelle,
        sante: x.sante.map(|s| s.vue(&crate::sante::plein(catalogue.unite(u.genre)))),
    }
}

/// Vue des unités et des itinéraires recalculée en entier, chaque unité et chaque navire revus,
/// comme avant la vue par différences : sa référence (essais). Le cache des itinéraires simplifiés,
/// `cache`, est gardé d'un passage à l'autre par l'appelant, comme par la vue.
pub fn vue_complete(world: &mut World, cache: &mut Cache) -> (Vec<UniteVue>, Itineraires) {
    let mut q = world.query::<(
        &Unite,
        &Mobile,
        &Ordre,
        &Intention,
        Option<&Mordue>,
        Option<&Feu>,
        Option<(&Carburant, &Passagers)>,
        &Trajet,
        Option<&Sante>,
    )>();
    let mut qn = world.query::<(&Navire, &OrdreNavire, &Traversee, &RouteMer)>();
    let c = Contexte {
        catalogue: world.resource::<Catalogue>(),
        avaries: world.resource::<Avaries>(),
        attelages: world.resource::<Attelages>(),
        sans_conducteur: world.resource::<SansConducteur>(),
        motorises: world.resource::<Motorises>(),
        binomes: world.resource::<Binomes>(),
        mecaniciens: world.resource::<Mecaniciens>(),
        vehicules_changes: true,
        tick: world.resource::<Tick>().0,
    };
    let mut chemins = Itineraires::new();
    let mut vues = Vec::new();
    for (unite, mobile, o, intention, mordue, feu, vehicule, trajet, sante) in q.iter(world) {
        let but = crate::unites::but_voulu(o, sante);
        let x = Lecture { unite, mobile, ordre: o, intention, mordue: mordue.is_some(), feu, vehicule, sante };
        vues.push(unite_vue(&c, &x, but));
        chemins.insert(unite.numero, cache.itineraire(unite.numero, but, trajet));
    }
    vues.sort_unstable_by_key(|u| u.numero);
    for (n, o, traversee, route) in qn.iter(world) {
        let but = but_de_route(o, traversee, &route.0);
        chemins.insert(n.numero, cache.itineraire(n.numero, but, &route.0));
    }
    cache.garder(&chemins);
    (vues, chemins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorties_d_une_suite_a_l_autre() {
        let s = |a: &[u32], b: &[u32]| sorties(a.iter().copied(), b.iter().copied());
        assert_eq!(s(&[1, 2, 3, 5, 8], &[2, 3, 4, 8, 9]), [1, 5]);
        assert_eq!(s(&[], &[1]), [] as [u32; 0]);
        assert_eq!(s(&[1, 2], &[]), [1, 2]);
        assert_eq!(s(&[4], &[1, 2, 3, 4]), [] as [u32; 0]);
    }

    #[test]
    fn celui_qui_porte_un_corps_se_voit() {
        let ordre = |etape| Ordre::TraiterCorps { site: 1, etape, but: None, depuis: 0 };
        assert_eq!(tache(&ordre(EtapeCorps::Cherche)), Tache::TraiterCorps);
        assert_eq!(tache(&ordre(EtapeCorps::Porte)), Tache::PorterCorps);
        assert_eq!(tache(&ordre(EtapeCorps::Collecte)), Tache::TraiterCorps, "un camion");
    }

    #[test]
    fn presence_un_bit_par_composant() {
        assert_eq!(presence(false, false, false, false), 0);
        assert_eq!(presence(true, true, true, true), MORDUE | FEU | VEHICULE | SANTE);
        assert_eq!(presence(false, true, false, true) ^ presence(false, true, false, false), SANTE);
    }
}
