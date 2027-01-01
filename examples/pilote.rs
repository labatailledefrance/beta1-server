//! Pilote d'essai : joue une suite d'ordres contre un serveur de jeu local (recette de la
//! démo, essais à l'écran sans souris). Il lit ses commandes sur l'entrée standard, une par
//! ligne, les exécute dans l'ordre, et écrit ce qu'il voit sur la sortie standard.
//! Coordonnées en Lambert-93 (m).
//!
//! ```text
//! cargo run --release --example pilote -- ws://127.0.0.1:7425 < commandes
//! ```
//!
//! Commandes (`#` : commentaire) :
//!
//! ```text
//! vue X Y                        centre de la vue (détail des unités à 5 km autour)
//! etat                           ce qui est vu : positions, aéronefs, navires, dépôts…
//! attendre S                     S secondes de jeu
//! jusqua S CONDITION             au plus S secondes de jeu, jusqu'à la condition :
//!     echoue SEL | pose SEL | vole SEL | vide SEL | proche SEL X Y R
//!     | stock DEPOT RESSOURCE QTE | bati TYPE N | sans-plateforme | sans-chantier
//!     | alerte (un chantier bloqué)
//! ordre SEL CONSIGNE             tenir | rejoindre X Y | embarquer SEL | debarquer
//!     | parcourir (une-fois | boucle) X1 Y1 X2 Y2… (points de passage, dans l'ordre)
//!     | feu X Y RAYON COUPS [eclairant] | frapper X1 Y1 X2 Y2 | larguer X1 Y1 X2 Y2 [passagers] | batir X Y
//!     | charger DEPOT RESSOURCE QTE (depot:N | depot=DEPOT | unite:N | X,Y | a-bord) [navette]
//!     | ravitailler UNITE DEPOT | patrouiller X Y RAYON | decontaminer X Y
//!     | traiter X Y (s'affecter à l'incinérateur ou à la fosse commune vus les plus proches du point)
//!     | approvisionner X Y (les chantiers de la zone, véhicules à fret)
//!     | detacher (un groupe ad hoc) | rattacher N (à la formation N)
//!     | depanner SEL (ramener ce véhicule à l'atelier) | deteler
//!     | eteindre X Y (le feu de la zone, unités à lance)
//!     | navette-largage DEPOT (RESSOURCE,… | tout) X1 Y1 X2 Y2 (navette de largage d'un A400M)
//!     | transborder N X Y (navette d'un engin de débarquement, du navire N à la grève, ou d'un hélicoptère, de son pont
//!       à ce point)
//! formation F CONSIGNE          ordre à la formation F (D-01), même CONSIGNE que `ordre`,
//!     | detacher | rattacher N (à la formation N) ; F : numéro, ou `MODELE` (la première
//!     de ce modèle), ou `MODELE#K` (la K-ième)
//! chercher (RESSOURCE | rien)    ce qu'il en reste dans le monde, et où ; redit quand ça change
//! transports (oui | non)         ceux qui attendent un ordre, et les flux ; redits quand ça change
//! organigramme                   formations reçues : place, membres, consigne
//! construire TYPE X Y CAP [NIVEAU]   chantier, cap en degrés (0 = nord, sens horaire)
//! demonter SEL TYPE X Y [annuler]    démonter (ou y renoncer) la construction de ce type la plus
//!                                proche du point, et ce qu'elle porte, par SEL (`-` : aucun)
//! ligne SEL TYPE X Y N CAP [NIVEAU]  N chantiers bout à bout depuis (X, Y) le long de leur
//!                                axe, en un seul ordre, ses bâtisseurs SEL (`-` : aucun)
//! plan SEL ID X Y [TOUR]         le plan ID d'un coup, son pivot en (X, Y), tourné de TOUR degrés
//!                                (sens horaire), ses bâtisseurs SEL (`-` : aucun)
//! capture FICHIER X Y [ECHELLE INCLINAISON CAP [ATTENTE]] [CLE=VALEUR…]
//!                                lance le client (PILOTE_CLIENT) qui capture et quitte ;
//!                                ATTENTE = S[,N,I] : une rafale de N captures tous les I s
//! fin
//! ```
//!
//! SEL : numéros (`12,15`), genre du catalogue (`caesar`), ses n premiers par numéro
//! (`nh90-caiman-tth*2`), ceux à moins de R m d'un point (`fusilier@X,Y,R` ; `*@X,Y,R` :
//! tous), plusieurs reliés par `+`. DEPOT : numéro, ou `RESSOURCE@X,Y,R` (le plus proche du
//! point qui en a).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::BufRead;
use std::net::TcpStream;
use std::time::Duration;

use beta1_common::catalogue::Catalogue;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    AeronefVue, BATIE, ClientMessage, Consigne, ConstructionsTile, DepotVue, Destination, EN_MARCHE, ElementPose,
    FINGERPRINT, FeuTile, FormationVue, Forme, Largage, MAX_ELEMENTS_POSE, MAX_POINTS_PARCOURS, NavireVue, Obus,
    Parcours, Patrouille, PhaseVol, ServerMessage, Sorte, U_EN_MARCHE, U_MORDUE, U_TIRE, UniteVue, ZonePose, de_niveau,
};
use tungstenite::{Message, WebSocket};

type Erreur = Box<dyn std::error::Error>;

/// Pont, munitions et fret d'un aéronef, en mots.
fn etat_aeronef(a: &AeronefVue) -> String {
    let pont = a.pont.map_or(String::new(), |n| format!(", pont du navire #{n}"));
    let fret = a.fret.map_or(String::new(), |f| format!(", fret {:?} ({:?})", f.etape, f.tournee));
    format!("munitions {}{pont}{fret}", a.munitions)
}

/// Position Lambert-93 (m) d'une position de la zone 0.
fn l93(p: Pos) -> (f32, f32) {
    let p = p.normalized();
    (p.tile.ix as f32 * 1000.0 + 500.0 + p.local[0], p.tile.iy as f32 * 1000.0 + 500.0 + p.local[1])
}

/// Position de la zone 0 au point Lambert-93 (m).
fn pos(x: f64, y: f64) -> Pos {
    let (ix, iy) = ((x / 1000.0).floor(), (y / 1000.0).floor());
    Pos::new(ix as i32, iy as i32, (x - ix * 1000.0 - 500.0) as f32, (y - iy * 1000.0 - 500.0) as f32)
}

/// Ordre `Construire` d'une pose d'un seul ordre.
fn pose(elements: Vec<ElementPose>, jeton: u16) -> Result<Consigne, Erreur> {
    let zone = ZonePose::de(&elements).ok_or("aucun élément")?;
    Ok(Consigne::Construire { elements, zone, jeton })
}

