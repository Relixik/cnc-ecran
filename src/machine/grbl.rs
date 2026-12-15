//! Protocole GRBL 1.1 : analyse des lignes reçues du contrôleur.

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pos {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Pos {
    pub fn sub(self, o: Pos) -> Pos {
        Pos {
            x: self.x - o.x,
            y: self.y - o.y,
            z: self.z - o.z,
        }
    }
    pub fn add(self, o: Pos) -> Pos {
        Pos {
            x: self.x + o.x,
            y: self.y + o.y,
            z: self.z + o.z,
        }
    }
}

/// Rapport d'état `<Idle|MPos:...|FS:...>`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    /// État brut, ex. "Idle", "Run", "Hold:0", "Alarm".
    pub state: String,
    pub mpos: Option<Pos>,
    pub wpos: Option<Pos>,
    pub wco: Option<Pos>,
    pub feed: Option<f64>,
    pub spindle: Option<f64>,
    /// Surcharges (avance, rapide, broche) en %.
    pub ov: Option<(u32, u32, u32)>,
    pub pins: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Ok,
    Error(u32),
    Alarm(u32),
    Status(Status),
    /// Message d'accueil "Grbl 1.1h ['$' for help]" (envoyé après chaque reset).
    Welcome(String),
    /// `[MSG:...]`
    Msg(String),
    /// Autres retours entre crochets : `[GC:...]`, `[G54:...]`, `[VER:...]`…
    Feedback(String),
    /// Réglage `$100=800.000`
    Setting(u32, String),
    /// Ligne de démarrage `$N0=G54` (réponse à `$N`) : G-code après le `=`, vide si la ligne n'est pas utilisée.
    Startup(u32, String),
    /// `[PRB:x,y,z:1]` : contact en coordonnées machine, et s'il a touché.
    Probe([f64; 3], bool),
    /// `[GC:G0 G54 …]` : mots de l'état modal.
    Modal(Vec<String>),
    /// `[OPT:VZH,15,128]` (réponse à `$I`) : lettres des options de compilation, et taille du tampon de réception
    /// quand la carte la donne.
    Options(String, Option<usize>),
    Other(String),
}

fn parse_pos(s: &str) -> Option<Pos> {
    let mut it = s.split(',').map(|v| v.trim().parse::<f64>());
    let x = it.next()?.ok()?;
    let y = it.next()?.ok()?;
    let z = it.next()?.ok()?;
    Some(Pos { x, y, z })
}

pub fn parse_status(s: &str) -> Option<Status> {
    let inner = s.strip_prefix('<')?.strip_suffix('>')?;
    let mut fields = inner.split('|');
    let mut st = Status {
        state: fields.next()?.to_string(),
        ..Default::default()
    };
    for f in fields {
        let Some((k, v)) = f.split_once(':') else { continue };
        match k {
            "MPos" => st.mpos = parse_pos(v),
            "WPos" => st.wpos = parse_pos(v),
            "WCO" => st.wco = parse_pos(v),
            "FS" => {
                let mut it = v.split(',');
                st.feed = it.next().and_then(|a| a.parse().ok());
                st.spindle = it.next().and_then(|a| a.parse().ok());
            }
            "F" => st.feed = v.parse().ok(),
            "Ov" => {
                let n: Vec<u32> = v.split(',').filter_map(|a| a.parse().ok()).collect();
                if n.len() == 3 {
                    st.ov = Some((n[0], n[1], n[2]));
                }
            }
            "Pn" => st.pins = Some(v.to_string()),
            _ => {}
        }
    }
    Some(st)
}

fn parse_prb(s: &str) -> Option<([f64; 3], bool)> {
    let body = s.strip_prefix("[PRB:")?.strip_suffix(']')?;
    let (pos, ok) = body.rsplit_once(':')?;
    let mut v = pos.split(',').map(|s| s.trim().parse::<f64>());
    let p = [v.next()?.ok()?, v.next()?.ok()?, v.next()?.ok()?];
    Some((p, ok == "1"))
}

