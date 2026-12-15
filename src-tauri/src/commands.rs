//! IPC commands called by the web UI. Heavy work runs on the blocking pool and panics are
//! turned into errors (`util::blocking`).

use crate::detect::{self, Kind};
use crate::util::{blocking, millis, normalize_arg, OrStr, Res};
use crate::{app, plugins};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub path: String,
    pub name: String,
    pub dir: Option<String>,
    pub ext: String,
    pub size: u64,
    pub modified: Option<i64>,
    pub created: Option<i64>,
    pub accessed: Option<i64>,
    pub readonly: bool,
    pub hidden: bool,
    pub symlink: Option<String>,
    pub mode: Option<u32>,
    pub kind: Kind,
    pub format: String,
    pub lang: Option<String>,
    pub mime: String,
    pub plugin: Option<plugins::Plugin>,
    pub fallback_plugin: Option<plugins::Plugin>,
    /// Why the file can't be read at all ("Permission denied.", "Broken link
    /// to …"); the preview shows this instead of trying viewers (LK-3).
    pub problem: Option<String>,
}

/// What stops `path` from being read, if anything.
pub fn read_problem(path: &Path, symlink: Option<&str>) -> Option<String> {
    let denied = |e: std::io::Error| {
        (e.kind() == std::io::ErrorKind::PermissionDenied).then(|| "Permission denied.".to_string())
    };
    match std::fs::metadata(path) {
        Err(e) if symlink.is_some() && e.kind() == std::io::ErrorKind::NotFound => {
            Some(format!("Broken link to {}.", symlink.unwrap_or_default()))
        }
        Err(e) => denied(e),
        Ok(m) if m.is_dir() => std::fs::read_dir(path).err().and_then(denied),
        Ok(_) => std::fs::File::open(path).err().and_then(denied),
    }
}

fn path_arg(p: &str) -> Res<PathBuf> {
    normalize_arg(p, None).ok_or_else(|| "empty path".to_string())
}

pub fn inspect_path(path: &Path, plugins: &[plugins::Plugin]) -> Res<FileInfo> {
    let lmeta = std::fs::symlink_metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "This file no longer exists.".to_string(),
        std::io::ErrorKind::PermissionDenied => "Permission denied.".to_string(),
        _ => e.to_string(),
    })?;
    let symlink = lmeta.file_type().is_symlink().then(|| {
        std::fs::read_link(path)
            .map(|t| t.to_string_lossy().to_string())
            .unwrap_or_default()
    });
    let problem = read_problem(path, symlink.as_deref());
    let meta = std::fs::metadata(path).unwrap_or(lmeta);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    let d = detect::detect(path);
    let ext = if meta.is_dir() {
        String::new()
    } else {
        detect::extension_of(&name)
    };
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode())
    };
    #[cfg(not(unix))]
    let mode = None;
    let kind_str = serde_json::to_value(d.kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let (over, fall) = plugins::matching(plugins, &ext, &kind_str);
    Ok(FileInfo {
        path: path.to_string_lossy().to_string(),
        dir: path.parent().map(|p| p.to_string_lossy().to_string()),
        hidden: crate::fsx::is_hidden(&name, path),
        name,
        ext,
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: millis(meta.modified()),
        created: millis(meta.created()),
        accessed: millis(meta.accessed()),
        readonly: meta.permissions().readonly(),
        symlink,
        mode,
        kind: d.kind,
        format: d.format,
        lang: d.lang,
        mime: d.mime,
        plugin: over.cloned(),
        fallback_plugin: fall.cloned(),
        problem,
    })
}

#[tauri::command]
pub async fn inspect(state: State<'_, app::AppState>, path: String) -> Res<FileInfo> {
    let plugins = state.plugins.read().map(|p| p.clone()).unwrap_or_default();
    blocking(move || inspect_path(&path_arg(&path)?, &plugins)).await
}