/// Ordres `Construire` du plan `id`, le pivot en `pivot`, tourné de `degres` dans le sens horaire :
/// autant qu'il en faut pour tous ses éléments, dans une seule zone.
fn poser_plan(catalogue: &Catalogue, id: &str, pivot: Pos, degres: f64) -> Result<Vec<Consigne>, Erreur> {
    let plan = catalogue.plans().iter().find(|p| p.id == id).ok_or("plan inconnu")?;
    let tour = (-degres / 360.0 * 256.0).round().rem_euclid(256.0) as u8;
    let elements: Vec<ElementPose> = plan
        .poser(pivot, tour)
        .into_iter()
        .map(|(genre, pos, cap, niveau)| ElementPose { construction: genre.0, pos, cap, niveau })
        .collect();
    let zone = ZonePose::de(&elements).ok_or("aucun élément")?;
    let parts = elements.chunks(MAX_ELEMENTS_POSE).zip(2..);
    Ok(parts.map(|(part, jeton)| Consigne::Construire { elements: part.to_vec(), zone, jeton }).collect())
}

fn nombre(s: Option<&str>) -> Result<f64, Erreur> {
    Ok(s.ok_or("argument manquant")?.trim().parse::<f64>()?)
}

/// Ce qu'on sait d'un numéro.
#[derive(Clone, Copy)]
struct Connu {
    sorte: Sorte,
    genre: u16,
    pos: Pos,
}

/// Condition d'attente.
enum Attente {
    Tick(u64),
    Condition { limite: u64, mots: Vec<String> },
}

#[derive(Default)]
struct Monde {
    tick: u64,
    tick0: u64,
    heure0: i64,
    vitesse: u8,
    joueurs: u16,
    /// Cadence du temps annoncée ; 0 : pas encore reçue.
    cadence: u8,
    catalogue: Option<Catalogue>,
    connus: BTreeMap<u32, Connu>,
    unites: Vec<UniteVue>,
    aeronefs: BTreeMap<u32, AeronefVue>,
    navires: BTreeMap<u32, NavireVue>,
    plateformes: usize,
    munitions: usize,
    explosions: usize,
    depots: Vec<DepotVue>,
    constructions: BTreeMap<TileId, ConstructionsTile>,
    feux: BTreeMap<TileId, FeuTile>,
    comptes: BTreeMap<TileId, u8>,
    zombies_vus: u32,
    alertes: BTreeMap<String, usize>,
    /// Actions en cours reçues, en mots.
    actions: Vec<String>,
    /// Vue contrôle : totaux de la partie et état des communes reçus.
    bilan: Option<beta1_common::protocol::Bilan>,
    communes: BTreeMap<u32, beta1_common::protocol::EtatCommune>,
    /// Organigramme (D-01) : formations reçues, dissoutes retirées.
    formations: BTreeMap<u32, FormationVue>,
}

impl Monde {
    fn cat(&self) -> Option<&Catalogue> {
        self.catalogue.as_ref()
    }

    fn nom(&self, sorte: Sorte, genre: u16) -> String {
        let Some(c) = self.cat() else { return format!("{genre}") };
        let c = c.contenu();
        let g = usize::from(genre);
        match sorte {
            Sorte::Unite => c.unites.get(g).map(|t| t.id.clone()),
            Sorte::Aeronef => c.aeronefs.get(g).map(|t| t.id.clone()),
            Sorte::Navire => c.navires.get(g).map(|t| t.id.clone()),
            Sorte::Train => c.trains.get(g).map(|t| t.id.clone()),
        }
        .unwrap_or_else(|| format!("{genre}"))
    }

    fn ressource(&self, id: u16) -> String {
        self.cat()
            .and_then(|c| c.contenu().ressources.get(usize::from(id)))
            .map_or_else(|| format!("{id}"), |r| r.id.clone())
    }

    fn construction(&self, id: u16) -> String {
        self.cat()
            .and_then(|c| c.contenu().constructions.get(usize::from(id)))
            .map_or_else(|| format!("{id}"), |r| r.id.clone())
    }

    /// Heure de Paris (UTC+1 en hiver) du tick courant.
    fn heure(&self) -> String {
        let ms = self.heure0 + (self.tick.saturating_sub(self.tick0) as i64) * 50 + 3_600_000;
        let s = ms.rem_euclid(86_400_000) / 1000;
        format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }

    fn entete(&self) -> String {
        format!("[{} t{}]", self.heure(), self.tick)
    }

    /// Numéros désignés par `sel`.
    fn selection(&self, sel: &str) -> Result<Vec<u32>, Erreur> {
        let mut tous = BTreeSet::new();
        for partie in sel.split('+') {
            if partie.chars().all(|c| c.is_ascii_digit() || c == ',') {
                for n in partie.split(',').filter(|s| !s.is_empty()) {
                    tous.insert(n.parse::<u32>()?);
                }
                continue;
            }
            let (genre, autour) = match partie.split_once('@') {
                Some((g, a)) => {
                    let v: Vec<f64> = a.split(',').map(|x| x.parse()).collect::<Result<_, _>>()?;
                    let [x, y, r] = v[..] else { return Err(format!("@X,Y,R attendu : {partie}").into()) };
                    (g, Some((pos(x, y), r as f32)))
                }
                None => (partie, None),
            };
            let (genre, combien) = match genre.split_once('*') {
                Some((g, n)) if !n.is_empty() => (g, Some(n.parse::<usize>()?)),
                _ => (genre, None),
            };
            let mut trouves: Vec<u32> = self
                .connus
                .iter()
                .filter(|(_, c)| genre == "*" || genre.is_empty() || self.nom(c.sorte, c.genre) == genre)
                .filter(|(_, c)| autour.is_none_or(|(p, r)| c.pos.distance(p) <= r))
                .map(|(n, _)| *n)
                .collect();
            if let Some(n) = combien {
                trouves.truncate(n);
            }
            if trouves.is_empty() {
                return Err(format!("aucune unité pour « {partie} »").into());
            }
            tous.extend(trouves);
        }
        Ok(tous.into_iter().collect())
    }

