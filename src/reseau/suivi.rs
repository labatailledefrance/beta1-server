//! Suivi des zombies d'un client, par navigation à l'estime (P-26, H-05).
//!
//! Le serveur garde, pour chaque client, ce que ce client croit : un numéro
//! court et une [`Estime`] par zombie suivi. À chaque état, il compare la
//! vraie position à l'estime et n'envoie que ce qui change, dans un budget
//! d'octets :
//!
//! 1. les **retraits** (zombies sortis de la vue), toujours ;
//! 2. les **corrections**, les estimes les plus fausses d'abord ;
//! 3. les **poses** de nouveaux zombies, les plus proches d'abord, qui ont
//!    droit à la moitié du budget au moins.
//!
//! Analogie : une réplication par journal plutôt que par instantanés complets,
//! avec une file de priorité devant un limiteur de débit.
//!
//! Retrouver ce que le client croit d'un zombie coûte bien plus que lire où il est : la mémoire se fait attendre. De près,
//! chacun se compare à chaque état ; au loin, à tour de rôle ([`masque`]), comme une ronde qui passe plus souvent aux portes
//! qui comptent. Ce qu'on tolère d'écart y est plus grand, et un zombie en chasse n'y attend pas.

use std::collections::VecDeque;

use bevy::platform::collections::HashMap;

use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::{Correction, ETAT_ERRANCE, Estime, Pose, RAYON_MAX, ServerMessage};

use super::etat::PERIODE_ETAT;
use super::{Instantane, ZombieInst};

/// Hystérésis au bord de la vue : un zombie suivi n'est retiré qu'au-delà de 108 % du rayon.
const HYSTERESIS: f32 = 1.08;
/// Au-delà, un zombie n'est ni montré ni suivi, si grande que soit la vue (m).
pub const PORTEE: f32 = RAYON_MAX * HYSTERESIS;
/// Ce dont un zombie montré en chemin peut dépasser le bord de sa tile (m).
const DEBORD: f32 = 10.0;
/// Zombie comparé à chaque état jusqu'à [`PROCHE`] m de la vue, un état sur quatre jusqu'à [`MOYEN`], un sur huit jusqu'à
/// [`LOIN`], un sur seize au-delà : plus de la moitié d'une vue, et un mètre d'écart ne s'y voit pas.
const PROCHE: f32 = 200.0;
const MOYEN: f32 = 450.0;
const LOIN: f32 = 750.0;
/// Écart au plus (m) entre un zombie et la dernière position qu'on en a envoyée.
const MARGE: f32 = 20.0;
/// Coût estimé (octets) d'un retrait, d'une correction, d'une pose ; en-tête du message.
const COUT_RETRAIT: f32 = 2.0;
const COUT_CORRECTION: f32 = 5.2;
const COUT_POSE: f32 = 7.5;
const EN_TETE: f32 = 30.0;
/// Zombies suivis au plus par client (numéros sur 16 bits).
const SUIVIS_MAX: usize = 60_000;
/// Numéros libérés gardés avant réemploi : pas de confusion à l'écran.
const RESERVE_LIBRES: usize = 512;

/// Ce que le client croit des zombies proches.
#[derive(Debug, Default)]
pub struct Suivi {
    /// Identifiant du zombie → numéro court.
    num: HashMap<u32, u16>,
    /// Numéro court → (identifiant, estime).
    z: Vec<Option<(u32, Estime)>>,
    libres: VecDeque<u16>,
    /// États envoyés : à qui le tour.
    etat: u32,
    /// Tick du dernier.
    tick: u64,
}

impl Suivi {
    /// Zombies suivis.
    pub fn suivis(&self) -> usize {
        self.num.len()
    }

