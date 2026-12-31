//! **Un véhicule vient chercher les siens** (D-01) : des hommes envoyés loin, sans véhicule près d'eux qui y aille, voient venir
//! un de ceux de leur groupe, de leur section ou de leur compagnie ([`Organigramme::cadres`]), dans cet ordre.
//!
//! - Lequel : vide, libre de partir (il tient sa place, ou il va au même endroit), le plus proche, et pas à plus de
//!   [`DETOUR`] fois le chemin de l'homme. Ceux qui sont près du premier servi montent avec lui.
//! - Il reçoit l'ordre d'aller près d'eux, et eux de l'attendre. Arrivé, il les appelle à bord ; tous montés, ou les
//!   retardataires oubliés, il reçoit l'ordre d'aller où ils vont.
//!
//! Rien d'autre n'est retenu que l'appel ([`Etape::Appelee`]) : qu'un véhicule vienne se lit à son ordre, qui mène plus près
//! d'eux que de leur but ([`vient`]). Un joueur ou un chef qui lui en donne un autre le reprend, et ils cherchent ailleurs.
//!
//! [`Organigramme::cadres`]: crate::commandement::Organigramme::cadres

use std::collections::{BTreeMap, BTreeSet};

use beta1_common::catalogue::ReglesMarche;
use beta1_common::geo::Pos;
use beta1_common::protocol::Consigne;

use super::{Accueil, Emmenee, Etape, Marcheuse, Motorises, Scene, Sortie, Transport};
use crate::app::ticks_de;

/// Un véhicule fait au plus ce nombre de fois le chemin de l'homme qu'il vient chercher, et au plus [`DETOUR_MAX`].
const DETOUR: f32 = 3.0;
/// Il ne vient pas de plus loin (m).
const DETOUR_MAX: f32 = 3_000.0;
/// Il s'arrête à cette distance de l'homme (m), pour ne pas lui rouler dessus.
const ECART: f32 = 8.0;
/// Il est rendu à cette distance du point où on l'attend (m).
const RENDU: f32 = 30.0;
/// Allure (m/s) à laquelle on compte qu'il vient, détours compris.
const ALLURE: f32 = 4.0;

/// Le véhicule envoyé en `b` vient chercher l'homme qui est en `pos` et qui va en `but`.
pub(super) fn vient(b: Pos, pos: Pos, but: Pos) -> bool {
    b.distance(pos) < b.distance(but)
}

impl Transport {
    /// Il est au bout de son ordre, arrêté : là où il vient chercher quelqu'un, s'il venait.
    pub(super) fn venu(&self) -> bool {
        !self.en_panne && self.a_l_arret && self.but.is_some_and(|b| self.arrive || self.pos.distance(b) <= RENDU)
    }

    /// Ce qu'il fait pour celle qu'il a appelée, qui est en `pos` et va en `but`.
    pub(super) fn accueil(&self, pos: Pos, but: Pos, regles: &ReglesMarche) -> Accueil {
        let venu = self.venu();
        let pres = self.pos.distance(pos) <= 2.0 * regles.rayon;
        match self.but {
            Some(b) if self.en_route() && !venu && vient(b, pos, but) => Accueil::Vient,
            Some(_) if (venu || self.en_route()) && pres && self.a_l_arret => Accueil::Monte,
            Some(_) if self.en_route() && pres => Accueil::Attend,
            _ => Accueil::Aucun,
        }
    }
}

/// Où un véhicule va prendre des hommes, et où il les mène.
#[derive(Debug, Clone, Copy)]
struct Course {
    prise: Pos,
    but: Pos,
}

impl Scene {
    /// Distance à laquelle le véhicule `t`, déjà en `course` pour d'autres ou non, prendrait `m` ; `None` : il ne vient pas.
    fn detour(&self, t: &Transport, course: Option<&Course>, m: &Marcheuse) -> Option<f32> {
        if t.libres == 0 {
            return None;
        }
        if let Some(c) = course {
            let d = c.prise.distance(m.pos);
            return (d <= self.regles.rayon && self.meme_but(m, c.but)).then_some(d);
        }
        let d = t.pos.distance(m.pos);
        let libre = t.but.is_none_or(|b| t.arrive || self.meme_but(m, b));
        (libre && d <= (DETOUR * m.pos.distance(m.but)).min(DETOUR_MAX)).then_some(d)
    }
}