    fn recevoir(&mut self, m: ServerMessage) {
        match m {
            ServerMessage::Welcome { tick, heure, vitesse, catalogue, .. } => {
                self.tick = tick;
                self.tick0 = tick;
                self.heure0 = heure;
                self.vitesse = vitesse;
                self.catalogue = Catalogue::decode(&catalogue).ok();
                println!("{} connecté, vitesse ×{vitesse}", self.entete());
            }
            ServerMessage::Rejected { reason } => println!("refusé : {reason:?}"),
            ServerMessage::Poches { tick, poches } => {
                self.tick = self.tick.max(tick);
                for (k, p) in poches.iter().enumerate() {
                    println!("{} poche {k} : {:?}, {} survivants", self.entete(), p.etat, p.survivants);
                }
            }
            ServerMessage::Transports { tick, transports: t } => {
                self.tick = self.tick.max(tick);
                println!("{} transports", self.entete());
                for p in &t.parcs {
                    let libres: Vec<u32> = p.libres.iter().map(|l| l.numero).collect();
                    println!("    {:?} {} : {} sur {} attendent {libres:?}", p.moyen, p.genre, p.attente, p.total);
                }
                for f in &t.flux {
                    let suite = if f.permanent { ", sans fin" } else { "" };
                    println!(
                        "    {:?} × {} : {:?} de {:?} vers {:?}{suite}",
                        f.moyen, f.transports, f.porte, f.de, f.vers
                    );
                }
            }
            ServerMessage::Trouvailles { tick, trouvailles: t } => {
                self.tick = self.tick.max(tick);
                println!(
                    "{} {} : {:.0} à prendre, {:.0} enfermé, {} endroits",
                    self.entete(),
                    self.ressource(t.ressource),
                    t.total,
                    t.ferme,
                    t.endroits
                );
                for e in &t.gros {
                    println!("    {:?} : {:.0}{}", e.garde, e.quantite, if e.ferme { " (fermé)" } else { "" });
                }
            }
            ServerMessage::Garnisons { tick, lieux } => {
                self.tick = self.tick.max(tick);
                println!("{} {} lieux gardés", self.entete(), lieux.len());
            }
            ServerMessage::Cales { tick, navires } => {
                self.tick = self.tick.max(tick);
                for n in &navires {
                    let etat = n.liaison.as_ref().map(|l| (l.decharge, l.etat));
                    println!(
                        "{} navire {} : {} ressources à bord, fret {etat:?}, carburant {:?}/255{}, obus {:?}",
                        self.entete(),
                        n.numero,
                        n.lots.len(),
                        n.carburant,
                        if n.attend { " (attend un plein pour traverser)" } else { "" },
                        n.obus
                    );
                }
            }
            ServerMessage::Production { tick, sites } => {
                self.tick = self.tick.max(tick);
                for s in &sites {
                    let part = s.file.first().map_or(0, |t| u32::from(t.avancement) * 100 / 255);
                    println!("{} site {} : {:?}, {part} %, {} lots", self.entete(), s.rang, s.etat, s.lots);
                }
            }
            ServerMessage::Traversees { tick, navires } => {
                self.tick = self.tick.max(tick);
                for x in &navires {
                    let (reste, ou) = (x.apres(0.0), if x.au_large { "en haute mer" } else { "va prendre le large" });
                    let jours = reste.duree / 86_400.0;
                    println!("{} navire {} : {ou}, {} étapes, {jours:.1} j", self.entete(), x.numero, x.etapes.len());
                }
            }
            ServerMessage::Energie { tick, centrales, secours } => {
                self.tick = self.tick.max(tick);
                let en_marche = centrales.iter().filter(|c| **c == EN_MARCHE).count();
                let eteints = secours.iter().filter(|s| !s.groupes).count();
                println!("{} {en_marche} centrales en marche, {eteints} lieux tenus sans courant", self.entete());
            }
            ServerMessage::State { tick, joueurs, cadence } => {
                self.tick = self.tick.max(tick);
                self.joueurs = joueurs;
                if cadence != self.cadence {
                    self.cadence = cadence;
                    println!("{} temps à {cadence} %", self.entete());
                }
            }
            ServerMessage::Positions { tick, positions } => {
                self.tick = self.tick.max(tick);
                let mut connus: BTreeMap<u32, Connu> = positions
                    .iter()
                    .map(|p| (p.numero, Connu { sorte: p.sorte, genre: p.genre, pos: p.pos() }))
                    .collect();
                // Les positions vues de près sont plus précises.
                for (n, c) in connus.iter_mut() {
                    if let Some(v) = self.connus.get(n)
                        && v.pos.distance(c.pos) < 5.0
                    {
                        c.pos = v.pos;
                    }
                }
                self.connus = connus;
            }
            ServerMessage::Unites { tick, unites, aeronefs, navires, explosions, munitions, plateformes, .. } => {
                self.tick = self.tick.max(tick);
                unites.recevoir(&mut self.unites);
                for u in &self.unites {
                    self.connus.insert(u.numero, Connu { sorte: Sorte::Unite, genre: u.genre, pos: u.pos });
                }
                let mut nouveaux = BTreeMap::new();
                let mut vus: Vec<_> = self.aeronefs.values().copied().collect();
                aeronefs.recevoir(&mut vus);
                for a in vus {
                    self.connus.insert(a.numero, Connu { sorte: Sorte::Aeronef, genre: a.genre, pos: a.pos });
                    if let Some(v) = self.aeronefs.get(&a.numero)
                        && v.phase != a.phase
                    {
                        let (x, y) = l93(a.pos);
                        println!(
                            "{} aéronef #{} {} : {:?} → {:?} à ({x:.0}, {y:.0}), passagers {}, emport {}, {}",
                            self.entete(),
                            a.numero,
                            self.nom(Sorte::Aeronef, a.genre),
                            v.phase,
                            a.phase,
                            a.passagers,
                            a.emport,
                            etat_aeronef(&a)
                        );
                    }
                    nouveaux.insert(a.numero, a);
                }
                self.aeronefs = nouveaux;
                let mut nouveaux = BTreeMap::new();
                let mut vus: Vec<_> = self.navires.values().copied().collect();
                navires.recevoir(&mut vus);
                for n in vus {
                    self.connus.insert(n.numero, Connu { sorte: Sorte::Navire, genre: n.genre, pos: n.pos });
                    if let Some(v) = self.navires.get(&n.numero)
                        && (v.echoue != n.echoue || v.unites != n.unites || v.embarcations != n.embarcations)
                    {
                        let (x, y) = l93(n.pos);
                        println!(
                            "{} navire #{} {} : échoué {}, unités {} → {}, embarcations {} → {} à ({x:.0}, {y:.0})",
                            self.entete(),
                            n.numero,
                            self.nom(Sorte::Navire, n.genre),
                            n.echoue,
                            v.unites,
                            n.unites,
                            v.embarcations,
                            n.embarcations
                        );
                    }
                    nouveaux.insert(n.numero, n);
                }
                self.navires = nouveaux;
                if plateformes.len() != self.plateformes {
                    println!("{} plateformes sous voile : {} → {}", self.entete(), self.plateformes, plateformes.len());
                }
                self.plateformes = plateformes.len();
                self.munitions = munitions.len();
                if !explosions.is_empty() {
                    let liste: Vec<String> = explosions
                        .iter()
                        .map(|e| {
                            let (x, y) = l93(e.pos);
                            format!("({x:.0}, {y:.0}){}", if e.incendiaire { " incendiaire" } else { "" })
                        })
                        .collect();
                    println!("{} explosions : {}", self.entete(), liste.join(" "));
                }
                self.explosions += explosions.len();
            }
            ServerMessage::Depots { tick, depots } => {
                self.tick = self.tick.max(tick);
                for d in &depots {
                    let avant = self.depots.iter().find(|a| a.numero == d.numero);
                    if avant.map(|a| &a.stocks) != Some(&d.stocks) {
                        println!("{} dépôt {}", self.entete(), self.depot(d));
                    }
                }
                for a in &self.depots {
                    if !depots.iter().any(|d| d.numero == a.numero) {
                        println!("{} dépôt #{} hors de vue ou disparu", self.entete(), a.numero);
                    }
                }
                self.depots = depots;
            }
            ServerMessage::Constructions { tick, tiles } => {
                self.tick = self.tick.max(tick);
                for t in tiles {
                    for c in &t.liste {
                        let avant =
                            self.constructions.get(&t.tile).and_then(|a| a.liste.iter().find(|x| x.numero == c.numero));
                        let devenue_batie = c.avancement == BATIE && avant.is_none_or(|a| a.avancement != BATIE);
                        let changement = avant.is_none_or(|a| a.drapeaux != c.drapeaux || a.vie.abs_diff(c.vie) >= 16);
                        if (devenue_batie && avant.is_some())
                            || (avant.is_none() && c.avancement != BATIE)
                            || (changement && avant.is_some())
                        {
                            let (x, y) = l93(Pos { tile: t.tile, local: c.local });
                            println!(
                                "{} construction #{} {} à ({x:.0}, {y:.0}) : {}{}",
                                self.entete(),
                                c.numero,
                                self.construction(c.genre),
                                if c.avancement == BATIE {
                                    "bâtie".to_owned()
                                } else {
                                    format!("{} %", u32::from(c.avancement) * 100 / 255)
                                },
                                etat_construction(c)
                            );
                        }
                    }
                    let avant = self.constructions.get(&t.tile).map(|a| a.liste.as_slice()).unwrap_or_default();
                    for c in avant.iter().filter(|a| !t.liste.iter().any(|x| x.numero == a.numero)) {
                        println!(
                            "{} construction #{} {} disparue",
                            self.entete(),
                            c.numero,
                            self.construction(c.genre)
                        );
                    }
                    self.constructions.insert(t.tile, t);
                }
            }
            // Explosions nucléaires et dégâts (P-27) : le pilote ne les suit pas.
            ServerMessage::Nucleaire { .. }
            | ServerMessage::Votes { .. }
            | ServerMessage::AccuseDemande { .. }
            | ServerMessage::Dissuasion(_) => {}
            ServerMessage::Degats { tick, .. }
            | ServerMessage::Coupures { tick, .. }
            | ServerMessage::Habitants { tick, .. }
            | ServerMessage::Passants { tick, .. } => self.tick = self.tick.max(tick),
            ServerMessage::Feux { tick, tiles } => {
                self.tick = self.tick.max(tick);
                for t in tiles {
                    self.feux.insert(t.tile, t);
                }
            }
            ServerMessage::Comptes { tick, tiles } => {
                self.tick = self.tick.max(tick);
                for (t, n) in tiles {
                    self.comptes.insert(t, n);
                }
            }
            ServerMessage::Zombies { tick, total, .. } => {
                self.tick = self.tick.max(tick);
                self.zombies_vus = total;
            }
            ServerMessage::Actions { tick, unites, zones } => {
                self.tick = self.tick.max(tick);
                self.actions = unites.iter().map(|a| format!("#{} {:?} {} %", a.numero, a.genre, a.part)).collect();
                self.actions.extend(zones.iter().map(|z| {
                    let (x, y) = l93(z.pos);
                    format!("({x:.0}, {y:.0}) {:?} {} %", z.genre, z.part)
                }));
            }
            ServerMessage::Alertes { tick, alertes } => {
                self.tick = self.tick.max(tick);
                let mut a = BTreeMap::new();
                for x in alertes {
                    *a.entry(format!("{:?}", x.genre)).or_insert(0) += 1;
                }
                if a != self.alertes {
                    println!("{} alertes : {a:?}", self.entete());
                }
                self.alertes = a;
            }
            ServerMessage::Controle { tick, bilan, communes } => {
                self.tick = self.tick.max(tick);
                self.bilan = Some(bilan);
                for c in communes {
                    self.communes.insert(c.code, c);
                }
            }
            ServerMessage::Organigramme { tick, formations } => {
                self.tick = self.tick.max(tick);
                for f in formations {
                    if f.dissoute {
                        self.formations.remove(&f.numero);
                    } else {
                        self.formations.insert(f.numero, f);
                    }
                }
            }
            ServerMessage::OrdrePerdu { raison } => println!("ordre refusé : {raison:?}"),
            ServerMessage::Liaison { niveau } => println!("{} liaison : {niveau:?}", self.entete()),
            ServerMessage::AccusePose { jeton, elements, refus } => {
                if refus.is_empty() {
                    println!("{} pose {jeton} : {elements} chantiers posés", self.entete());
                } else {
                    println!("{} pose {jeton} : {} sur {elements} refusés : {refus:?}", self.entete(), refus.len());
                }
            }
            ServerMessage::Installations { tick, installations } => {
                self.tick = self.tick.max(tick);
                println!("{} {} constructions sur la carte", self.entete(), installations.len());
            }
            ServerMessage::Pistes { pistes } => {
                println!("{} pistes en service : {}", self.entete(), pistes.len());
            }
            ServerMessage::VolRefuse { aeronef, refus } => println!("aéronef {aeronef} : ordre refusé, {refus:?}"),
            ServerMessage::Paroles { paroles } => {
                paroles.iter().for_each(|p| println!("{} : {} {:?}", p.auteur, p.texte, p.lieu));
            }
            ServerMessage::Groupements { groupements } => {
                for g in &groupements {
                    println!("{} groupement {} « {} » : {} unités", self.entete(), g.numero, g.nom, g.unites.len());
                }
            }
            ServerMessage::Verrous { verrous } => {
                for v in &verrous {
                    println!("{} {:?} à {}, encore {} s", self.entete(), v.cible, v.auteur, v.reste);
                }
            }
            ServerMessage::Epaves { epaves } => {
                for e in &epaves {
                    println!("{} épave de l'aéronef {} ({})", self.entete(), e.numero, e.genre);
                }
            }
            ServerMessage::ConsignesTir { groupes } => {
                for g in &groupes {
                    println!("{} consigne de tir {:?} : {} unités", self.entete(), g.consigne, g.unites.len());
                }
            }
            // Le brouillard de guerre, la prévision et la météo de la carte ne sont que de l'affichage.
            ServerMessage::Actives(_) | ServerMessage::Prevision(_) | ServerMessage::CarteMeteo { .. } => {}
            ServerMessage::Meteo { tick, .. }
            | ServerMessage::Densites { tick, .. }
            | ServerMessage::Corps { tick, .. }
            | ServerMessage::Itineraires { tick, .. }
            | ServerMessage::Cargaisons { tick, .. }
            | ServerMessage::Passagers { tick, .. } => self.tick = self.tick.max(tick),
        }
    }

