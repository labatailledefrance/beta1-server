//! File de production d'un site (A-09) : ses tâches, la première en cours. Chacune garde ce que son lot a déjà reçu :
//! passer devant une autre ne lui fait rien perdre. Une tâche sans fin est toujours la dernière.

use beta1_common::catalogue::{IdRecette, Recette};
use beta1_common::protocol::{GesteFile, MAX_FILE, MAX_LOTS_TACHE, TacheVue};

/// Des lots d'une même recette.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tache {
    /// Sa recette (indice dans celles du catalogue).
    pub(super) recette: u16,
    /// Lots qui lui restent, celui en cours compris ; 0 : sans fin.
    lots: u16,
    /// Part de chaque intrant déjà reçue pour son lot, dans l'ordre de la recette, de 0 à 1.
    pub(super) recus: Vec<f32>,
    /// L'engin de ce lot est fini, et proposé : il n'a pas encore de place.
    pub(super) propose: bool,
}

impl Tache {
    /// Part faite de son lot : celle de l'intrant le moins servi.
    pub(super) fn avancement(&self) -> f32 {
        self.recus.iter().copied().fold(1.0, f32::min)
    }
}

/// Les tâches d'un site, dans l'ordre où il les fera.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct File(Vec<Tache>);

crate::etat::format::sauver_struct!(Tache { recette, lots, recus, propose });
crate::etat::format::sauver_newtype!(File);

impl File {
    /// Sans fin, une seule recette.
    pub(super) fn sans_fin(id: IdRecette, r: &Recette) -> File {
        let mut file = File::default();
        file.ajouter(id.0, 0, r);
        file
    }

    /// Rien à faire.
    pub(super) fn vide(&self) -> bool {
        self.0.is_empty()
    }

    /// La tâche en cours.
    pub(super) fn en_cours(&self) -> Option<&Tache> {
        self.0.first()
    }

    /// La tâche en cours, à faire avancer.
    pub(super) fn en_cours_mut(&mut self) -> Option<&mut Tache> {
        self.0.first_mut()
    }

    /// La tâche dont l'engin est proposé, celle en cours d'abord.
    pub(super) fn proposee(&self) -> Option<usize> {
        self.0.iter().position(|t| t.propose)
    }

    /// Le lot de la tâche `place` est rendu : le suivant commence, ou la tâche est finie. Rend sa recette.
    pub(super) fn rendre(&mut self, place: usize) -> Option<IdRecette> {
        let t = self.0.get_mut(place)?;
        let recette = IdRecette(t.recette);
        t.recus.fill(0.0);
        t.propose = false;
        if t.lots == 1 {
            self.0.remove(place);
        } else {
            t.lots = t.lots.saturating_sub(1);
        }
        Some(recette)
    }

    /// Ce qu'en voit le client.
    pub(super) fn vue(&self) -> Vec<TacheVue> {
        let vue = |t: &Tache| TacheVue {
            recette: t.recette,
            lots: t.lots,
            avancement: (t.avancement() * f32::from(u8::MAX)) as u8,
        };
        self.0.iter().map(vue).collect()
    }

