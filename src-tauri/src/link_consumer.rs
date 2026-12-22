//! Look's cached peer actions. Discovery, probes, handoffs and invocations run
//! on workers; opening the strip only reads the already-rendered entries.
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use arcade_link::catalog::Catalog;
use arcade_link::client::{self, Client};
use arcade_link::content::accepts_content;
use arcade_link::manifest::surface;
use arcade_link::offers::{offers, Item, Prefs};
use arcade_link::wire::{method, JobDone, Kind, LineReader, Message};
use arcade_link::{
    ids, Action, Content, ErrorCode, Handoff, InvokeRequest, InvokeResult, JobProgress, LinkError,
    Locations, Manifest, PeerInfo, SharedRegistry,
};
use serde::Serialize;
use serde_json::json;
use tauri::{ipc::Channel, AppHandle, Emitter, Manager};

use crate::config::Config;
use crate::util::{blocking, Res};

/// What Look and `peer` do together, for Settings › Connected apps.
fn together(peer: &str) -> &'static str {
    match peer {
        ids::BOX => "Run Box tools on the file you're previewing.",
        ids::LENS => "Read or analyze an image or PDF page.",
        ids::CLIPBOARD => "Send the file you're previewing to your devices.",
        ids::SHELF => "Keep the file you're previewing on a shelf.",
        ids::WHEEL => "Add the file you're previewing to the wheel.",
        ids::FIND => "Preview files from your search.",
        ids::CONTROL => "Preview the largest files Storage finds.",
        _ => arcade_link::manifest::peer_description(ids::LOOK, peer),
    }
}

const CLIPBOARD_LIMIT: u64 = 16 << 20;
/// Entries one app may add to the strip (Box alone offers dozens for an image).
const PER_APP: usize = 4;
/// Owner verbs the preview's action bar offers as one-press buttons ("Send to Box", "Add to Shelf"). Link still
/// decides whether each is offered for the file; these are kept past [`PER_APP`], outside the menu.
const QUICK: [(&str, &str); 2] = [(ids::BOX, "box.open"), (ids::SHELF, "shelf.add")];
const JOB_TIMEOUT: Duration = Duration::from_secs(30 * 60);
type Change = Arc<dyn Fn() + Send + Sync>;
type LiveActions = HashMap<String, (String, Vec<Action>)>;