    /// Formation désignée par son numéro, par `MODELE` (la première de ce modèle) ou par
    /// `MODELE#K` (la K-ième, à partir de 1).
    fn numero_formation(&self, s: &str) -> Result<u32, Erreur> {
        if let Ok(n) = s.parse::<u32>() {
            return Ok(n);
        }
        let (id, k) = s.split_once('#').map_or((s, 1), |(a, b)| (a, b.parse::<usize>().unwrap_or(1)));
        let modele = self.cat().and_then(|c| c.id_formation(id)).ok_or("modèle de formation inconnu")?.0;
        self.formations
            .values()
            .filter(|f| f.modele == Some(modele))
            .nth(k.saturating_sub(1))
            .map(|f| f.numero)
            .ok_or_else(|| format!("aucune formation « {s} » reçue").into())
    }

    /// Affiche l'organigramme reçu, en arbre.
    fn organigramme(&self) {
        fn ligne(m: &Monde, f: &FormationVue, profondeur: usize) {
            let modele = f
                .modele
                .and_then(|x| m.cat().and_then(|c| c.formations().get(usize::from(x))).map(|t| t.id.clone()))
                .unwrap_or_else(|| "ad hoc".into());
            let propre = if f.propre { " (propre)" } else { "" };
            let but = f.but.map(|p| format!(" → {:.0},{:.0}", l93(p).0, l93(p).1)).unwrap_or_default();
            println!(
                "    {}#{} {:?} {modele} n°{} : {} membres, consigne {}{but}{propre}",
                "  ".repeat(profondeur),
                f.numero,
                f.echelon,
                f.ordinal,
                f.membres.len(),
                f.consigne
            );
            for s in m.formations.values().filter(|s| s.parent == Some(f.numero)) {
                ligne(m, s, profondeur + 1);
            }
        }
        println!("{} organigramme : {} formations", self.entete(), self.formations.len());
        for f in self.formations.values().filter(|f| f.parent.is_none_or(|p| !self.formations.contains_key(&p))) {
            ligne(self, f, 0);
        }
    }