/// Valeur numérique d'un réglage `$n=` ; `None` si elle est illisible (`nan` et `inf` compris).
pub fn setting_number(v: &str) -> Option<f64> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite())
}

pub fn parse_line(raw: &str) -> Line {
    let s = raw.trim();
    if s == "ok" {
        return Line::Ok;
    }
    if let Some(n) = s.strip_prefix("error:") {
        return Line::Error(n.trim().parse().unwrap_or(0));
    }
    if let Some(n) = s.strip_prefix("ALARM:") {
        return Line::Alarm(n.trim().parse().unwrap_or(0));
    }
    if s.starts_with('<')
        && let Some(st) = parse_status(s)
    {
        return Line::Status(st);
    }
    if s.starts_with("Grbl ") || s.starts_with("GrblHAL ") {
        return Line::Welcome(s.to_string());
    }
    if let Some(m) = s.strip_prefix("[MSG:").and_then(|m| m.strip_suffix(']')) {
        return Line::Msg(m.to_string());
    }
    if let Some((p, ok)) = parse_prb(s) {
        return Line::Probe(p, ok);
    }
    if let Some(gc) = s.strip_prefix("[GC:").and_then(|g| g.strip_suffix(']')) {
        return Line::Modal(gc.split_whitespace().map(String::from).collect());
    }
    if let Some(opt) = s.strip_prefix("[OPT:").and_then(|o| o.strip_suffix(']')) {
        let mut fields = opt.split(',');
        let letters = fields.next().unwrap_or_default();
        let rx_buffer = fields.nth(1).and_then(|n| n.trim().parse().ok());
        return Line::Options(letters.to_string(), rx_buffer);
    }
    if s.starts_with('[') {
        return Line::Feedback(s.to_string());
    }
    if let Some(rest) = s.strip_prefix('$')
        && let Some((k, v)) = rest.split_once('=')
    {
        if let Ok(n) = k.parse() {
            // Certains firmwares ARM32 ajoutent une description : `$22=1 (home cycle,bool)`.
            let value = v.split_once('(').map_or(v, |(value, _)| value).trim();
            return Line::Setting(n, value.to_string());
        }
        if let Some(Ok(n)) = k.strip_prefix('N').map(str::parse) {
            return Line::Startup(n, v.to_string());
        }
    }
    Line::Other(s.to_string())
}

/// Caractères utiles par ligne : `LINE_BUFFER_SIZE` de GRBL (80) moins la fin de ligne.
pub const LINE_MAX: usize = 79;

/// Première ligne trop longue pour GRBL une fois nettoyée : (numéro dans le fichier, longueur).
pub fn too_long_line(text: &str) -> Option<(usize, usize)> {
    text.lines().enumerate().find_map(|(i, l)| {
        clean_gcode_line(l)
            .filter(|c| c.len() > LINE_MAX)
            .map(|c| (i + 1, c.len()))
    })
}

/// GRBL exécute `!`, `~`, `?`, 0x18 et tout octet >= 0x80 comme commandes temps réel où qu'ils soient, et un saut de
/// ligne décalerait le comptage de caractères de la liaison.
pub fn forbidden_char(line: &str) -> bool {
    line.bytes().any(|b| !(0x20..0x7f).contains(&b) || b"!~?".contains(&b))
}

/// Première ligne (numérotation du fichier) dont la partie envoyée contient un octet que GRBL exécuterait en temps
/// réel.
pub fn forbidden_char_line(text: &str) -> Option<usize> {
    text.lines()
        .enumerate()
        .find_map(|(i, l)| clean_gcode_line(l).filter(|c| forbidden_char(c)).map(|_| i + 1))
}

/// Première ligne (numérotation du fichier) portant une commande système GRBL (`$H`, `$X`, `$J=`…) : dans un usinage
/// elle contournerait les garde-fous, et `$H` laisse GRBL muet au-delà du chien de garde de la liaison.
pub fn system_command_line(text: &str) -> Option<usize> {
    text.lines()
        .enumerate()
        .find_map(|(i, l)| clean_gcode_line(l).filter(|c| c.starts_with('$')).map(|_| i + 1))
}