    /// Message de mise à jour pour une vue de `rayon` autour de `centre`, de `budget` octets environ ; met le suivi à
    /// jour.
    pub fn maj(&mut self, inst: &Instantane, centre: Pos, rayon: f32, budget: usize) -> ServerMessage {
        let (ancre, budget) = (centre.tile, budget as f32);
        // Un lien lent espace les états : chacun des siens compare tout.
        let espace = inst.tick.saturating_sub(self.tick) > 2 * PERIODE_ETAT;
        let ronde = Ronde { centre, sortie: rayon * HYSTERESIS, etat: self.etat, tous: espace };
        (self.etat, self.tick) = (self.etat.wrapping_add(1), inst.tick);
        let Releve { total, presence, fautes, nouveaux } = self.relever(inst, &ronde, rayon);
        let mut retraits = self.retirer(&presence, &ronde);
        let octets = EN_TETE + retraits.len() as f32 * COUT_RETRAIT;
        let mut envoi = Envoi { ancre, octets, corrections: Vec::new(), poses: Vec::new() };
        // Les nouveaux gardent la moitié du budget.
        let reserve = (nouveaux.len() as f32 * COUT_POSE).min((budget - octets) * 0.5);
        self.corriger(fautes, budget - reserve, &mut envoi);
        self.accueillir(nouveaux, budget, &mut envoi);
        let Envoi { mut poses, mut corrections, .. } = envoi;
        retraits.sort_unstable();
        poses.sort_unstable_by_key(|p| p.n);
        corrections.sort_unstable_by_key(|c| c.n);
        ServerMessage::Zombies { tick: inst.tick, ancre, total, retraits, poses, corrections }
    }

    /// Compte les zombies de la vue ; pour ceux dont c'est le tour, compare ce que le client croit à ce qui est. En boucles
    /// courtes plutôt qu'en une longue : un numéro, puis une estime, se font attendre de la mémoire, et le processeur mène
    /// de front plusieurs de ces attentes quand elles se suivent.
    fn relever(&self, inst: &Instantane, ronde: &Ronde, rayon: f32) -> Releve {
        let (centre, r2, s2) = (ronde.centre, rayon * rayon, ronde.sortie * ronde.sortie);
        let presence = vec![false; self.z.len()];
        let mut r = Releve { total: 0, presence, fautes: Vec::new(), nouveaux: Vec::new() };
        let mut a_comparer: Vec<(f32, Pos, &ZombieInst)> = Vec::new();
        let (n, TileId { ix, iy }) = ((ronde.sortie / TILE_SIZE).ceil() as i32 + 1, centre.tile);
        for tile in (-n..=n).flat_map(|dx| (-n..=n).map(move |dy| TileId { ix: ix + dx, iy: iy + dy })) {
            // Une tile hors de la vue ne se lit pas : la plupart, dans le carré qui entoure un disque.
            let Some(zombies) = inst.tiles.get(&tile).filter(|_| carre(ecart(centre, tile)) <= s2) else { continue };
            for z in zombies {
                let pos = Pos { tile, local: z.local };
                let d2 = carre(centre.vector_to(pos));
                if d2 > s2 {
                    continue;
                }
                r.total += u32::from(d2 <= r2);
                let chasse = z.ve & 3 != ETAT_ERRANCE;
                if ronde.passe(z.id, if chasse { masque(d2) & 1 } else { masque(d2) }) {
                    a_comparer.push((d2, pos, z));
                }
            }
        }
        let numeros: Vec<Option<u16>> = a_comparer.iter().map(|(.., z)| self.num.get(&z.id).copied()).collect();
        let crus: Vec<Option<(u32, Estime)>> = numeros.iter().map(|n| self.z[usize::from((*n)?)]).collect();
        for (((d2, pos, z), n), cru) in a_comparer.into_iter().zip(numeros).zip(crus) {
            let vrai = Estime { pos, tick: inst.tick, cap: z.cap, ve: z.ve };
            let Some(n) = n else {
                if d2 <= r2 {
                    r.nouveaux.push((d2, z.id, vrai));
                }
                continue;
            };
            r.presence[usize::from(n)] = true;
            if let Some((id, cru)) = cru {
                r.fautes.extend(faute((id, n), cru, vrai, z.vitesse, d2.sqrt()));
            }
        }
        r
    }

    /// Oublie les zombies que la ronde aurait dû voir : morts, ou sortis de la vue. Rend leurs numéros, toujours envoyés,
    /// quel que soit le budget.
    fn retirer(&mut self, presence: &[bool], ronde: &Ronde) -> Vec<u16> {
        let mut retraits = Vec::new();
        for (k, x) in self.z.iter_mut().enumerate().filter(|x| !presence[x.0]) {
            if let Some((id, _)) = x.take_if(|(id, cru)| ronde.aurait_vu(*id, cru.pos)) {
                self.num.remove(&id);
                self.libres.push_back(k as u16);
                retraits.push(k as u16);
            }
        }
        retraits
    }