    /// Dépôt désigné par son numéro, ou par `RESSOURCE@X,Y,R` : le plus proche du point, à
    /// moins de R m, qui a de cette ressource.
    fn numero_depot(&self, s: &str) -> Result<u32, Erreur> {
        let Some((r, autour)) = s.split_once('@') else { return Ok(s.parse()?) };
        let v: Vec<f64> = autour.split(',').map(|x| x.parse()).collect::<Result<_, _>>()?;
        let [x, y, rayon] = v[..] else { return Err(format!("RESSOURCE@X,Y,R attendu : {s}").into()) };
        let p = pos(x, y);
        self.depots
            .iter()
            .filter(|d| d.pos.distance(p) <= rayon as f32)
            .filter(|d| d.stocks.iter().any(|(id, q)| *q > 0.0 && self.ressource(*id) == r))
            .min_by(|a, b| a.pos.distance(p).total_cmp(&b.pos.distance(p)))
            .map(|d| d.numero)
            .ok_or_else(|| format!("aucun dépôt de {r} près du point").into())
    }

    fn depot(&self, d: &DepotVue) -> String {
        let (x, y) = l93(d.pos);
        let stocks: Vec<String> = d.stocks.iter().map(|(r, q)| format!("{} {q:.0}", self.ressource(*r))).collect();
        format!(
            "#{} ({x:.0}, {y:.0}) r {:.0}{} : {}",
            d.numero,
            d.rayon,
            if d.mairie { " mairie" } else { "" },
            if stocks.is_empty() { "vide".to_owned() } else { stocks.join(", ") }
        )
    }

    fn etat(&self) {
        println!(
            "== {} vitesse ×{}, joueurs {}, {} numéros connus",
            self.entete(),
            self.vitesse,
            self.joueurs,
            self.connus.len()
        );
        let mut par_genre: BTreeMap<String, Vec<(u32, Pos)>> = BTreeMap::new();
        for (n, c) in &self.connus {
            par_genre.entry(self.nom(c.sorte, c.genre)).or_default().push((*n, c.pos));
        }
        for (g, l) in &par_genre {
            let premiers: Vec<String> = l
                .iter()
                .take(8)
                .map(|(n, p)| {
                    let (x, y) = l93(*p);
                    format!("#{n} ({x:.0}, {y:.0})")
                })
                .collect();
            println!("  {g} ×{} : {}{}", l.len(), premiers.join(" "), if l.len() > 8 { " …" } else { "" });
        }
        for a in self.aeronefs.values() {
            let (x, y) = l93(a.pos);
            println!(
                "  aéronef #{} {} {:?} ({x:.0}, {y:.0}) h {} carburant {} passagers {} emport {}{}",
                a.numero,
                self.nom(Sorte::Aeronef, a.genre),
                a.phase,
                a.hauteur,
                a.carburant,
                a.passagers,
                a.emport,
                a.emplacement.map_or(String::new(), |e| format!(" emplacement #{e}")) + ", " + &etat_aeronef(a)
            );
        }
        if !self.actions.is_empty() {
            println!("  actions : {}", self.actions.join(", "));
        }
        for n in self.navires.values() {
            let (x, y) = l93(n.pos);
            println!(
                "  navire #{} {} ({x:.0}, {y:.0}) échoué {} unités {} embarcations {} stocks {} t{}{}",
                n.numero,
                self.nom(Sorte::Navire, n.genre),
                n.echoue,
                n.unites,
                n.embarcations,
                n.tonnes,
                n.navette.map_or(String::new(), |v| format!(" navette #{} {:?}", v.navire, v.etape)),
                n.but.map_or(String::new(), |b| {
                    let (x, y) = l93(b);
                    format!(" but ({x:.0}, {y:.0})")
                })
            );
        }
        let mut vues: BTreeMap<String, [usize; 4]> = BTreeMap::new();
        for u in &self.unites {
            let e = vues.entry(self.nom(Sorte::Unite, u.genre)).or_default();
            e[0] += 1;
            e[1] += usize::from(u.drapeaux & U_EN_MARCHE != 0);
            e[2] += usize::from(u.drapeaux & U_TIRE != 0);
            e[3] += usize::from(u.drapeaux & U_MORDUE != 0);
        }
        let vues: Vec<String> =
            vues.iter().map(|(g, [n, m, t, b])| format!("{g} ×{n} (marche {m}, tir {t}, mordues {b})")).collect();
        println!("  unités vues : {}", vues.join(", "));
        for u in self.unites.iter().filter(|u| u.vehicule.is_some()) {
            let (x, y) = l93(u.pos);
            if let Some(v) = u.vehicule {
                println!(
                    "  véhicule #{} {} ({x:.0}, {y:.0}) carburant {} passagers {}",
                    u.numero,
                    self.nom(Sorte::Unite, u.genre),
                    v.carburant,
                    v.passagers
                );
            }
        }
        for d in &self.depots {
            println!("  dépôt {}", self.depot(d));
        }
        let mut cons: BTreeMap<String, [usize; 2]> = BTreeMap::new();
        for t in self.constructions.values() {
            for c in &t.liste {
                let e = cons.entry(self.construction(c.genre)).or_default();
                e[usize::from(c.avancement == BATIE)] += 1;
            }
        }
        let cons: Vec<String> = cons.iter().map(|(g, [c, b])| format!("{g} {b} bâties, {c} chantiers")).collect();
        println!("  constructions : {}", cons.join(", "));
        let (en_feu, brulees) = self.feux.values().fold((0, 0), |(f, b), t| (f + t.en_feu.len(), b + t.brulees.len()));
        let presquile: f32 = self
            .comptes
            .iter()
            .filter(|(t, _)| (137..=143).contains(&t.ix) && (6824..=6832).contains(&t.iy))
            .map(|(_, n)| de_niveau(*n))
            .sum();
        println!(
            "  plateformes en vol {}, munitions en vol {}, explosions depuis le début {} ; feu : {en_feu} cases en feu, {brulees} brûlées ; zombies vus {}, presqu'île ≈ {presquile:.0}",
            self.plateformes, self.munitions, self.explosions, self.zombies_vus
        );
        if !self.alertes.is_empty() {
            println!("  alertes : {:?}", self.alertes);
        }
        if let Some(b) = self.bilan {
            let rouges = self.communes.values().filter(|c| c.zombies > 0).count();
            let jaunes = self.communes.values().filter(|c| c.zombies == 0 && (c.corps > 0 || !c.mairie)).count();
            let vertes = self.communes.values().filter(|c| c.zombies == 0 && c.corps == 0 && c.mairie).count();
            println!(
                "  contrôle : éliminés {}, incinérés {}, restants {} ; communes {} (rouges {rouges}, jaunes {jaunes}, vertes {vertes})",
                b.elimines,
                b.incineres,
                b.restants,
                self.communes.len()
            );
            let avec_corps: Vec<String> =
                self.communes.values().filter(|c| c.corps > 0).map(|c| format!("{} : {}", c.code, c.corps)).collect();
            if !avec_corps.is_empty() {
                println!("    cadavres : {}", avec_corps.join(", "));
            }
            for (code, c) in self.communes.range(29_238..=29_238).chain(self.communes.range(29_155..=29_155)) {
                println!(
                    "    commune {code} : {} zombies, {} cadavres, mairie {}",
                    c.zombies,
                    c.corps,
                    if c.mairie { "reprise" } else { "non" }
                );
            }
        }
    }

