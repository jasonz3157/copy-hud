use super::{app_icon, instance, App, STARTUP_ARG};
use crate::{
    model::{Settings, Transparency},
    preferences,
};
use std::{ffi::OsString, io, path::PathBuf, ptr::null_mut};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        UI::{Controls::*, WindowsAndMessaging::*},
    },
};
use winreg::{enums::*, RegKey};

const LEGACY_KEY: &str = r"Software\copy-hud";
const WINSHUN_PREF: &str = "WinShunScreenshotsOnly";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

fn user() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

pub fn dark() -> bool {
    let Ok(key) = user().open_subkey(PERSONALIZE) else {
        return false;
    };
    key.get_value::<u32, _>("SystemUsesLightTheme")
        .or_else(|_| key.get_value("AppsUseLightTheme"))
        .unwrap_or(1)
        == 0
}

fn config_path() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("copy-hud.toml"))
}

pub fn load() -> io::Result<Settings> {
    preferences::load(&config_path()?, legacy_settings)
}

// Versions through 0.1.3 used HKCU. Only consult it when the file is missing.
fn legacy_settings() -> Settings {
    let Ok(key) = user().open_subkey(LEGACY_KEY) else {
        return Settings::default();
    };
    let Ok(raw) = key.get_value::<String, _>("Preferences") else {
        return Settings::default();
    };
    let mut values = raw.splitn(3, '\n');
    let mut number = || values.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let Ok(mut config) = Settings::new(number(), number(), values.next().unwrap_or("")) else {
        return Settings::default();
    };
    config.winshun_screenshots_only = key.get_value::<u32, _>(WINSHUN_PREF).unwrap_or(0) == 1;
    config
}

fn startup_entry() -> Option<OsString> {
    user()
        .open_subkey(RUN)
        .and_then(|key| key.get_value("copy-hud"))
        .ok()
}

fn set_startup(command: Option<&OsString>) -> io::Result<()> {
    let (key, _) = user().create_subkey_with_flags(RUN, KEY_SET_VALUE)?;
    match command {
        Some(value) => key.set_value("copy-hud", value),
        None => key.delete_value("copy-hud"),
    }
}

fn save(value: &Settings, startup: bool) -> Result<(), &'static str> {
    const FILE_ERROR: &str = "无法保存 copy-hud.toml。请检查程序所在文件夹和配置文件的写入权限。";
    const STARTUP_ERROR: &str = "无法修改当前用户的开机启动项。";
    let path = config_path().map_err(|_| FILE_ERROR)?;
    let old = startup_entry();
    let command = if startup {
        let mut exe = OsString::from("\"");
        exe.push(std::env::current_exe().map_err(|_| STARTUP_ERROR)?);
        exe.push("\" ");
        exe.push(STARTUP_ARG);
        Some(exe)
    } else {
        None
    };
    if command != old {
        set_startup(command.as_ref()).map_err(|_| STARTUP_ERROR)?;
    }
    if preferences::save(&path, value).is_err() {
        if command != old && set_startup(old.as_ref()).is_err() {
            return Err("配置文件保存失败，开机启动项也未能恢复。请检查文件夹和启动项权限。");
        }
        return Err(FILE_ERROR);
    }
    Ok(())
}

const WIDTH: i32 = 201;
const DURATION: i32 = 202;
const STARTUP: i32 = 203;
const IGNORED: i32 = 204;
const PREVIEW: i32 = 205;
const WINSHUN: i32 = 206;
const TIMING: i32 = 207;
const HIDE_TRAY: i32 = 208;
const EXIT_APP: i32 = 209;
const NOTICE: i32 = 210;
const SHOW_SOURCE_ICON: i32 = 211;
const TRANSPARENCY: i32 = 212;

