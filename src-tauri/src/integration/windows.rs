//! Windows: press Space in File Explorer (or on the desktop) to preview the selection.
//!
//! A low-level keyboard hook sees Space before Explorer does. We only swallow it when the
//! foreground window is Explorer *and* keyboard focus is in its item view (not the address
//! bar, the search box or a rename field), so typing is never affected. The selection is
//! read over COM (IShellWindows → IShellBrowser → IFolderView) on a worker thread, keeping
//! the hook callback instant.

use crate::app::{self, AppState, Source};
use crate::util::{OrStr, Res};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IServiceProvider, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::Shell::{
    IFolderView, IShellBrowser, IShellItemArray, IShellWindows, IWebBrowser2, SID_STopLevelBrowser,
    ShellWindows, CSIDL_DESKTOP, SIGDN_FILESYSPATH, SVGIO_SELECTION, SWC_DESKTOP,
    SWFO_NEEDDISPATCH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, FindWindowExW, GetClassNameW, GetForegroundWindow,
    GetGUIThreadInfo, GetMessageW, GetWindowThreadProcessId, SetWindowsHookExW, TranslateMessage,
    GUITHREADINFO, HC_ACTION, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

/// Sentinel `dwExtraInfo` tag for Space events replayed by Look when Explorer had no selection.
const REPLAY_TAG: usize = 0x4152_434C;

static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
static SWALLOWING: AtomicBool = AtomicBool::new(false);
static WORKER: OnceLock<Mutex<Sender<isize>>> = OnceLock::new();

pub fn hook_active() -> bool {
    HOOK_ACTIVE.load(Ordering::SeqCst)
}

pub fn start_hook(app: AppHandle) {
    let (tx, rx) = channel::<isize>();
    if WORKER.set(Mutex::new(tx)).is_err() {
        return;
    }
    // Worker: resolves the selection over COM and opens the preview.
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        while let Ok(hwnd) = rx.recv() {
            let Some(path) = selection_of(HWND(hwnd as *mut _)) else {
                // No file is selected in Explorer: replay Space so Explorer can select the focused item.
                replay_space();
                continue;
            };
            let state = app.state::<AppState>();
            let same = state.current.lock().ok().and_then(|c| c.clone()) == Some(path.clone());
            if same && state.is_visible() {
                app::hide(&app);
            } else {
                app::open(&app, Some(path), Source::Explorer);
            }
        }
    });
    // Hook thread: needs its own message loop.
    std::thread::spawn(|| unsafe {
        let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) else {
            eprintln!("arcade-look: could not install the Explorer keyboard hook");
            return;
        };
        HOOK_ACTIVE.store(true, Ordering::SeqCst);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = hook;
        HOOK_ACTIVE.store(false, Ordering::SeqCst);
    });
}

fn key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn replay_space() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_SPACE,
                    dwExtraInfo: REPLAY_TAG,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_SPACE,
                    dwFlags: KEYEVENTF_KEYUP,
                    dwExtraInfo: REPLAY_TAG,
                    ..Default::default()
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if kb.vkCode == VK_SPACE.0 as u32 && kb.dwExtraInfo != REPLAY_TAG {
            let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
            if down {
                if SWALLOWING.load(Ordering::SeqCst) {
                    return LRESULT(1); // auto-repeat while held
                }
                let modifiers = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
                    .iter()
                    .any(|k| key_down(k.0));
                if !modifiers {
                    if let Some(hwnd) = explorer_item_view_focused() {
                        SWALLOWING.store(true, Ordering::SeqCst);
                        if let Some(tx) = WORKER.get().and_then(|m| m.lock().ok()) {
                            let _ = tx.send(hwnd.0 as isize);
                        }
                        return LRESULT(1);
                    }
                }
            } else if SWALLOWING.swap(false, Ordering::SeqCst) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The foreground Explorer window if keyboard focus is in its file list.
fn explorer_item_view_focused() -> Option<HWND> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let class = class_of(fg);
        if !matches!(
            class.as_str(),
            "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW"
        ) {
            return None;
        }
        let tid = GetWindowThreadProcessId(fg, None);
        let mut gui = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(tid, &mut gui).ok()?;
        if !gui.hwndCaret.0.is_null() {
            return None; // a text field (rename, address bar, search) is being edited
        }
        let focus = class_of(gui.hwndFocus);
        matches!(focus.as_str(), "DirectUIHWND" | "SysListView32").then_some(fg)
    }
}