    /// La condition `mots` est-elle remplie ?
    fn remplie(&self, mots: &[String]) -> Result<bool, Erreur> {
        let mot = |k: usize| mots.get(k).map(String::as_str);
        Ok(match mot(0) {
            Some("echoue") => {
                self.selection(mot(1).ok_or("SEL")?)?.iter().all(|n| self.navires.get(n).is_some_and(|v| v.echoue))
            }
            Some("vide") => {
                self.selection(mot(1).ok_or("SEL")?)?.iter().all(|n| self.navires.get(n).is_some_and(|v| v.unites == 0))
            }
            Some("pose") => self
                .selection(mot(1).ok_or("SEL")?)?
                .iter()
                .all(|n| self.aeronefs.get(n).is_some_and(|a| a.phase == PhaseVol::Pose)),
            Some("vole") => self
                .selection(mot(1).ok_or("SEL")?)?
                .iter()
                .all(|n| self.aeronefs.get(n).is_some_and(|a| a.phase != PhaseVol::Pose)),
            Some("proche") => {
                let p = pos(nombre(mot(2))?, nombre(mot(3))?);
                let r = nombre(mot(4))? as f32;
                self.selection(mot(1).ok_or("SEL")?)?
                    .iter()
                    .all(|n| self.connus.get(n).is_some_and(|c| c.pos.distance(p) <= r))
            }
            Some("stock") => {
                // Un dépôt qui n'existe pas encore (largage, déchargement à venir) : pas encore.
                let Ok(d) = self.numero_depot(mot(1).ok_or("DEPOT")?) else { return Ok(false) };
                let r = mot(2).ok_or("RESSOURCE")?;
                let q = nombre(mot(3))? as f32;
                self.depots
                    .iter()
                    .any(|x| x.numero == d && x.stocks.iter().any(|(id, v)| self.ressource(*id) == r && *v >= q))
            }
            Some("bati") => {
                let g = mot(1).ok_or("TYPE")?;
                let n: usize = mot(2).ok_or("N")?.parse()?;
                self.constructions
                    .values()
                    .flat_map(|t| &t.liste)
                    .filter(|c| c.avancement == BATIE && self.construction(c.genre) == g)
                    .count()
                    >= n
            }
            Some("sans-plateforme") => self.plateformes == 0,
            Some("alerte") => self.alertes.contains_key("ChantierBloque"),
            Some("sans-chantier") => self.constructions.values().flat_map(|t| &t.liste).all(|c| c.avancement == BATIE),
            _ => return Err(format!("condition inconnue : {mots:?}").into()),
        })
    }

    fn consigne(&self, mots: &[&str]) -> Result<Consigne, Erreur> {
        let n = |k: usize| nombre(mots.get(k).copied());
        let p = |k: usize| -> Result<Pos, Erreur> { Ok(pos(n(k)?, n(k + 1)?)) };
        Ok(match mots.first().copied() {
            Some("tenir") => Consigne::Tenir,
            Some("rejoindre") => Consigne::Rejoindre { but: p(1)? },
            Some("parcourir") => {
                let boucle = match mots.get(1).copied() {
                    Some("boucle") => true,
                    Some("une-fois") => false,
                    _ => return Err("une-fois ou boucle".into()),
                };
                let points = (2..mots.len()).step_by(2).map(p).collect::<Result<Vec<Pos>, Erreur>>()?;
                if !(2..=MAX_POINTS_PARCOURS).contains(&points.len()) {
                    return Err(format!("de 2 à {MAX_POINTS_PARCOURS} points").into());
                }
                Consigne::Parcourir(Parcours { points, boucle })
            }
            Some("embarquer") => {
                let v = self.selection(mots.get(1).ok_or("SEL")?)?;
                Consigne::Embarquer { vehicule: *v.first().ok_or("véhicule")? }
            }
            Some("debarquer") => Consigne::Debarquer,
            Some("depanner") => {
                let v = self.selection(mots.get(1).ok_or("SEL")?)?;
                Consigne::Depanner { vehicule: *v.first().ok_or("véhicule")? }
            }
            Some("deteler") => Consigne::Deteler,
            Some("detacher") => Consigne::Detacher,
            Some("rattacher") => Consigne::Rattacher { formation: self.numero_formation(mots.get(1).ok_or("N")?)? },
            Some("transborder") => Consigne::Transborder { navire: n(1)? as u32, plage: p(2)? },
            Some("eteindre") => Consigne::Eteindre { zone: p(1)? },
            Some("feu") => {
                let obus = if mots.get(5) == Some(&"eclairant") { Obus::Eclairant } else { Obus::Explosif };
                Consigne::MissionDeFeu { centre: p(1)?, rayon: n(3)? as u16, coups: n(4)? as u16, obus }
            }
            Some("frapper") => Consigne::Frapper { de: p(1)?, a: p(3)? },
            Some("larguer") => {
                let quoi = if mots.get(5) == Some(&"passagers") { Largage::Passagers } else { Largage::Fret };
                Consigne::Larguer { de: p(1)?, a: p(3)?, quoi }
            }
            Some("navette-largage") => {
                let depot = self.numero_depot(mots.get(1).ok_or("DEPOT")?)?;
                let liste = mots.get(2).ok_or("RESSOURCE")?;
                let mut ressources = Vec::new();
                for r in liste.split(',').filter(|_| *liste != "tout") {
                    ressources.push(self.cat().and_then(|c| c.id_ressource(r)).ok_or("ressource inconnue")?.0);
                }
                ressources.sort_unstable();
                ressources.dedup();
                Consigne::NavetteLargage { depot, ressources, de: p(3)?, a: p(5)? }
            }
            Some("batir") => Consigne::Batir { zone: p(1)? },
            Some("decontaminer") => Consigne::Decontaminer { zone: p(1)? },
            Some("approvisionner") => Consigne::Approvisionner { zone: p(1)? },
            Some("traiter") => {
                let ici = p(1)?;
                let traite = |g: u16| {
                    self.cat()
                        .and_then(|c| c.contenu().constructions.get(usize::from(g)))
                        .is_some_and(|t| t.traitement.is_some())
                };
                let site = self
                    .constructions
                    .iter()
                    .flat_map(|(t, l)| l.liste.iter().map(move |c| (Pos { tile: *t, local: c.local }, c)))
                    .filter(|(_, c)| traite(c.genre))
                    .min_by(|a, b| a.0.distance(ici).total_cmp(&b.0.distance(ici)))
                    .map(|(_, c)| c.numero)
                    .ok_or("aucun incinérateur ni fosse commune en vue")?;
                Consigne::TraiterCorps { site }
            }
            Some("patrouiller") => {
                Consigne::Patrouiller(Patrouille { centre: p(1)?, rayon: n(3)? as u16, axe: 0, forme: Forme::Cercle })
            }
            Some("ravitailler") => {
                Consigne::Ravitailler { unite: n(1)? as u32, depot: self.numero_depot(mots.get(2).ok_or("DEPOT")?)? }
            }
            Some("charger") => {
                let depot = self.numero_depot(mots.get(1).ok_or("DEPOT")?)?;
                let r = mots.get(2).ok_or("RESSOURCE")?;
                let ressource = self.cat().and_then(|c| c.id_ressource(r)).ok_or("ressource inconnue")?.0;
                let quantite = n(3)? as f32;
                let vers = mots.get(4).ok_or("VERS")?;
                let vers = if let Some(d) = vers.strip_prefix("depot:") {
                    Destination::Depot(d.parse()?)
                } else if let Some(d) = vers.strip_prefix("depot=") {
                    Destination::Depot(self.numero_depot(d)?)
                } else if let Some(u) = vers.strip_prefix("unite:") {
                    Destination::Unite(u.parse()?)
                } else if *vers == "a-bord" {
                    Destination::ABord
                } else {
                    let (x, y) = vers.split_once(',').ok_or("X,Y")?;
                    Destination::Point(pos(x.parse()?, y.parse()?))
                };
                Consigne::Charger { depot, ressource, quantite, vers, navette: mots.get(5) == Some(&"navette") }
            }
            _ => return Err(format!("consigne inconnue : {mots:?}").into()),
        })
    }
}

