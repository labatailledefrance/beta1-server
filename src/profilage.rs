//! Profilage (feature `profilage`, banc d'essai) : temps passé dans chaque système Bevy,
//! donné par le bilan des ticks ([`crate::app`]). Les spans `system` de Bevy (feature `trace`)
//! sont chronométrés à l'entrée et à la sortie, comme un traceur chronomètre chaque appel d'un
//! service. Coupé en release : un span coûte à chaque passage dans chaque système.
//!
//! Bevy crée le span d'un système avec le système : le subscriber doit être installé avant de
//! construire l'`App` ([`installer`]), sans quoi ces spans restent éteints.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use bevy::log::tracing::field::{Field, Visit};
use bevy::log::tracing::{Subscriber, span};
use bevy::log::tracing_subscriber::filter::filter_fn;
use bevy::log::tracing_subscriber::layer::{Context, SubscriberExt};
use bevy::log::tracing_subscriber::registry::LookupSpan;
use bevy::log::tracing_subscriber::{EnvFilter, Layer, fmt, registry};

/// Systèmes donnés par le bilan : les plus coûteux.
const AFFICHES: usize = 20;
/// Cible des spans de [`mesure!`](crate::mesure) : allumés ici seulement.
pub const CIBLE: &str = "lbdf_mesure";
/// Systèmes de Bevy qui enveloppent un schedule entier : ni comptés ni donnés.
const ENVELOPPES: [&str; 3] = ["main_schedule::", "run_fixed_main_schedule", "app::finir_phase"];

/// Temps cumulé d'un système sur la fenêtre du bilan.
#[derive(Debug, Default, Clone, Copy)]
struct Cumul {
    /// Temps total (ms).
    total: f64,
    /// Passages.
    passages: u32,
    /// Passage le plus long (ms).
    max: f32,
}

fn releve() -> MutexGuard<'static, HashMap<Arc<str>, Cumul>> {
    static RELEVE: OnceLock<Mutex<HashMap<Arc<str>, Cumul>>> = OnceLock::new();
    RELEVE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Nom du système d'un span `system`.
struct Nom(Arc<str>);
/// Entrée dans le span en cours.
struct Entree(Instant);

/// Lit le champ `name` d'un span.
struct VisiteurNom(Option<String>);

impl Visit for VisiteurNom {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "name" {
            self.0 = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "name" && self.0.is_none() {
            self.0 = Some(format!("{value:?}").trim_matches('"').to_owned());
        }
    }
}

/// Couche qui chronomètre les spans `system`.
struct Chronometre;

impl<S> Layer<S> for Chronometre
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &span::Attributes<'_>, id: &span::Id, ctx: Context<'_, S>) {
        // Mesure à l'intérieur d'un système ([`mesure!`](crate::mesure)) : son nom suffit.
        if attrs.metadata().target() == CIBLE {
            if let Some(s) = ctx.span(id) {
                s.extensions_mut().replace(Nom(Arc::from(format!("· {}", attrs.metadata().name()))));
            }
            return;
        }
        if attrs.metadata().name() != "system" {
            return;
        }
        let mut v = VisiteurNom(None);
        attrs.record(&mut v);
        if let (Some(nom), Some(s)) = (v.0, ctx.span(id))
            && !ENVELOPPES.iter().any(|e| nom.contains(e))
        {
            let court = nom.strip_prefix("beta1_server::").unwrap_or(&nom);
            s.extensions_mut().replace(Nom(Arc::from(court)));
        }
    }

    fn on_enter(&self, id: &span::Id, ctx: Context<'_, S>) {
        if let Some(s) = ctx.span(id) {
            let mut x = s.extensions_mut();
            if x.get_mut::<Nom>().is_some() {
                x.replace(Entree(Instant::now()));
            }
        }
    }

    fn on_exit(&self, id: &span::Id, ctx: Context<'_, S>) {
        let Some(s) = ctx.span(id) else { return };
        let mut x = s.extensions_mut();
        let Some(Entree(debut)) = x.remove::<Entree>() else { return };
        let ms = debut.elapsed().as_secs_f32() * 1000.0;
        let Some(Nom(nom)) = x.get_mut::<Nom>() else { return };
        let mut r = releve();
        let c = r.entry(nom.clone()).or_default();
        c.total += f64::from(ms);
        c.passages += 1;
        c.max = c.max.max(ms);
    }
}

/// Installe le subscriber global : journal au format de Bevy (niveau `info`, ou `RUST_LOG`)
/// et chronomètre des systèmes. À appeler avant de construire l'`App`, à la place du
/// `LogPlugin`.
pub fn installer() {
    let defaut = format!("info,{CIBLE}=trace");
    let filtre = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(defaut));
    // Le journal ne voit que les événements : pas de spans des systèmes devant chaque ligne.
    let journal = fmt::Layer::default().with_writer(std::io::stderr).with_filter(filter_fn(|m| m.is_event()));
    let abonne = registry().with(filtre).with(journal).with(Chronometre);
    if bevy::log::tracing::subscriber::set_global_default(abonne).is_err() {
        eprintln!("profilage : un subscriber est déjà installé, systèmes non chronométrés");
    }
}

/// Les systèmes les plus coûteux de la fenêtre, pour le bilan : part du temps des ticks
/// (`ticks_ms`), temps moyen et maximum d'un passage. Remet le relevé à zéro.
pub fn bilan(ticks_ms: f32) -> String {
    let mut l: Vec<(Arc<str>, Cumul)> = releve().drain().collect();
    l.sort_by(|a, b| b.1.total.total_cmp(&a.1.total).then_with(|| a.0.cmp(&b.0)));
    l.iter()
        .take(AFFICHES)
        .map(|(nom, c)| {
            format!(
                "{nom} {:.1} % (moy {:.2}, max {:.1} ms)",
                100.0 * c.total / f64::from(ticks_ms.max(f32::MIN_POSITIVE)),
                c.total / f64::from(c.passages.max(1)),
                c.max
            )
        })
        .collect::<Vec<_>>()
        .join(" ; ")
}
