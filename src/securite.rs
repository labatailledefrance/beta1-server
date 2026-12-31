//! Sécurité des zones reprises (G-06) : les formations qui ont l'ordre de **sécuriser** une commune
//! ([`Consigne::Securiser`]).
//!
//! L'état désiré est « plus un zombie dans la commune ». Comme une boucle de réconciliation, une fois par
//! seconde, on compare à ce qui y est, et chaque **équipe** (un groupe, avec ce qui est sous lui) reçoit au besoin
//! un ordre ordinaire :
//!
//! - **Aller** au zombie le plus proche d'elle, à portée de tir de ses armes ; deux équipes ne prennent pas le même
//!   endroit tant qu'il y en a d'autres. Là, elle s'arrête et tire ; un zombie qui l'a vue vient à elle, elle l'attend
//!   de plus loin. S'il ne tombe pas (un mur entre eux), elle va jusqu'à lui ; si elle n'avance plus, elle le laisse un
//!   moment.
//! - **Aller voir** une tile inerte dont le compteur dit qu'elle en a : elle s'active à son approche.
//! - **Se tenir près de la mairie** quand il n'y en a plus, ou qu'elle n'a plus de munitions : le dépôt de la
//!   mairie, s'il en a, la réapprovisionne. Les états-majors des sections et au-dessus y restent.
//!
//! Une équipe **laisse une horde** trop nombreuse pour elle ([`PAR_COMBATTANT`]) : sécuriser, c'est achever
//! une zone reprise, pas prendre une ville. S'il ne reste que des hordes, une alerte le dit ([`Gardes::hordes`]) ; quand
//! la commune n'a plus de zombie, une autre ([`Gardes::sures`]).
//!
//! L'ordre est celui des formations de l'organigramme ([`crate::commandement`]) : rien n'est retenu ici de qui le suit,
//! on le relit chaque seconde. Un renfort rattaché s'y met donc, et une unité qui reçoit un autre ordre en sort.
//!
//! La commune est celle du point désigné, jugée une fois : sa case si la tile est active, sinon la commune où vivent le
//! plus d'habitants de la tile.

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::Echelon;
use beta1_common::formation::{NORD, dispositif};
use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::Consigne;

use crate::app::{Phase, Tick, a_son_tour, secondes};
use crate::catalogue::{Catalogue, IdUnite};
use crate::commandement::{self, Decomposition, Organigramme};
use crate::controle::{CommunesJeu, Controle};
use crate::etat::Inscrire;
use crate::horaire;
use crate::paquets::parcourir;
use crate::tiles::{TileActive, TilesActives, autour};
use crate::unites::combat::Feu;
use crate::unites::{Mobile, OrdreJoueur, ReceptionOrdres, Unite};
use crate::zombies::batiments::ZombiesDedans;
use crate::zombies::rangees::Rangees;
use crate::zombies::{Etat, Stocks, Zombies};

/// Période des choix (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Une équipe s'arrête pour tirer à cette part de la portée de ses armes.
const PART_DE_PORTEE: f32 = 0.6;
/// Bornes de cette distance pour un zombie qui erre (m) : à bout portant, on se fait mordre ; de trop loin, un mur les
/// sépare.
const APPROCHE: [f32; 2] = [15.0, 60.0];
/// Zombies autour d'une cible, au plus, par combattant qui a des munitions.
pub const PAR_COMBATTANT: usize = 5;
/// Côté des carrés où l'on compte les zombies d'une horde (m) : ceux d'un carré et de ses huit voisins.
const CARRE: f32 = 50.0;
/// Deux équipes ne prennent pas des cibles plus proches que cela l'une de l'autre (m).
const ECART_CIBLES: f32 = 60.0;
/// Une équipe change de cible pour une autre au moins deux fois plus proche.
const CHANGER: f32 = 0.5;
/// La cible a bougé de plus que cela : l'équipe est renvoyée où elle est (m).
const DERIVE: f32 = 15.0;
/// Entre deux ordres à une équipe dont la cible bouge.
const ENTRE_ORDRES: u64 = secondes(5);
/// Une équipe qui n'a pas bougé d'autant (m) en [`PATIENCE`] n'avance plus.
const PROGRES: f32 = 5.0;
/// Patience d'une équipe : arrêtée devant une cible qui ne tombe pas, ou en chemin sans avancer.
const PATIENCE: u64 = secondes(30);
/// Temps pendant lequel on laisse une cible que l'on n'atteint pas, ou une horde trop forte.
pub const LAISSER: u64 = secondes(600);
/// Une commune redevenue sûre ne se redit pas avant ce délai.
const REDIRE: u64 = secondes(600);
/// Écart entre les équipes au repos, autour de la mairie (m).
const ECART_REPOS: f32 = 30.0;