pub(super) fn refresh_timing(app: &App) {
    let hwnd = app.dialog.get();
    if let Some(ms) = app.last_image_ms.get().filter(|_| !hwnd.is_null()) {
        let label = wide(&format!("上次图片从剪贴板通知到显示用时 {ms} 毫秒"));
        unsafe {
            SetDlgItemTextW(hwnd, TIMING, label.as_ptr());
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe fn read_fields(hwnd: HWND) -> Result<Settings, &'static str> {
    let mut names = vec![0; 8193];
    let count = GetDlgItemTextW(hwnd, IGNORED, names.as_mut_ptr(), names.len() as i32);
    let ignored = String::from_utf16_lossy(&names[..count as usize]);
    let mut config = Settings::new(
        GetDlgItemInt(hwnd, WIDTH, null_mut(), 0),
        GetDlgItemInt(hwnd, DURATION, null_mut(), 0),
        &ignored,
    )?;
    // Read one extra character so that a pasted 100 is rejected, not read as 10.
    let mut input = [0; 4];
    let len = GetDlgItemTextW(hwnd, TRANSPARENCY, input.as_mut_ptr(), input.len() as i32) as usize;
    config.transparency = String::from_utf16_lossy(&input[..len])
        .parse::<u32>()
        .ok()
        .filter(|_| len <= 2)
        .and_then(Transparency::new)
        .ok_or("透明度应为 0 到 99 之间的整数。")?;
    config.winshun_screenshots_only = IsDlgButtonChecked(hwnd, WINSHUN) == BST_CHECKED;
    config.show_source_icon = IsDlgButtonChecked(hwnd, SHOW_SOURCE_ICON) == BST_CHECKED;
    config.hide_tray_icon = IsDlgButtonChecked(hwnd, HIDE_TRAY) == BST_CHECKED;
    Ok(config)
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp);
            let app = &*(lp as *const App);
            app.dialog.set(hwnd);
            refresh_timing(app);
            if app.config_error.get() {
                SetDlgItemTextW(
                    hwnd,
                    NOTICE,
                    w!("配置读取失败，提示已暂停。请修复后重启或保存新设置。"),
                );
            }
            let value = app.config.borrow().clone();
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, app_icon() as isize);
            SetDlgItemInt(hwnd, WIDTH, value.width, 0);
            SetDlgItemInt(hwnd, DURATION, value.duration_ms, 0);
            SetDlgItemInt(hwnd, TRANSPARENCY, value.transparency.percent(), 0);
            SendDlgItemMessageW(hwnd, IGNORED, EM_SETLIMITTEXT, 8192, 0);
            SetDlgItemTextW(hwnd, IGNORED, wide(&value.ignored.join("\r\n")).as_ptr());
            for (id, checked) in [
                (STARTUP, startup_entry().is_some()),
                (WINSHUN, value.winshun_screenshots_only),
                (SHOW_SOURCE_ICON, value.show_source_icon),
                (HIDE_TRAY, value.hide_tray_icon),
            ] {
                CheckDlgButton(hwnd, id, if checked { BST_CHECKED } else { BST_UNCHECKED });
            }
            SetForegroundWindow(hwnd);
        }
        WM_COMMAND => {
            let id = (wp & 0xffff) as i32;
            match id {
                IDOK | PREVIEW => {
                    let app = &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App);
                    let value = match read_fields(hwnd) {
                        Ok(v) => v,
                        Err(message) => {
                            MessageBoxW(
                                hwnd,
                                wide(message).as_ptr(),
                                w!("copy-hud"),
                                MB_ICONWARNING,
                            );
                            return 1;
                        }
                    };
                    if id == PREVIEW {
                        app.sample(&value);
                    } else {
                        match save(&value, IsDlgButtonChecked(hwnd, STARTUP) == BST_CHECKED) {
                            Ok(()) => {
                                app.apply_settings(value);
                                EndDialog(hwnd, IDOK as isize);
                            }
                            Err(message) => {
                                MessageBoxW(
                                    hwnd,
                                    wide(message).as_ptr(),
                                    w!("copy-hud"),
                                    MB_ICONERROR,
                                );
                            }
                        }
                    }
                }
                IDCANCEL | EXIT_APP => {
                    EndDialog(hwnd, id as isize);
                }
                _ => return 0,
            }
        }
        WM_CLOSE => {
            EndDialog(hwnd, 0);
        }
        _ => return 0,
    }
    1
}

pub fn show(app: &App) {
    unsafe {
        let existing = app.dialog.get();
        if !existing.is_null() {
            ShowWindow(existing, SW_RESTORE);
            SetForegroundWindow(existing);
            return;
        }
        // The modal loop returns before the stack-allocated App can go away.
        let result = DialogBoxParamW(
            instance(),
            102 as *const u16,
            app.hwnd,
            Some(dialog),
            app as *const App as isize,
        );
        app.dialog.set(null_mut());
        if result == EXIT_APP as isize {
            PostMessageW(app.hwnd, WM_CLOSE, 0, 0);
        }
    }
}
