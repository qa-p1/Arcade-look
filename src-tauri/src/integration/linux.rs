//! Linux: GNOME Files Space-bar integration via the NautilusPreviewer D-Bus protocol, and
//! Open-With / custom-action entries for GNOME Files, Dolphin, Nemo and others.
//!
//! GNOME Files calls `ShowFile(uri, windowHandle, closeIfShown[, activationToken])` on
//! `org.gnome.NautilusPreviewer` (the 4-argument form is newer). We answer both forms and
//! emit `SelectionEvent` so ←/→ move the selection in the file manager, like Sushi does.

use crate::app::{self, AppState, Source};
use crate::util::{normalize_arg, OrStr, Res};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};
use zbus::message::Type as MsgType;
use zbus::zvariant::Value;

const NAME: &str = "org.gnome.NautilusPreviewer";
const PATH: &str = "/org/gnome/NautilusPreviewer";
const IFACE2: &str = "org.gnome.NautilusPreviewer2";
const IFACE1: &str = "org.gnome.NautilusPreviewer";
const PROPS: &str = "org.freedesktop.DBus.Properties";

static CONN: OnceLock<zbus::Connection> = OnceLock::new();
static OWNS_NAME: AtomicBool = AtomicBool::new(false);
static VISIBLE: AtomicBool = AtomicBool::new(false);

const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.gnome.NautilusPreviewer2">
    <method name="ShowFile">
      <arg type="s" direction="in" name="uri"/>
      <arg type="s" direction="in" name="windowHandle"/>
      <arg type="b" direction="in" name="closeIfAlreadyShown"/>
      <arg type="s" direction="in" name="activationToken"/>
    </method>
    <method name="Close"/>
    <property name="ParentHandle" type="s" access="read"/>
    <property name="Visible" type="b" access="read"/>
    <signal name="SelectionEvent"><arg type="u" name="direction"/></signal>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
    <method name="GetAll"><arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method>
    <signal name="PropertiesChanged"><arg type="s"/><arg type="a{sv}"/><arg type="as"/></signal>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect"><arg type="s" direction="out"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
    <method name="GetMachineId"><arg type="s" direction="out"/></method>
  </interface>
</node>"#;

/// The single-instance plugin's D-Bus name: Tauri's identifier plus
/// ".SingleInstance" (the plugin's `semver` feature is off).
const SINGLE_INSTANCE: &str = "dev.arcade.Look.SingleInstance";
const SINGLE_INSTANCE_PATH: &str = "/dev/arcade/Look/SingleInstance";

/// A second launch hands its arguments to the running Look before loading
/// config, plugins and GTK. The single-instance plugin makes the same call,
/// but only once the app is set up. Returns false when no Look is running or
/// the call fails, and the normal start takes over.
pub fn forward_to_running(argv: &[String]) -> bool {
    tauri::async_runtime::block_on(async {
        let Ok(conn) = zbus::Connection::session().await else {
            return false;
        };
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
            return false;
        };
        let cwd = std::env::current_dir().unwrap_or_default();
        for (bus, path) in [
            (SINGLE_INSTANCE, SINGLE_INSTANCE_PATH),
            (
                "app.arcadelook.SingleInstance",
                "/app/arcadelook/SingleInstance",
            ),
        ] {
            let Ok(name) = zbus::names::BusName::try_from(bus) else {
                continue;
            };
            if !dbus.name_has_owner(name).await.unwrap_or(false) {
                continue;
            }
            if conn
                .call_method(
                    Some(bus),
                    path,
                    Some("org.SingleInstance.DBus"),
                    "ExecuteCallback",
                    &(argv.to_vec(), cwd.to_string_lossy().into_owned()),
                )
                .await
                .is_ok()
            {
                return true;
            }
        }
        false
    })
}

pub fn start_previewer(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(e) = serve(app).await {
            eprintln!("arcade-look: GNOME Files integration unavailable: {e}");
        }
    });
}