/// Ce qu'une équipe a pour cible.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cible {
    /// Où.
    pos: Pos,
    /// Le zombie ; `None` : une tile inerte à aller voir, ou un bâtiment où il y en a.
    zombie: Option<u32>,
    /// Il chasse, au lieu d'errer : il vient.
    vient: bool,
}

impl Cible {
    /// La même cible, qui a pu bouger.
    fn meme(&self, autre: &Cible) -> bool {
        match (self.zombie, autre.zombie) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.pos == autre.pos,
            _ => false,
        }
    }
}

crate::etat::format::sauver_struct!(Cible { pos, zombie, vient });

/// Où en est une équipe.
#[derive(Debug, Clone, PartialEq)]
struct Equipe {
    /// Code de la commune qu'elle sécurise.
    commune: u32,
    /// Sa cible ; `None` : elle se tient près de la mairie.
    cible: Option<Cible>,
    /// Point où elle a été envoyée ; `None` : on lui a dit de s'arrêter là où elle est.
    but: Option<Pos>,
    /// Tick de cet ordre.
    ordre: u64,
    /// Où elle était la dernière fois qu'on l'a vue avancer, ou changer de cible.
    place: Option<Pos>,
    /// Tick où on l'a vue avancer.
    progres: u64,
    /// Elle va jusqu'à sa cible, sans s'arrêter à portée de tir.
    au_contact: bool,
    /// Unités au sol quand elle a reçu son ordre : un renfort le recevra aussi.
    effectif: u16,
}

crate::etat::format::sauver_struct!(Equipe { commune, cible, but, ordre, place, progres, au_contact, effectif });

/// Une commune que l'on sécurise.
#[derive(Debug, Clone, PartialEq, Default)]
struct Garde {
    /// Les points désignés par les ordres.
    points: Vec<Pos>,
    /// Sa mairie, sinon une de ses tiles : où l'on se tient quand il n'y a rien à faire.
    ancre: Option<Pos>,
    /// Elle n'avait plus un zombie, la dernière seconde.
    propre: bool,
    /// Tick où l'on a dit qu'elle est sûre.
    sure: Option<u64>,
    /// La horde la plus proche de la mairie, quand il ne reste que des hordes trop fortes.
    horde: Option<Pos>,
    /// Zombies que l'on laisse, jusqu'à ce tick.
    laisses: BTreeMap<u32, u64>,
    /// Tiles que l'on ne va plus voir, jusqu'à ce tick : horde trop forte, ou zombies hors d'atteinte.
    evitees: BTreeMap<TileId, u64>,
}

crate::etat::format::sauver_struct!(Garde { points, ancre, propre, sure, horde, laisses, evitees });

/// Les communes que l'on sécurise, par code, et les équipes qui y sont, par numéro de formation.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Gardes {
    communes: BTreeMap<u32, Garde>,
    equipes: BTreeMap<u32, Equipe>,
}

crate::etat::format::sauver_struct!(Gardes { communes, equipes });

impl Gardes {
    /// Communes devenues sûres il y a moins de `duree` ticks : code, mairie.
    pub fn sures(&self, tick: u64, duree: u64) -> impl Iterator<Item = (u32, Pos)> {
        let recentes = move |g: &Garde| g.sure.is_some_and(|t| t <= tick && t + duree > tick);
        self.communes.iter().filter(move |(_, g)| recentes(g)).filter_map(|(&c, g)| Some((c, g.ancre?)))
    }

