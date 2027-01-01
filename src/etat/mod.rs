//! État du monde (A-12, A-13) : le registre où chaque domaine inscrit ce qu'il simule.
//!
//! Un domaine inscrit chaque donnée de son état **une fois**, dans son plugin, sous un nom :
//!
//! ```ignore
//! app.inscrire_ressource::<Corps>("corps");
//! app.inscrire_entites::<Navire>("navires");
//! app.inscrire_composant::<Navire, Cale>("navires.cale");
//! ```
//!
//! L'instantané ([`crate::sauvegarde`]), la reprise et le hash d'état
//! ([`crate::determinisme`]) en découlent : ce qui est sauvé est haché, et ce qui est haché est
//! repris. C'est l'inverse d'un module central qui connaîtrait tous les domaines : comme des
//! services qui déclarent eux-mêmes ce qu'il faut sauvegarder, au lieu d'un script de
//! sauvegarde à tenir à jour à côté.
//!
//! Une **section** est l'état d'une donnée à un tick : ses octets ([`format::Sauver`]), dans un
//! ordre qui ne dépend ni des threads ni de l'ordre d'itération (entités triées par numéro), et
//! leur empreinte. Les sections sont relevées en parallèle ([`relever`]), puis rangées par nom :
//! l'ordre des plugins n'y change rien.
//!
//! **Messages en transit** : l'état d'un tick comprend les messages que leurs lecteurs ne lisent
//! qu'au tick suivant, parce qu'ils passent avant leurs écrivains. Un domaine les inscrit
//! ([`Inscrire::inscrire_messages`]) ; seuls ceux qui n'ont pas été lus sont relevés, comme une
//! file de messages se sauve avec la base qu'elle alimente.
//!
//! **Reprise** ([`reprendre`]) : les sections de l'instantané sont exactement celles du registre,
//! sinon il est refusé. Elles sont remises par [`Rang`] : les tiles, les entités posées dessus,
//! puis le reste.

pub mod format;
mod section;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use bevy::ecs::component::ComponentId;
use bevy::ecs::message::MessageCursor;
use bevy::ecs::schedule::{LogLevel, ScheduleBuildSettings, ScheduleLabel};
use bevy::ecs::system::{ReadOnlySystem, SystemAccess};
use bevy::prelude::*;

use beta1_common::codec::{Reader, Writer};

pub use format::Sauver;
pub use section::{Morceaux, Section};

/// Ordre de reprise d'une section : chaque rang trouve les précédents en place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rang {
    /// Les tiles actives et leur terrain.
    Tiles,
    /// Les entités numérotées, et ce qu'elles changent au terrain.
    Entites,
    /// Le reste : composants de ces entités, ressources, calculs à relancer.
    Reste,
}

/// Composant d'identité d'une entité de l'état : son numéro la retrouve d'une partie à l'autre.
pub trait Identite: Component + Sauver + Clone {
    /// Numéro, unique parmi les entités qui ont cette identité.
    fn numero(&self) -> u32;
}

/// Tout l'état simulé à un tick : ses sections, par nom.
#[derive(Default)]
pub struct Etat(BTreeMap<Cow<'static, str>, Section>);

impl Etat {
    /// Empreinte de chaque section, dans l'ordre des noms.
    pub fn empreintes(&self) -> impl Iterator<Item = u64> + '_ {
        self.0.values().map(Section::empreinte)
    }

    /// Nombre de sections.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Aucune section.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Valeur de la section `nom`.
    pub fn valeur<T: Sauver>(&self, nom: &str) -> Result<T, String> {
        let s = self.0.get(nom).ok_or_else(|| format!("section « {nom} » absente"))?;
        let octets = s.octets();
        let mut r = Reader::new(&octets);
        let v = lire(&mut r).and_then(|v| r.finish().map(|()| v).map_err(|_| ILLISIBLE.to_owned()));
        v.map_err(|e| format!("section « {nom} » : {e}"))
    }

    /// Écrit la section `nom`, à la place de ce qu'elle contient : pour les migrations.
    pub fn poser<T: Sauver>(&mut self, nom: &'static str, valeur: &T) {
        self.0.insert(nom.into(), Section::de(valeur));
    }

    /// La section `nom` existe.
    pub fn contient(&self, nom: &str) -> bool {
        self.0.contains_key(nom)
    }

    /// Noms des sections qui ne sont pas les mêmes dans `autre`.
    pub fn differences(&self, autre: &Etat) -> Vec<String> {
        let mut noms: Vec<&Cow<'static, str>> = self.0.keys().chain(autre.0.keys()).collect();
        noms.sort_unstable();
        noms.dedup();
        noms.retain(|n| self.0.get(*n).map(Section::octets) != autre.0.get(*n).map(Section::octets));
        noms.into_iter().map(|n| n.to_string()).collect()
    }

    /// Écrit les sections : nom, longueur, octets.
    pub fn ecrire(&self, w: &mut Writer) {
        w.varint(self.0.len() as u64);
        for (nom, s) in &self.0 {
            w.string(nom);
            s.ecrire(w);
        }
    }

    /// Relit ce qu'a écrit [`Etat::ecrire`], sans décoder les sections.
    pub fn lire(r: &mut Reader) -> beta1_common::codec::Result<Etat> {
        let mut etat = Etat::default();
        for _ in 0..r.count()? {
            let nom = r.string()?;
            let n = usize::try_from(r.u64()?).map_err(|_| beta1_common::codec::Invalid)?;
            etat.0.insert(nom.into(), Section::from(r.slice(n)?.to_vec()));
        }
        Ok(etat)
    }
}