pub struct Consumer {
    pub registry: SharedRegistry,
    pub locations: Locations,
    live: Mutex<LiveActions>,
    subscriptions: Mutex<HashMap<String, String>>,
    jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    last_error: Mutex<Option<String>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub app: String,
    pub action: String,
    pub title: String,
    pub reason: Option<String>,
    pub outbound: bool,
    pub pdf_page: bool,
    /// Listed in the actions menu. False for a [`QUICK`] verb past the per-app cap, kept for the action bar.
    pub menu: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedPeer {
    pub id: String,
    pub name: String,
    pub state: String,
    pub installed: bool,
    pub enabled: bool,
    pub pitch: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedApps {
    peers: Vec<ConnectedPeer>,
    registry: String,
    endpoint: String,
    last_error: Option<String>,
    activity: Vec<String>,
}

pub fn me() -> PeerInfo {
    PeerInfo {
        id: ids::LOOK.into(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

impl Consumer {
    /// Call off the UI thread.
    pub fn new(locations: Locations) -> Arc<Self> {
        Arc::new(Self {
            registry: SharedRegistry::load(&locations),
            locations,
            live: Mutex::new(HashMap::new()),
            subscriptions: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            last_error: Mutex::new(None),
        })
    }

    pub fn watch(self: &Arc<Self>, changed: impl Fn() + Send + Sync + 'static) -> bool {
        let changed: Change = Arc::new(changed);
        let consumer = Arc::downgrade(self);
        let notify = changed.clone();
        let watching = self.registry.watch(move |_| {
            if let Some(consumer) = consumer.upgrade() {
                consumer.subscribe_live(notify.clone());
                notify();
            }
        });
        self.subscribe_live(changed.clone());
        changed();
        watching
    }

    fn subscribe_live(self: &Arc<Self>, changed: Change) {
        for manifest in self.registry.snapshot().peers(ids::LOOK) {
            if !ids::APPS.contains(&manifest.id.as_str()) || !manifest.settings.link_enabled {
                continue;
            }
            let Ok(endpoint) = arcade_link::endpoint::read(&self.locations, &manifest.id) else {
                self.live.lock().unwrap().remove(&manifest.id);
                continue;
            };
            let id = manifest.id.clone();
            let token = endpoint.token;
            {
                let mut subscriptions = self.subscriptions.lock().unwrap();
                if subscriptions.get(&id) == Some(&token) {
                    continue;
                }
                subscriptions.insert(id.clone(), token.clone());
            }
            let consumer = self.clone();
            let notify = changed.clone();
            std::thread::spawn(move || {
                if let Ok(mut client) = Client::connect(&consumer.locations, &id, &me()) {
                    // Subscribe first: changes during describe remain queued.
                    if client.subscribe(&["app.changed"]).is_ok() {
                        loop {
                            if let Ok(actions) = client.describe() {
                                consumer
                                    .live
                                    .lock()
                                    .unwrap()
                                    .insert(id.clone(), (token.clone(), actions));
                                notify();
                            }
                            if client.next_notification(None).is_err() {
                                break;
                            }
                        }
                    }
                }
                let mut subscriptions = consumer.subscriptions.lock().unwrap();
                if subscriptions.get(&id) == Some(&token) {
                    subscriptions.remove(&id);
                    consumer.live.lock().unwrap().remove(&id);
                }
                drop(subscriptions);
                notify();
            });
        }
    }

    fn peers(&self) -> Vec<Manifest> {
        let mut peers: Vec<_> = self.registry.snapshot().peers(ids::LOOK).cloned().collect();
        let live = self.live.lock().unwrap().clone();
        let subscriptions = self.subscriptions.lock().unwrap();
        for peer in &mut peers {
            if let Some((token, actions)) = live.get(&peer.id) {
                if subscriptions.get(&peer.id) == Some(token) {
                    peer.actions.clone_from(actions);
                }
            }
        }
        peers
    }

    pub fn has_peers(&self, config: &Config) -> bool {
        config.link_enabled
            && self.peers().iter().any(|peer| {
                !config.link_disabled_peers.contains(&peer.id)
                    && peer.settings.link_enabled
                    && peer
                        .actions
                        .iter()
                        .any(|a| a.available && a.on_this_platform())
            })
    }

    /// Probe on a worker when settings opens or the watcher reports a change.
    pub fn connected_peers(&self, config: &Config) -> Vec<ConnectedPeer> {
        let registry = self.registry.snapshot();
        ids::APPS
            .iter()
            .filter(|id| **id != ids::LOOK)
            .map(|id| {
                let installed = registry.get(id).is_some();
                let state = match client::app_state(&self.locations, &registry, id, &me()) {
                    client::AppState::Running { .. } => "Connected".into(),
                    client::AppState::Installed { .. } => "Not running".into(),
                    client::AppState::NotInstalled => "Not installed".into(),
                };
                ConnectedPeer {
                    id: (*id).into(),
                    name: arcade_link::manifest::app_name(id).into(),
                    state,
                    installed,
                    enabled: !config.link_disabled_peers.iter().any(|peer| peer == id),
                    pitch: together(id).into(),
                }
            })
            .collect()
    }

    pub fn shortcut_owner(&self, accelerator: &str) -> Option<String> {
        self.registry
            .with(|registry| registry.shortcut_owner(ids::LOOK, accelerator))
    }

    pub fn busy(&self) -> bool {
        self.jobs
            .lock()
            .map(|jobs| !jobs.is_empty())
            .unwrap_or(false)
    }

    /// What the strip offers for the previewed file: Arcade Link's shared answer for the file manager's menu
    /// (SPEC §5.5: the installed apps' cards, the catalog's rules, the user's hidden and pinned actions), so Look
    /// lists the same actions, order and names as the right-click menu. Look's own checks still apply on top
    /// (Clipboard's 16 MiB cap shows as a reason; anything else that doesn't fit is left out), and one app shows at
    /// most [`PER_APP`] entries. With `pdf_page`, Lens analyzes the current page of a PDF as an image.
    pub fn offers(&self, config: &Config, content: &Content, pdf_page: bool) -> Vec<Offer> {
        if !config.link_enabled {
            return Vec::new();
        }
        let peers: Vec<Manifest> = self
            .peers()
            .into_iter()
            .filter(|peer| peer.id != ids::LOOK && !config.link_disabled_peers.contains(&peer.id))
            .collect();
        let rules = Catalog::load(&self.locations).rules;
        let prefs = Prefs::load(&self.locations);
        let surface = if content.kind == "folder/reference" {
            surface::FOLDER_MENU
        } else {
            surface::FILE_MENU
        };
        let page = pdf_page && content.kind == "file/pdf";
        let mut page_input = content.clone();
        page_input.kind = "file/image".into();
        page_input.size = None; // checked again against the actual PNG at invoke time
        let mut lists = vec![(content, false)];
        if page {
            lists.push((&page_input, true));
        }
        let mut out: Vec<Offer> = Vec::new();
        let mut per_app: HashMap<String, usize> = HashMap::new();
        for (input, is_page) in lists {
            let item = Item {
                kind: input.kind.clone(),
                size: input.size,
                hints: input.hints.clone(),
            };
            for offer in offers(&[item], surface, &peers, &rules, &prefs) {
                // The page is for Lens's analysis alone (link_invoke enforces it); the file itself is not.
                let for_page = offer.app == ids::LENS && offer.action == "lens.analyze" && page;
                // Box before 1.0: its generic pipeline list and runner need a pipeline Look doesn't pick. From 1.0
                // each saved pipeline is an action of its own and these two are offered nowhere.
                let generic = offer.app == ids::BOX
                    && matches!(offer.action.as_str(), "box.pipelines" | "box.pipeline.run");
                // An unavailable action offered only as "install what it needs": Look doesn't install engines.
                if for_page != is_page || generic || offer.install.is_some() {
                    continue;
                }
                let Some(peer) = peers.iter().find(|peer| peer.id == offer.app) else {
                    continue;
                };
                let Some(action) = peer.action(&offer.action) else {
                    continue;
                };
                let reason = match availability(peer, action, input) {
                    Ok(()) => offer.reason.clone(),
                    Err(error) if error.code == ErrorCode::TooLarge => {
                        Some(error.user_message(&peer.name))
                    }
                    Err(_) => continue,
                };
                let shown = per_app.entry(offer.app.clone()).or_default();
                let menu = *shown < PER_APP;
                let quick = !is_page
                    && QUICK
                        .iter()
                        .any(|&(app, verb)| offer.app == app && offer.action == verb);
                if !menu && !quick {
                    continue;
                }
                if menu {
                    *shown += 1;
                }
                out.push(Offer {
                    app: offer.app,
                    action: offer.action,
                    title: offer.title,
                    reason,
                    outbound: action.has_effect("sends-to-device")
                        || action.has_effect("uploads-content")
                        || action.has_effect("network")
                        || action.privacy != "local",
                    pdf_page: is_page,
                    menu,
                });
            }
        }
        out
    }

    pub fn invoke(
        &self,
        config: &Config,
        target: (&str, &str),
        content: Content,
        progress: &mut dyn FnMut(&JobProgress),
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<InvokeResult, LinkError> {
        let (app_id, action_id) = target;
        let peer = self
            .peers()
            .into_iter()
            .find(|peer| peer.id == app_id)
            .ok_or_else(|| LinkError::new(ErrorCode::NotInstalled, "no manifest"))?;
        if !config.link_enabled || config.link_disabled_peers.iter().any(|id| id == app_id) {
            return Err(LinkError::denied(arcade_link::error::reason::DISABLED));
        }
        let action = peer
            .action(action_id)
            .ok_or_else(|| LinkError::unavailable("action no longer offered"))?;
        availability(&peer, action, &content)?;
        let mut req = InvokeRequest::new(action_id, ids::LOOK).input(content);
        req.version = Some(action.version);
        req.context.interactive = true;
        let mut client = match Client::connect(&self.locations, app_id, &me()) {
            Ok(client) => client,
            Err(_) if !action.interactive && peer.launch.invoke.is_some() => {
                return oneshot(&peer, &req, progress, cancel, timeout);
            }
            Err(_) => client::launch_and_connect(&self.locations, &peer, &me())?,
        };
        // Recheck live availability on the same connection before sending content.
        let live = client.describe()?;
        let current = live
            .iter()
            .find(|a| a.id == action_id)
            .ok_or_else(|| LinkError::unavailable("action no longer offered"))?;
        availability(&peer, current, &req.inputs[0])?;
        if cancel.load(Ordering::SeqCst) {
            return Err(LinkError::cancelled());
        }
        invoke_connected(&mut client, &req, progress, cancel, timeout)
    }

    pub fn get(&self, app_id: &str) -> Result<Option<String>, LinkError> {
        if !ids::APPS.contains(&app_id) || app_id == ids::LOOK {
            return Err(LinkError::unsupported("Unknown Arcade app"));
        }
        let registry = self.registry.snapshot();
        if let Some(manager) = registry
            .get(ids::TOOLS)
            .filter(|manager| manager.settings.link_enabled)
        {
            if let Some(action) = manager
                .action("tools.install")
                .filter(|a| a.available && a.on_this_platform())
            {
                let mut client = match Client::connect(&self.locations, ids::TOOLS, &me()) {
                    Ok(client) => client,
                    Err(_) => client::launch_and_connect(&self.locations, manager, &me())?,
                };
                let mut request = InvokeRequest::new("tools.install", ids::LOOK);
                request.version = Some(action.version);
                request.options = json!({"app": app_id});
                request.context.interactive = true;
                invoke_connected(
                    &mut client,
                    &request,
                    &mut |_| {},
                    &AtomicBool::new(false),
                    Duration::from_secs(5),
                )?;
                return Ok(None);
            }
        }
        Ok(Some(arcade_link::manifest::releases_url(app_id).into()))
    }
}

fn availability(peer: &Manifest, action: &Action, input: &Content) -> Result<(), LinkError> {
    if !peer.settings.link_enabled {
        return Err(LinkError::denied(arcade_link::error::reason::DISABLED));
    }
    if !action.available {
        return Err(LinkError::unavailable(
            action.reason.clone().unwrap_or_default(),
        ));
    }
    if !action.on_this_platform() || !accepts_content(&action.accepts, input) {
        return Err(LinkError::unsupported("input does not match"));
    }
    let limit = if peer.id == ids::CLIPBOARD {
        Some(
            action
                .max_bytes
                .unwrap_or(CLIPBOARD_LIMIT)
                .min(CLIPBOARD_LIMIT),
        )
    } else {
        action.max_bytes
    };
    if let Some(limit) = limit {
        if input.size.is_some_and(|size| size > limit) {
            return Err(LinkError::too_large(limit));
        }
    }
    Ok(())
}

/// Bounded job wait using the shared client's wire API. The crate's default
/// wait_job retries timeouts forever, so Look enforces its deadline here.
pub fn invoke_connected(
    client: &mut Client,
    request: &InvokeRequest,
    progress: &mut dyn FnMut(&JobProgress),
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<InvokeResult, LinkError> {
    let result = client.call(
        method::INVOKE,
        serde_json::to_value(request).map_err(|e| LinkError::internal(e.to_string()))?,
    )?;
    let Some(job) = result.get("job").and_then(|v| v.as_str()) else {
        return serde_json::from_value(result).map_err(|e| LinkError::internal(e.to_string()));
    };
    let deadline = Instant::now() + timeout;
    loop {
        let stopped = if cancel.load(Ordering::SeqCst) {
            Some(LinkError::cancelled())
        } else if Instant::now() >= deadline {
            Some(LinkError::new(ErrorCode::Timeout, "job deadline exceeded"))
        } else {
            None
        };
        if let Some(error) = stopped {
            let _ = client.call(method::JOB_CANCEL, json!({"job": job}));
            return Err(error); // caller drops the connection, also cancelling on the server
        }
        let message = match client.next_notification(Some(Duration::from_millis(100))) {
            Ok(m) => m,
            Err(e) if e.code == ErrorCode::Timeout => continue,
            Err(_) => {
                return Err(LinkError::new(
                    ErrorCode::NotRunning,
                    "peer stopped while working",
                ))
            }
        };
        if message.params().get("job").and_then(|v| v.as_str()) != Some(job) {
            continue;
        }
        match message.method.as_deref() {
            Some(method::JOB_PROGRESS) => {
                if let Ok(p) = serde_json::from_value(message.params().clone()) {
                    progress(&p);
                }
            }
            Some(method::JOB_DONE) => {
                return serde_json::from_value::<JobDone>(message.params().clone())
                    .map_err(|e| LinkError::internal(e.to_string()))?
                    .into_result()
            }
            _ => {}
        }
    }
}

// The shared one-shot runner only checks cancellation after a quiet 100 ms.
// Look checks every message as well, so frequent progress cannot starve Cancel.
fn oneshot(
    peer: &Manifest,
    req: &InvokeRequest,
    progress: &mut dyn FnMut(&JobProgress),
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<InvokeResult, LinkError> {
    let line = Message::request(
        1,
        method::INVOKE,
        serde_json::to_value(req).map_err(|e| LinkError::internal(e.to_string()))?,
    )
    .to_line();
    let mut child = arcade_link::process::command(&peer.executable)
        .args(peer.launch.invoke.as_ref().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| LinkError::new(ErrorCode::LaunchFailed, e.to_string()))?;
    let deadline = Instant::now() + timeout;
    let result = (|| {
        child
            .stdin
            .take()
            .ok_or_else(|| LinkError::internal("no stdin"))?
            .write_all(line.as_bytes())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LinkError::internal("no stdout"))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = LineReader::new(stdout);
            loop {
                let message = reader.read_message();
                let ended = !matches!(message, Ok(Some(_)));
                if tx.send(message).is_err() || ended {
                    break;
                }
            }
        });
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(LinkError::cancelled());
            }
            if Instant::now() >= deadline {
                return Err(LinkError::new(ErrorCode::Timeout, "job deadline exceeded"));
            }
            let message = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(Some(message))) => message,
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => {
                    return Err(LinkError::new(
                        ErrorCode::NotRunning,
                        "one-shot peer stopped while working",
                    ))
                }
            };
            if message.kind() == Kind::Response && message.id == Some(1) {
                if let Some(error) = message.error {
                    return Err(error);
                }
                return serde_json::from_value(message.result.unwrap_or_default())
                    .map_err(|e| LinkError::internal(e.to_string()));
            }
            if message.method.as_deref() == Some(method::JOB_PROGRESS) {
                if let Ok(p) = serde_json::from_value(message.params().clone()) {
                    progress(&p);
                }
            }
        }
    })();
    // Reap the one-shot even if it stalls after writing its response.
    let exit_deadline = Instant::now() + Duration::from_secs(1);
    while result.is_ok() && Instant::now() < exit_deadline {
        if child.try_wait().ok().flatten().is_some() {
            return result;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

pub fn file_content(path: &str) -> Result<Content, LinkError> {
    let path = Path::new(path)
        .canonicalize()
        .map_err(|e| LinkError::unsupported(e.to_string()))?;
    let meta = std::fs::metadata(&path).map_err(|e| LinkError::unsupported(e.to_string()))?;
    let mut content = Content::file(&path);
    content.kind = crate::link::link_type(&path);
    content.size = Some(if meta.is_file() { meta.len() } else { 0 });
    Ok(content)
}

pub fn page_content(locations: &Locations, png: &[u8]) -> Result<(Handoff, Content), LinkError> {
    if png.len() > CLIPBOARD_LIMIT as usize || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(LinkError::unsupported("invalid PDF page image"));
    }
    let handoff = Handoff::create(locations, ids::LOOK)?;
    let content = handoff.file("page.png", png)?;
    Ok((handoff, content))
}

static CONSUMER: OnceLock<Arc<Consumer>> = OnceLock::new();
fn consumer() -> Arc<Consumer> {
    CONSUMER
        .get_or_init(|| Consumer::new(Locations::discover()))
        .clone()
}

pub fn shortcut_owner(accelerator: &str) -> Option<String> {
    consumer().shortcut_owner(accelerator)
}

pub fn busy() -> bool {
    CONSUMER.get().is_some_and(|consumer| consumer.busy())
}

pub fn start(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let consumer = consumer();
        let notify = app.clone();
        if !consumer.watch(move || {
            let enabled = consumer_has_peers(&notify);
            let _ = notify.emit_to(crate::app::MAIN, "link-changed", enabled);
        }) {
            *consumer.last_error.lock().unwrap() = Some("Registry watch is unavailable.".into());
        }
    });
}

fn consumer_has_peers(app: &AppHandle) -> bool {
    consumer().has_peers(&app.state::<crate::app::AppState>().config())
}

pub fn refresh(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        consumer().registry.refresh();
        let _ = app.emit_to(crate::app::MAIN, "link-changed", consumer_has_peers(&app));
    });
}