    /// Communes où il ne reste que des hordes trop fortes : code, horde la plus proche de la mairie.
    pub fn hordes(&self) -> impl Iterator<Item = (u32, Pos)> {
        self.communes.iter().filter_map(|(&c, g)| Some((c, g.horde?)))
    }
}

/// Plugin de la sécurité des zones reprises.
pub struct SecuritePlugin;

impl Plugin for SecuritePlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Gardes>("securite");
        app.init_resource::<Gardes>().add_systems(
            FixedUpdate,
            securiser
                .in_set(Phase::Entrees)
                .in_set(ReceptionOrdres)
                .in_set(Decomposition)
                .after(commandement::Reception),
        );
    }
}

/// Un zombie que l'on voit.
struct Vu {
    /// Son identifiant.
    id: u32,
    pos: Pos,
    /// Il n'erre plus : il a vu ou entendu quelqu'un.
    vient: bool,
    /// Zombies autour de lui, lui compris.
    horde: usize,
}

/// Les zombies d'une commune, cette seconde.
#[derive(Default)]
struct Presents {
    /// Un par un, dans les tiles actives.
    vus: Vec<Vu>,
    /// Endroits où il y en a, sans savoir où au juste : tiles inertes, bâtiments, tiles qui se peuplent.
    ailleurs: Vec<Pos>,
}

/// Carré de [`CARRE`] m de `p`.
fn carre(p: Pos) -> (i32, i32) {
    let par_tile = (TILE_SIZE / CARRE) as i32;
    let k = |x: f32| ((x + 500.0) / CARRE).floor() as i32;
    (p.tile.ix * par_tile + k(p.local[0]), p.tile.iy * par_tile + k(p.local[1]))
}

impl Presents {
    fn vide(&self) -> bool {
        self.vus.is_empty() && self.ailleurs.is_empty()
    }

    /// Compte la horde de chacun : ceux de son carré et des huit voisins.
    fn compter(&mut self) {
        let mut carres: BTreeMap<(i32, i32), usize> = BTreeMap::new();
        for x in &self.vus {
            let (i, j) = carre(x.pos);
            for k in (i - 1..=i + 1).flat_map(|a| (j - 1..=j + 1).map(move |b| (a, b))) {
                *carres.entry(k).or_default() += 1;
            }
        }
        for x in &mut self.vus {
            x.horde = carres.get(&carre(x.pos)).copied().unwrap_or(0);
        }
    }
}

/// Le monde, tel qu'il faut le lire pour savoir où sont les zombies d'une commune.
#[derive(SystemParam)]
struct Zone<'w, 's> {
    controle: Res<'w, Controle>,
    actives: Res<'w, TilesActives>,
    tiles: Query<'w, 's, (&'static TileActive, &'static Zombies)>,
    stocks: Res<'w, Stocks>,
    rangees: Res<'w, Rangees>,
    dedans: Res<'w, ZombiesDedans>,
}

impl Zone<'_, '_> {
    /// Code de la commune de `p`.
    fn commune(&self, c: &CommunesJeu, p: Pos) -> Option<u32> {
        let active = self.actives.0.get(&p.tile).and_then(|&e| self.tiles.get(e).ok());
        match active.and_then(|(t, _)| t.terrain.communes.as_ref()) {
            Some(x) => x.code_en(p.local),
            None => c.principale(p.tile).map(|k| c.codes[k]),
        }
    }

