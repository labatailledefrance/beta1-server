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

use std::collections::{HashMap, VecDeque};

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    Correction, ETAT_CHASSE, ETAT_ERRANCE, Estime, Pose, ServerMessage, cap_octet, vitesse_etat,
};

use super::Instantane;

/// Hystérésis au bord de la vue : un zombie suivi n'est retiré qu'au-delà de 108 % du rayon.
const HYSTERESIS: f32 = 1.08;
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
        let t = inst.tick;
        let ancre = centre.tile;
        let (r2, s2) = (rayon * rayon, (rayon * HYSTERESIS).powi(2));
        let mut presence = vec![false; self.z.len()];
        let mut candidats: Vec<(f32, u32, Correction, Estime)> = Vec::new();
        let mut reposes: Vec<(f32, u32, u16, Estime)> = Vec::new();
        let mut nouveaux: Vec<(f32, u32, Estime)> = Vec::new();
        let mut total = 0u32;
        let n = (rayon * HYSTERESIS / 1000.0).ceil() as i32 + 1;
        for dx in -n..=n {
            for dy in -n..=n {
                let tile = TileId { ix: ancre.ix + dx, iy: ancre.iy + dy };
                let Some(zombies) = inst.tiles.get(&tile) else { continue };
                for z in zombies {
                    let pos = Pos { tile, local: z.local };
                    let v = centre.vector_to(pos);
                    let d2 = v[0] * v[0] + v[1] * v[1];
                    if d2 > s2 {
                        continue;
                    }
                    if d2 <= r2 {
                        total += 1;
                    }
                    let vit = (z.vitesse[0] * z.vitesse[0] + z.vitesse[1] * z.vitesse[1]).sqrt();
                    let cap = cap_octet(if vit > 0.15 { z.vitesse[1].atan2(z.vitesse[0]) } else { z.cap });
                    let ve = vitesse_etat(vit, if z.chasse { ETAT_CHASSE } else { ETAT_ERRANCE });
                    let Some(&num) = self.num.get(&z.id) else {
                        if d2 <= r2 {
                            nouveaux.push((d2, z.id, Estime { pos, tick: t, cap, ve }));
                        }
                        continue;
                    };
                    presence[num as usize] = true;
                    let Some((_, es)) = self.z[num as usize] else { continue };
                    let pred = es.a(t);
                    let d = pred.vector_to(pos);
                    let ecart = (d[0] * d[0] + d[1] * d[1]).sqrt();
                    // Tolérance : 0,3 m de près, 1,5 m à 1 km.
                    let tolerance = 0.3 + 1.2 * d2.sqrt() / 1000.0;
                    let dcap = f32::from((cap.wrapping_sub(es.cap) as i8).unsigned_abs()) / 128.0;
                    let dv = (f32::from(ve >> 2) - f32::from(es.ve >> 2)).abs() / 10.0;
                    // Un changement d'état part tout de suite.
                    let prio = ecart / tolerance
                        + if (ve & 3) != (es.ve & 3) { 1.0 } else { 0.0 }
                        + if dv > 0.8 { dv * 0.4 } else { 0.0 }
                        + if vit > 0.3 { dcap * 0.4 } else { 0.0 };
                    if prio < 1.0 {
                        continue;
                    }
                    let dq = [(d[0] * 10.0).round(), (d[1] * 10.0).round()];
                    if dq[0].abs() <= 127.0 && dq[1].abs() <= 127.0 {
                        let c = Correction { n: num, d: [dq[0] as i8, dq[1] as i8], cap, ve };
                        candidats.push((prio, z.id, c, Estime { pos: c.pos(pred), tick: t, cap, ve }));
                    } else {
                        // Trop loin de l'estime pour une correction : nouvelle pose, même numéro.
                        reposes.push((prio, z.id, num, Estime { pos, tick: t, cap, ve }));
                    }
                }
            }
        }
        let mut octets = EN_TETE;
        // 1. Retraits : toujours.
        let mut retraits = Vec::new();
        for (k, x) in self.z.iter_mut().enumerate() {
            if let Some((id, _)) = x
                && !presence[k]
            {
                self.num.remove(id);
                self.libres.push_back(k as u16);
                retraits.push(k as u16);
                *x = None;
                octets += COUT_RETRAIT;
            }
        }
        // 2. Corrections et reposes, les plus fausses d'abord ; les nouveaux gardent la moitié du budget.
        let budget = budget as f32;
        let reserve = (nouveaux.len() as f32 * COUT_POSE).min((budget - octets) * 0.5);
        let mut corrections = Vec::new();
        let mut poses = Vec::new();
        enum Maj {
            Correction(Correction),
            Pose(u16),
        }
        let mut file: Vec<(f32, u32, Maj, Estime)> = candidats
            .into_iter()
            .map(|(p, id, c, e)| (p, id, Maj::Correction(c), e))
            .chain(reposes.into_iter().map(|(p, id, n, e)| (p, id, Maj::Pose(n), e)))
            .collect();
        file.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, _, maj, mut es) in file {
            let cout = if matches!(maj, Maj::Pose(_)) { COUT_POSE } else { COUT_CORRECTION };
            if octets + cout > budget - reserve {
                break;
            }
            let n = match maj {
                Maj::Correction(c) => {
                    corrections.push(c);
                    c.n
                }
                Maj::Pose(n) => {
                    let Some(p) = Pose::new(n, ancre, es.pos, es.cap, es.ve) else { continue };
                    es.pos = p.pos(ancre);
                    poses.push(p);
                    n
                }
            };
            octets += cout;
            if let Some(x) = self.z[n as usize].as_mut() {
                x.1 = es;
            }
        }
        // 3. Nouveaux, du plus proche au plus loin.
        nouveaux.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, id, mut es) in nouveaux {
            if octets + COUT_POSE > budget || self.num.len() >= SUIVIS_MAX {
                break;
            }
            let n = if self.libres.len() > RESERVE_LIBRES || self.z.len() >= u16::MAX as usize {
                match self.libres.pop_front() {
                    Some(n) => n,
                    None => break,
                }
            } else {
                self.z.push(None);
                (self.z.len() - 1) as u16
            };
            let Some(p) = Pose::new(n, ancre, es.pos, es.cap, es.ve) else { continue };
            es.pos = p.pos(ancre);
            octets += COUT_POSE;
            self.num.insert(id, n);
            self.z[n as usize] = Some((id, es));
            poses.push(p);
        }
        retraits.sort_unstable();
        poses.sort_unstable_by_key(|p| p.n);
        corrections.sort_unstable_by_key(|c| c.n);
        ServerMessage::Zombies { tick: t, ancre, total, retraits, poses, corrections }
    }
}