fn etat_construction(c: &beta1_common::protocol::ConstructionVue) -> String {
    let mut s = String::new();
    if c.vie < beta1_common::protocol::INTACTE {
        s.push_str(&format!(", barre de vie à {} %", u32::from(c.vie) * 100 / 255));
    }
    if c.drapeaux & beta1_common::protocol::C_DEMONTAGE != 0 {
        s.push_str(", à démonter");
    }
    for (bit, nom) in [(1, "matériaux"), (2, "bâtisseurs"), (4, "occupée"), (8, "bloqué")] {
        if c.drapeaux & bit != 0 {
            s.push_str(&format!(" (attend : {nom})"));
        }
    }
    s
}

/// Lance le client du pilote (`PILOTE_CLIENT`), caméra au point Lambert-93, qui capture
/// la fenêtre dans `fichier` puis quitte.
fn capture(mots: &[&str]) -> Result<(), Erreur> {
    let client = std::env::var("PILOTE_CLIENT")?;
    let (env, mots): (Vec<&str>, Vec<&str>) = mots.iter().partition(|m| m.contains('='));
    let fichier = mots.get(1).ok_or("FICHIER")?;
    let x = nombre(mots.get(2).copied())? / 1000.0;
    let y = nombre(mots.get(3).copied())? / 1000.0;
    let mut depart = format!("{x:.4},{y:.4}");
    for k in 4..7 {
        if let Some(v) = mots.get(k) {
            depart.push_str(&format!(",{v}"));
        }
    }
    let attente = mots.get(7).copied().unwrap_or("20");
    let journal = std::fs::File::create(format!("{fichier}.log"))?;
    std::process::Command::new(client)
        .envs(env.iter().filter_map(|m| m.split_once('=')))
        .env("LBDF_DEPART", depart)
        .env("LBDF_CAPTURE", format!("{fichier},{attente}"))
        .env("LBDF_INTRO", "0")
        .stdout(journal.try_clone()?)
        .stderr(journal)
        .spawn()?;
    Ok(())
}

fn envoyer(ws: &mut WebSocket<TcpStream>, m: &ClientMessage) -> Result<(), Erreur> {
    ws.send(Message::Binary(m.encode().into()))?;
    Ok(())
}

