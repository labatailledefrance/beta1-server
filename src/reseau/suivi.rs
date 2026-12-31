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

use std::collections::VecDeque;

use bevy::platform::collections::HashMap;

use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::{Correction, Estime, Pose, ServerMessage};

use super::Instantane;

/// Hystérésis au bord de la vue : un zombie suivi n'est retiré qu'au-delà de 108 % du rayon.
const HYSTERESIS: f32 = 1.08;
/// Ce dont un zombie montré en chemin peut dépasser le bord de sa tile (m).
const DEBORD: f32 = 10.0;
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
        let Releve { total, presence, fautes, nouveaux } = self.relever(inst, centre, rayon);
        let mut retraits = self.retirer(&presence);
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

    /// Compare ce que le client croit à ce qui est, dans la vue.
    fn relever(&self, inst: &Instantane, centre: Pos, rayon: f32) -> Releve {
        let (r2, s2) = (rayon * rayon, (rayon * HYSTERESIS).powi(2));
        let presence = vec![false; self.z.len()];
        let mut r = Releve { total: 0, presence, fautes: Vec::new(), nouveaux: Vec::new() };
        let (n, TileId { ix, iy }) = ((rayon * HYSTERESIS / 1000.0).ceil() as i32 + 1, centre.tile);
        for tile in (-n..=n).flat_map(|dx| (-n..=n).map(move |dy| TileId { ix: ix + dx, iy: iy + dy })) {
            // Une tile hors de la vue ne se lit pas : la plupart, dans le carré qui entoure un disque.
            let Some(zombies) = inst.tiles.get(&tile).filter(|_| carre(ecart(centre, tile)) <= s2) else { continue };
            for z in zombies {
                let pos = Pos { tile, local: z.local };
                let d2 = carre(centre.vector_to(pos));
                if d2 > s2 {
                    continue;
                }
                let en_vue = d2 <= r2;
                r.total += u32::from(en_vue);
                let vrai = Estime { pos, tick: inst.tick, cap: z.cap, ve: z.ve };
                let Some(&n) = self.num.get(&z.id) else {
                    if en_vue {
                        r.nouveaux.push((d2, z.id, vrai));
                    }
                    continue;
                };
                r.presence[usize::from(n)] = true;
                if let Some((id, cru)) = self.z[usize::from(n)] {
                    r.fautes.extend(faute((id, n), cru, vrai, z.vitesse, d2.sqrt()));
                }
            }
        }
        r
    }

    /// Oublie les zombies sortis de la vue ; rend leurs numéros. Toujours envoyés, quel que soit le budget.
    fn retirer(&mut self, presence: &[bool]) -> Vec<u16> {
        let mut retraits = Vec::new();
        for (k, x) in self.z.iter_mut().enumerate().filter(|x| !presence[x.0]) {
            if let Some((id, _)) = x.take() {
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

/// Ce qu'une vue demanderait d'envoyer, avant tout budget.
struct Releve {
    /// Zombies de la vue.
    total: u32,
    /// Par numéro court : toujours en vue, à l'hystérésis près.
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