async fn serve(app: AppHandle) -> zbus::Result<()> {
    let conn = zbus::connection::Builder::session()?.build().await?;
    ensure_activatable(&conn).await;
    let reply = conn
        .request_name_with_flags(NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into())
        .await;
    match reply {
        Ok(
            zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner,
        ) => {}
        _ => {
            // Another previewer (e.g. Sushi) is running; stay out of its way.
            return Ok(());
        }
    }
    OWNS_NAME.store(true, Ordering::SeqCst);
    let _ = CONN.set(conn.clone());
    let mut stream = zbus::MessageStream::from(&conn);
    while let Some(msg) = stream.next().await {
        let Ok(msg) = msg else { continue };
        if msg.message_type() != MsgType::MethodCall {
            continue;
        }
        if let Err(e) = dispatch(&app, &conn, &msg).await {
            eprintln!("arcade-look: D-Bus call failed: {e}");
        }
    }
    Ok(())
}

async fn dispatch(
    app: &AppHandle,
    conn: &zbus::Connection,
    msg: &zbus::Message,
) -> zbus::Result<()> {
    let hdr = msg.header();
    let path = hdr
        .path()
        .map(|p| p.as_str().to_string())
        .unwrap_or_default();
    let iface = hdr.interface().map(|i| i.as_str().to_string());
    let member = hdr
        .member()
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    let body = msg.body();

    match (iface.as_deref(), member.as_str()) {
        (Some("org.freedesktop.DBus.Peer"), "Ping") => return conn.reply(&hdr, &()).await,
        (Some("org.freedesktop.DBus.Peer"), "GetMachineId") => {
            let id = std::fs::read_to_string("/etc/machine-id").unwrap_or_default();
            return conn.reply(&hdr, &id.trim()).await;
        }
        _ => {}
    }
    if path != PATH {
        if member == "Introspect" {
            // Let introspection tools walk down to our object.
            let xml = r#"<node><node name="org"/></node>"#;
            let xml = match path.as_str() {
                "/" => xml.to_string(),
                "/org" => r#"<node><node name="gnome"/></node>"#.to_string(),
                "/org/gnome" => r#"<node><node name="NautilusPreviewer"/></node>"#.to_string(),
                _ => "<node/>".to_string(),
            };
            return conn.reply(&hdr, &xml).await;
        }
        return conn
            .reply_dbus_error(
                &hdr,
                zbus::fdo::Error::UnknownObject(format!("No object at {path}")),
            )
            .await;
    }

    match (iface.as_deref(), member.as_str()) {
        (Some(IFACE2) | Some(IFACE1) | None, "ShowFile") => {
            // zbus renders the body signature as a struct, e.g. "(ssbs)".
            let sig = body.signature().to_string();
            let sig = sig
                .trim_start_matches('(')
                .trim_end_matches(')')
                .to_string();
            let parsed: Option<(String, bool, String)> = match sig.as_str() {
                "ssbs" => body
                    .deserialize::<(String, String, bool, String)>()
                    .ok()
                    .map(|(u, _, c, t)| (u, c, t)),
                "ssb" => body
                    .deserialize::<(String, String, bool)>()
                    .ok()
                    .map(|(u, _, c)| (u, c, String::new())),
                "sib" => body
                    .deserialize::<(String, i32, bool)>()
                    .ok()
                    .map(|(u, _, c)| (u, c, String::new())),
                _ => None,
            };
            let Some((uri, close_if_shown, token)) = parsed else {
                return conn
                    .reply_dbus_error(
                        &hdr,
                        zbus::fdo::Error::InvalidArgs(format!("unexpected signature {sig}")),
                    )
                    .await;
            };
            conn.reply(&hdr, &()).await?;
            show_file(app, &uri, close_if_shown, token);
            Ok(())
        }
        (Some(IFACE2) | Some(IFACE1) | None, "Close") => {
            conn.reply(&hdr, &()).await?;
            let app = app.clone();
            let _ = app.clone().run_on_main_thread(move || app::hide(&app));
            Ok(())
        }
        (Some(PROPS), "Get") => {
            let (_, prop): (String, String) = body.deserialize().unwrap_or_default();
            match prop.as_str() {
                "Visible" => {
                    conn.reply(&hdr, &Value::from(VISIBLE.load(Ordering::SeqCst)))
                        .await
                }
                "ParentHandle" => conn.reply(&hdr, &Value::from("")).await,
                _ => {
                    conn.reply_dbus_error(&hdr, zbus::fdo::Error::UnknownProperty(prop))
                        .await
                }
            }
        }
        (Some(PROPS), "GetAll") => {
            let mut m: HashMap<&str, Value> = HashMap::new();
            m.insert("Visible", Value::from(VISIBLE.load(Ordering::SeqCst)));
            m.insert("ParentHandle", Value::from(""));
            conn.reply(&hdr, &m).await
        }
        (Some(PROPS), "Set") => {
            conn.reply_dbus_error(&hdr, zbus::fdo::Error::PropertyReadOnly("read-only".into()))
                .await
        }
        (Some("org.freedesktop.DBus.Introspectable"), "Introspect") => {
            conn.reply(&hdr, &INTROSPECT).await
        }
        _ => {
            conn.reply_dbus_error(
                &hdr,
                zbus::fdo::Error::UnknownMethod(format!("Unknown method {member}")),
            )
            .await
        }
    }
}