impl PartialEq for Etat {
    fn eq(&self, autre: &Etat) -> bool {
        self.differences(autre).is_empty()
    }
}

impl std::fmt::Debug for Etat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.0.iter().map(|(n, s)| (n, s.octets().len()))).finish()
    }
}

const ILLISIBLE: &str = "contenu illisible";

/// Lit une valeur d'une section ; l'erreur se dit en clair.
pub fn lire<T: Sauver>(r: &mut Reader) -> Result<T, String> {
    T::lire(r).map_err(|_| ILLISIBLE.to_owned())
}

/// Systèmes qui relèvent les sections : tous en lecture seule, donc en parallèle.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct Releve;

/// Sections relevées, en attente de [`relever`].
#[derive(Resource, Default)]
struct Relevees(Mutex<Etat>);

type Reprendre = Box<dyn Fn(&mut World, &mut Reader) -> Result<(), String> + Send + Sync>;

/// Ce que les domaines ont inscrit.
#[derive(Resource, Default)]
struct Registre {
    /// Sections : leur rang et comment les reprendre.
    sections: BTreeMap<&'static str, (Rang, Reprendre)>,
    /// Composants et ressources que leurs relevés lisent.
    lus: BTreeSet<ComponentId>,
}

/// Messages `M` qu'un tick laisse au suivant.
#[derive(Resource)]
pub struct EnTransit<M: Message> {
    /// Les messages d'après ce repère n'ont pas été lus.
    repere: MessageCursor<M>,
    /// Ceux d'un instantané, à remettre au premier tick.
    repris: Vec<M>,
}

impl<M: Message> Default for EnTransit<M> {
    fn default() -> Self {
        EnTransit { repere: MessageCursor::default(), repris: Vec::new() }
    }
}

/// Début du tick : les messages d'avant seront lus à ce tick, ceux de l'instantané compris.
fn rouvrir<M: Message>(mut transit: ResMut<EnTransit<M>>, mut messages: ResMut<Messages<M>>) {
    messages.write_batch(std::mem::take(&mut transit.repris));
    transit.repere = messages.get_cursor_current();
}

/// Les messages `M` écrits jusqu'ici sont lus : à ranger juste après leur lecteur, quand des
/// écrivains passent avant lui et d'autres après.
pub fn lus<M: Message>(mut transit: ResMut<EnTransit<M>>, messages: Res<Messages<M>>) {
    transit.repere = messages.get_cursor_current();
}

fn relever_messages<M: Message + Sauver>(transit: Res<EnTransit<M>>, messages: Res<Messages<M>>) -> Section {
    let mut repere = transit.repere.clone();
    let v: Vec<&M> = transit.repris.iter().chain(repere.read(&messages)).collect();
    Section::ecrite(|w| {
        w.varint(v.len() as u64);
        for m in v {
            m.ecrire(w);
        }
    })
}

/// Inscription de l'état d'un domaine, dans son plugin.
pub trait Inscrire {
    /// Une section relevée par le système `releve` et remise par `reprendre`. Le nom commence
    /// par celui du domaine ; deux sections de même nom sont une erreur de programmation.
    fn inscrire<M, S>(
        &mut self,
        nom: &'static str,
        rang: Rang,
        releve: S,
        reprendre: impl Fn(&mut World, &mut Reader) -> Result<(), String> + Send + Sync + 'static,
    ) -> &mut Self
    where
        S: IntoSystem<(), Section, M>,
        S::System: ReadOnlySystem;

