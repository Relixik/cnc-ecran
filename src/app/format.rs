//! Durées, âges et tailles tels que l'écran les affiche.

use std::time::Duration;

/// « il y a 5 min » : l'écran n'a pas le fuseau horaire, une durée relative ne dépend pas de lui.
pub(super) fn fmt_ago(secs: u64) -> String {
    match secs {
        s if s < 60 => "à l'instant".into(),
        s if s < 3600 => format!("il y a {} min", s / 60),
        s if s < 86_400 => format!("il y a {} h", s / 3600),
        s => format!("il y a {} j", s / 86_400),
    }
}

pub(super) fn human_size(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} Mo", n as f64 / (1 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.0} ko", n as f64 / 1024.0),
        n => format!("{n} o"),
    }
}

pub(super) fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h{:02}m{:02}s", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}m{:02}s", s / 60, s % 60)
    }
}

/// Durée estimée en secondes ; « ? » si l'estimation n'en est pas une (coordonnée absurde d'un fichier abîmé).
pub(super) fn fmt_estimate(secs: f32) -> String {
    Duration::try_from_secs_f32(secs).map_or_else(|_| "?".into(), fmt_duration)
}

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