/// dbus-broker reads service files only at login or on ReloadConfig. If GNOME Files can't
/// reach (or start) the previewer even once, it switches to `NautilusPreviewerDevel` and never
/// tries us again until it restarts, so make sure our service file is known to the bus.
async fn ensure_activatable(conn: &zbus::Connection) {
    if !files().dbus.exists() {
        return;
    }
    let Ok(proxy) = zbus::fdo::DBusProxy::new(conn).await else {
        return;
    };
    let known = proxy
        .list_activatable_names()
        .await
        .is_ok_and(|names| names.iter().any(|n| n.as_str() == NAME));
    if !known {
        crate::dbg_log!("reloading D-Bus config so {NAME} is activatable");
        let _ = proxy.reload_config().await;
    }
}

fn show_file(app: &AppHandle, uri: &str, close_if_shown: bool, token: String) {
    let Some(path) = normalize_arg(uri, None) else {
        return;
    };
    let state = app.state::<AppState>();
    if close_if_shown && state.is_visible() {
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || app::hide(&app2));
        return;
    }
    if !token.is_empty() {
        if let Ok(mut t) = state.activation_token.lock() {
            *t = Some(token);
        }
    }
    app::open(app, Some(path), Source::Nautilus);
}

/// Ask GNOME Files to move its selection; it answers with ShowFile for the new file.
pub fn selection_event(delta: i64) -> bool {
    let Some(conn) = CONN.get().cloned() else {
        return false;
    };
    // GtkDirectionType: LEFT = 4, RIGHT = 5.
    let dir: u32 = if delta < 0 { 4 } else { 5 };
    tauri::async_runtime::spawn(async move {
        let _ = conn
            .emit_signal(
                None::<zbus::names::BusName>,
                PATH,
                IFACE2,
                "SelectionEvent",
                &(dir,),
            )
            .await;
    });
    true
}

pub fn visibility_changed(visible: bool) {
    VISIBLE.store(visible, Ordering::SeqCst);
    let Some(conn) = CONN.get().cloned() else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let mut changed: HashMap<&str, Value> = HashMap::new();
        changed.insert("Visible", Value::from(visible));
        let _ = conn
            .emit_signal(
                None::<zbus::names::BusName>,
                PATH,
                PROPS,
                "PropertiesChanged",
                &(IFACE2, changed, Vec::<&str>::new()),
            )
            .await;
    });
}

