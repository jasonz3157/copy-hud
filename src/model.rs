use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transparency(u8);

impl Transparency {
    pub fn new(percent: u32) -> Option<Self> {
        (percent <= 99).then_some(Self(percent as u8))
    }

    pub fn percent(self) -> u32 {
        u32::from(self.0)
    }

    // Apply the fade and the user's setting together, rounding only once.
    pub fn alpha(self, fade: f32) -> u8 {
        (255.0 * f32::from(100 - self.0) * fade / 100.0).round() as u8
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub width: u32,
    pub duration_ms: u32,
    pub transparency: Transparency,
    pub ignored: Vec<String>,
    pub winshun_screenshots_only: bool,
    pub show_source_icon: bool,
    pub hide_tray_icon: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            width: 420,
            duration_ms: 1500,
            transparency: Transparency::default(),
            ignored: vec![],
            winshun_screenshots_only: false,
            show_source_icon: true,
            hide_tray_icon: false,
        }
    }
}

fn basename(path: &str) -> String {
    let name = path
        .trim()
        .trim_matches('"')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_lowercase();
    if name.is_empty() || name.ends_with(".exe") {
        name
    } else {
        format!("{name}.exe")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewPolicy {
    Skip,
    ImageOnly,
    TextOrImage,
}

impl Settings {
    pub fn new(width: u32, duration_ms: u32, processes: &str) -> Result<Self, &'static str> {
        if !(120..=1600).contains(&width) {
            return Err("最大宽度应为 120 到 1600 之间的整数。");
        }
        if !(500..=10000).contains(&duration_ms) {
            return Err("显示时长应为 500 到 10000 之间的整数。");
        }
        let mut ignored = Vec::new();
        for line in processes.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let name = basename(line);
            if name == ".exe"
                || name.is_empty()
                || name.contains(['*', '?', ':', '"', '|', '<', '>'])
            {
                return Err("请每行输入一个有效的进程名，例如 notepad.exe，不支持通配符。");
            }
            ignored.push(name);
        }
        ignored.sort();
        ignored.dedup();
        Ok(Self {
            width,
            duration_ms,
            ignored,
            ..Self::default()
        })
    }

    // The opt-in exception is scoped to this basename AND a marked image.
    // Never use text as a fallback for a missing or malformed screenshot.
    pub fn preview_policy(&self, path: Option<&str>, has_origin: bool) -> PreviewPolicy {
        use PreviewPolicy::*;
        let Some(path) = path else {
            return if self.ignored.is_empty() {
                TextOrImage
            } else {
                Skip
            };
        };
        if self.winshun_screenshots_only
            && path
                .rsplit(['/', '\\'])
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("winshun.exe"))
        {
            return if has_origin { ImageOnly } else { Skip };
        }
        if self.ignores(path) {
            Skip
        } else {
            TextOrImage
        }
    }

    fn ignores(&self, path: &str) -> bool {
        self.ignored.binary_search(&basename(path)).is_ok()
    }
}

// Bound both UTF-16 conversion and font shaping even for very large copies.
pub fn single_line(units: &[u16]) -> Option<String> {
    let prefix = &units[..units.len().min(4096)];
    let len = prefix.iter().position(|&u| u == 0).unwrap_or(prefix.len());
    let raw = String::from_utf16_lossy(&prefix[..len]);
    let mut line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return None;
    }
    if len == 4096 {
        line.truncate(line.grapheme_indices(true).next_back()?.0);
        line.push_str("...");
    }
    Some(line)
}

