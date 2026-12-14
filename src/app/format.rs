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

/// « 1 200 », « -1 234.5 » : chiffres groupés par trois (espace insécable), comme DESIGN.md le demande.
pub(super) fn group_thousands(num: &str) -> String {
    let (sign, rest) = num.strip_prefix('-').map_or(("", num), |r| ("-", r));
    let (int, frac) = rest.split_once('.').map_or((rest, None), |(i, f)| (i, Some(f)));
    if !int.bytes().all(|b| b.is_ascii_digit()) {
        return num.to_string();
    }
    let mut out = String::from(sign);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// Relit un nombre affiché par l'écran, espaces de groupement compris.
pub(super) fn parse_num(s: &str) -> Option<f64> {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .parse()
        .ok()
}

/// « 120 % » : la valeur d'une correction telle que l'écran l'affiche.
pub(super) fn percent(v: u32) -> String {
    format!("{v}\u{a0}%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(group_thousands("1500"), "1\u{a0}500");
        assert_eq!(group_thousands("-1234.5"), "-1\u{a0}234.5");
        assert_eq!(group_thousands("999"), "999");
        assert_eq!(group_thousands("12345678"), "12\u{a0}345\u{a0}678");
        assert_eq!(group_thousands("abc"), "abc");
    }

    #[test]
    fn reads_back_grouped_numbers_and_percents() {
        assert_eq!(parse_num("1\u{a0}500"), Some(1500.0));
        assert_eq!(parse_num(" 0.1 "), Some(0.1));
        assert_eq!(parse_num(percent(120).trim_end_matches('%')), Some(120.0));
    }
}