/// Give the window the startup token GNOME Files passed so Wayland/X11 let it take focus.
pub fn apply_activation_token(w: &tauri::WebviewWindow, token: &str) {
    use gtk::prelude::GtkWindowExt;
    if let Ok(gw) = w.gtk_window() {
        gw.set_startup_id(token);
    }
}

/// Generation of the current size pin (0 = not pinned).
static PINNED: AtomicU64 = AtomicU64::new(0);
static PIN_GEN: AtomicU64 = AtomicU64::new(0);

/// Tiling compositors (Hyprland, Sway, i3, ...) tile ordinary windows but float fixed-size ones,
/// which they also center. Pin the size while the window maps so it opens as a centered popup,
/// then make it resizable again once it has focus (or after a second, whichever comes first).
pub fn pin_size_for_map(w: &tauri::WebviewWindow, width: f64, height: f64) {
    let gen = PIN_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    PINNED.store(gen, Ordering::SeqCst);
    let size = tauri::LogicalSize::new(width, height);
    let _ = w.set_min_size(Some(size));
    let _ = w.set_max_size(Some(size));
    let w = w.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if PINNED.load(Ordering::SeqCst) == gen {
            unpin_size(&w);
        }
    });
}

pub fn unpin_size(w: &tauri::WebviewWindow) {
    if PINNED.swap(0, Ordering::SeqCst) == 0 {
        return;
    }
    let _ = w.set_max_size(None::<tauri::Size>);
    let _ = w.set_min_size(Some(tauri::LogicalSize::new(420.0, 300.0)));
}

fn data_home() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"))
}

struct Files {
    desktop: PathBuf,
    dbus: PathBuf,
    dolphin: PathBuf,
    nemo: PathBuf,
    icon: PathBuf,
}

fn files() -> Files {
    let d = data_home();
    Files {
        desktop: d.join(format!(
            "applications/{}.desktop",
            crate::identity::DESKTOP_ID
        )),
        dbus: d.join("dbus-1/services/org.gnome.NautilusPreviewer.service"),
        dolphin: d.join("kio/servicemenus/arcade-look.desktop"),
        nemo: d.join("nemo/actions/arcade-look.nemo_action"),
        icon: d.join("icons/hicolor/256x256/apps/arcade-look.png"),
    }
}

fn autostart_file() -> PathBuf {
    arcade_link::install::Environment::discover()
        .ok()
        .map(|e| e.config)
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"))
        .join(format!("autostart/{}.desktop", crate::identity::DESKTOP_ID))
}

/// Quote a path as one argument of a desktop entry's `Exec` key. The spec applies string
/// unescaping (`\\` -> `\`) first, then shell-like quoting, and `%` starts a field code.
fn exec_quote(path: &std::path::Path) -> String {
    let mut out = String::from("\"");
    for c in path.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Inverse of `exec_quote` for the first argument of an `Exec` value.
fn exec_program(exec: &str) -> Option<PathBuf> {
    let rest = exec.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(PathBuf::from(out)),
            '\\' => {
                // `\\x` in the file is an escaped x; `\\\\` is a backslash.
                let next: String = chars.clone().take(3).collect();
                if next.starts_with("\\\\\\") {
                    out.push('\\');
                    chars.nth(2);
                } else if next.starts_with('\\') {
                    chars.next();
                    out.extend(chars.next());
                } else {
                    out.push(c);
                }
            }
            '%' => {
                if chars.clone().next() == Some('%') {
                    chars.next();
                }
                out.push('%');
            }
            _ => out.push(c),
        }
    }
    None
}

fn autostart_entry(exe: &std::path::Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Arcade Look\nComment=Press Space, see anything.\nStartupWMClass=dev.arcade.Look\nExec={} --service\nIcon=arcade-look\nTerminal=false\nX-Arcade-Id=arcade.look\nX-GNOME-Autostart-enabled=true\nX-GNOME-Autostart-Delay=2\n",
        exec_quote(exe)
    )
}

pub fn autostart_enabled() -> bool {
    autostart_file().exists()
}

