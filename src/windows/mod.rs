mod clipboard;
mod icons;
mod render;
mod settings;

use crate::model::{Settings, Transparency};
use clipboard::{Content, Preview};
use render::{Frame, Layers, Renderer, Screen};
use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    ptr::{null, null_mut},
    sync::mpsc::{channel, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

const TRAY: u32 = WM_APP + 1;
const READY: u32 = WM_APP + 2;
const REOPEN: u32 = WM_APP + 3;
const STARTUP_ARG: &str = "--startup";
const ANIMATE: usize = 1;
const RETRY_TRAY: usize = 2;
const CONTROLLER: *const u16 = w!("copy-hud.controller");
const OVERLAY: *const u16 = w!("copy-hud.overlay");

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(null()) }
}
fn app_icon() -> HICON {
    unsafe { LoadImageW(instance(), 101 as *const u16, IMAGE_ICON, 32, 32, LR_SHARED) }
}

struct Toast {
    window: HWND,
    frame: Frame,
    start: Instant,
    duration: u32,
    transparency: Transparency,
    animate: bool,
}

impl Toast {
    fn new(layers: Layers, screen: Screen, settings: &Settings) -> Option<Self> {
        let frame = Frame::draw(layers, screen)?;
        unsafe {
            let mut animations: i32 = 1;
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut animations as *mut i32).cast(),
                0,
            );
            // WS_EX_TRANSPARENT on a layered window passes mouse input through
            // even to windows in other processes. Never activate the overlay.
            let window = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                OVERLAY,
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance(),
                null(),
            );
            if window.is_null() {
                return None;
            }
            Some(Self {
                window,
                frame,
                start: Instant::now(),
                duration: settings.duration_ms,
                transparency: settings.transparency,
                animate: animations != 0,
            })
        }
    }

    // Schedule a single wake-up for the static portion. Idle has no polling.
    fn update(&self) -> Option<u32> {
        let elapsed = self.start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        if elapsed >= self.duration {
            return None;
        }
        let remaining = self.duration - elapsed;
        let (fade, next) = if !self.animate {
            (1., remaining)
        } else if elapsed < 120 {
            let t = (elapsed + 10) as f32 / 130.;
            (1. - (1. - t).powi(3), 16)
        } else if remaining <= 160 {
            (remaining as f32 / 160., 16)
        } else {
            (1., remaining - 160)
        };
        self.frame
            .present(self.window, fade, self.transparency)
            .then_some(next)
    }
}

impl Drop for Toast {
    fn drop(&mut self) {
        // Drop the layered window as well as the DIB when the copy expires.
        unsafe {
            DestroyWindow(self.window);
        }
    }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

struct Request {
    id: u64,
    screen: Screen,
    settings: Settings,
    // None for the synthetic settings preview.
    notified: Option<Instant>,
}

impl Request {
    fn preview(&self) -> Option<Preview> {
        if self.notified.is_none() {
            Some(Preview {
                content: Content::Text(
                    "设计稿已更新，文件大小 50 MB，预计 5.6 秒完成同步。".into(),
                ),
                icon: self.screen.show_source_icon.then(icons::Icon::default),
            })
        } else {
            clipboard::capture(self)
        }
    }
}

struct App {
    hwnd: HWND,
    dialog: Cell<HWND>,
    taskbar_created: u32,
    tray_icon: RefCell<Option<icons::Icon>>,
    config: RefCell<Settings>,
    config_error: Cell<bool>,
    toast: RefCell<Option<Toast>>,
    last_image_ms: Cell<Option<u64>>,
    last_seq: Cell<u32>,
    generation: Cell<u64>,
    requests: Sender<Request>,
    results: Receiver<(Request, Layers)>,
}

impl App {
    fn new(hwnd: HWND) -> Self {
        let (send, requests) = channel::<Request>();
        let (results, receive) = channel();
        let target = hwnd as usize;
        thread::spawn(move || {
            let renderer = Renderer::new();
            renderer.warm_up();
            while let Ok(first) = requests.recv() {
                let job = requests.try_iter().last().unwrap_or(first);
                if let Some(layers) = job.preview().and_then(|p| renderer.prepare(p, job.screen)) {
                    if results.send((job, layers)).is_err() {
                        break;
                    }
                    unsafe {
                        PostMessageW(target as HWND, READY, 0, 0);
                    }
                }
            }
        });
        let config = settings::load();
        Self {
            hwnd,
            dialog: Cell::new(null_mut()),
            tray_icon: RefCell::new(None),
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            config_error: Cell::new(config.is_err()),
            config: RefCell::new(config.unwrap_or_default()),
            toast: RefCell::new(None),
            last_image_ms: Cell::new(None),
            last_seq: Cell::new(unsafe { GetClipboardSequenceNumber() }),
            generation: Cell::new(0),
            requests: send,
            results: receive,
        }
    }