    /// Zombies de la commune `code`, dans ses tiles et celles qui les bordent.
    fn zombies(&self, c: &CommunesJeu, code: u32, tiles: &[TileId]) -> Presents {
        let mut v = Presents::default();
        for &t in tiles {
            let centre = Pos { tile: t, local: [0.0; 2] };
            let Some((active, z)) = self.actives.0.get(&t).and_then(|&e| self.tiles.get(e).ok()) else {
                if c.inertes(t, code, &self.stocks, &self.rangees) > 0 {
                    v.ailleurs.push(centre);
                }
                continue;
            };
            let Some(com) = active.terrain.communes.as_ref() else { continue };
            for x in z.liste.iter().filter(|x| com.code_en(x.local) == Some(code)) {
                v.vus.push(Vu {
                    id: x.id,
                    pos: Pos { tile: t, local: x.local },
                    vient: x.etat != Etat::Errance,
                    horde: 0,
                });
            }
            // Sans place ou pas encore placés, ils comptent dans la première commune de la tile (C-02).
            if z.total() as usize > z.liste.len() && com.fragments.first().is_some_and(|f| f.code == code) {
                v.ailleurs.push(centre);
            }
            let entres = self.dedans.0.range((t, 0)..=(t, u64::MAX)).filter(|(_, l)| !l.is_empty());
            let portes = entres.filter_map(|(&(_, b), _)| active.terrain.batiment(b).map(|b| b.porte));
            let ici = portes.filter(|&p| com.code_en(p) == Some(code));
            v.ailleurs.extend(ici.map(|local| Pos { tile: t, local }));
        }
        v.compter();
        v
    }
}

/// Une équipe, telle qu'elle est cette seconde.
struct Troupe {
    /// Numéro de sa formation.
    formation: u32,
    /// Ses unités, numéros croissants.
    unites: Vec<u32>,
    /// Milieu de celles qui sont au sol.
    milieu: Pos,
    /// Combien le sont.
    au_sol: u16,
    /// Unités qui ont de quoi tirer ; 0 pour un état-major : il reste à la mairie.
    combattants: usize,
    /// Distance à laquelle elle s'arrête pour tirer (m) : sur un zombie qui erre, sur un qui vient.
    approche: [f32; 2],
}

impl Troupe {
    /// Horde la plus nombreuse qu'elle attaque.
    fn limite(&self) -> usize {
        self.combattants * PAR_COMBATTANT
    }
}