fn variant_i4(v: i32) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        (*var.Anonymous.Anonymous).vt = VT_I4;
        (*var.Anonymous.Anonymous).Anonymous.lVal = v;
    }
    var
}

/// Selected item in the Explorer window `fg` (or the desktop).
fn selection_of(fg: HWND) -> Option<PathBuf> {
    selections_of(fg)?.into_iter().next()
}

fn selections_of(fg: HWND) -> Option<Vec<PathBuf>> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let class = class_of(fg);
        if class == "Progman" || class == "WorkerW" {
            let loc = variant_i4(CSIDL_DESKTOP as i32);
            let empty = VARIANT::default();
            let mut hwnd = 0i32;
            let disp = windows
                .FindWindowSW(&loc, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
                .ok()?;
            let sp: IServiceProvider = disp.cast().ok()?;
            let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
            return selected_files(&browser);
        }
        // Windows 11 tabs: the first ShellTabWindowClass child is the active tab.
        let tab_class: Vec<u16> = "ShellTabWindowClass\0".encode_utf16().collect();
        let active_tab =
            FindWindowExW(Some(fg), None, PCWSTR(tab_class.as_ptr()), PCWSTR::null()).ok();
        let count = windows.Count().ok()?;
        for i in 0..count {
            let Ok(disp) = windows.Item(&variant_i4(i)) else {
                continue;
            };
            let Ok(wb) = disp.cast::<IWebBrowser2>() else {
                continue;
            };
            let Ok(h) = wb.HWND() else { continue };
            if h.0 != fg.0 as isize {
                continue;
            }
            let Ok(sp) = wb.cast::<IServiceProvider>() else {
                continue;
            };
            let Ok(browser) = sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else {
                continue;
            };
            if let Some(tab) = active_tab {
                if let Ok(w) = browser.GetWindow() {
                    if w != tab {
                        continue;
                    }
                }
            }
            if let Some(p) = selected_files(&browser) {
                return Some(p);
            }
        }
        None
    }
}

unsafe fn selected_files(browser: &IShellBrowser) -> Option<Vec<PathBuf>> {
    unsafe {
        let view = browser.QueryActiveShellView().ok()?;
        let fv: IFolderView = view.cast().ok()?;
        let items: IShellItemArray = fv.Items(SVGIO_SELECTION).ok()?;
        let mut paths = Vec::new();
        for index in 0..items.GetCount().ok()? {
            let item = items.GetItemAt(index).ok()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = name.to_string().ok();
            CoTaskMemFree(Some(name.0 as *const _));
            if let Some(path) = path {
                paths.push(PathBuf::from(path));
            }
        }
        (!paths.is_empty()).then_some(paths)
    }
}

/// Used by the global shortcut.
pub fn foreground_selection() -> Option<PathBuf> {
    foreground_selections().into_iter().next()
}

pub fn foreground_selections() -> Vec<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let fg = GetForegroundWindow();
        let class = class_of(fg);
        if !matches!(
            class.as_str(),
            "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW"
        ) {
            return Vec::new();
        }
        selections_of(fg).unwrap_or_default()
    }
}

pub fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn status() -> Vec<(String, bool)> {
    vec![("Explorer Space key".into(), hook_active())]
}

fn reg(args: &[&str]) -> Res<()> {
    let st = arcade_link::process::command("reg")
        .args(args)
        .status()
        .or_str()?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("reg {} failed", args.join(" ")))
    }
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_SHORTCUT_REL: &str = r"Microsoft\Windows\Start Menu\Programs\Startup\Arcade Look.lnk";

fn startup_shortcut_path() -> Res<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "APPDATA is not available".to_string())
        .map(|d| d.join(STARTUP_SHORTCUT_REL))
}

fn write_windows_shortcut(
    path: &std::path::Path,
    executable: &std::path::Path,
    arguments: &str,
) -> Res<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).or_str()?;
    }
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath={}; $s.Arguments={}; $s.Save()",
        quote(&path.to_string_lossy()),
        quote(&executable.to_string_lossy()),
        quote(arguments)
    );
    let st = arcade_link::process::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .or_str()?;
    if st.success() {
        Ok(())
    } else {
        Err("Couldn't create the Windows Startup shortcut".into())
    }
}