    /// Une ressource, remise telle quelle.
    fn inscrire_ressource<R: Resource + Sauver>(&mut self, nom: &'static str) -> &mut Self;

    /// Les entités d'identité `I`.
    fn inscrire_entites<I: Identite>(&mut self, nom: &'static str) -> &mut Self;

    /// Les messages `M` écrits après leurs lecteurs, donc lus au tick suivant. Si certains sont
    /// écrits avant leur lecteur, [`lus`] se range juste après lui.
    fn inscrire_messages<M: Message + Sauver>(&mut self, nom: &'static str) -> &mut Self;

    /// Le composant `C` des entités d'identité `I` qui l'ont.
    fn inscrire_composant<I: Identite, C: Component + Sauver>(&mut self, nom: &'static str) -> &mut Self;
}

impl Inscrire for App {
    fn inscrire<M, S>(
        &mut self,
        nom: &'static str,
        rang: Rang,
        releve: S,
        reprendre: impl Fn(&mut World, &mut Reader) -> Result<(), String> + Send + Sync + 'static,
    ) -> &mut Self
    where
        S: IntoSystem<(), Section, M>,
        S::System: ReadOnlySystem,
    {
        let ranger = move |s: In<Section>, relevees: Res<Relevees>| {
            relevees.0.lock().unwrap_or_else(PoisonError::into_inner).0.insert(nom.into(), s.0);
        };
        self.init_resource::<Relevees>().init_resource::<Registre>();
        let mut releve = IntoSystem::into_system(releve);
        let lus = match releve.initialize(self.world_mut()) {
            SystemAccess::Shared(a) => a.combined_access().reads().as_finite_set().cloned().unwrap_or_default(),
            _ => default(),
        };
        self.add_systems(Releve, releve.pipe(ranger));
        self.edit_schedule(Releve, |s| {
            s.set_build_settings(ScheduleBuildSettings { ambiguity_detection: LogLevel::Error, ..default() });
        });
        let mut registre = self.world_mut().resource_mut::<Registre>();
        registre.lus.extend(lus.iter());
        let avant = registre.sections.insert(nom, (rang, Box::new(reprendre)));
        assert!(avant.is_none(), "état : section « {nom} » inscrite deux fois");
        self
    }

    fn inscrire_ressource<R: Resource + Sauver>(&mut self, nom: &'static str) -> &mut Self {
        self.inscrire(nom, Rang::Reste, |x: Res<R>| Section::de(&*x), reprendre_ressource::<R>)
    }

    fn inscrire_entites<I: Identite>(&mut self, nom: &'static str) -> &mut Self {
        self.inscrire(nom, Rang::Entites, relever_entites::<I>, |w, r| reprendre_entites::<I>(w, r).map(|_| ()))
    }

    fn inscrire_messages<M: Message + Sauver>(&mut self, nom: &'static str) -> &mut Self {
        self.add_message::<M>().init_resource::<EnTransit<M>>().add_systems(FixedFirst, rouvrir::<M>);
        self.inscrire(nom, Rang::Reste, relever_messages::<M>, |w, r| {
            let repris = lire(r)?;
            w.resource_mut::<EnTransit<M>>().repris = repris;
            Ok(())
        })
    }

    fn inscrire_composant<I: Identite, C: Component + Sauver>(&mut self, nom: &'static str) -> &mut Self {
        self.inscrire(nom, Rang::Reste, relever_composant::<I, C>, reprendre_composant::<I, C>)
    }
}

/// Remet une ressource.
pub fn reprendre_ressource<R: Resource + Sauver>(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let v: R = lire(r)?;
    world.insert_resource(v);
    Ok(())
}

/// Relève les entités d'identité `I`, par numéro.
pub fn relever_entites<I: Identite>(entites: Query<&I>) -> Section {
    par_numero(entites.iter().map(|x| (x.numero(), x)), |(_, x), w| x.ecrire(w))
}

/// Taille moyenne d'un élément écrit (octets), pour les répartir entre les threads.
const OCTETS_PAR_ELEMENT: usize = 128;

/// Écrit des éléments numérotés, par numéro croissant, à plusieurs threads s'ils sont nombreux : les dépôts sont des
/// dizaines de milliers.
fn par_numero<T: Copy + Send>(elements: impl Iterator<Item = (u32, T)>, ecrire: fn(&(u32, T), &mut Writer)) -> Section {
    let mut v: Vec<(u32, T)> = elements.collect();
    v.sort_unstable_by_key(|x| x.0);
    let mut m = Morceaux::default();
    m.liste(v.into_iter(), |_| OCTETS_PAR_ELEMENT, ecrire);
    m.section()
}

/// Remplace les entités d'identité `I` par celles de la section, et les rend, par numéro.
pub fn reprendre_entites<I: Identite>(world: &mut World, r: &mut Reader) -> Result<Vec<I>, String> {
    let v: Vec<I> = lire(r)?;
    let avant: Vec<Entity> = world.query_filtered::<Entity, With<I>>().iter(world).collect();
    for e in avant {
        world.despawn(e);
    }
    for x in &v {
        world.spawn(x.clone());
    }
    Ok(v)
}

fn relever_composant<I: Identite, C: Component + Sauver>(entites: Query<(&I, &C)>) -> Section {
    par_numero(entites.iter().map(|(i, c)| (i.numero(), c)), |(n, c), w| {
        n.ecrire(w);
        c.ecrire(w);
    })
}

fn reprendre_composant<I: Identite, C: Component + Sauver>(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let v: Vec<(u32, C)> = lire(r)?;
    let mut entites = world.query::<(Entity, &I)>();
    let par_numero: BTreeMap<u32, Entity> = entites.iter(world).map(|(e, i)| (i.numero(), e)).collect();
    for (n, c) in v {
        let e = par_numero.get(&n).ok_or_else(|| format!("entité {n} absente"))?;
        world.entity_mut(*e).insert(c);
    }
    Ok(())
}

/// Relève l'état de `world` : toutes les sections inscrites.
pub fn relever(world: &mut World) -> Etat {
    world.run_schedule(Releve);
    std::mem::take(world.resource_mut::<Relevees>().0.get_mut().unwrap_or_else(PoisonError::into_inner))
}

/// Remet dans `world` les sections de `etat`, par rang puis par nom.
pub fn reprendre(world: &mut World, etat: &Etat) -> Result<(), String> {
    world.resource_scope(|world, registre: Mut<Registre>| {
        if let Some(n) = registre.sections.keys().find(|n| !etat.0.contains_key(**n)) {
            return Err(format!("section « {n} » absente de l'instantané"));
        }
        if let Some(n) = etat.0.keys().find(|n| !registre.sections.contains_key(n.as_ref())) {
            return Err(format!("section « {n} » inconnue de ce serveur"));
        }
        let mut ordre: Vec<_> = registre.sections.iter().collect();
        ordre.sort_by_key(|(nom, (rang, _))| (*rang, **nom));
        for (nom, (_, reprendre)) in ordre {
            let octets = etat.0[*nom].octets();
            let mut r = Reader::new(&octets);
            reprendre(world, &mut r)
                .and_then(|()| r.finish().map_err(|_| ILLISIBLE.to_owned()))
                .map_err(|e| format!("section « {nom} » : {e}"))?;
        }
        Ok(())
    })
}

/// Composants et ressources du serveur qu'aucune section ne lit : une entrée, un réglage, une vue
/// du réseau, une donnée recalculée... ou un oubli, que le hash d'état ne verrait pas. Un essai
/// en tient la liste.
pub fn hors_de_l_etat(world: &World) -> Vec<String> {
    let lus = &world.resource::<Registre>().lus;
    let hors = world.components().iter_registered().filter(|(id, _)| !lus.contains(id));
    let mut noms: Vec<String> = hors
        .filter_map(|(_, c)| {
            c.name().to_string().strip_prefix(concat!(env!("CARGO_CRATE_NAME"), "::")).map(str::to_owned)
        })
        .collect();
    noms.sort_unstable();
    noms.dedup();
    noms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Component, Debug, Clone, PartialEq)]
    struct Nom(u32);
    format::sauver_newtype!(Nom);

    impl Identite for Nom {
        fn numero(&self) -> u32 {
            self.0
        }
    }

    #[derive(Component, Debug, Clone, PartialEq)]
    struct Vie(f32);
    format::sauver_newtype!(Vie);

    #[derive(Resource, Debug, Clone, PartialEq, Default)]
    struct Compteur(u64);
    format::sauver_newtype!(Compteur);

    /// Une ressource qui compte les entités déjà reprises quand la sienne l'est.
    #[derive(Resource, Default, Debug, PartialEq)]
    struct Vus(usize);

    fn app() -> App {
        let mut a = App::new();
        a.init_resource::<Compteur>()
            .init_resource::<Vus>()
            // Avant « noms » dans l'alphabet, après par le rang.
            .inscrire(
                "compteur",
                Rang::Reste,
                |c: Res<Compteur>| Section::copie(c.clone(), c.0),
                |w, r| {
                    let n = w.query::<&Nom>().iter(w).count();
                    w.insert_resource(Vus(n));
                    reprendre_ressource::<Compteur>(w, r)
                },
            )
            .inscrire_composant::<Nom, Vie>("noms.vie")
            .inscrire_entites::<Nom>("noms");
        a
    }

    #[test]
    fn releve_triee_reprise_a_l_identique() {
        let mut a = app();
        a.insert_resource(Compteur(7));
        for (n, v) in [(3, Some(0.5)), (1, None), (2, Some(-0.0))] {
            let mut e = a.world_mut().spawn(Nom(n));
            if let Some(v) = v {
                e.insert(Vie(v));
            }
        }
        let etat = relever(a.world_mut());
        assert_eq!(etat.len(), 3);
        assert_eq!(etat.valeur::<Vec<Nom>>("noms"), Ok(vec![Nom(1), Nom(2), Nom(3)]));
        assert!(etat.valeur::<Vec<Nom>>("compteur").is_err() && etat.valeur::<Compteur>("rien").is_err());

        // Relu d'un fichier, remis dans un monde qui a déjà des entités : elles sont remplacées.
        let mut w = Writer::default();
        etat.ecrire(&mut w);
        let relu = Etat::lire(&mut Reader::new(&w.buf)).unwrap();
        assert_eq!(relu, etat);
        let mut b = app();
        b.world_mut().spawn((Nom(9), Vie(9.0)));
        reprendre(b.world_mut(), &relu).unwrap();
        assert_eq!(b.world().resource::<Vus>(), &Vus(3), "les entités avant le reste");
        let repris = relever(b.world_mut());
        assert_eq!(repris.differences(&etat), Vec::<String>::new());
        assert!(repris.empreintes().eq(etat.empreintes()));

        // Un seul bit de différence change l'empreinte et se nomme.
        let mut q = b.world_mut().query::<&mut Vie>();
        q.iter_mut(b.world_mut()).filter(|v| v.0 == 0.0).for_each(|mut v| v.0 = 0.0);
        let autre = relever(b.world_mut());
        assert_eq!(autre.differences(&etat), ["noms.vie"]);
        assert!(!autre.empreintes().eq(etat.empreintes()));
    }

    #[test]
    fn sections_en_trop_ou_manquantes_refusees() {
        let mut a = app();
        let mut etat = relever(a.world_mut());
        let vie = etat.0.remove("noms.vie").unwrap();
        assert_eq!(reprendre(a.world_mut(), &etat), Err("section « noms.vie » absente de l'instantané".into()));
        etat.0.insert("autre".into(), Section::from(Vec::new()));
        etat.0.insert("noms.vie".into(), vie);
        assert_eq!(reprendre(a.world_mut(), &etat), Err("section « autre » inconnue de ce serveur".into()));
        // Une section illisible, ou plus longue que prévu : refusée, sous son nom.
        etat.0.remove("autre");
        etat.0.insert("noms".into(), Section::from(vec![1]));
        assert_eq!(reprendre(a.world_mut(), &etat), Err("section « noms » : contenu illisible".into()));
        etat.0.insert("noms".into(), Section::from(vec![0, 0]));
        assert_eq!(reprendre(a.world_mut(), &etat), Err("section « noms » : contenu illisible".into()));
        // Un composant sans son entité.
        etat.0.insert("noms".into(), Section::from(vec![0]));
        etat.0.insert("noms.vie".into(), Section::de(&vec![(4u32, Vie(1.0))]));
        assert_eq!(reprendre(a.world_mut(), &etat), Err("section « noms.vie » : entité 4 absente".into()));
    }

    #[test]
    fn ce_que_personne_n_inscrit_se_voit() {
        let mut a = app();
        a.world_mut().spawn((Nom(1), Vie(1.0)));
        assert_eq!(hors_de_l_etat(a.world()), ["etat::Registre", "etat::Relevees", "etat::tests::Vus"]);
    }

    #[test]
    #[should_panic(expected = "inscrite deux fois")]
    fn deux_sections_de_meme_nom() {
        app().inscrire_ressource::<Compteur>("compteur");
    }
}