/// Où s'arrête, pour prendre l'homme en `pos`, un véhicule qui vient de `depuis` : juste avant lui ; déjà près, là où il est.
fn prise(depuis: Pos, pos: Pos) -> Pos {
    let v = pos.vector_to(depuis);
    let d = v[0].hypot(v[1]);
    if d <= RENDU { depuis } else { pos.offset([v[0] / d * ECART, v[1] / d * ECART]) }
}

impl Motorises {
    /// Envoie des véhicules vers celles des `marcheuses` qui n'en ont pas trouvé près d'elles ; `cadres` : les formations dont
    /// celle-ci partage les véhicules, la sienne d'abord. Rend ceux qui partent.
    pub(super) fn chercher(
        &mut self,
        s: &mut Scene,
        marcheuses: Vec<Marcheuse>,
        cadres: impl Fn(u32) -> Vec<u32>,
        sortie: &mut Sortie,
    ) -> BTreeSet<u32> {
        if marcheuses.is_empty() {
            return BTreeSet::new();
        }
        let pris: BTreeSet<u32> = self.emmenees.values().map(|x| x.vehicule).collect();
        let mut parc: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&n, t) in s.transports.iter().filter(|&(n, t)| t.disponible && !t.en_panne && !pris.contains(n)) {
            for c in cadres(t.formation) {
                parc.entry(c).or_default().push(n);
            }
        }
        let mut courses: BTreeMap<u32, Course> = BTreeMap::new();
        let mut attendent = Vec::new();
        for m in marcheuses {
            // Dans la plus petite formation qui en a un : celui qui vient déjà par ici, puis le plus proche.
            let du_cadre = |c: u32| {
                let siens = parc.get(&c).into_iter().flatten();
                let viennent = siens.filter_map(|n| {
                    let course = courses.get(n);
                    Some((course.is_none(), s.detour(s.transports.get(n)?, course, &m)?, *n))
                });
                viennent.min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)))
            };
            let Some((_, _, vehicule)) = cadres(m.formation).into_iter().find_map(du_cadre) else { continue };
            let Some(t) = s.transports.get_mut(&vehicule) else { continue };
            t.libres -= 1;
            let course = *courses.entry(vehicule).or_insert(Course { prise: prise(t.pos, m.pos), but: m.but });
            let trajet = t.pos.distance(course.prise) / ALLURE;
            let jusqu_a = s.tick + ticks_de(s.regles.attente + trajet);
            attendent.push(m.numero);
            self.emmenees
                .insert(m.numero, Emmenee { vehicule, etape: Etape::Appelee { jusqu_a }, consigne: m.consigne });
        }
        if !attendent.is_empty() {
            attendent.sort_unstable();
            sortie.push((attendent, Consigne::Tenir));
        }
        sortie.extend(courses.iter().map(|(n, c)| (vec![*n], Consigne::Rejoindre { but: c.prise })));
        courses.into_keys().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::Ordre;
    use super::super::tests::{GRIFFON, en, marcheuse, places, scene, transport};
    use super::*;

    /// Un véhicule de la formation `formation`, en `x`, sans rien à faire.
    fn au_repos(formation: u32, x: f32, libres: usize) -> Transport {
        Transport { but: None, disponible: true, ..transport(formation, x, libres) }
    }

    /// Les formations 1 et 2 sont deux groupes de la section 0 ; la 7 est ailleurs.
    fn cadres(n: u32) -> Vec<u32> {
        if matches!(n, 1 | 2) { vec![n, 0] } else { vec![n] }
    }

    /// Ceux que vont chercher les véhicules de `s`, et les ordres donnés.
    fn chercher(s: &mut Scene, marcheuses: Vec<Marcheuse>) -> (Motorises, Sortie) {
        let (mut m, mut sortie) = (Motorises::default(), Sortie::new());
        m.chercher(s, marcheuses, cadres, &mut sortie);
        (m, sortie)
    }

    /// Le véhicule du groupe d'abord, puis celui de la section, même plus près ; ni celui d'une autre, ni un trop lointain, ni
    /// un occupé.
    #[test]
    fn un_des_leurs_vient() {
        let mut s =
            scene(vec![(GRIFFON, au_repos(1, 900.0, 8)), (10, au_repos(2, 300.0, 8)), (11, au_repos(7, 250.0, 8))]);
        let (m, sortie) = chercher(&mut s, vec![marcheuse(1, 1), marcheuse(2, 1)]);
        assert_eq!(places(&m), [(1, GRIFFON), (2, GRIFFON)]);
        let vers = Consigne::Rejoindre { but: en(ECART) };
        assert_eq!(sortie, [(vec![1, 2], Consigne::Tenir), (vec![GRIFFON], vers)]);
        s.transports.remove(&GRIFFON);
        assert_eq!(places(&chercher(&mut s, vec![marcheuse(1, 1)]).0), [(1, 10)]);
        assert!(places(&chercher(&mut s, vec![marcheuse(1, 3)]).0).is_empty(), "celui d'une autre section reste");
        let occupe = Transport { disponible: false, ..au_repos(1, 300.0, 8) };
        for t in [
            occupe,
            au_repos(1, 3_100.0, 8),
            au_repos(1, 300.0, 0),
            Transport { en_panne: true, ..au_repos(1, 300.0, 8) },
        ] {
            let mut s = scene(vec![(GRIFFON, t)]);
            assert!(places(&chercher(&mut s, vec![marcheuse(1, 1)]).0).is_empty());
        }
        // Pour cent vingt mètres, il ne vient pas d'un kilomètre.
        let mut s = scene(vec![(GRIFFON, au_repos(1, 1_000.0, 8))]);
        let pres = Marcheuse { but: en(120.0), ..marcheuse(1, 1) };
        assert!(places(&chercher(&mut s, vec![pres]).0).is_empty());
    }

    /// Il roule vers eux, les attend, tous, puis les mène à leur but.
    #[test]
    fn il_vient_attend_et_repart() {
        let mut s = scene(vec![(GRIFFON, au_repos(1, 900.0, 8))]);
        let (mut m, _) = chercher(&mut s, vec![marcheuse(1, 1), marcheuse(2, 1)]);
        let mut avancer = |s: &Scene| {
            let mut sortie = Sortie::new();
            let approchent = m.avancer(s, &mut sortie);
            m.relever(&approchent);
            (sortie, m.attend(GRIFFON))
        };
        for n in [1, 2] {
            s.a_terre.insert(n, (Ordre::Tenir, en(0.0)));
        }
        // À l'arrêt le temps de trouver son chemin, il n'appelle encore personne.
        s.transports.get_mut(&GRIFFON).unwrap().but = Some(en(ECART));
        assert_eq!(avancer(&s), (vec![], false));
        s.transports.get_mut(&GRIFFON).unwrap().pos = en(12.0);
        assert_eq!(avancer(&s), (vec![(vec![1, 2], Consigne::Embarquer { vehicule: GRIFFON })], true));
        s.a_terre.clear();
        s.a_bord.insert(1, GRIFFON);
        s.a_terre.insert(2, (Ordre::Embarquer { vehicule: GRIFFON, but: en(12.0) }, en(5.0)));
        s.transports.get_mut(&GRIFFON).unwrap().arrive = true;
        assert_eq!(avancer(&s), (vec![], true), "il attend la seconde");
        s.a_terre.clear();
        s.a_bord.insert(2, GRIFFON);
        assert_eq!(avancer(&s), (vec![(vec![GRIFFON], Consigne::Rejoindre { but: en(3000.0) })], false));
        // En route, elles restent à bord.
        let t = s.transports.get_mut(&GRIFFON).unwrap();
        (t.but, t.arrive) = (Some(en(3000.0)), false);
        assert_eq!(avancer(&s), (vec![], false));
    }

    /// Repris par un autre ordre, il ne vient plus : elles repartent, et en chercheront un autre.
    #[test]
    fn repris_il_ne_vient_plus() {
        let mut s = scene(vec![(GRIFFON, au_repos(1, 900.0, 8))]);
        let (mut m, _) = chercher(&mut s, vec![marcheuse(1, 1)]);
        s.a_terre.insert(1, (Ordre::Tenir, en(0.0)));
        s.transports.get_mut(&GRIFFON).unwrap().but = Some(en(9000.0));
        let mut sortie = Sortie::new();
        m.avancer(&s, &mut sortie);
        assert_eq!(sortie, [(vec![1], Consigne::Rejoindre { but: en(3000.0) })]);
        assert_eq!(m, Motorises::default());
    }

    /// Il s'arrête juste avant l'homme ; déjà près de lui, il ne bouge pas.
    #[test]
    fn ou_il_s_arrete() {
        assert_eq!(prise(en(500.0), en(100.0)), en(100.0 + ECART));
        assert_eq!(prise(en(110.0), en(100.0)), en(110.0));
    }
}