pub fn set_autostart(enabled: bool) -> Res<()> {
    let path = autostart_file();
    if !enabled {
        return super::set_login_entry(&arcade_link::receipt::Store::discover(), &path, None);
    }
    let exe = super::launcher_path();
    // An entry pointing into a temporary folder stops working after a reboot.
    if ["/tmp/", "/var/tmp/", "/run/"]
        .iter()
        .any(|t| exe.starts_with(t))
    {
        return Err(format!(
            "Arcade Look is running from a temporary folder ({}). Move it somewhere permanent, \
            then turn on Start at login again.",
            exe.display()
        ));
    }
    super::set_login_entry(
        &arcade_link::receipt::Store::discover(),
        &path,
        Some(autostart_entry(&exe).as_bytes()),
    )
}

/// If our autostart entry points at an executable that no longer exists (the app was moved,
/// or reinstalled from a different package), point it at this one.
pub fn refresh_autostart() {
    let path = autostart_file();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    if !text.contains("\nName=Arcade Look\n") {
        return;
    }
    let target = text
        .lines()
        .find_map(|l| l.strip_prefix("Exec="))
        .and_then(exec_program);
    if target.is_some_and(|t| !t.exists()) {
        crate::dbg_log!("autostart entry points to a missing executable, updating it");
        let _ = set_autostart(true);
    }
}

pub fn status() -> Vec<(String, bool)> {
    let f = files();
    vec![
        (
            "GNOME Files Space key".into(),
            OWNS_NAME.load(Ordering::SeqCst) || f.dbus.exists(),
        ),
        (
            "Open With menu".into(),
            f.desktop.exists()
                || PathBuf::from("/usr/share/applications/dev.arcade.Look.desktop").exists(),
        ),
    ]
}

const MIME_TYPES: &str = "application/octet-stream;text/plain;text/markdown;text/csv;text/html;application/json;application/pdf;application/zip;application/gzip;application/x-tar;application/x-7z-compressed;application/x-xz;application/x-bzip2;application/zstd;image/png;image/jpeg;image/gif;image/webp;image/svg+xml;image/bmp;image/tiff;image/x-tga;image/vnd.adobe.photoshop;image/avif;image/heif;image/x-canon-cr2;image/x-nikon-nef;image/x-adobe-dng;video/mp4;video/webm;video/quicktime;video/x-matroska;video/ogg;audio/mpeg;audio/flac;audio/ogg;audio/wav;audio/x-wav;audio/mp4;audio/opus;font/ttf;font/otf;font/woff;font/woff2;application/x-font-ttf;model/gltf-binary;model/gltf+json;model/stl;model/obj;application/vnd.openxmlformats-officedocument.wordprocessingml.document;application/vnd.openxmlformats-officedocument.spreadsheetml.sheet;application/vnd.openxmlformats-officedocument.presentationml.presentation;application/vnd.oasis.opendocument.text;application/vnd.oasis.opendocument.spreadsheet;application/vnd.oasis.opendocument.presentation;application/vnd.ms-excel;application/rtf;application/epub+zip;application/x-ipynb+json;inode/directory;";

