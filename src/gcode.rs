//! G-code words and GRBL modal state, read from cleaned lines (`grbl::clean_gcode_line`).

/// Words of a cleaned line: (uppercase letter, value). A letter without a valid number is skipped.
pub fn words(line: &str) -> Vec<(u8, f64)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || b[j] == b'-' || b[j] == b'+') {
            j += 1;
        }
        if c.is_ascii_alphabetic()
            && let Ok(v) = line[i + 1..j].parse::<f64>()
        {
            out.push((c.to_ascii_uppercase(), v));
        }
        i = j.max(i + 1);
    }
    out
}

/// G or M number × 10, so G38.2 is 382 and M3 is 30.
pub fn code(v: f64) -> i32 {
    (v * 10.0).round() as i32
}

/// `G` word for a code × 10: 170 → "G17", 382 → "G38.2".
pub fn g_word(n: i32) -> String {
    if n % 10 == 0 {
        format!("G{}", n / 10)
    } else {
        format!("G{}.{}", n / 10, n % 10)
    }
}

/// GRBL modal state after a sequence of lines. Codes are stored × 10 (see `code`).
#[derive(Clone, Debug, PartialEq)]
pub struct Modal {
    /// Motion mode: 0, 10, 20, 30, 382…385, 800.
    pub motion: i32,
    pub absolute: bool,
    pub inches: bool,
    /// 170, 180 or 190.
    pub plane: i32,
    /// 540 to 590.
    pub wcs: i32,
    /// In program units, as written.
    pub feed: Option<f64>,
    /// 30, 40 or 50.
    pub spindle: i32,
    pub speed: Option<f64>,
}

impl Default for Modal {
    /// GRBL's state after power-up or reset.
    fn default() -> Self {
        Modal {
            motion: 0,
            absolute: true,
            inches: false,
            plane: 170,
            wcs: 540,
            feed: None,
            spindle: 50,
            speed: None,
        }
    }
}

impl Modal {
    pub fn apply(&mut self, line: &str) {
        for (c, v) in words(line) {
            let n = code(v);
            match (c, n) {
                (b'G', 0 | 10 | 20 | 30 | 382..=385 | 800) => self.motion = n,
                (b'G', 900) => self.absolute = true,
                (b'G', 910) => self.absolute = false,
                (b'G', 200) => self.inches = true,
                (b'G', 210) => self.inches = false,
                (b'G', 170 | 180 | 190) => self.plane = n,
                (b'G', 540..=590) if n % 10 == 0 => self.wcs = n,
                (b'M', 30 | 40 | 50) => self.spindle = n,
                // M2/M30 end the program: GRBL stops the spindle.
                (b'M', 20 | 300) => self.spindle = 50,
                (b'F', _) => self.feed = Some(v),
                (b'S', _) => self.speed = Some(v),
                _ => {}
            }
        }
    }

    /// State after `lines`, from GRBL's reset state.
    pub fn after(lines: &[String]) -> Self {
        let mut m = Modal::default();
        for l in lines {
            m.apply(l);
        }
        m
    }

    /// One line that puts GRBL back in this state (spindle aside). A probe mode becomes G80: an axis word left
    /// alone must not start a probe.
    pub fn restore_line(&self) -> String {
        let motion = if (382..=385).contains(&self.motion) {
            800
        } else {
            self.motion
        };
        let mut s = format!(
            "{} {} {} {} {}",
            if self.inches { "G20" } else { "G21" },
            if self.absolute { "G90" } else { "G91" },
            g_word(self.plane),
            g_word(self.wcs),
            g_word(motion)
        );
        if let Some(f) = self.feed {
            s += &format!(" F{}", crate::settings::fmt_num(f));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn words_skip_letters_without_a_number() {
        assert_eq!(words("G1X-1.5Y+2F"), [(b'G', 1.0), (b'X', -1.5), (b'Y', 2.0)]);
    }

    #[test]
    fn modal_state_follows_the_program() {
        let m = Modal::after(&lines(&["G20G91G18", "G55", "M3S12000", "G1X1F30", "G38.2Z-1F5"]));
        assert_eq!(m.motion, 382);
        assert_eq!((m.inches, m.absolute, m.plane, m.wcs), (true, false, 180, 550));
        assert_eq!((m.spindle, m.speed, m.feed), (30, Some(12000.0), Some(5.0)));
        assert_eq!(m.restore_line(), "G20 G91 G18 G55 G80 F5");
        let m = Modal::after(&lines(&["G1Z-1F150", "X5", "M30"]));
        assert_eq!(m.restore_line(), "G21 G90 G17 G54 G1 F150");
        assert_eq!(m.spindle, 50);
        assert_eq!(Modal::default().restore_line(), "G21 G90 G17 G54 G0");
    }
}
