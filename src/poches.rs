//! Poches de survivants (A-10, `survivants.md`) : des gens retranchés dans un bâtiment depuis
//! l'effondrement, que n'importe quelle unité peut secourir.
//!
//! Une poche **fermée** ne coûte rien : personne n'y est simulé, aucune tile n'est tenue active, les zombies
//! l'ignorent. Ce qu'elle mange et boit se calcule d'avance d'après les règles des colons : le tick où son
//! stock s'épuise est connu dès le premier jour, comme l'expiration d'un certificat. Elle s'ouvre d'une des
//! trois façons ; ce qui reste de son stock est laissé devant la porte, et elle devient une colonie comme
//! une autre ([`crate::colons`]), dans son bâtiment :
//!
//! - **secourue** : une unité est à moins de `secours` m de la porte et aucun zombie à moins de `rayon_tenu` ;
//! - **sortie** : le stock est épuisé, ou le bâtiment brûle. Rien ne décide de la suite : les zombies les
//!   voient désormais, la mairie ne les nourrit que reprise. On peut encore les sauver ;
//! - **perdue** : le bâtiment s'est effondré sur eux, ou il ne reste personne après la sortie.
//!
//! Le bâtiment vient du scénario (son identifiant de la BD TOPO) ; sa porte et sa commune se lisent dans le
//! terrain de sa tile. Si la publication ne le connaît plus, ou qu'aucune case praticable
//! n'est devant sa porte, le bâtiment occupable le plus proche le remplace.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{PocheInitiale, ReglesColons, ReglesSante};
use beta1_common::geo::Pos;
use beta1_common::protocol::{EtatPoche, PocheVue};

use crate::app::{Phase, ScenarioEnCours, Tick, secondes, ticks_de};
use crate::batiments::{Degats, FeuxBatiments, brulent, habitable};
use crate::catalogue::{Catalogue, IdRessource};
use crate::colonisation::Colonisation;
use crate::colons::{Colonies, Installes, Logement, Morts, besoins_par_heure};
use crate::etat::Inscrire;
use crate::logistique::{MisesAuSol, RAYON_SOL, StocksATerre};
use crate::quais::Debarquements;
use crate::tiles::terrain::Terrain;
use crate::tiles::{Terrains, autour};
use crate::unites::Mobile;
use crate::zombies::presence::Presence;

/// Période où l'on revoit les poches (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Secondes d'une heure : les besoins sont par heure.
const HEURE: f32 = 3600.0;

/// Une poche de survivants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Poche {
    /// Où elle en est.
    pub etat: EtatPoche,
    /// Où elle est, d'après le scénario.
    pub pos: Pos,
    /// Survivants : retranchés, ou, depuis leur sortie, encore dans leur bâtiment.
    pub survivants: u16,
    /// Tick où elle a commencé à vivre sur son stock.
    depuis: u64,
    /// Tick où il est épuisé.
    pub jusqu_au: u64,
    /// Leur bâtiment, une fois lu dans sa tile.
    logement: Option<Logement>,
}

/// Les poches, au rang de celles du scénario.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Poches {
    /// Poches.
    pub liste: Vec<Poche>,
    /// Change avec ce que le client en voit.
    pub version: u64,
}

crate::etat::format::sauver_struct!(Poche { etat, pos, survivants, depuis, jusqu_au, logement });
crate::etat::format::sauver_struct!(Poches { liste, version });

impl Poches {
    /// Les poches telles que le client les voit.
    pub fn vue(&self) -> Vec<PocheVue> {
        let vue = |p: &Poche| PocheVue { etat: p.etat, survivants: p.survivants, jusqu_au: p.jusqu_au };
        self.liste.iter().map(vue).collect()
    }

    /// Poches fermées dont le stock ne dure plus que `preavis` ticks au tick `tick` : leur rang, et où.
    pub fn a_bout(&self, tick: u64, preavis: u64) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let fermees = (0u32..).zip(&self.liste).filter(|(_, p)| p.etat == EtatPoche::Tient);
        fermees.filter(move |(_, p)| p.jusqu_au <= tick + preavis).map(|(k, p)| (k, p.pos))
    }
}

/// Plugin des poches de survivants.
pub struct PochesPlugin;

impl Plugin for PochesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Poches>("poches");
        app.init_resource::<Poches>().add_systems(
            FixedUpdate,
            tenir
                .in_set(Phase::Logistique)
                .after(Debarquements)
                .after(crate::corps::Ramassage)
                .before(Colonisation)
                .before(MisesAuSol),
        );
    }
}

/// Ce que devient une poche qui s'ouvre.
#[derive(SystemParam)]
struct Issues<'w> {
    installes: MessageWriter<'w, Installes>,
    stocks: MessageWriter<'w, StocksATerre>,
    morts: Morts<'w>,
}