    fn dismiss(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        unsafe {
            KillTimer(self.hwnd, ANIMATE);
        }
        self.toast.take();
    }

    fn changed(&self) {
        // Never bypass the user's ignore list if the file can't be read.
        if self.config_error.get() {
            return;
        }
        let notified = Instant::now();
        let seq = unsafe { GetClipboardSequenceNumber() };
        if self.last_seq.replace(seq) == seq && seq != 0 {
            return;
        }
        self.request(self.config.borrow().clone(), Some(notified));
    }

    fn sample(&self, config: &Settings) {
        self.request(config.clone(), None);
    }

    fn request(&self, settings: Settings, notified: Option<Instant>) {
        self.dismiss();
        if let Some(screen) = Screen::active(settings.width, settings.show_source_icon) {
            let _ = self.requests.send(Request {
                id: self.generation.get(),
                screen,
                settings,
                notified,
            });
        }
    }

    fn ready(&self) {
        if let Some((job, layers)) = self.results.try_iter().last() {
            if job.id == self.generation.get() {
                self.show(layers, job);
            }
        }
    }

    fn show(&self, layers: Layers, job: Request) {
        let is_image = layers.is_image();
        if let Some(toast) = Toast::new(layers, job.screen, &job.settings) {
            let window = toast.window;
            self.toast.replace(Some(toast));
            if self.tick() {
                unsafe {
                    ShowWindow(window, SW_SHOWNOACTIVATE);
                }
                if let Some(start) = job.notified.filter(|_| is_image) {
                    self.last_image_ms
                        .set(Some(start.elapsed().as_millis() as u64));
                    settings::refresh_timing(self);
                }
            }
        }
    }

    fn tick(&self) -> bool {
        unsafe {
            KillTimer(self.hwnd, ANIMATE);
        }
        let Some(toast) = self.toast.take() else {
            return false;
        };
        let Some(next) = toast.update() else {
            return false;
        };
        if unsafe { SetTimer(self.hwnd, ANIMATE, next, None) } == 0 {
            return false;
        }
        self.toast.replace(Some(toast));
        true
    }

    fn apply_settings(&self, value: Settings) {
        self.dismiss();
        self.config_error.set(false);
        let hidden = value.hide_tray_icon;
        if self.config.replace(value).hide_tray_icon != hidden {
            unsafe { self.tray(if hidden { NIM_DELETE } else { NIM_ADD }) };
        }
    }

    unsafe fn tray(&self, action: NOTIFY_ICON_MESSAGE) {
        KillTimer(self.hwnd, RETRY_TRAY);
        // Startup, Explorer restarts, DPI changes and queued retries all pass
        // through here. Only removal should reach the shell while hidden.
        if action != NIM_DELETE && self.config.borrow().hide_tray_icon {
            return;
        }
        let resource = (action != NIM_DELETE).then(icons::tray);
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: TRAY,
            hIcon: resource.as_ref().map_or(null_mut(), icons::Icon::handle),
            ..Default::default()
        };
        for (dest, unit) in icon
            .szTip
            .iter_mut()
            .zip("copy-hud · 单击打开设置".encode_utf16())
        {
            *dest = unit;
        }
        if Shell_NotifyIconW(action, &icon) != 0
            || action == NIM_DELETE
            || (action == NIM_ADD && Shell_NotifyIconW(NIM_MODIFY, &icon) != 0)
        {
            self.tray_icon.replace(resource);
        } else {
            // Explorer may still be starting during sign-in.
            SetTimer(self.hwnd, RETRY_TRAY, 3000, None);
        }
    }

