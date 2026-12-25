use crate::model::{Settings, Transparency};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};
use toml::{Table, Value};

// Only these preferences travel with the executable. Autostart belongs to the
// current Windows user and is never inferred from a portable configuration.
fn encode(settings: &Settings) -> String {
    let mut data = Table::new();
    data.insert("width".into(), settings.width.into());
    data.insert("duration_ms".into(), settings.duration_ms.into());
    data.insert(
        "transparency".into(),
        settings.transparency.percent().into(),
    );
    data.insert("ignored".into(), settings.ignored.clone().into());
    data.insert("show_source_icon".into(), settings.show_source_icon.into());
    data.insert("hide_tray_icon".into(), settings.hide_tray_icon.into());
    data.insert(
        "winshun_screenshots_only".into(),
        settings.winshun_screenshots_only.into(),
    );
    data.to_string()
}

fn decode(raw: &str) -> Option<Settings> {
    let data = raw.trim_start_matches('\u{feff}').parse::<Table>().ok()?;
    let defaults = Settings::default();
    let number = |name: &str, fallback| match data.get(name) {
        Some(v) => u32::try_from(v.as_integer()?).ok(),
        None => Some(fallback),
    };
    let flag = |name: &str, fallback| data.get(name).map_or(Some(fallback), Value::as_bool);
    let ignored = match data.get("ignored") {
        None => String::new(),
        Some(list) => list
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?
            .join("\n"),
    };
    let mut settings = Settings::new(
        number("width", defaults.width)?,
        number("duration_ms", defaults.duration_ms)?,
        &ignored,
    )
    .ok()?;
    settings.transparency =
        Transparency::new(number("transparency", defaults.transparency.percent())?)?;
    settings.show_source_icon = flag("show_source_icon", defaults.show_source_icon)?;
    settings.hide_tray_icon = flag("hide_tray_icon", defaults.hide_tray_icon)?;
    settings.winshun_screenshots_only = flag(
        "winshun_screenshots_only",
        defaults.winshun_screenshots_only,
    )?;
    Some(settings)
}

pub fn load(path: &Path, legacy: impl FnOnce() -> Settings) -> io::Result<Settings> {
    match fs::read_to_string(path) {
        Ok(raw) => decode(&raw).ok_or_else(|| io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let initial = legacy();
            // A read-only installation can still run with the imported values.
            // Saving in the dialog reports write errors explicitly.
            let _ = save(path, &initial);
            Ok(initial)
        }
        Err(e) => Err(e),
    }
}

pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    // Replace in the same directory so a failed write leaves the old file intact.
    let temp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    let mut file = File::create_new(&temp)?;
    let result = (|| {
        file.write_all(encode(settings).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_settings_round_trip_and_first_run_defaults() {
        let mut prefs = Settings::new(460, 2100, "WinShun.exe\n密码管理器.exe").unwrap();
        prefs.hide_tray_icon = true;
        prefs.winshun_screenshots_only = true;
        let raw = encode(&prefs);
        assert!(!raw.contains("startup"));
        assert_eq!(decode(&raw), Some(prefs));
        assert_eq!(decode(""), Some(Settings::default()));
        let partial = decode("\u{feff}width = 560\r\nignored = ['Notepad']\r\n").unwrap();
        assert_eq!(partial.width, 560);
        assert_eq!(partial.ignored, ["notepad.exe"]);
        assert!(!partial.hide_tray_icon);
    }

    #[test]
    fn source_icon_defaults_on_for_existing_configs_and_saves_independently() {
        assert!(decode("").unwrap().show_source_icon);
        let mut prefs = decode("hide_tray_icon = true\nignored = ['WinShun.exe']").unwrap();
        assert!(prefs.show_source_icon);
        prefs.show_source_icon = false;
        assert_eq!(decode(&encode(&prefs)).unwrap(), prefs);
        prefs.hide_tray_icon = false;
        assert_eq!(decode(&encode(&prefs)).unwrap(), prefs);
    }

    #[test]
    fn old_configs_are_opaque_and_transparency_round_trips() {
        let mut prefs =
            decode("width = 380\nshow_source_icon = false\nignored = ['WinShun.exe']").unwrap();
        assert_eq!(prefs.transparency.percent(), 0);
        for percent in [0, 1, 50, 99] {
            prefs.transparency = Transparency::new(percent).unwrap();
            let raw = encode(&prefs);
            assert!(raw.contains(&format!("transparency = {percent}")));
            assert_eq!(decode(&raw).unwrap(), prefs);
        }
    }

    #[test]
    fn invalid_preferences_do_not_silently_disable_filtering() {
        for raw in [
            "width = -10",
            "duration_ms = 1",
            "transparency = -1",
            "transparency = 100",
            "transparency = 256",
            "transparency = 12.5",
            "transparency = '50%'",
            "hide_tray_icon = 'yes'",
            "show_source_icon = 1",
            "ignored = ['*']",
            "ignored = [false]",
            "ignored = [",
        ] {
            assert!(decode(raw).is_none());
        }
    }

    #[test]
    fn import_only_when_missing_and_preserve_corrupt_files() {
        let dir = std::env::temp_dir().join(format!(
            "copy-hud-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("copy-hud.toml");
        let legacy = Settings::new(560, 2000, "KeepassXC").unwrap();
        assert_eq!(load(&path, || legacy.clone()).unwrap(), legacy);
        assert_eq!(load(&path, || panic!()).unwrap(), legacy);
        let hidden = Settings {
            hide_tray_icon: true,
            ..legacy
        };
        save(&path, &hidden).unwrap();
        assert_eq!(load(&path, || panic!()).unwrap(), hidden);
        fs::write(&path, "ignored = [").unwrap();
        assert_eq!(
            load(&path, || panic!()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "ignored = [");
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