/// Une unité, vue de sa formation.
type Soldat = (&'static Unite, Option<&'static Mobile>, Option<&'static Feu>);

/// Portées d'une unité (m) sur un zombie qui erre, et sur un qui vient : celles de son arme de tir direct qui porte le
/// plus loin, parmi celles dont les munitions ne sont pas sous le seuil d'alerte. `None` : elle n'est pas en état de se
/// battre.
fn portees(catalogue: &Catalogue, genre: IdUnite, feu: Option<&Feu>) -> Option<[f32; 2]> {
    let t = catalogue.unite(genre)?;
    let armes = t.armes.iter().zip(&feu?.armes).filter(|(d, _)| !d.a_passer);
    let assez = armes.filter(|(d, e)| e.restant() > 0 && e.restant() as f32 >= t.seuil_alerte * d.total() as f32);
    let chargees = assez.filter_map(|(d, _)| catalogue.arme(d.arme));
    let directes = chargees.filter(|a| a.indirect.is_none() && a.portee_errants > 0.0);
    directes.map(|a| [a.portee_errants, a.portee]).max_by(|a, b| a[0].total_cmp(&b[0]))
}

/// Milieu de positions ; `None` s'il n'y en a pas.
fn milieu(positions: &[Pos]) -> Option<Pos> {
    let &premiere = positions.first()?;
    let n = positions.len() as f32;
    let somme = positions.iter().map(|&p| premiere.vector_to(p)).fold([0.0f32; 2], |s, v| [s[0] + v[0], s[1] + v[1]]);
    Some(premiere.offset([somme[0] / n, somme[1] / n]))
}

/// Les équipes qui ont l'ordre de sécuriser, avec le point désigné, par numéro de formation. Une équipe est un groupe
/// avec ce qui est sous lui, ou le commandement d'une formation plus grande.
fn troupes(o: &Organigramme, catalogue: &Catalogue, unites: &Query<Soldat>) -> Vec<(Pos, Troupe)> {
    let ordres: Vec<(u32, Pos)> = o
        .formations
        .iter()
        .filter(|(_, f)| !f.dissoute)
        .filter_map(|(&n, f)| match f.consigne {
            Consigne::Securiser { zone } => Some((n, zone)),
            _ => None,
        })
        .collect();
    if ordres.is_empty() {
        return Vec::new();
    }
    // Elles seules, et ce qui est sous elles : pas toute l'armée.
    let mut formations = BTreeSet::new();
    let mut pile: Vec<u32> = ordres.iter().map(|x| x.0).collect();
    while let Some(n) = pile.pop() {
        if formations.insert(n)
            && let Some(f) = o.formations.get(&n)
        {
            pile.extend(&f.subordonnees);
        }
    }
    let siennes = parcourir(unites, |x| formations.contains(&x.0.formation).then_some(x));
    let (membres, positions) = commandement::effectifs(siennes.iter().map(|&(u, m, _)| (u, m)));
    let armees: BTreeMap<u32, [f32; 2]> =
        siennes.iter().filter_map(|&(u, _, f)| Some((u.numero, portees(catalogue, u.genre, f)?))).collect();
    let petit = |n: u32| o.formations.get(&n).is_some_and(|f| f.echelon <= Echelon::Groupe);
    let mut v = Vec::new();
    for (n, zone) in ordres {
        let f = &o.formations[&n];
        // Elle est de l'équipe de sa formation supérieure.
        if !f.propre && f.parent.is_some_and(petit) {
            continue;
        }
        let mut siennes = if petit(n) { o.obeissantes(n, &membres) } else { o.directs(n, &membres) };
        siennes.sort_unstable();
        let au_sol: Vec<Pos> = siennes.iter().filter_map(|u| positions.get(u).copied()).collect();
        let Some(milieu) = milieu(&au_sol) else { continue };
        let tireurs: Vec<[f32; 2]> =
            siennes.iter().filter_map(|u| armees.get(u).copied()).filter(|_| petit(n)).collect();
        // Que chacun puisse tirer : la plus courte des portées.
        let courte = |k: usize| tireurs.iter().map(|x| x[k]).fold(f32::INFINITY, f32::min) * PART_DE_PORTEE;
        let errant = courte(0).clamp(APPROCHE[0], APPROCHE[1]);
        let troupe = Troupe {
            formation: n,
            milieu,
            au_sol: au_sol.len().min(usize::from(u16::MAX)) as u16,
            combattants: tireurs.len(),
            approche: [errant, courte(1).max(errant)],
            unites: siennes,
        };
        v.push((zone, troupe));
    }
    v
}

/// Les cibles les plus proches d'une équipe, avec leur distance : loin de celles des autres, puis à défaut.
#[derive(Default)]
struct Proches {
    libre: Option<(f32, Cible)>,
    prise: Option<(f32, Cible)>,
}

impl Proches {
    fn parmi(cibles: impl Iterator<Item = Cible>, de: Pos, prises: &[Pos]) -> Proches {
        let mut v = Proches::default();
        for c in cibles {
            let d = de.distance(c.pos);
            if v.libre.is_some_and(|x| x.0 <= d) {
                continue;
            }
            if libre(&c, prises) {
                v.libre = Some((d, c));
            } else if v.prise.is_none_or(|x| d < x.0) {
                v.prise = Some((d, c));
            }
        }
        v
    }
}

/// Aucune autre équipe n'est sur cette cible.
fn libre(c: &Cible, prises: &[Pos]) -> bool {
    prises.iter().all(|p| p.distance(c.pos) > ECART_CIBLES)
}

impl Garde {
    /// Cible de l'équipe `t` : la plus proche d'elle, loin de celles des autres (`prises`) s'il y en a ; on ne va voir
    /// ailleurs que si l'on ne voit personne. Elle garde la sienne (`avant`) tant qu'aucune n'est bien plus près.
    fn choisir(&self, t: &Troupe, z: &Presents, prises: &[Pos], avant: Option<Cible>) -> Option<Cible> {
        let limite = t.limite();
        if limite == 0 {
            return None;
        }
        let attaquable = |x: &&Vu| x.horde <= limite && !self.laisses.contains_key(&x.id);
        let vus = || z.vus.iter().filter(attaquable).map(|x| Cible { pos: x.pos, zombie: Some(x.id), vient: x.vient });
        let a_voir = || z.ailleurs.iter().filter(|p| !self.evitees.contains_key(&p.tile));
        let ailleurs = || a_voir().map(|&pos| Cible { pos, zombie: None, vient: false });
        let (ici, loin) = (Proches::parmi(vus(), t.milieu, prises), Proches::parmi(ailleurs(), t.milieu, prises));
        let (d, meilleure) = ici.libre.or(loin.libre).or(ici.prise).or(loin.prise)?;
        let sienne = avant.and_then(|a| vus().chain(ailleurs()).find(|c| c.meme(&a)));
        let gardee = sienne.filter(|s| {
            let aussi_bonne =
                libre(s, prises) >= libre(&meilleure, prises) && s.zombie.is_some() >= meilleure.zombie.is_some();
            aussi_bonne && t.milieu.distance(s.pos) * CHANGER <= d
        });
        Some(gardee.unwrap_or(meilleure))
    }

    /// Ce que l'on ne laisse plus.
    fn oublier(&mut self, tick: u64) {
        self.laisses.retain(|_, jusqu_a| *jusqu_a > tick);
        self.evitees.retain(|_, jusqu_a| *jusqu_a > tick);
    }

    /// Bilan de la seconde : la commune est-elle sûre, ne reste-t-il que des hordes ? `limite` : la plus grande horde
    /// qu'une de ses équipes attaque ; `occupees` : une équipe au moins a une cible.
    fn bilan(&mut self, tick: u64, z: &Presents, limite: usize, occupees: bool) {
        if z.vide() && !self.propre && self.sure.is_none_or(|t| tick - t >= REDIRE) {
            self.sure = Some(tick);
        }
        self.propre = z.vide();
        // Sans munitions, tout serait une horde : elles en cherchent d'abord.
        let fortes: Vec<Pos> = z.vus.iter().filter(|x| limite > 0 && x.horde > limite).map(|x| x.pos).collect();
        // Rendormie, sa tile ne se retourne pas voir aussitôt.
        self.evitees.extend(fortes.iter().map(|p| (p.tile, tick + LAISSER)));
        self.horde = match self.ancre.filter(|_| !occupees) {
            None => None,
            Some(a) => {
                let proche = fortes.into_iter().min_by(|p, q| a.distance(*p).total_cmp(&a.distance(*q)));
                // Vue tout à l'heure, elle est encore dans une tile rendormie.
                proche.or(self.horde.filter(|p| z.ailleurs.iter().any(|x| x.tile == p.tile)))
            }
        };
    }
}

impl Equipe {
    fn neuve(commune: u32, tick: u64) -> Equipe {
        Equipe {
            commune,
            cible: None,
            but: None,
            ordre: tick,
            place: None,
            progres: tick,
            au_contact: false,
            effectif: 0,
        }
    }

    /// Prend `cible`. Arrêtée à portée d'une cible qui ne tombe pas, elle ira jusqu'à elle ; rend `true` si elle
    /// renonce à la sienne, qu'elle n'atteint pas.
    fn viser(&mut self, cible: Option<Cible>, milieu: Pos, tick: u64) -> bool {
        let meme = self.cible.zip(cible).is_some_and(|(a, b)| a.meme(&b));
        self.cible = cible;
        self.au_contact &= meme;
        let avance = self.place.is_none_or(|p| p.distance(milieu) > PROGRES);
        if !meme || avance {
            (self.place, self.progres) = (Some(milieu), tick);
            return false;
        }
        if tick - self.progres < PATIENCE {
            return false;
        }
        self.progres = tick;
        std::mem::replace(&mut self.au_contact, true)
    }

    /// Ordre à donner à l'équipe, s'il change : aller à sa cible ou à sa place `repos`, ou s'arrêter pour tirer.
    fn ordonner(&mut self, t: &Troupe, repos: Pos, tick: u64) -> Option<Consigne> {
        let but = match self.cible {
            Some(c) if !self.au_contact && t.milieu.distance(c.pos) <= t.approche[usize::from(c.vient)] => None,
            Some(c) => Some(c.pos),
            None => Some(repos),
        };
        let change = match (self.but, but) {
            (None, None) => false,
            (Some(a), Some(b)) => a.distance(b) > DERIVE && tick - self.ordre >= ENTRE_ORDRES,
            _ => true,
        };
        // Neuve, son effectif est nul : elle reçoit son premier ordre.
        if !change && t.au_sol <= self.effectif {
            self.effectif = t.au_sol;
            return None;
        }
        (self.but, self.ordre, self.effectif) = (but, tick, t.au_sol);
        Some(but.map_or(Consigne::Tenir, |but| Consigne::Rejoindre { but }))
    }
}

/// Une fois par seconde, chaque équipe qui sécurise une commune reçoit ce qu'elle a à y faire.
#[allow(clippy::too_many_arguments)]
fn securiser(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    organigramme: Res<Organigramme>,
    unites: Query<Soldat>,
    zone: Zone,
    mut gardes: ResMut<Gardes>,
    mut tiles: Local<BTreeMap<u32, Vec<TileId>>>,
    mut ordres: MessageWriter<OrdreJoueur>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::SECURITE) {
        return;
    }
    let Some(c) = zone.controle.communes.as_deref() else { return };
    let troupes = troupes(&organigramme, &catalogue, &unites);
    if troupes.is_empty() {
        gardes.set_if_neq(Gardes::default());
        return;
    }
    let Gardes { communes, equipes } = &mut *gardes;
    let mut par_commune: BTreeMap<u32, Vec<Troupe>> = BTreeMap::new();
    let mut points: BTreeMap<u32, Vec<Pos>> = BTreeMap::new();
    for (point, t) in troupes {
        let connue = communes.iter().find(|(_, g)| g.points.contains(&point)).map(|(&code, _)| code);
        let Some(code) = connue.or_else(|| zone.commune(c, point)) else { continue };
        let siens = points.entry(code).or_default();
        if !siens.contains(&point) {
            siens.push(point);
        }
        par_commune.entry(code).or_default().push(t);
    }
    communes.retain(|code, _| par_commune.contains_key(code));
    equipes.retain(|n, e| par_commune.get(&e.commune).is_some_and(|l| l.iter().any(|t| t.formation == *n)));
    tiles.retain(|code, _| par_commune.contains_key(code));
    for (code, troupes) in par_commune {
        let g = communes.entry(code).or_default();
        g.points = points.remove(&code).unwrap_or_default();
        g.ancre = c.indice(code).map(|k| c.ancres[k]);
        let Some(ancre) = g.ancre else { continue };
        g.oublier(tick.0);
        let z = zone.zombies(c, code, tiles.entry(code).or_insert_with(|| voisinage(&c.tiles_de(code))));
        let (_, places) = dispositif(ancre, NORD, ECART_REPOS, troupes.len());
        let mut prises: Vec<Pos> = Vec::new();
        for (t, repos) in troupes.iter().zip(places) {
            let e = equipes.entry(t.formation).or_insert_with(|| Equipe::neuve(code, tick.0));
            let cible = g.choisir(t, &z, &prises, e.cible);
            if e.viser(cible, t.milieu, tick.0)
                && let Some(x) = e.cible.take()
            {
                // Hors d'atteinte : on verra plus tard. Une autre cible à la prochaine seconde.
                g.evitees.insert(x.pos.tile, tick.0 + LAISSER);
                g.laisses.extend(x.zombie.map(|id| (id, tick.0 + LAISSER)));
            }
            prises.extend(e.cible.map(|x| x.pos));
            if let Some(consigne) = e.ordonner(t, repos, tick.0) {
                ordres.write(OrdreJoueur { origine: 0, unites: t.unites.clone(), consigne });
            }
        }
        g.bilan(tick.0, &z, troupes.iter().map(Troupe::limite).max().unwrap_or(0), !prises.is_empty());
    }
}

/// Ces tiles et celles qui les bordent, croissantes : un zombie sort des tiles habitées sans quitter la commune.
fn voisinage(tiles: &[TileId]) -> Vec<TileId> {
    tiles.iter().flat_map(|&t| autour(t)).collect::<BTreeSet<_>>().into_iter().collect()
}