    /// Corrige les estimes, les plus fausses d'abord, tant que l'envoi tient dans `budget`.
    fn corriger(&mut self, mut fautes: Vec<Faute>, budget: f32, envoi: &mut Envoi) {
        fautes.sort_by(|a, b| b.priorite.total_cmp(&a.priorite).then(a.id.cmp(&b.id)));
        for Faute { n, correction, mut vrai, .. } in fautes {
            let cout = if correction.is_some() { COUT_CORRECTION } else { COUT_POSE };
            if envoi.octets + cout > budget {
                break;
            }
            let pris = match correction {
                Some(c) => {
                    envoi.corriger(c);
                    true
                }
                None => envoi.poser(n, &mut vrai),
            };
            if pris && let Some(x) = self.z[usize::from(n)].as_mut() {
                x.1 = vrai;
            }
        }
    }

    /// Suit de nouveaux zombies, du plus proche au plus loin, tant que l'envoi tient dans `budget`.
    fn accueillir(&mut self, mut nouveaux: Vec<(f32, u32, Estime)>, budget: f32, envoi: &mut Envoi) {
        nouveaux.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, id, mut vrai) in nouveaux {
            if envoi.octets + COUT_POSE > budget || self.num.len() >= SUIVIS_MAX {
                break;
            }
            let Some(n) = self.numero() else { break };
            if envoi.poser(n, &mut vrai) {
                self.num.insert(id, n);
                self.z[usize::from(n)] = Some((id, vrai));
            } else {
                self.libres.push_back(n);
            }
        }
    }

    /// Un numéro que personne ne porte : neuf, ou le plus anciennement libéré quand il y en a assez.
    fn numero(&mut self) -> Option<u16> {
        if self.libres.len() > RESERVE_LIBRES || self.z.len() >= usize::from(u16::MAX) {
            return self.libres.pop_front();
        }
        self.z.push(None);
        Some((self.z.len() - 1) as u16)
    }
}

/// Qui se compare à cet état, dans la vue.
struct Ronde {
    centre: Pos,
    /// Distance (m) au-delà de laquelle un zombie n'est plus suivi.
    sortie: f32,
    /// Rang de l'état.
    etat: u32,
    /// Tous, quelle que soit leur distance.
    tous: bool,
}

impl Ronde {
    /// C'est le tour du zombie `id`, de masque `masque`.
    fn passe(&self, id: u32, masque: u32) -> bool {
        self.tous || id.wrapping_add(self.etat) & masque == 0
    }

    /// Le zombie `id`, dernièrement en `pos`, serait passé sous les yeux de la ronde s'il était encore dans la vue. Entre
    /// deux anneaux, on attend le tour du plus lointain.
    fn aurait_vu(&self, id: u32, pos: Pos) -> bool {
        let d = self.centre.distance(pos) + MARGE;
        d > self.sortie + 2.0 * MARGE || self.passe(id, masque(d * d))
    }
}

/// Quand vient le tour d'un zombie, d'après le carré de sa distance à la vue : aux états dont le rang, ajouté à son
/// identifiant, n'a aucun de ces bits. Le tour d'un anneau est aussi celui de tous les anneaux plus proches : personne n'est
/// oublié en passant de l'un à l'autre.
fn masque(d2: f32) -> u32 {
    if d2 <= PROCHE * PROCHE {
        0
    } else if d2 <= MOYEN * MOYEN {
        3
    } else if d2 <= LOIN * LOIN {
        7
    } else {
        15
    }
}

/// Ce qu'une vue demanderait d'envoyer, avant tout budget.
struct Releve {
    /// Zombies de la vue.
    total: u32,
    /// Par numéro court : comparé, donc toujours en vue, à l'hystérésis près.
    presence: Vec<bool>,
    fautes: Vec<Faute>,
    /// Zombies pas encore suivis : distance au carré, identifiant, ce qu'ils sont.
    nouveaux: Vec<(f32, u32, Estime)>,
}

/// Estime trop fausse d'un zombie suivi.
struct Faute {
    /// À partir de 1 ; la plus grande part d'abord.
    priorite: f32,
    id: u32,
    n: u16,
    /// Aucune si le zombie est trop loin de l'estime : il lui faut une nouvelle pose, sous le même numéro.
    correction: Option<Correction>,
    /// Ce que le client en croira.
    vrai: Estime,
}