/// Retire commentaires et espaces d'une ligne de G-code, et `/` que GRBL jette aussi (`protocol.c`). Renvoie None si
/// la ligne est vide.
pub fn clean_gcode_line(line: &str) -> Option<String> {
    let mut out = String::with_capacity(line.len());
    let mut in_paren = false;
    for c in line.chars() {
        match c {
            '(' => in_paren = true,
            ')' => in_paren = false,
            ';' if !in_paren => break,
            _ if in_paren => {}
            c if c.is_whitespace() || c == '/' => {}
            c => out.push(c.to_ascii_uppercase()),
        }
    }
    if out.is_empty() || out == "%" { None } else { Some(out) }
}

/// État simplifié pour l'interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Disconnected = 0,
    Idle = 1,
    Run = 2,
    Hold = 3,
    Alarm = 4,
    Moving = 5,
    Other = 6,
}

pub fn state_kind(state: &str) -> Kind {
    let base = state.split(':').next().unwrap_or("");
    match base {
        "Idle" => Kind::Idle,
        "Run" => Kind::Run,
        "Hold" | "Door" => Kind::Hold,
        "Alarm" => Kind::Alarm,
        "Jog" | "Home" => Kind::Moving,
        _ => Kind::Other,
    }
}

pub fn state_label(state: &str) -> String {
    let base = state.split(':').next().unwrap_or("");
    match base {
        "Idle" => "Prêt",
        "Run" => "Usinage",
        "Hold" => "Pause",
        "Jog" => "Déplacement",
        "Home" => "Prise d'origine",
        "Alarm" => "Alarme",
        "Door" => "Porte ouverte",
        "Check" => "Mode test",
        "Sleep" => "Veille",
        other => return other.to_string(),
    }
    .to_string()
}

pub fn alarm_text(n: u32) -> String {
    let t = match n {
        1 => "Fin de course déclenché : position perdue, refaire l'origine",
        2 => "Déplacement hors des limites logicielles",
        3 => "Reset pendant un mouvement : position perdue, refaire l'origine",
        4 => "Sonde : déjà en contact avant le palpage",
        5 => "Sonde : aucun contact pendant le palpage",
        6 => "Origine : reset pendant la prise d'origine",
        7 => "Origine : porte ouverte pendant la prise d'origine",
        8 => "Origine : impossible de dégager le fin de course",
        9 => "Origine : fin de course introuvable",
        10 => "Origine : second fin de course de l'axe double introuvable",
        _ => "",
    };
    if t.is_empty() {
        format!("Alarme {n}")
    } else {
        format!("Alarme {n} : {t}")
    }
}