fn legacy_run_enabled() -> bool {
    arcade_link::process::command("reg")
        .args(["query", RUN_KEY, "/v", "ArcadeLook"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn remove_legacy_run() {
    if legacy_run_enabled() {
        let _ = reg(&["delete", RUN_KEY, "/v", "ArcadeLook", "/f"]);
    }
}

fn receipt_autostart_path() -> Option<PathBuf> {
    arcade_link::install::Environment::discover()
        .ok()
        .and_then(|e| e.receipts().read(arcade_link::ids::LOOK).ok().flatten())
        .and_then(|r| r.integration.autostart)
}

fn update_receipt_autostart(path: Option<&std::path::Path>) -> Res<()> {
    let Ok(environment) = arcade_link::install::Environment::discover() else {
        return Ok(());
    };
    let store = environment.receipts();
    let Ok(Some(receipt)) = store.read(arcade_link::ids::LOOK) else {
        return Ok(());
    };
    receipt.validate_native_paths().or_str()?;
    let receipt_path = store.path(arcade_link::ids::LOOK).or_str()?;
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt_path).or_str()?).or_str()?;
    document["integration"]["autostart"] = serde_json::to_value(path).or_str()?;
    document["updatedAt"] = arcade_link::manifest::now_rfc3339().into();
    let bytes = serde_json::to_vec_pretty(&document).or_str()?;
    arcade_link::paths::write_atomic(&receipt_path, &bytes, true).or_str()
}

pub fn install() -> Res<String> {
    let exe = super::launcher_path();
    let exe = exe.to_string_lossy();
    set_autostart(true)?;
    for base in [
        r"HKCU\Software\Classes\*\shell\ArcadeLook",
        r"HKCU\Software\Classes\Directory\shell\ArcadeLook",
    ] {
        reg(&["add", base, "/v", "MUIVerb", "/d", "Quick Look", "/f"])?;
        reg(&["add", base, "/v", "Icon", "/d", &format!("\"{exe}\""), "/f"])?;
        reg(&[
            "add",
            &format!(r"{base}\command"),
            "/ve",
            "/d",
            &format!("\"{exe}\" \"%1\""),
            "/f",
        ])?;
    }
    // A standalone integration request starts the listener immediately;
    // installer hooks use --silent and leave launching to the finish page.
    if !std::env::args().any(|arg| arg == "--silent") {
        let _ = arcade_link::process::command(&*exe)
            .arg("--service")
            .spawn();
    }
    Ok(
        "Installed: press Space on any file in File Explorer. Arcade Look now starts with Windows \
        in the background, and \"Quick Look\" is in the right-click menu."
            .into(),
    )
}

pub fn autostart_enabled() -> bool {
    if receipt_autostart_path().is_some_and(|p| p.is_file()) {
        return true;
    }
    if startup_shortcut_path().is_ok_and(|p| p.is_file()) {
        return true;
    }
    legacy_run_enabled()
}

pub fn set_autostart(enabled: bool) -> Res<()> {
    if !enabled {
        if let Some(p) = receipt_autostart_path() {
            match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("remove {}: {e}", p.display()));
                }
                _ => {}
            }
        }
        if let Ok(p) = startup_shortcut_path() {
            match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("remove {}: {e}", p.display()));
                }
                _ => {}
            }
        }
        update_receipt_autostart(None)?;
        remove_legacy_run();
        return Ok(());
    }
    let shortcut = startup_shortcut_path()?;
    let exe = super::launcher_path();
    write_windows_shortcut(&shortcut, &exe, "--service")?;
    update_receipt_autostart(Some(&shortcut))?;
    remove_legacy_run();
    Ok(())
}

pub fn uninstall() -> Res<String> {
    let _ = set_autostart(false);
    let _ = reg(&["delete", r"HKCU\Software\Classes\*\shell\ArcadeLook", "/f"]);
    let _ = reg(&[
        "delete",
        r"HKCU\Software\Classes\Directory\shell\ArcadeLook",
        "/f",
    ]);
    Ok("Removed Arcade Look autostart and context menu entries.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_shortcut_lives_in_roaming_startup_folder() {
        let p = startup_shortcut_path().expect("APPDATA should be set");
        assert_eq!(
            p.file_name().and_then(|s| s.to_str()),
            Some("Arcade Look.lnk")
        );
        assert!(p.ends_with(STARTUP_SHORTCUT_REL));
    }

    #[test]
    fn write_windows_shortcut_creates_lnk_file() {
        let dir = std::env::temp_dir().join(format!("arcade-look-lnk-test-{}", std::process::id()));
        let lnk = dir.join("Arcade Look.lnk");
        let exe = std::env::current_exe().expect("current_exe");
        write_windows_shortcut(&lnk, &exe, "--service").expect("shortcut created");
        assert!(lnk.is_file());
        assert!(std::fs::metadata(&lnk).unwrap().len() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