fn write(path: &PathBuf, content: &str, executable: bool) -> Res<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ctx(&format!("create {}", dir.display()))?;
    }
    std::fs::write(path, content).ctx(&format!("write {}", path.display()))?;
    if executable {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

pub fn install() -> Res<String> {
    let exe = super::launcher_path();
    let exe_q = format!("\"{}\"", exe.display());
    let exec = exec_quote(&exe);
    let f = files();
    write(
        &f.desktop,
        &format!(
            "[Desktop Entry]\nType=Application\nName=Arcade Look\nGenericName=File Previewer\nComment=Press Space, see anything.\nKeywords=preview;files;images;documents;space;\nStartupWMClass=dev.arcade.Look\nExec={exec} %U\nIcon=arcade-look\nTerminal=false\nCategories=Utility;Viewer;\nMimeType={MIME_TYPES}\nStartupNotify=true\nInitialPreference=1\nActions=settings;\n\n[Desktop Action settings]\nName=Settings\nExec={exec} --settings\n"
        ),
        false,
    )?;
    write(
        &f.dbus,
        &format!("[D-BUS Service]\nName={NAME}\nExec={exe_q} --service\n"),
        false,
    )?;
    write(
        &f.dolphin,
        &format!(
            "[Desktop Entry]\nType=Service\nMimeType=all/allfiles;inode/directory;\nActions=arcadeLook\nX-KDE-Priority=TopLevel\n\n[Desktop Action arcadeLook]\nName=Quick Look\nIcon=arcade-look\nExec={exec} %u\n"
        ),
        true,
    )?;
    write(
        &f.nemo,
        &format!(
            "[Nemo Action]\nName=Quick Look\nComment=Preview with Arcade Look\nExec={exec} %F\nIcon-Name=arcade-look\nSelection=s\nExtensions=any;dir;\n"
        ),
        false,
    )?;
    if let Some(dir) = f.icon.parent() {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(&f.icon, include_bytes!("../../icons/128x128@2x.png"));
    }
    tauri::async_runtime::block_on(async {
        if let Ok(conn) = zbus::Connection::session().await {
            ensure_activatable(&conn).await;
        }
    });
    let _ = arcade_link::process::command("update-desktop-database")
        .arg(data_home().join("applications"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    // Like on Windows: stay ready in the background (with a tray icon) from the next login.
    let autostart = match set_autostart(true) {
        Ok(()) => "  • Arcade Look now starts in the background when you log in (change this in Settings).\n".to_string(),
        Err(e) => format!("  • Start at login could not be turned on: {e}\n"),
    };
    let files = if files_needs_restart() {
        "  • GNOME Files: select a file and press Space, after restarting Files once (Settings › File manager › \
         Restart Files, or `nautilus -q`).\n"
    } else {
        "  • GNOME Files: select a file and press Space.\n"
    };
    Ok(format!(
        "Set up:\n{files}  • Dolphin and Nemo: right-click → Quick Look.\n  • Any file manager: Open With → Arcade Look.\n{autostart}"
    ))
}

/// GNOME Files asks for its previewer when it starts, so a Files that was already running when Look registered as
/// the previewer keeps the old one (or none) until it restarts.
pub fn files_needs_restart() -> bool {
    let Ok(registered) = std::fs::metadata(files().dbus).and_then(|m| m.modified()) else {
        return false;
    };
    nautilus_started()
        .into_iter()
        .any(|started| started < registered)
}

/// When each of this user's GNOME Files processes started (from /proc; empty when there is none).
fn nautilus_started() -> Vec<std::time::SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let boot = std::fs::read_to_string("/proc/stat").ok().and_then(|stat| {
        stat.lines()
            .find_map(|line| line.strip_prefix("btime ")?.trim().parse::<u64>().ok())
    });
    let (Some(boot), Ok(dir)) = (boot, std::fs::read_dir("/proc")) else {
        return Vec::new();
    };
    // SAFETY: sysconf only reads a system constant.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    let uid = unsafe { libc::getuid() };
    dir.flatten()
        .filter(|entry| entry.metadata().is_ok_and(|m| m.uid() == uid))
        .filter_map(|entry| {
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let start = nautilus_start_ticks(&stat)?;
            Some(
                std::time::UNIX_EPOCH
                    + std::time::Duration::from_secs(boot)
                    + std::time::Duration::from_millis(start * 1000 / ticks),
            )
        })
        .collect()
}

/// The start time (clock ticks after boot) in a `/proc/<pid>/stat` line, if that process is GNOME Files. The name
/// sits in parentheses and may itself hold spaces and parentheses, so the fields are counted after the last `)`.
fn nautilus_start_ticks(stat: &str) -> Option<u64> {
    let (head, rest) = stat.rsplit_once(')')?;
    if head.split_once('(')?.1 != "nautilus" {
        return None;
    }
    // `rest` starts at field 3 (state); field 22 is the start time.
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// Quits GNOME Files and starts it again, so it picks up Look as its previewer. Its windows close and one opens.
pub fn restart_files() -> Res<()> {
    let mut quit = arcade_link::process::command("nautilus");
    arcade_link::childenv::detach_from_image(&mut quit)
        .arg("-q")
        .status()
        .map_err(|e| format!("Couldn't restart Files. {e}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !nautilus_started().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let mut start = arcade_link::process::command("nautilus");
    arcade_link::childenv::detach_from_image(&mut start)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(crate::util::collect)
        .map_err(|e| format!("Files closed but didn't start again. Open it from the app menu. {e}"))
}

/// After the self-installer placed the AppImage: rewrite its launcher entry
/// with Look's MIME types and Settings action (keeping the Arcade keys), and
/// point the GNOME Files previewer, Dolphin and Nemo hooks at the installed
/// copy. Paths come from the install environment, so tests stay isolated.
pub fn write_installed_entries(
    environment: &arcade_link::install::Environment,
    receipt: &arcade_link::receipt::Receipt,
) -> Res<()> {
    let exe = &receipt.path;
    let exec = exec_quote(exe);
    let exe_q = format!("\"{}\"", exe.display());
    if let Some(desktop) = &receipt.integration.desktop_entry {
        write(
            desktop,
            &format!(
                "# Generated by Arcade Link\n[Desktop Entry]\nType=Application\nName=Arcade Look\nGenericName=File Previewer\nComment=Press Space, see anything.\nKeywords=preview;files;images;documents;space;\nStartupWMClass=dev.arcade.Look\nExec={exec} %U\nIcon=arcade-look\nTerminal=false\nCategories=Utility;Viewer;\nMimeType={MIME_TYPES}\nStartupNotify=true\nInitialPreference=1\nX-Arcade-Id=arcade.look\nActions=Settings;Quit;Uninstall;\n\n[Desktop Action Settings]\nName=Settings\nExec={exec} --settings\n\n[Desktop Action Quit]\nName=Quit Arcade Look\nExec={exec} --quit\n\n[Desktop Action Uninstall]\nName=Uninstall\nExec={exec} --uninstall\n"
            ),
            false,
        )?;
    }
    let d = &environment.data;
    write(
        &d.join("dbus-1/services/org.gnome.NautilusPreviewer.service"),
        &format!("[D-BUS Service]\nName={NAME}\nExec={exe_q} --service\n"),
        false,
    )?;
    write(
        &d.join("kio/servicemenus/arcade-look.desktop"),
        &format!(
            "[Desktop Entry]\nType=Service\nMimeType=all/allfiles;inode/directory;\nActions=arcadeLook\nX-KDE-Priority=TopLevel\n\n[Desktop Action arcadeLook]\nName=Quick Look\nIcon=arcade-look\nExec={exec} %u\n"
        ),
        true,
    )?;
    write(
        &d.join("nemo/actions/arcade-look.nemo_action"),
        &format!(
            "[Nemo Action]\nName=Quick Look\nComment=Preview with Arcade Look\nExec={exec} %F\nIcon-Name=arcade-look\nSelection=s\nExtensions=any;dir;\n"
        ),
        false,
    )?;
    Ok(())
}

/// The file-manager hooks the receipt doesn't list (it lists the launcher,
/// icons, command and login entry, which Link removes).
pub fn remove_installed_entries(environment: &arcade_link::install::Environment) {
    let d = &environment.data;
    for p in [
        d.join("dbus-1/services/org.gnome.NautilusPreviewer.service"),
        d.join("kio/servicemenus/arcade-look.desktop"),
        d.join("nemo/actions/arcade-look.nemo_action"),
    ] {
        let _ = std::fs::remove_file(p);
    }
}

pub fn uninstall() -> Res<String> {
    let f = files();
    for p in [
        &f.desktop,
        &f.dbus,
        &f.dolphin,
        &f.nemo,
        &f.icon,
        &autostart_file(),
    ] {
        let _ = std::fs::remove_file(p);
    }
    Ok("Removed Arcade Look file manager integration and start on login.".into())
}

/// Preserve existing Exec arguments and file-manager actions while changing the id.
pub fn migrate_entries() -> Res<()> {
    let config = dirs::config_dir().unwrap_or_else(std::env::temp_dir);
    for (old, new, field) in [
        (
            data_home().join("applications/arcade-look.desktop"),
            files().desktop,
            "desktopEntry",
        ),
        (
            config.join("autostart/arcade-look.desktop"),
            autostart_file(),
            "autostart",
        ),
    ] {
        if !old.is_file() {
            continue;
        }
        let original = std::fs::read_to_string(&old).or_str()?;
        if !original.contains("Name=Arcade Look") {
            continue;
        }
        let mut text = String::new();
        for line in original.lines() {
            if line.starts_with("Comment=") {
                text.push_str("Comment=Press Space, see anything.\n");
            } else if line.starts_with("StartupWMClass=") {
                text.push_str("StartupWMClass=dev.arcade.Look\n");
            } else {
                text.push_str(line);
                text.push('\n');
            }
        }
        // Insert metadata in the Desktop Entry section, before any action section.
        if !text.contains("StartupWMClass=") {
            text = text.replacen(
                "[Desktop Entry]\n",
                "[Desktop Entry]\nStartupWMClass=dev.arcade.Look\n",
                1,
            );
        }
        if !text.contains("Keywords=") {
            text = text.replacen(
                "[Desktop Entry]\n",
                "[Desktop Entry]\nKeywords=preview;files;images;documents;space;\n",
                1,
            );
        }
        super::migrate_entry(&old, &new, text, field)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn files_start_time_comes_from_its_stat_line() {
        use super::nautilus_start_ticks;
        let fields = "S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987654 20 21";
        assert_eq!(
            nautilus_start_ticks(&format!("4242 (nautilus) {fields}")),
            Some(987654)
        );
        assert_eq!(nautilus_start_ticks(&format!("4243 (bash) {fields}")), None);
        // A name with ") (" in it must not shift the fields or pass as Files.
        assert_eq!(
            nautilus_start_ticks(&format!("4244 (x) (nautilus) {fields}")),
            None
        );
        assert_eq!(nautilus_start_ticks("garbage"), None);
    }

    #[test]
    fn single_instance_name_matches_the_plugin() {
        // The plugin names its bus after tauri.conf.json's identifier.
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let identifier = conf["identifier"].as_str().unwrap();
        assert_eq!(SINGLE_INSTANCE, format!("{identifier}.SingleInstance"));
        assert_eq!(
            SINGLE_INSTANCE_PATH,
            format!("/{}", SINGLE_INSTANCE.replace('.', "/").replace('-', "_"))
        );
    }
    use super::*;

    #[test]
    fn login_entry_identifies_its_owner_and_quotes_the_executable() {
        let entry = autostart_entry(std::path::Path::new("/home/user/My Apps/Look.AppImage"));
        assert!(entry.contains("\nX-Arcade-Id=arcade.look\n"));
        assert!(entry.contains("Exec=\"/home/user/My Apps/Look.AppImage\" --service\n"));
    }

    #[test]
    fn exec_quoting_round_trips() {
        for p in [
            "/usr/bin/arcade-look",
            "/home/a b/Arcade \"Look\"/$x`y`/50%/c\\d",
        ] {
            let quoted = exec_quote(std::path::Path::new(p));
            assert_eq!(
                exec_program(&format!("{quoted} --service")),
                Some(PathBuf::from(p))
            );
        }
        assert_eq!(exec_quote(std::path::Path::new("/a\\b%")), r#""/a\\\\b%%""#);
    }
}
