//! Priorité des threads : la simulation passe devant ceux que personne n'attend à la milliseconde (A-02, H-05).
//!
//! Un thread par joueur, jusqu'à mille, réveillés ensemble à chaque état : à égalité, ils prendraient les cœurs au tick
//! suivant. Ils se mettent en retrait, comme un traitement par lots lancé sous `nice` à côté d'un service en ligne.

/// Ce que cède un thread en retrait (`nice`) : à charge égale, il a le dixième du temps d'un thread de la simulation.
#[cfg(target_os = "linux")]
const RETRAIT: i32 = 10;

/// Met en retrait le thread qui appelle, pour toute sa vie ; les threads qu'il lance en héritent.
#[cfg(target_os = "linux")]
pub fn en_retrait() {
    // Sous Linux, la priorité est celle d'un thread ; `None` : celui qui appelle.
    if let Err(e) = rustix::process::setpriority_process(None, RETRAIT) {
        bevy::log::debug!("priorité du thread inchangée : {e}");
    }
}

/// Ailleurs, la priorité est celle du processus entier : rien.
#[cfg(not(target_os = "linux"))]
pub fn en_retrait() {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn un_seul_thread_se_met_en_retrait() {
        let ici = || rustix::process::getpriority_process(None).unwrap();
        let avant = ici();
        let retire = std::thread::spawn(move || {
            en_retrait();
            ici()
        });
        assert_eq!(retire.join().unwrap(), RETRAIT.max(avant));
        assert_eq!(ici(), avant, "les autres gardent la leur");
    }
}