/// Une fois par seconde : ouvre les poches secourues, à bout de stock ou perdues, et compte ceux qui
/// restent après une sortie.
fn tenir(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    (colonies, feux, degats): (Res<Colonies>, Res<FeuxBatiments>, Res<Degats>),
    presence: Presence,
    unites: Query<&Mobile>,
    mut terrains: Terrains,
    mut poches: ResMut<Poches>,
    mut issues: Issues,
) {
    let t = tick.0;
    let Some(initiales) = scenario.0.as_ref().map(|s| &s.poches).filter(|p| !p.is_empty()) else { return };
    if !t.is_multiple_of(PERIODE) {
        return;
    }
    let (Some(r), Some(c)) = (catalogue.sante(), catalogue.colons()) else { return };
    let poches = &mut *poches;
    if poches.liste.is_empty() {
        poches.liste = initiales.iter().map(|p| fermee(r, c, p, t)).collect();
        poches.version += 1;
    }
    for (p, de) in poches.liste.iter_mut().zip(initiales) {
        if matches!(p.etat, EtatPoche::Secourue | EtatPoche::Perdue) {
            continue;
        }
        let Some(l) = p.logement else {
            match terrains.terrain(p.pos.tile) {
                Some(x) => p.logement = Some(logement(de, x)),
                None => terrains.demander(p.pos.tile),
            }
            continue;
        };
        let (tile, batiment) = l.cle;
        let porte = l.devant();
        let proche = |m: &Mobile| autour(tile).any(|x| x == m.pos.tile) && m.pos.distance(porte) <= c.secours;
        let secourue = presence.tenu(porte, r.rayon_tenu) && unites.iter().any(proche);
        let brule = brulent(&feux, &degats, tile).any(|b| b == batiment);
        let avant = *p;
        if p.etat == EtatPoche::Sortie {
            p.survivants = colonies.presents(l.cle).min(u32::from(u16::MAX)) as u16;
        } else if !brule && !habitable(&feux, &degats, tile, batiment) {
            issues.morts.mourir(porte, usize::from(p.survivants));
            p.survivants = 0;
        }
        p.etat = match p.etat {
            _ if p.survivants == 0 => EtatPoche::Perdue,
            _ if secourue => EtatPoche::Secourue,
            EtatPoche::Tient if brule || t >= p.jusqu_au => EtatPoche::Sortie,
            tel_quel => tel_quel,
        };
        if *p == avant {
            continue;
        }
        info!("poche « {} » : {:?}, {} survivants", de.site.nom, p.etat, p.survivants);
        poches.version += 1;
        if avant.etat != EtatPoche::Tient || p.survivants == 0 {
            continue;
        }
        let nombre = u32::from(p.survivants);
        issues.installes.write(Installes { logement: l, nombre, depuis: t, arrivee: t + 1 });
        let stocks = reste(r, c, p, de, t);
        if !stocks.is_empty() {
            issues.stocks.write(StocksATerre { pos: porte, portee: RAYON_SOL, stock: stocks.into() });
        }
    }
}

/// Ce qu'un survivant consomme de `x` par heure.
fn consomme(r: &ReglesSante, c: &ReglesColons, x: IdRessource) -> f32 {
    besoins_par_heure(r, c).into_iter().filter(|b| b.0 == x).map(|b| b.1).sum()
}

/// La poche `p` au tick `t` : elle vit sur son stock jusqu'à ce que les vivres, ou l'eau, manquent.
fn fermee(r: &ReglesSante, c: &ReglesColons, p: &PocheInitiale, t: u64) -> Poche {
    let heures = [c.vivres, r.eau].map(|x| {
        let stock = p.stocks.iter().find(|s| s.0 == x).map_or(0.0, |s| s.1);
        stock / (consomme(r, c, x) * f32::from(p.survivants)).max(f32::MIN_POSITIVE)
    });
    let jusqu_au = t.saturating_add(ticks_de(heures[0].min(heures[1]) * HEURE));
    let pos = p.site.position;
    Poche { etat: EtatPoche::Tient, pos, survivants: p.survivants, depuis: t, jusqu_au, logement: None }
}

/// Ce qui reste au tick `t` du stock de la poche `p`, `de` dans le scénario.
fn reste(r: &ReglesSante, c: &ReglesColons, p: &Poche, de: &PocheInitiale, t: u64) -> Vec<(IdRessource, f32)> {
    let heures = t.saturating_sub(p.depuis) as f32 / ticks_de(HEURE) as f32;
    let parti = |x: IdRessource| consomme(r, c, x) * f32::from(p.survivants) * heures;
    de.stocks.iter().map(|&(x, q)| (x, q - parti(x))).filter(|(_, q)| *q > 0.0).collect()
}