// Measure in the actual display font. Never cut a surrogate pair, accent or ZWJ emoji.
pub fn fit_text(text: &str, limit: i32, measure: impl Fn(&str) -> i32) -> String {
    if measure(text) <= limit {
        return text.into();
    }
    let breaks: Vec<_> = text.grapheme_indices(true).map(|(i, _)| i).collect();
    let count = breaks.partition_point(|&i| measure(&format!("{}...", &text[..i])) <= limit);
    if count == 0 {
        return String::new();
    }
    format!("{}...", text[..breaks[count - 1]].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparency_scales_the_fade_and_never_hides_a_settled_hud() {
        let opaque = Settings::default().transparency;
        assert_eq!(opaque.percent(), 0);
        assert_eq!(opaque.alpha(1.0), 255);
        assert_eq!(opaque.alpha(0.5), 128);
        let half = Transparency::new(50).unwrap();
        assert_eq!(half.alpha(1.0), 128);
        assert_eq!(half.alpha(0.5), 64);
        assert_eq!(Transparency::new(99).unwrap().alpha(1.0), 3);
        for percent in 0..=99 {
            let value = Transparency::new(percent).unwrap();
            assert_eq!(value.percent(), percent);
            assert_eq!(value.alpha(0.0), 0);
            assert_eq!(
                u32::from(value.alpha(1.0)),
                (255 * (100 - percent) + 50) / 100
            );
        }
        assert!(Transparency::new(100).is_none());
        assert!(Transparency::new(256).is_none());
    }

    #[test]
    fn exact_ignore_match() {
        let s = Settings::new(
            420,
            1500,
            " KeepassXC.EXE\r\nnotepad\nNOTEPAD.exe\nC:\\apps\\应用.exe",
        )
        .unwrap();
        assert_eq!(s.ignored.len(), 3);
        assert!(s.ignores(r"C:\Program Files\KeepassXC.exe"));
        assert!(s.ignores("NOTEPAD.EXE"));
        assert!(s.ignores("应用.exe"));
        assert!(!s.ignores("mynotepad.exe"));
        assert!(!s.ignores("notepad.exe.bak"));
    }

    #[test]
    fn winshun_exception_needs_opt_in_and_an_origin() {
        use PreviewPolicy::*;
        let owner = Some(r"C:\Programs\WinShun\WinShun.EXE");
        let mut settings = Settings::new(420, 1500, "WinShun.exe\nother.exe").unwrap();
        assert_eq!(settings.preview_policy(owner, true), Skip);
        assert_eq!(settings.preview_policy(owner, false), Skip);
        settings.winshun_screenshots_only = true;
        assert_eq!(settings.preview_policy(owner, false), Skip);
        assert_eq!(settings.preview_policy(owner, true), ImageOnly);
        assert_eq!(settings.preview_policy(Some("Other.exe"), true), Skip);
        assert_eq!(settings.preview_policy(None, true), Skip);
        assert_eq!(
            settings.preview_policy(Some("MyWinShun.exe"), true),
            TextOrImage
        );
    }

    #[test]
    fn winshun_mode_works_without_an_ignore_entry() {
        use PreviewPolicy::*;
        let mut settings = Settings::default();
        let owner = Some("winshun.exe");
        assert_eq!(settings.preview_policy(owner, false), TextOrImage);
        settings.winshun_screenshots_only = true;
        assert_eq!(settings.preview_policy(owner, false), Skip);
        assert_eq!(settings.preview_policy(owner, true), ImageOnly);
        assert_eq!(
            settings.preview_policy(Some("notepad.exe"), false),
            TextOrImage
        );
    }

    #[test]
    fn bounds_and_bad_rules() {
        assert!(Settings::new(119, 1500, "").is_err());
        assert!(Settings::new(1601, 1500, "").is_err());
        assert!(Settings::new(120, 499, "").is_err());
        assert!(Settings::new(420, 10001, "").is_err());
        assert!(Settings::new(120, 500, "*.exe").is_err());
        assert!(Settings::new(1600, 10000, "").is_ok());
    }

    #[test]
    fn one_line_bounded_and_nul_terminated() {
        let utf16 = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            single_line(&utf16("  A\r\n 测试\tB\0tail")).unwrap(),
            "A 测试 B"
        );
        assert!(single_line(&utf16("\t\n")).is_none());
        assert!(single_line(&vec![65; 5000]).unwrap().ends_with("..."));
        assert_eq!(single_line(&[0xd800]).unwrap(), "�");
    }

    #[test]
    fn truncate_by_width_and_grapheme() {
        let measure = |s: &str| {
            s.graphemes(true)
                .map(|c| if c.is_ascii() { 1 } else { 2 })
                .sum()
        };
        assert_eq!(fit_text("你好ab", 6, measure), "你好ab");
        assert_eq!(fit_text("你好abcd", 6, measure), "你...");
        assert_eq!(fit_text("🧑‍💻a\u{301}bcdef", 7, measure), "🧑‍💻a\u{301}...");
        assert_eq!(fit_text("abcdef", 3, measure), "...");
    }
}