/// De `centre` au plus près des zombies de `tile` (m).
fn ecart(centre: Pos, tile: TileId) -> [f32; 2] {
    let au_centre = centre.vector_to(Pos { tile, local: [0.0; 2] });
    au_centre.map(|x| (x.abs() - TILE_SIZE / 2.0 - DEBORD).max(0.0))
}

/// L'estime `cru` du zombie `id`, de numéro `n`, est-elle trop fausse vue de `distance` ?
fn faute((id, n): (u32, u16), cru: Estime, vrai: Estime, vitesse: f32, distance: f32) -> Option<Faute> {
    // Immobile, la plupart le sont : le même point que [`Estime::a`], sans sinus ni cosinus.
    let estimee = if cru.vitesse() > 0.0 { cru.a(vrai.tick) } else { cru.pos.offset([0.0; 2]) };
    let d = estimee.vector_to(vrai.pos);
    // Tolérance : 0,3 m de près, 1,5 m à 1 km.
    let tolerance = 0.3 + 1.2 * distance / 1000.0;
    let dcap = f32::from((vrai.cap.wrapping_sub(cru.cap) as i8).unsigned_abs()) / 128.0;
    let dv = f32::from((vrai.ve >> 2).abs_diff(cru.ve >> 2)) / 10.0;
    // Un changement d'état part tout de suite.
    let priorite = carre(d).sqrt() / tolerance
        + if vrai.etat() != cru.etat() { 1.0 } else { 0.0 }
        + if dv > 0.8 { dv * 0.4 } else { 0.0 }
        + if vitesse > 0.3 { dcap * 0.4 } else { 0.0 };
    if priorite < 1.0 {
        return None;
    }
    let dm = d.map(|x| (x * 10.0).round());
    let proche = dm.iter().all(|x| x.abs() <= 127.0);
    let correction = proche.then(|| Correction { n, d: dm.map(|x| x as i8), cap: vrai.cap, ve: vrai.ve });
    let pos = correction.map_or(vrai.pos, |c| c.pos(estimee));
    Some(Faute { priorite, id, n, correction, vrai: Estime { pos, ..vrai } })
}

/// Le message en cours, et son coût estimé.
struct Envoi {
    ancre: TileId,
    octets: f32,
    corrections: Vec<Correction>,
    poses: Vec<Pose>,
}

impl Envoi {
    fn corriger(&mut self, c: Correction) {
        self.corrections.push(c);
        self.octets += COUT_CORRECTION;
    }

    /// Pose le zombie `n`, dont `e` devient ce que le client lira ; faux, et rien de fait, trop loin de l'ancre.
    fn poser(&mut self, n: u16, e: &mut Estime) -> bool {
        let Some(p) = Pose::new(n, self.ancre, e.pos, e.cap, e.ve) else { return false };
        e.pos = p.pos(self.ancre);
        self.poses.push(p);
        self.octets += COUT_POSE;
        true
    }
}