#[tauri::command]
pub async fn link_available(app: AppHandle) -> Res<bool> {
    blocking(move || Ok(consumer_has_peers(&app))).await
}

#[tauri::command]
pub async fn link_actions(app: AppHandle, path: String, pdf_page: bool) -> Res<Vec<Offer>> {
    blocking(move || {
        let content = file_content(&path).map_err(|e| e.user_message(crate::identity::NAME))?;
        Ok(consumer().offers(
            &app.state::<crate::app::AppState>().config(),
            &content,
            pdf_page,
        ))
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri's typed IPC boundary.
pub async fn link_invoke(
    app: AppHandle,
    app_id: String,
    action_id: String,
    path: String,
    request_id: String,
    pdf_png: Option<Vec<u8>>,
    progress: Channel<JobProgress>,
) -> Res<InvokeResult> {
    blocking(move || {
        let consumer = consumer();
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut jobs = consumer.jobs.lock().unwrap();
            if !jobs.is_empty() {
                return Err(LinkError::busy().user_message(crate::identity::NAME));
            }
            jobs.insert(request_id.clone(), cancel.clone());
        }
        let result = crate::util::catch(|| {
            let _ = progress.send(JobProgress {
                job: request_id.clone(),
                fraction: None,
                message: "Starting…".into(),
            });
            let config = app.state::<crate::app::AppState>().config();
            if !config.link_enabled || config.link_disabled_peers.contains(&app_id) {
                return Err(LinkError::denied(arcade_link::error::reason::DISABLED)
                    .user_message(crate::identity::NAME));
            }
            let mut content =
                file_content(&path).map_err(|e| e.user_message(crate::identity::NAME))?;
            let mut handoff = None;
            if let Some(png) = pdf_png {
                if app_id != ids::LENS || action_id != "lens.analyze" || content.kind != "file/pdf"
                {
                    return Err(LinkError::unsupported("a PDF page is only for Lens")
                        .user_message("Arcade Lens"));
                }
                let (h, page) = page_content(&consumer.locations, &png)
                    .map_err(|e| e.user_message("Arcade Lens"))?;
                content = page;
                handoff = Some(h);
            }
            let result = consumer
                .invoke(
                    &config,
                    (&app_id, &action_id),
                    content,
                    &mut |p| {
                        let _ = progress.send(p.clone());
                    },
                    &cancel,
                    JOB_TIMEOUT,
                )
                .map_err(|e| e.user_message(arcade_link::manifest::app_name(&app_id)));
            drop(handoff);
            result
        });
        consumer.jobs.lock().unwrap().remove(&request_id);
        {
            let mut activity = ACTIVITY
                .get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            activity.insert(
                0,
                format!(
                    "{}: {}",
                    arcade_link::manifest::app_name(&app_id),
                    if result.is_ok() {
                        "Completed"
                    } else {
                        "Couldn't complete the action."
                    }
                ),
            );
            activity.truncate(50);
        }
        let state = app.state::<crate::app::AppState>();
        let any_window_visible = app
            .webview_windows()
            .values()
            .any(|window| window.is_visible().unwrap_or(true));
        if should_notify(
            state.config().notifications,
            any_window_visible,
            cancel.load(Ordering::SeqCst),
        ) {
            let body = if result.is_ok() {
                "Your connected app action finished."
            } else {
                "Couldn't finish the connected app action. Open Settings for details."
            };
            #[cfg(target_os = "linux")]
            drop(linux_notification(body));
            #[cfg(not(target_os = "linux"))]
            {
                use tauri_plugin_notification::NotificationExt;
                if let Err(error) = app
                    .notification()
                    .builder()
                    .title(crate::identity::NAME)
                    .body(body)
                    .show()
                {
                    eprintln!("Couldn't show the action notification: {error}");
                }
            }
        }
        if let Err(error) = &result {
            *consumer.last_error.lock().unwrap() = Some(error.clone());
        }
        result
    })
    .await
}

#[tauri::command]
pub fn link_cancel(request_id: String) {
    if let Some(consumer) = CONSUMER.get() {
        if let Some(cancel) = consumer.jobs.lock().unwrap().get(&request_id) {
            cancel.store(true, Ordering::SeqCst);
        }
    }
}

#[tauri::command]
pub async fn link_connected(app: AppHandle) -> Res<ConnectedApps> {
    blocking(move || {
        let consumer = consumer();
        let config = app.state::<crate::app::AppState>().config();
        let last_error = consumer
            .last_error
            .lock()
            .unwrap()
            .clone()
            .or_else(crate::link::last_error);
        Ok(ConnectedApps {
            peers: consumer.connected_peers(&config),
            registry: consumer.locations.registry.to_string_lossy().into_owned(),
            endpoint: if !config.link_enabled {
                "Connections off".into()
            } else if client::probe(&consumer.locations, ids::LOOK, &me()).is_some() {
                "Listening".into()
            } else {
                "Not listening".into()
            },
            last_error,
            activity: ACTIVITY
                .get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        })
    })
    .await
}

/// Get opens the installed manager; otherwise returns the canonical release
/// URL for the settings view to open through Look's existing URL guard.
#[tauri::command]
pub async fn link_get(app_id: String) -> Res<Option<String>> {
    blocking(move || {
        consumer()
            .get(&app_id)
            .map_err(|error| error.user_message("Arcade Tools"))
    })
    .await
}

#[tauri::command]
pub async fn link_shortcut_owner(accelerator: String) -> Res<Option<String>> {
    blocking(move || Ok(consumer().shortcut_owner(&accelerator))).await
}

/// The conflict for a recorded chord (Link 1.4, SPEC 8.5): another Arcade app, the OS sheet, or a chord another
/// program holds. Look's own saved shortcut is never a conflict with itself.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutConflict {
    message: String,
    can_overwrite: bool,
    overwrite_label: String,
    app_id: Option<String>,
    shortcut_id: Option<String>,
}

#[tauri::command]
pub async fn link_shortcut_check(
    app: AppHandle,
    accelerator: String,
) -> Res<Option<ShortcutConflict>> {
    let own = app
        .state::<crate::app::AppState>()
        .config()
        .global_shortcut
        .clone();
    blocking(move || {
        let accelerator = arcade_link::accelerator::normalize(&accelerator)
            .map_err(|error| format!("This shortcut is not supported: {error}"))?;
        let registry = consumer().registry.snapshot();
        let own = [own.as_str()];
        Ok(
            arcade_link::hotkeys::check(Some(&registry), ids::LOOK, &accelerator, &own).map(
                |conflict| {
                    let (app_id, shortcut_id) = match &conflict.kind {
                        arcade_link::hotkeys::ConflictKind::Arcade {
                            app_id,
                            shortcut_id,
                            ..
                        } => (Some(app_id.clone()), Some(shortcut_id.clone())),
                        _ => (None, None),
                    };
                    ShortcutConflict {
                        can_overwrite: conflict.can_overwrite(),
                        overwrite_label: conflict.overwrite_label(),
                        message: conflict.message,
                        app_id,
                        shortcut_id,
                    }
                },
            ),
        )
    })
    .await
}

/// "Take it from <App>": the peer clears its binding first (`app.shortcuts.set` with an empty accelerator), so
/// registering it here doesn't meet the chord still held; then Look saves and registers it.
#[tauri::command]
pub async fn link_take_shortcut(
    app: AppHandle,
    accelerator: String,
    app_id: String,
    shortcut_id: String,
) -> Res<Config> {
    let name = app_id.clone();
    let released = blocking(move || {
        let me = PeerInfo {
            id: ids::LOOK.into(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        Ok(arcade_link::hotkeys::release_from_peer(
            &Locations::discover(),
            &me,
            &app_id,
            &shortcut_id,
        ))
    })
    .await?;
    if !released {
        let name = consumer()
            .registry
            .snapshot()
            .get(&name)
            .map(|manifest| manifest.name.clone())
            .unwrap_or(name);
        return Err(format!(
            "{name} didn't give up the shortcut. Change it in {name}, or choose another."
        ));
    }
    link_save_shortcut(app, accelerator).await
}

/// While Settings records, Windows' low-level hook (Link 1.4) hears Win combinations and chords other programs
/// hold, which the webview never sees; its events reach Settings as `shortcut-record`. Elsewhere the webview's key
/// events are used.
static RECORDING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Serialize)]
struct RecordEvent {
    kind: &'static str,
    value: String,
}

/// Starts or stops recording; returns whether the hook records (Windows), so Settings knows not to read keys itself.
#[tauri::command]
pub fn link_shortcut_recording(app: AppHandle, recording: bool) -> bool {
    crate::integration::set_shortcut_recording(recording);
    // Each start is a generation; stopping (or the next start) ends the previous one.
    let generation = RECORDING.fetch_add(1, Ordering::SeqCst) + 1;
    if !recording || !cfg!(windows) {
        return false;
    }
    let (started, ready) = mpsc::channel();
    std::thread::spawn(move || {
        // The previous generation's hook may still be letting go.
        let mut hook = None;
        for _ in 0..20 {
            hook = arcade_link::hotkeys::record();
            if hook.is_some() || RECORDING.load(Ordering::SeqCst) != generation {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = started.send(hook.is_some());
        let Some(hook) = hook else { return };
        while RECORDING.load(Ordering::SeqCst) == generation {
            while let Some(event) = hook.try_next() {
                use arcade_link::hotkeys::RecordEvent as E;
                let (kind, value, done) = match event {
                    E::Held(held) => ("held", held, false),
                    E::Chord(chord) => ("chord", chord, true),
                    E::Invalid(reason) => ("invalid", reason, false),
                    E::Cancel => ("cancel", String::new(), true),
                    E::Clear => ("clear", String::new(), true),
                };
                let _ = app.emit("shortcut-record", RecordEvent { kind, value });
                if done {
                    let _ = RECORDING.compare_exchange(
                        generation,
                        generation + 1,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    });
    ready.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

#[tauri::command]
pub async fn link_save_shortcut(app: AppHandle, accelerator: String) -> Res<Config> {
    let accelerator = blocking(move || {
        if accelerator.is_empty() {
            Ok(accelerator)
        } else {
            arcade_link::accelerator::normalize(&accelerator)
                .map_err(|error| format!("This shortcut is not supported: {error}"))
        }
    })
    .await?;
    crate::commands::set_config(
        app,
        serde_json::Map::from_iter([("globalShortcut".into(), json!(accelerator))]),
    )
    .await
}

static ACTIVITY: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

#[tauri::command]
pub async fn link_open(app_id: String) -> Res<()> {
    blocking(move || {
        if !ids::APPS.contains(&app_id.as_str()) && app_id != ids::TOOLS {
            return Err("Unknown Arcade app.".into());
        }
        let locations = Locations::discover();
        let registry = arcade_link::Registry::load(&locations);
        let manifest = registry
            .get(&app_id)
            .ok_or("This Arcade app isn't installed.")?;
        let mut command = arcade_link::process::command(&manifest.executable);
        arcade_link::childenv::detach_from_image(&mut command)
            .spawn()
            .map(crate::util::collect)
            .map_err(|e| format!("Couldn't open the app. {e}"))
    })
    .await
}

#[cfg(target_os = "linux")]
fn linux_notification(body: &'static str) -> tauri::async_runtime::JoinHandle<Res<()>> {
    // The synchronous zbus delivery can enter its own Tokio runtime. Keep it
    // on a blocking worker rather than the notification plugin's async task.
    tauri::async_runtime::spawn_blocking(move || {
        let result = notify_rust::Notification::new()
            .appname(crate::identity::NAME)
            .summary(crate::identity::NAME)
            .body(body)
            .icon("arcade-look")
            .show()
            .map(|_| ())
            .map_err(|error| error.to_string());
        if let Err(error) = &result {
            eprintln!("Couldn't show the action notification: {error}");
        }
        result
    })
}

fn should_notify(enabled: bool, any_window_visible: bool, cancelled: bool) -> bool {
    enabled && !any_window_visible && !cancelled
}

#[cfg(test)]
mod connected_tests {
    use super::*;

    #[test]
    fn every_app_says_what_it_does_with_look() {
        for id in ids::APPS.iter().filter(|id| **id != ids::LOOK) {
            assert!(!together(id).is_empty(), "{id}");
            assert_ne!(together(id), arcade_link::manifest::app_pitch(id), "{id}");
        }
    }
}

#[cfg(test)]
mod notification_tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delivery_from_async_runtime_returns_bus_error_without_panicking() {
        const CHILD: &str = "ARCADE_LOOK_NOTIFICATION_TEST_CHILD";
        if std::env::var(CHILD).as_deref() != Ok("1") {
            // Scope the unavailable bus to a child so ordinary cargo test can
            // neither send a real notification nor race process-wide env edits.
            let root = std::env::temp_dir().join(format!(
                "look-notification-{}",
                arcade_link::endpoint::new_token().unwrap()
            ));
            let output = arcade_link::process::command(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "link_consumer::notification_tests::linux_delivery_from_async_runtime_returns_bus_error_without_panicking",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/no-bus", root.display()))
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let delivery = tauri::async_runtime::block_on(async {
            tauri::async_runtime::spawn(async {
                super::linux_notification("Notification delivery regression test").await
            })
            .await
        })
        .expect("the async caller must not panic")
        .expect("notification delivery on the blocking worker must not panic");
        assert!(
            delivery.is_err(),
            "the unavailable private bus must return an ordinary error"
        );
    }

    #[test]
    fn notifications_require_opt_in_a_hidden_app_and_a_finished_action() {
        for enabled in [false, true] {
            for visible in [false, true] {
                for cancelled in [false, true] {
                    assert_eq!(
                        super::should_notify(enabled, visible, cancelled),
                        enabled && !visible && !cancelled
                    );
                }
            }
        }
    }
}