    unsafe fn menu(&self) {
        if !self.dialog.get().is_null() {
            settings::show(self);
            return;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, 1, w!("设置(&S)…"));
        AppendMenuW(menu, MF_STRING, 2, w!("预览(&P)"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 3, w!("退出(&X)"));
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(self.hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            self.hwnd,
            null(),
        );
        DestroyMenu(menu);
        PostMessageW(self.hwnd, WM_NULL, 0, 0);
        match command {
            1 => settings::show(self),
            2 => self.sample(&self.config.borrow()),
            3 => {
                DestroyWindow(self.hwnd);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn controller_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    // The controller and settings dialog live on the message-loop thread.
    // Use shared references because modal dialogs can re-enter this procedure.
    let app = &*ptr;
    match msg {
        WM_CLIPBOARDUPDATE => app.changed(),
        READY => app.ready(),
        REOPEN if app.config.borrow().hide_tray_icon => settings::show(app),
        WM_DPICHANGED | WM_DISPLAYCHANGE => app.tray(NIM_MODIFY),
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            app.tray(NIM_MODIFY);
            let changed = app
                .toast
                .borrow_mut()
                .as_mut()
                .is_some_and(|toast| toast.frame.refresh_theme());
            if changed {
                app.tick();
            }
        }
        WM_TIMER if wp == ANIMATE => {
            app.tick();
        }
        WM_TIMER if wp == RETRY_TRAY => app.tray(NIM_ADD),
        TRAY if app.config.borrow().hide_tray_icon => {}
        TRAY if lp as u32 == WM_LBUTTONUP => settings::show(app),
        TRAY if lp as u32 == WM_RBUTTONUP => app.menu(),
        WM_DESTROY => {
            RemoveClipboardFormatListener(hwnd);
            app.tray(NIM_DELETE);
            app.dismiss();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            PostQuitMessage(0);
        }
        _ if msg != 0 && msg == app.taskbar_created => app.tray(NIM_ADD),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

pub fn run() {
    unsafe {
        let mutex = CreateMutexW(null(), 0, w!("Local\\copy-hud.98d33fd6"));
        if mutex.is_null() {
            return;
        }
        if GetLastError() != ERROR_ALREADY_EXISTS {
            message_loop();
        } else if !std::env::args_os().skip(1).any(|arg| arg == STARTUP_ARG) {
            reopen_settings();
        }
        CloseHandle(mutex);
    }
}

unsafe fn reopen_settings() {
    // The mutex can exist just before the first instance creates its window.
    for _ in 0..40 {
        let window = FindWindowW(CONTROLLER, null());
        if !window.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(window, &mut pid);
            if pid != 0 {
                AllowSetForegroundWindow(pid);
                if PostMessageW(window, REOPEN, 0, 0) != 0 {
                    return;
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
}

unsafe fn message_loop() {
    let classes: [(_, WNDPROC); 2] = [
        (CONTROLLER, Some(controller_proc)),
        (OVERLAY, Some(overlay_proc)),
    ];
    for (name, proc) in classes {
        let class = WNDCLASSW {
            hInstance: instance(),
            lpfnWndProc: proc,
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return;
        }
    }
    // An invisible top-level window can receive TaskbarCreated after Explorer restarts.
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        CONTROLLER,
        null(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        null_mut(),
        null_mut(),
        instance(),
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    let app = App::new(hwnd);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, &app as *const App as isize);
    if AddClipboardFormatListener(hwnd) == 0 {
        DestroyWindow(hwnd);
        return;
    }
    app.tray(NIM_ADD);
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if IsWindow(hwnd) != 0 {
        DestroyWindow(hwnd);
    }
}