#[tauri::command]
pub async fn read_text(
    state: State<'_, app::AppState>,
    path: String,
    max_bytes: Option<u64>,
) -> Res<crate::text::TextData> {
    let limit = state.config().text_limit_mb.max(1) << 20;
    let max = max_bytes.unwrap_or(limit).min(limit * 4);
    blocking(move || crate::text::read_text(&path_arg(&path)?, max)).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Markdown {
    html: String,
    truncated: bool,
}

#[tauri::command]
pub async fn render_markdown(state: State<'_, app::AppState>, path: String) -> Res<Markdown> {
    let limit = state.config().text_limit_mb.max(1) << 20;
    blocking(move || {
        let t = crate::text::read_text(&path_arg(&path)?, limit)?;
        Ok(Markdown {
            html: crate::markdown::to_html(&t.text),
            truncated: t.truncated,
        })
    })
    .await
}

#[tauri::command]
pub async fn markdown_batch(sources: Vec<String>) -> Res<Vec<String>> {
    blocking(move || {
        Ok(sources
            .iter()
            .map(|s| crate::markdown::to_html(s))
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn read_bytes(path: String, offset: u64, length: u64) -> Res<tauri::ipc::Response> {
    blocking(move || {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path_arg(&path)?).or_str()?;
        f.seek(SeekFrom::Start(offset)).or_str()?;
        let mut v = Vec::with_capacity(length.min(1 << 20) as usize);
        f.take(length.min(1 << 20)).read_to_end(&mut v).or_str()?;
        Ok(tauri::ipc::Response::new(v))
    })
    .await
}

#[tauri::command]
pub async fn list_archive(path: String, format: String) -> Res<crate::archive::Listing> {
    blocking(move || crate::archive::list(&path_arg(&path)?, &format)).await
}

#[tauri::command]
pub async fn extract_entry(path: String, format: String, entry: String) -> Res<String> {
    blocking(move || {
        Ok(crate::archive::extract(&path_arg(&path)?, &format, &entry)?
            .to_string_lossy()
            .to_string())
    })
    .await
}

#[tauri::command]
pub async fn read_table(
    path: String,
    format: String,
    sheet: Option<usize>,
) -> Res<crate::table::TableData> {
    blocking(move || {
        let p = path_arg(&path)?;
        match format.as_str() {
            "csv" | "tsv" | "psv" => crate::table::read_csv(&p, &format),
            _ => crate::table::read_sheet(&p, sheet.unwrap_or(0)),
        }
    })
    .await
}

#[tauri::command]
pub async fn read_document(path: String, format: String) -> Res<crate::office::DocOut> {
    blocking(move || crate::office::read(&path_arg(&path)?, &format)).await
}

#[tauri::command]
pub async fn read_slides(path: String, format: String) -> Res<crate::slides::Deck> {
    blocking(move || crate::slides::read(&path_arg(&path)?, &format)).await
}

#[tauri::command]
pub async fn font_info(path: String, ext: String) -> Res<crate::font::FontInfo> {
    blocking(move || crate::font::info(&path_arg(&path)?, &ext)).await
}

#[tauri::command]
pub async fn audio_info(path: String) -> Res<crate::media::AudioInfo> {
    blocking(move || crate::media::info(&path_arg(&path)?)).await
}

#[tauri::command]
pub async fn image_info(path: String, format: String) -> Res<crate::imaging::ImageInfo> {
    blocking(move || crate::imaging::info(&path_arg(&path)?, &format)).await
}

#[tauri::command]
pub async fn list_dir(path: String) -> Res<crate::fsx::DirListing> {
    blocking(move || crate::fsx::list_dir(&path_arg(&path)?)).await
}

#[tauri::command]
pub async fn dir_size(path: String) -> Res<crate::fsx::DirSize> {
    blocking(move || {
        Ok(crate::fsx::dir_size(
            &path_arg(&path)?,
            Duration::from_millis(1500),
        ))
    })
    .await
}

#[tauri::command]
pub async fn neighbor(app: AppHandle, path: String, delta: i64) -> Res<Option<String>> {
    if let Some(next) = app::batch_neighbor(&app, &path_arg(&path)?, delta) {
        return Ok(next);
    }
    blocking(move || crate::fsx::neighbor(&path_arg(&path)?, delta)).await
}

#[tauri::command]
pub async fn run_plugin(
    state: State<'_, app::AppState>,
    id: String,
    path: String,
) -> Res<plugins::PluginOutput> {
    let plugin = state
        .plugins
        .read()
        .ok()
        .and_then(|ps| ps.iter().find(|p| p.id == id).cloned())
        .ok_or("plugin not found")?;
    blocking(move || plugins::run(&plugin, &path_arg(&path)?)).await
}

#[tauri::command]
pub fn open_default(app: AppHandle, path: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_path(path, None::<&str>).or_str()
}

/// Links a document may ask Look to open: web and mail addresses, never `file:`, `javascript:` or an app's own scheme.
fn is_web_or_mail_link(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

#[tauri::command]
pub fn open_url(app: AppHandle, url: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    if !is_web_or_mail_link(&url) {
        return Err("only web and mail links can be opened".into());
    }
    app.opener().open_url(url, None::<&str>).or_str()
}

const NOTICES: &str = "THIRD_PARTY_NOTICES.md";

/// The notices file to open: the one bundled as a resource, else (a development build) the repository's copy.
fn notices_path(resource_dir: Option<&Path>, repository_dir: Option<&Path>) -> Option<PathBuf> {
    [resource_dir, repository_dir]
        .into_iter()
        .flatten()
        .map(|dir| dir.join(NOTICES))
        .find(|path| path.is_file())
}

/// Settings → About → "Third-party notices": opens the bundled file in the default app.
#[tauri::command]
pub fn open_notices(app: AppHandle) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    let resources = app.path().resource_dir().ok();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent();
    let path = notices_path(resources.as_deref(), repository)
        .ok_or("The third-party notices file isn't in this installation.")?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .or_str()
}

#[tauri::command]
pub fn reveal(app: AppHandle, path: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener().reveal_item_in_dir(path).or_str()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    platform: &'static str,
    version: &'static str,
    config: crate::config::Config,
    config_path: String,
    plugins_dir: String,
    info_panel: bool,
    service: bool,
    debug: bool,
    media_base: Option<String>,
    integration: Vec<(String, bool)>,
    shortcut_supported: bool,
    /// The "What's new" card to show once (after an update to a new minor version), else null.
    whats_new: Option<crate::whatsnew::Card>,
}

#[tauri::command]
pub fn bootstrap(state: State<'_, app::AppState>) -> Bootstrap {
    Bootstrap {
        platform: std::env::consts::OS,
        version: env!("CARGO_PKG_VERSION"),
        config: state.config(),
        config_path: crate::config::config_path().to_string_lossy().to_string(),
        plugins_dir: crate::config::plugins_dir().to_string_lossy().to_string(),
        info_panel: state
            .window_state
            .lock()
            .map(|s| s.info_panel)
            .unwrap_or(false),
        service: state.service.load(std::sync::atomic::Ordering::SeqCst),
        debug: crate::util::debug_enabled(),
        media_base: crate::mediaserver::base(),
        integration: crate::integration::status(),
        shortcut_supported: crate::integration::shortcut_supported(),
        whats_new: state
            .whats_new
            .lock()
            .map(|card| card.clone())
            .unwrap_or(None),
    }
}

/// The Settings page the tray asked for (Troubleshooting › About), once.
#[tauri::command]
pub fn take_settings_section(state: State<'_, app::AppState>) -> Option<String> {
    state
        .settings_section
        .lock()
        .ok()
        .and_then(|mut s| s.take())
}

/// The page has shown the "What's new" card: remember the version so it never shows again.
#[tauri::command]
pub fn whats_new_seen(state: State<'_, app::AppState>) {
    let card = state.whats_new.lock().ok().and_then(|mut card| card.take());
    if let Some(card) = card {
        crate::whatsnew::record(&crate::config::dir(), &card.version);
    }
}

/// A separate handshake avoids losing Link requests during bootstrap/listener setup.
#[tauri::command]
pub fn frontend_ready(app: AppHandle, window: tauri::WebviewWindow) {
    if window.label() == app::SETTINGS {
        app::settings_ready(&app);
    } else {
        app::frontend_ready(&app);
    }
}

/// Frontend diagnostics: warnings and errors reach the support log (LK-8),
/// the rest only with `ALOOK_DEBUG=1`.
#[tauri::command]
pub fn log(level: String, message: String) {
    match log_line(&level, &message) {
        Some(line) => eprintln!("{line}"),
        None => crate::dbg_log!("ui {level}: {message}"),
    }
}

/// The log line for a frontend warning or error: one line, at most 500 characters.
fn log_line(level: &str, message: &str) -> Option<String> {
    if !matches!(level, "warn" | "error") {
        return None;
    }
    let text: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(500)
        .collect();
    Some(format!("arcade-look: ui {level}: {text}"))
}

#[tauri::command]
pub fn show_window(app: AppHandle, window: tauri::WebviewWindow) {
    if window.label() == app::SETTINGS {
        app::show_settings(&app);
    } else {
        app::show(&app);
    }
}

/// The page mounted a preview: a step to the next file, or a type only the info card can show.
#[tauri::command]
pub fn sound_moment(state: State<'_, app::AppState>, moment: crate::sounds::Moment) {
    let visible = state.is_visible();
    state
        .moments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .mounted(&state.sounds, moment, visible);
}

#[tauri::command]
pub fn hide_window(app: AppHandle) {
    app::hide(&app);
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub fn set_info_panel(state: State<'_, app::AppState>, open: bool) {
    if let Ok(mut s) = state.window_state.lock() {
        s.info_panel = open;
        crate::config::save_state(&s);
    }
}

/// ←/→ in the UI. When GNOME Files drives the preview, let it move its own selection
/// (it then calls ShowFile with the new file); returns false to navigate locally.
#[tauri::command]
pub fn navigate_external(app: AppHandle, delta: i64) -> bool {
    let state = app.state::<app::AppState>();
    let source = state
        .source
        .lock()
        .map(|s| *s)
        .unwrap_or(app::Source::Local);
    crate::integration::navigate(&app, source, delta)
}

#[tauri::command]
pub async fn install_integration() -> Res<String> {
    blocking(crate::integration::install).await
}

#[tauri::command]
pub async fn get_autostart() -> Res<bool> {
    blocking(|| Ok(crate::integration::autostart_enabled())).await
}

/// Turn "Start at login" on or off; returns the resulting state.
#[tauri::command]
pub async fn set_autostart(enabled: bool) -> Res<bool> {
    blocking(move || {
        crate::integration::set_autostart(enabled)?;
        Ok(crate::integration::autostart_enabled())
    })
    .await
}

#[tauri::command]
pub async fn files_needs_restart() -> Res<bool> {
    blocking(|| Ok(crate::integration::files_needs_restart())).await
}

#[tauri::command]
pub async fn restart_files() -> Res<()> {
    blocking(crate::integration::restart_files).await
}

#[tauri::command]
pub async fn integration_status() -> Res<Vec<(String, bool)>> {
    blocking(|| Ok(crate::integration::status())).await
}

/// Change settings from the settings screen; returns the new config.
#[tauri::command]
pub async fn set_config(
    app: AppHandle,
    patch: serde_json::Map<String, serde_json::Value>,
) -> Res<crate::config::Config> {
    blocking(move || {
        crate::link::update_config(&app, patch)
            .map(|(config, _)| config)
            .map_err(|error| error.user_message(crate::identity::NAME))
    })
    .await
}

#[tauri::command]
pub fn open_settings(app: AppHandle) {
    app::open_settings(&app);
}

#[tauri::command]
pub fn open_welcome(app: AppHandle) {
    app::open(&app, None, app::Source::Local);
}

#[tauri::command]
pub async fn list_plugins() -> Res<Vec<plugins::Plugin>> {
    blocking(|| Ok(plugins::load_all(true))).await
}

#[derive(Serialize)]
pub struct AboutInfo {
    channel: String,
    tools: bool,
    logs: String,
}

pub fn channel() -> String {
    arcade_link::install::Environment::discover()
        .ok()
        .and_then(|environment| {
            environment
                .receipts()
                .read(arcade_link::ids::LOOK)
                .ok()
                .flatten()
        })
        .map_or_else(|| "stable".into(), |receipt| receipt.channel)
}

pub fn logs_dir() -> PathBuf {
    arcade_link::paths::app_dirs(arcade_link::ids::LOOK)
        .data
        .join("logs")
}

#[tauri::command]
pub async fn about_info() -> Res<AboutInfo> {
    blocking(|| {
        let logs = logs_dir();
        std::fs::create_dir_all(&logs).or_str()?;
        Ok(AboutInfo {
            channel: channel(),
            tools: arcade_link::Registry::load(&arcade_link::Locations::discover())
                .get(arcade_link::ids::TOOLS)
                .is_some(),
            logs: logs.to_string_lossy().into_owned(),
        })
    })
    .await
}

#[tauri::command]
pub async fn diagnostics(app: AppHandle) -> Res<String> {
    blocking(move || {
        let mut header = arcade_link::diagnostics::Header::new(
            arcade_link::ids::LOOK,
            env!("CARGO_PKG_VERSION"),
            &channel(),
        );
        let state = app.state::<app::AppState>();
        header.link_enabled = state.config().link_enabled;
        header.peers_from(&arcade_link::Locations::discover());
        Ok(header.render()
            + &format!(
                "Plugins: {}\n",
                state.plugins.read().map(|list| list.len()).unwrap_or(0)
            ))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// About opens the notices that ship with the app; a development build finds the repository's.
    #[test]
    fn the_notices_come_from_the_bundle_else_the_repository() {
        let root = std::env::temp_dir().join(format!("look-notices-{}", std::process::id()));
        let (bundle, repo) = (root.join("bundle"), root.join("repo"));
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        assert_eq!(notices_path(Some(&bundle), Some(&repo)), None);
        std::fs::write(repo.join(NOTICES), "repo").unwrap();
        assert_eq!(
            notices_path(Some(&bundle), Some(&repo)),
            Some(repo.join(NOTICES))
        );
        std::fs::write(bundle.join(NOTICES), "bundle").unwrap();
        assert_eq!(
            notices_path(Some(&bundle), Some(&repo)),
            Some(bundle.join(NOTICES))
        );
        assert_eq!(notices_path(None, None), None);
        std::fs::remove_dir_all(&root).ok();
    }

    /// Links in a previewed document open in the browser or mail app, and nothing else does.
    #[test]
    fn open_url_takes_web_and_mail_links_only() {
        for ok in [
            "https://example.com/a?b=c#d",
            "HTTP://example.com",
            "mailto:someone@example.com",
        ] {
            assert!(is_web_or_mail_link(ok), "{ok}");
        }
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<b>x</b>",
            "alook://localhost/f/etc/passwd",
            "ms-msdt:/id",
            "smb://host/share",
            "/usr/bin/xterm",
            "C:\\Windows\\System32\\calc.exe",
            "",
        ] {
            assert!(!is_web_or_mail_link(refused), "{refused}");
        }
    }

    /// LK-8: preview failures reach the log, on one bounded line.
    #[test]
    fn warnings_and_errors_are_logged_on_one_line() {
        assert_eq!(log_line("trace", "x"), None);
        assert_eq!(
            log_line("warn", "viewer \"image\" failed\nsecond").as_deref(),
            Some("arcade-look: ui warn: viewer \"image\" failed second")
        );
        assert!(log_line("error", &"x".repeat(2000)).unwrap().len() < 600);
    }

    /// LK-3: unreadable files and dangling links say so.
    #[cfg(unix)]
    #[test]
    fn unreadable_and_broken_links_are_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("look-problem-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("ok.txt");
        std::fs::write(&ok, "hello").unwrap();
        assert_eq!(inspect_path(&ok, &[]).unwrap().problem, None);
        let link = dir.join("broken.lnk");
        std::os::unix::fs::symlink(dir.join("nonexist"), &link).unwrap();
        let info = inspect_path(&link, &[]).unwrap();
        assert_eq!(
            info.problem,
            Some(format!(
                "Broken link to {}.",
                dir.join("nonexist").display()
            ))
        );
        let locked = dir.join("noperm.txt");
        std::fs::write(&locked, "secret!").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::File::open(&locked).is_ok(); // root
        let info = inspect_path(&locked, &[]).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        if !readable_anyway {
            assert_eq!(info.problem.as_deref(), Some("Permission denied."));
        }
    }
}