pub fn error_text(n: u32) -> String {
    let t = match n {
        1 => "lettre de commande attendue",
        2 => "valeur numérique invalide ou absente",
        3 => "commande $ non reconnue par ce firmware (ex. $HZ si l'origine axe par axe n'est pas compilée)",
        4 => "valeur négative interdite",
        5 => "prise d'origine non activée ($22)",
        6 => "impulsion de pas trop courte (3 µs minimum)",
        7 => "lecture de l'EEPROM impossible : réglages remis par défaut",
        8 => "commande refusée : la machine n'est pas au repos",
        9 => "G-code bloqué pendant une alarme (faire l'origine ou débloquer) ou un déplacement manuel en cours",
        10 => "limites logicielles impossibles sans prise d'origine",
        11 => "ligne trop longue (79 caractères au maximum)",
        12 => "réglage refusé : vitesse de pas trop élevée",
        13 => "porte de sécurité ouverte",
        14 => "information ou ligne de démarrage trop longue",
        15 => "déplacement hors des limites de la machine",
        16 => "commande de déplacement invalide",
        17 => "mode laser impossible sans sortie PWM",
        20 => "commande G-code non supportée",
        21 => "deux commandes du même groupe sur une ligne",
        22 => "vitesse d'avance F non définie",
        23 => "valeur entière attendue",
        24 => "deux commandes qui utilisent les axes sur une ligne",
        25 => "mot répété sur la ligne",
        26 => "aucun axe donné alors que la commande en demande",
        27 => "numéro de ligne N invalide",
        28 => "valeur obligatoire manquante",
        29 => "repère G59.x non supporté",
        30 => "G53 n'est permis qu'avec G0 ou G1",
        31 => "axe donné sans commande qui l'utilise",
        32 => "arc sans axe dans le plan choisi",
        33 => "cible du mouvement invalide",
        34 => "arc : rayon impossible",
        35 => "arc : décalage I/J/K manquant dans le plan",
        36 => "mots inutilisés sur la ligne",
        37 => "correction de longueur d'outil : axe invalide",
        38 => "numéro d'outil trop grand",
        _ => "",
    };
    if t.is_empty() {
        format!("Erreur {n}")
    } else {
        format!("Erreur {n} : {t}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_and_modal_feedback() {
        assert_eq!(
            parse_line("[PRB:1.000,-2.500,-40.125:1]"),
            Line::Probe([1.0, -2.5, -40.125], true)
        );
        assert_eq!(parse_line("[PRB:0,0,0:0]"), Line::Probe([0.0; 3], false));
        assert!(matches!(parse_line("[PRB:x:1]"), Line::Feedback(_)));
        assert_eq!(
            parse_line("[GC:G0 G55 G17 G21 G90 G94 M3 M9 T0 F0 S0]"),
            Line::Modal(
                ["G0", "G55", "G17", "G21", "G90", "G94", "M3", "M9", "T0", "F0", "S0"]
                    .map(String::from)
                    .to_vec()
            )
        );
    }

    /// `$I` lists the compile options: `H` single-axis homing (`$HZ`), `Z` origin forced to 0 after homing.
    #[test]
    fn build_options_are_read() {
        assert_eq!(parse_line("[OPT:VZH,15,128]"), Line::Options("VZH".into(), Some(128)));
        assert_eq!(parse_line("[OPT:V,15,64]"), Line::Options("V".into(), Some(64)));
        assert_eq!(parse_line("[OPT:]"), Line::Options(String::new(), None));
        assert!(matches!(parse_line("[VER:1.1h.20190825:]"), Line::Feedback(_)));
    }

    #[test]
    fn status_mpos_wco() {
        let l = parse_line("<Idle|MPos:1.000,-2.500,3.250|FS:0,0|WCO:0.000,1.000,2.000>");
        let Line::Status(s) = l else { panic!() };
        assert_eq!(s.state, "Idle");
        assert_eq!(
            s.mpos,
            Some(Pos {
                x: 1.0,
                y: -2.5,
                z: 3.25
            })
        );
        assert_eq!(s.wco, Some(Pos { x: 0.0, y: 1.0, z: 2.0 }));
        assert_eq!(s.feed, Some(0.0));
    }

    #[test]
    fn status_hold_ov_pins() {
        let Line::Status(s) = parse_line("<Hold:0|WPos:0.0,0.0,0.0|FS:500,12000|Ov:120,100,90|Pn:XZ>") else {
            panic!()
        };
        assert_eq!(state_kind(&s.state), Kind::Hold);
        assert_eq!(s.ov, Some((120, 100, 90)));
        assert_eq!(s.spindle, Some(12000.0));
        assert_eq!(s.pins.as_deref(), Some("XZ"));
    }

    #[test]
    fn state_labels_are_sentence_case() {
        assert_eq!(state_label("Alarm:1"), "Alarme");
        assert_eq!(state_label("Check"), "Mode test");
    }

    #[test]
    fn simple_lines() {
        assert_eq!(parse_line("ok\r"), Line::Ok);
        assert_eq!(parse_line("error:9"), Line::Error(9));
        assert_eq!(parse_line("ALARM:1"), Line::Alarm(1));
        assert!(matches!(parse_line("Grbl 1.1h ['$' for help]"), Line::Welcome(_)));
        assert_eq!(
            parse_line("[MSG:Caution: Unlocked]"),
            Line::Msg("Caution: Unlocked".into())
        );
        assert_eq!(parse_line("$110=2000.000"), Line::Setting(110, "2000.000".into()));
        // ARM32 V3.8 (Genmitsu 4040-PRO MAX) ajoute une description après la valeur.
        assert_eq!(parse_line("$22=1 (home cycle,bool)"), Line::Setting(22, "1".into()));
        assert_eq!(
            parse_line("$130=400.000 (X aixs max travel:mm)\r\n"),
            Line::Setting(130, "400.000".into())
        );
    }

    #[test]
    fn unreadable_setting_values_are_not_numbers() {
        assert_eq!(setting_number("400.000"), Some(400.0));
        for v in ["", "abc", "nan", "inf", "400.000 mm"] {
            assert_eq!(setting_number(v), None, "{v:?}");
        }
    }

    #[test]
    fn gcode_cleaning() {
        assert_eq!(clean_gcode_line("G1 X10 Y2 ; commentaire").as_deref(), Some("G1X10Y2"));
        assert_eq!(clean_gcode_line("(entete) g0 z5 (fin)").as_deref(), Some("G0Z5"));
        assert_eq!(clean_gcode_line("   ; rien"), None);
        assert_eq!(clean_gcode_line("%"), None);
        // GRBL drops `/` (block delete is not supported): the travel check must see X100, as the board does.
        assert_eq!(clean_gcode_line("G0X1/00").as_deref(), Some("G0X100"));
        assert_eq!(clean_gcode_line("/"), None);
    }

    /// Every GRBL 1.1 error (1 to 38, 18 and 19 unused) and alarm (1 to 9) has a French explanation.
    #[test]
    fn every_grbl_code_is_explained() {
        for n in (1..=38).filter(|n| ![18, 19].contains(n)) {
            assert!(error_text(n).contains(" : "), "error:{n}");
        }
        for n in 1..=10 {
            assert!(alarm_text(n).contains(" : "), "ALARM:{n}");
        }
        assert!(error_text(24).contains("axes"), "{}", error_text(24));
        // GRBL also locks G-code out during a jog (protocol.c: STATE_ALARM | STATE_JOG).
        assert!(error_text(9).contains("déplacement manuel"), "{}", error_text(9));
    }

    #[test]
    fn too_long_lines_are_found_with_their_file_line() {
        let ok = format!("(long commentaire {})\nG1 X1 Y2 F100", "x".repeat(100));
        assert_eq!(too_long_line(&ok), None);
        let bad = format!("G21\n\nG1 X{} F100", "1".repeat(80));
        assert_eq!(too_long_line(&bad), Some((3, 87)));
    }

    /// GRBL runs `!`, `~`, `?` and bytes >= 0x80 as real-time commands wherever they are: a damaged file would
    /// pause, resume or toggle the coolant mid-job. Comments are stripped before sending, so they may hold them.
    #[test]
    fn realtime_bytes_in_a_file_are_found_with_their_line() {
        assert_eq!(forbidden_char_line("G21\n(pièce n°2 ! ?)\nG0 X1 ; fin ~\n"), None);
        assert_eq!(forbidden_char_line("G21\nG0 X1\nG1 X2! F100\n"), Some(3));
        assert_eq!(forbidden_char_line("G1 Xé1"), Some(1));
        assert_eq!(forbidden_char_line("G0 X1\tY2"), None, "tab is whitespace, removed");
        for example in [
            include_str!("../../gcodes/exemple_carre.nc"),
            include_str!("../../gcodes/exemple_changement_outil.nc"),
            include_str!("../../gcodes/exemple_poche.nc"),
        ] {
            assert_eq!(forbidden_char_line(example), None);
        }
    }

    /// A `$` line streamed as part of a job bypasses the guards, and `$H` silences GRBL past the link watchdog.
    #[test]
    fn system_commands_in_a_file_are_found_with_their_line() {
        assert_eq!(system_command_line("G21\n(voir $H)\nG0 X1 ; $X\n"), None);
        assert_eq!(system_command_line("G21\n\n $H\nG0 X1\n"), Some(3));
        assert_eq!(system_command_line("$J=G91X1F100"), Some(1));
    }
}