    /// Le geste d'un joueur ; `recette` : celles que le site sait faire. `false` : rien ne change.
    pub(super) fn changer<'a>(&mut self, geste: GesteFile, recette: impl Fn(IdRecette) -> Option<&'a Recette>) -> bool {
        match geste {
            GesteFile::Ajouter { recette: id, lots } => {
                recette(IdRecette(id)).is_some_and(|r| self.ajouter(id, lots.min(MAX_LOTS_TACHE), r))
            }
            GesteFile::Retirer { place, recette } => {
                let la = self.la(place, recette);
                la.map(|k| self.0.remove(k)).is_some()
            }
            GesteFile::Deplacer { place, recette, vers } => self.deplacer(place, recette, vers),
            GesteFile::Vider => !std::mem::take(&mut self.0).is_empty(),
        }
    }

    /// La place `place`, si sa tâche a bien cette recette.
    fn la(&self, place: u8, recette: u16) -> Option<usize> {
        let k = usize::from(place);
        self.0.get(k).is_some_and(|t| t.recette == recette).then_some(k)
    }

    /// Tâches qui ont une fin : elles précèdent toutes celle qui n'en a pas.
    fn finies(&self) -> usize {
        self.0.iter().take_while(|t| t.lots > 0).count()
    }

    fn ajouter(&mut self, recette: u16, lots: u16, r: &Recette) -> bool {
        let n = self.finies();
        let nouvelle = Tache { recette, lots, recus: vec![0.0; r.intrants.len()], propose: false };
        if lots == 0 {
            if self.0.get(n).is_some_and(|t| t.recette == recette) {
                return false;
            }
            self.0.truncate(n);
        } else if let Some(t) = n.checked_sub(1).and_then(|k| self.0.get_mut(k)).filter(|t| t.recette == recette) {
            let total = t.lots.saturating_add(lots).min(MAX_LOTS_TACHE);
            return std::mem::replace(&mut t.lots, total) != total;
        }
        if self.0.len() >= MAX_FILE {
            return false;
        }
        self.0.insert(n, nouvelle);
        true
    }

    fn deplacer(&mut self, place: u8, recette: u16, vers: u8) -> bool {
        let n = self.finies();
        let Some(k) = self.la(place, recette).filter(|k| *k < n) else { return false };
        let vers = usize::from(vers).min(n - 1);
        if k == vers {
            return false;
        }
        let t = self.0.remove(k);
        self.0.insert(vers, t);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r() -> Recette {
        let intrants = vec![(beta1_common::catalogue::IdRessource(0), 10.0)];
        Recette { id: "x".into(), intrants, produits: vec![], engin: None, duree: 60.0 }
    }

    /// Fait ces gestes, et rend la file : (recette, lots).
    fn apres(file: &mut File, gestes: &[GesteFile]) -> Vec<(u16, u16)> {
        let r = r();
        for g in gestes {
            file.changer(*g, |id| (id.0 < 10).then_some(&r));
        }
        file.0.iter().map(|t| (t.recette, t.lots)).collect()
    }

    fn ajouter(recette: u16, lots: u16) -> GesteFile {
        GesteFile::Ajouter { recette, lots }
    }

    #[test]
    fn celle_sans_fin_reste_la_derniere() {
        let mut f = File::sans_fin(IdRecette(1), &r());
        assert_eq!(apres(&mut f, &[ajouter(2, 3), ajouter(3, 1), ajouter(3, 2)]), [(2, 3), (3, 3), (1, 0)]);
        assert_eq!(apres(&mut f, &[ajouter(4, 0)]), [(2, 3), (3, 3), (4, 0)]);
        let monter = GesteFile::Deplacer { place: 2, recette: 4, vers: 0 };
        assert_eq!(apres(&mut f, &[monter]), [(2, 3), (3, 3), (4, 0)]);
        let descendre = GesteFile::Deplacer { place: 0, recette: 2, vers: 9 };
        assert_eq!(apres(&mut f, &[descendre]), [(3, 3), (2, 3), (4, 0)]);
        assert_eq!(apres(&mut f, &[ajouter(10, 1)]).len(), 3, "une recette qu'il ne sait pas faire");
        assert_eq!(apres(&mut f, &[GesteFile::Vider]), []);
    }

    #[test]
    fn deplacer_ne_perd_rien() {
        let mut f = File::default();
        apres(&mut f, &[ajouter(1, 2), ajouter(2, 1)]);
        f.0[0].recus[0] = 0.75;
        apres(&mut f, &[GesteFile::Deplacer { place: 1, recette: 2, vers: 0 }]);
        assert_eq!((f.0[0].recette, f.0[1].avancement()), (2, 0.75));
        // Un autre joueur a déjà changé la file : la tâche visée n'y est plus.
        assert_eq!(apres(&mut f, &[GesteFile::Retirer { place: 0, recette: 1 }]), [(2, 1), (1, 2)]);
    }

    #[test]
    fn une_tache_finie_laisse_la_suivante() {
        let mut f = File::default();
        apres(&mut f, &[ajouter(1, 2), ajouter(2, 0)]);
        assert_eq!((f.rendre(0), f.vue()[0].lots), (Some(IdRecette(1)), 1));
        f.rendre(0);
        f.rendre(0);
        assert_eq!(apres(&mut f, &[]), [(2, 0)]);
    }

    #[test]
    fn une_file_est_bornee() {
        let mut f = File::default();
        let gestes: Vec<GesteFile> = (0..40).map(|k| ajouter(k % 2, MAX_LOTS_TACHE)).collect();
        let pleine = apres(&mut f, &gestes);
        assert_eq!((pleine.len(), pleine[0]), (MAX_FILE, (0, MAX_LOTS_TACHE)));
    }
}