/// Carré de la longueur de `v`.
fn carre(v: [f32; 2]) -> f32 {
    v[0] * v[0] + v[1] * v[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;

    const VUE: Pos = Pos { tile: TileId { ix: 146, iy: 6839 }, local: [0.0; 2] };
    const LARGE: usize = 1_000_000;

    /// Un état où chaque zombie `(position, vitesse, en chasse)` a son rang pour identifiant.
    fn etat(tick: u64, zombies: &[(Pos, [f32; 2], bool)]) -> Instantane {
        let mut tiles: BTreeMap<TileId, Vec<ZombieInst>> = BTreeMap::new();
        for (id, &(p, v, chasse)) in (0u32..).zip(zombies) {
            tiles.entry(p.tile).or_default().push(ZombieInst::new(id, p.local, 0.0, v, chasse));
        }
        Instantane { tick, tiles, ..Default::default() }
    }

    /// Seize zombies à `d` m de la vue, `decale` m plus au nord.
    fn seize(d: f32, decale: f32, chasse: bool) -> Vec<(Pos, [f32; 2], bool)> {
        (0..16).map(|k| (VUE.offset([d, k as f32 + decale]), [0.0; 2], chasse)).collect()
    }

    /// Ce qui part à cet état : retraits, poses, corrections.
    fn envois(s: &mut Suivi, i: &Instantane, centre: Pos) -> [usize; 3] {
        let ServerMessage::Zombies { retraits, poses, corrections, .. } = s.maj(i, centre, 1000.0, LARGE) else {
            unreachable!()
        };
        [retraits.len(), poses.len(), corrections.len()]
    }

    #[test]
    fn plus_souvent_de_pres_qu_au_loin() {
        // À quelle distance, en chasse ou non, et combien se corrigent à chaque état.
        let anneaux = [
            (100.0, false, 16),
            (300.0, false, 4),
            (600.0, false, 2),
            (900.0, false, 1),
            (600.0, true, 8),
            (900.0, true, 8),
        ];
        for (d, chasse, par_etat) in anneaux {
            let mut s = Suivi::default();
            assert_eq!(envois(&mut s, &etat(100, &seize(d, 0.0, chasse)), VUE), [0, 16, 0], "tous au premier");
            let mut corriges = 0;
            for k in 1..=16 {
                let c = envois(&mut s, &etat(100 + k * PERIODE_ETAT, &seize(d, 5.0, chasse)), VUE);
                assert_eq!(c, [0, 0, if corriges < 16 { par_etat } else { 0 }], "à {d} m, état {k}");
                corriges += c[2];
            }
            assert_eq!(corriges, 16, "à {d} m, chacun une fois");
        }
    }

    #[test]
    fn un_mort_s_efface_a_son_tour_et_tout_de_suite_de_pres() {
        for (d, par_etat) in [(100.0, 16), (300.0, 4), (600.0, 2), (900.0, 1)] {
            let mut s = Suivi::default();
            envois(&mut s, &etat(100, &seize(d, 0.0, false)), VUE);
            let partis: Vec<usize> =
                (1..=16).map(|k| envois(&mut s, &etat(100 + k * PERIODE_ETAT, &[]), VUE)[0]).collect();
            assert_eq!(partis[0], par_etat, "à {d} m");
            assert_eq!((partis.iter().sum::<usize>(), s.suivis()), (16, 0), "à {d} m");
        }
        // La vue saute ailleurs : ceux d'avant n'attendent pas leur tour.
        let mut s = Suivi::default();
        let ici = etat(100, &seize(800.0, 0.0, false));
        envois(&mut s, &ici, VUE);
        let i = Instantane { tick: 100 + PERIODE_ETAT, ..ici };
        assert_eq!(envois(&mut s, &i, VUE.offset([-3000.0, 0.0])), [16, 0, 0]);
    }

    #[test]
    fn un_lien_lent_compare_tout() {
        let mut s = Suivi::default();
        envois(&mut s, &etat(100, &seize(800.0, 0.0, false)), VUE);
        assert_eq!(envois(&mut s, &etat(120, &seize(800.0, 5.0, false)), VUE), [0, 0, 16]);
        assert_eq!(envois(&mut s, &etat(140, &[]), VUE), [16, 0, 0]);
    }

    /// Des zombies passent d'un anneau à l'autre, la caméra aussi : personne n'est cru parti.
    #[test]
    fn personne_ne_se_perd_entre_deux_anneaux() {
        let mut s = Suivi::default();
        let mut z: Vec<(Pos, [f32; 2], bool)> = (0..2000i32)
            .map(|k| {
                let (a, d) = (k as f32 * 2.399_963, 10.0 + k as f32 * 0.35);
                let v = [(k as f32).cos(), (k as f32).sin()].map(|x| x * if k % 9 == 0 { 5.0 } else { 0.8 });
                (VUE.offset([d * a.cos(), d * a.sin()]), v, k % 9 == 0)
            })
            .collect();
        for k in 0..150u64 {
            let camera = VUE.offset([120.0 * (k as f32 * 0.1).sin(), 0.0]);
            let [retraits, ..] = envois(&mut s, &etat(100 + k * PERIODE_ETAT, &z), camera);
            assert_eq!((retraits, s.suivis()), (0, 2000), "état {k}");
            // Demi-tour toutes les 4 s : aucun ne sort de la vue.
            let sens = if (k / 40).is_multiple_of(2) { 0.1 } else { -0.1 };
            for (p, v, _) in &mut z {
                *p = p.offset(v.map(|x| x * sens));
            }
        }
    }
}