/// Le bâtiment de la poche `p` dans le terrain de sa tile ; à défaut, le bâtiment occupable le plus
/// proche ; à défaut encore, le point du scénario.
fn logement(p: &PocheInitiale, terrain: &Terrain) -> Logement {
    let Pos { tile, local } = p.site.position;
    let ecart = |porte: [f32; 2]| (porte[0] - local[0]).hypot(porte[1] - local[1]);
    let trouve = terrain.batiment(p.batiment).or_else(|| {
        warn!("poche « {} » : bâtiment {} sans porte praticable, le plus proche le remplace", p.site.nom, p.batiment);
        let proches = terrain.batiments.iter();
        proches.min_by(|a, b| ecart(a.porte).total_cmp(&ecart(b.porte)).then(a.id.cmp(&b.id)))
    });
    let (id, porte) = trouve.map_or((p.batiment, local), |b| (b.id, b.porte));
    let commune = terrain.communes.as_ref().and_then(|c| c.code_en(porte)).unwrap_or(0);
    // Ils y ont tenu : chacun y a sa place.
    Logement { cle: (tile, id), porte, commune, places: u32::from(p.survivants) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::catalogue::SiteInitial;
    use beta1_common::geo::TileId;

    const VIVRES: IdRessource = IdRessource(3);
    const EAU: IdRessource = IdRessource(1);

    /// Un quart de repas de 2 kg et un huitième de prise de 4 L par heure et par personne.
    fn regles() -> (ReglesSante, ReglesColons) {
        let r = ReglesSante {
            faim_par_heure: 0.125,
            soif_par_heure: 0.0625,
            seuil_vivres: 0.5,
            eau: EAU,
            eau_par_prise: 4.0,
            ..ReglesSante::uniformes(EAU, 0.0)
        };
        let c = ReglesColons {
            vivres: VIVRES,
            repas: 2.0,
            surface: 1.0,
            rayon: 1.0,
            debit: 1.0,
            marche: 1.0,
            detour: 1.0,
            privation: 0.0,
            secours: 40.0,
            preavis: 0.0,
            entassement: 1.0,
            risque_entassement: 0.0,
            alerte_malades: 1.0,
            embauche: 1.0,
            novice: 1.0,
            plein_emploi: 0.0,
            journee: None,
        };
        (r, c)
    }

    fn initiale(stocks: Vec<(IdRessource, f32)>) -> PocheInitiale {
        let position = Pos { tile: TileId { ix: 367, iy: 6846 }, local: [264.0, 309.0] };
        PocheInitiale { site: SiteInitial { nom: "Le mont".into(), position }, batiment: 7, survivants: 10, stocks }
    }

    #[test]
    fn elle_tient_sur_ce_qui_manque_en_premier() {
        let (r, c) = regles();
        let heures = |stocks| (fermee(&r, &c, &initiale(stocks), 100).jusqu_au - 100) as f32 / ticks_de(HEURE) as f32;
        // 5 kg et 5 L par heure à dix.
        assert!((heures(vec![(EAU, 500.0), (VIVRES, 50.0)]) - 10.0).abs() < 0.001);
        assert!((heures(vec![(EAU, 20.0), (VIVRES, 50.0)]) - 4.0).abs() < 0.001);
        assert_eq!(heures(vec![(VIVRES, 50.0)]), 0.0, "sans eau, ils sortent aussitôt");
    }

    #[test]
    fn le_reste_du_stock() {
        let (r, c) = regles();
        let autre = IdRessource(9);
        let de = initiale(vec![(EAU, 20.0), (VIVRES, 50.0), (autre, 3.0)]);
        let p = fermee(&r, &c, &de, 0);
        let v = reste(&r, &c, &p, &de, ticks_de(2.0 * HEURE));
        assert_eq!(v.iter().map(|x| x.0).collect::<Vec<_>>(), [EAU, VIVRES, autre]);
        assert!((v[0].1 - 10.0).abs() < 0.001 && (v[1].1 - 40.0).abs() < 0.001 && v[2].1 == 3.0, "{v:?}");
        let fin = reste(&r, &c, &p, &de, p.jusqu_au + 100);
        assert_eq!(fin.iter().map(|x| x.0).collect::<Vec<_>>(), [VIVRES, autre], "plus d'eau");
    }

    #[test]
    fn celles_qui_vont_manquer() {
        let (r, c) = regles();
        let mut poches = Poches::default();
        for eau in [5.0, 50.0, 500.0] {
            poches.liste.push(fermee(&r, &c, &initiale(vec![(EAU, eau), (VIVRES, 1e6)]), 0));
        }
        let rangs = |p: &Poches, heures: f32| p.a_bout(0, ticks_de(heures * HEURE)).map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(rangs(&poches, 11.0), [0, 1]);
        poches.liste[0].etat = EtatPoche::Secourue;
        assert_eq!(rangs(&poches, 11.0), [1]);
    }
}