fn main() -> Result<(), Erreur> {
    let url = std::env::args().nth(1).unwrap_or_else(|| "ws://127.0.0.1:7425".to_owned());
    let hote = url.trim_start_matches("ws://").split('/').next().unwrap_or_default().to_owned();
    let flux = TcpStream::connect(&hote)?;
    let (mut ws, _) = tungstenite::client(url.as_str(), flux).map_err(|e| format!("handshake : {e}"))?;
    ws.get_mut().set_read_timeout(Some(Duration::from_millis(20)))?;
    envoyer(&mut ws, &ClientMessage::Hello { fingerprint: FINGERPRINT })?;

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for ligne in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(ligne).is_err() {
                break;
            }
        }
    });

    let mut monde = Monde::default();
    let mut file: VecDeque<String> = VecDeque::new();
    let mut attente: Option<Attente> = None;
    loop {
        while let Ok(l) = rx.try_recv() {
            file.push_back(l);
        }
        match ws.read() {
            Ok(Message::Binary(b)) => match ServerMessage::decode(&b) {
                Ok(m) => monde.recevoir(m),
                Err(e) => println!("message illisible : {e:?}"),
            },
            Ok(Message::Close(_)) => {
                println!("{} connexion fermée", monde.entete());
                return Ok(());
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.into()),
        }
        if monde.catalogue.is_none() {
            continue;
        }
        // Attente en cours.
        match &attente {
            Some(Attente::Tick(t)) if monde.tick < *t => continue,
            Some(Attente::Condition { limite, mots }) => {
                match monde.remplie(mots) {
                    Ok(true) => println!("{} condition remplie : {}", monde.entete(), mots.join(" ")),
                    Ok(false) if monde.tick < *limite => continue,
                    Ok(false) => println!("{} DÉLAI DÉPASSÉ : {}", monde.entete(), mots.join(" ")),
                    Err(e) => println!("{} condition illisible ({e}) : {}", monde.entete(), mots.join(" ")),
                }
                attente = None;
            }
            _ => attente = None,
        }
        let Some(ligne) = file.pop_front() else { continue };
        let ligne = ligne.split('#').next().unwrap_or_default().trim().to_owned();
        let mots: Vec<&str> = ligne.split_whitespace().collect();
        let Some(&commande) = mots.first() else { continue };
        println!("{} > {ligne}", monde.entete());
        let r: Result<(), Erreur> = (|| {
            match commande {
                "vue" => {
                    let p = pos(nombre(mots.get(1).copied())?, nombre(mots.get(2).copied())?);
                    envoyer(&mut ws, &ClientMessage::vue(p, 1500.0))?;
                }
                "etat" => monde.etat(),
                "attendre" => {
                    let s = nombre(mots.get(1).copied())?;
                    attente = Some(Attente::Tick(monde.tick + (s * 20.0) as u64));
                }
                "jusqua" => {
                    let s = nombre(mots.get(1).copied())?;
                    attente = Some(Attente::Condition {
                        limite: monde.tick + (s * 20.0) as u64,
                        mots: mots[2..].iter().map(|m| (*m).to_owned()).collect(),
                    });
                }
                "ordre" => {
                    let unites = monde.selection(mots.get(1).ok_or("SEL")?)?;
                    let consigne = monde.consigne(&mots[2..])?;
                    println!("    unités {unites:?}");
                    envoyer(&mut ws, &ClientMessage::Ordre { unites, consigne })?;
                }
                "formation" => {
                    let formation = monde.numero_formation(mots.get(1).ok_or("F")?)?;
                    let consigne = monde.consigne(&mots[2..])?;
                    println!("    formation {formation}");
                    envoyer(&mut ws, &ClientMessage::OrdreFormation { formation, consigne })?;
                }
                "chercher" => {
                    let ressource = match *mots.get(1).ok_or("RESSOURCE")? {
                        "rien" => None,
                        r => Some(monde.cat().and_then(|c| c.id_ressource(r)).ok_or("ressource inconnue")?.0),
                    };
                    envoyer(&mut ws, &ClientMessage::Chercher { ressource })?;
                }
                "transports" => {
                    let oui = mots.get(1).is_none_or(|m| *m == "oui");
                    envoyer(&mut ws, &ClientMessage::VoirTransports { oui })?;
                }
                "organigramme" => monde.organigramme(),
                "construire" => {
                    let id = mots.get(1).ok_or("TYPE")?;
                    let construction = monde
                        .cat()
                        .and_then(|c| c.contenu().constructions.iter().position(|t| t.id == *id))
                        .ok_or("construction inconnue")? as u16;
                    let p = pos(nombre(mots.get(2).copied())?, nombre(mots.get(3).copied())?);
                    let compas = nombre(mots.get(4).copied())?;
                    let cap = ((90.0 - compas) / 360.0 * 256.0).round().rem_euclid(256.0) as u8;
                    let niveau = mots.get(5).map_or(Ok(0), |n| n.parse::<u8>())?;
                    let element = ElementPose { construction, pos: p, cap, niveau };
                    let consigne = pose(vec![element], 0)?;
                    envoyer(&mut ws, &ClientMessage::Ordre { unites: Vec::new(), consigne })?;
                }
                "ligne" => {
                    let unites = match mots.get(1).copied() {
                        Some("-") => Vec::new(),
                        Some(s) => monde.selection(s)?,
                        None => return Err("SEL".into()),
                    };
                    let id = mots.get(2).ok_or("TYPE")?;
                    let (construction, longueur) = monde
                        .cat()
                        .and_then(|c| {
                            let k = c.contenu().constructions.iter().position(|t| t.id == *id)?;
                            Some((k as u16, c.contenu().constructions[k].longueur))
                        })
                        .ok_or("construction inconnue")?;
                    let p = pos(nombre(mots.get(3).copied())?, nombre(mots.get(4).copied())?);
                    let n = nombre(mots.get(5).copied())? as usize;
                    let compas = nombre(mots.get(6).copied())?;
                    let cap = ((90.0 - compas) / 360.0 * 256.0).round().rem_euclid(256.0) as u8;
                    let niveau = mots.get(7).map_or(Ok(0), |n| n.parse::<u8>())?;
                    let a = f32::from(cap) / 256.0 * std::f32::consts::TAU;
                    let elements = (0..n)
                        .map(|k| ElementPose {
                            construction,
                            pos: p.offset([longueur * k as f32 * a.cos(), longueur * k as f32 * a.sin()]),
                            cap,
                            niveau,
                        })
                        .collect();
                    println!("    unités {unites:?}");
                    let consigne = pose(elements, 1)?;
                    envoyer(&mut ws, &ClientMessage::Ordre { unites, consigne })?;
                }
                "plan" => {
                    let unites = match mots.get(1).copied() {
                        Some("-") => Vec::new(),
                        Some(s) => monde.selection(s)?,
                        None => return Err("SEL".into()),
                    };
                    let id = mots.get(2).ok_or("ID")?;
                    let p = pos(nombre(mots.get(3).copied())?, nombre(mots.get(4).copied())?);
                    let tour = mots.get(5).copied().map_or(Ok(0.0), |t| nombre(Some(t)))?;
                    println!("    unités {unites:?}");
                    for consigne in poser_plan(monde.cat().ok_or("pas de catalogue")?, id, p, tour)? {
                        envoyer(&mut ws, &ClientMessage::Ordre { unites: unites.clone(), consigne })?;
                    }
                }
                "demonter" => {
                    let unites = match mots.get(1).copied() {
                        Some("-") => Vec::new(),
                        Some(s) => monde.selection(s)?,
                        None => return Err("SEL".into()),
                    };
                    let genre = *mots.get(2).ok_or("TYPE")?;
                    let p = pos(nombre(mots.get(3).copied())?, nombre(mots.get(4).copied())?);
                    let loin = |t: TileId, c: &beta1_common::protocol::ConstructionVue| {
                        p.distance(Pos { tile: t, local: c.local })
                    };
                    let construction = monde
                        .constructions
                        .iter()
                        .flat_map(|(&t, l)| l.liste.iter().map(move |c| (t, c)))
                        .filter(|(_, c)| monde.construction(c.genre) == genre)
                        .min_by(|a, b| loin(a.0, a.1).total_cmp(&loin(b.0, b.1)).then(a.1.niveau.cmp(&b.1.niveau)))
                        .map(|(_, c)| c.numero)
                        .ok_or("aucune construction de ce type en vue")?;
                    let annuler = mots.get(5) == Some(&"annuler");
                    println!("    construction #{construction}, unités {unites:?}");
                    let consigne = Consigne::Demonter { constructions: vec![construction], annuler };
                    envoyer(&mut ws, &ClientMessage::Ordre { unites, consigne })?;
                }
                "capture" => capture(&mots)?,
                "fin" => return Err("fin".into()),
                _ => return Err(format!("commande inconnue : {commande}").into()),
            }
            Ok(())
        })();
        match r {
            Err(e) if e.to_string() == "fin" => {
                println!("{} fin", monde.entete());
                return Ok(());
            }
            Err(e) => println!("{} ERREUR : {e}", monde.entete()),
            Ok(()) => {}
        }
    }
}
