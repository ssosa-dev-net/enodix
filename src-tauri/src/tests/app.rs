//! The harness: the app on the mock runtime ([`TestApp`]), its commands
//! called as the interface calls them, with a time limit, and a session's
//! channels read as a terminal reads them ([`TestSession`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockWriteGuard};
use std::time::{Duration, Instant};

use enodix_core::credentials::SecretPrograms;
use enodix_core::launch::Launch;
use enodix_core::session::SerialPorts;
use serde_json::{json, Value};
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponse, InvokeResponseBody};
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use tauri::{Emitter, Listener, Manager, Webview};
use tempfile::TempDir;

use crate::{with_app, Start, WebviewWindow, MAIN_WINDOW};

/// How long a command may take to answer. One that takes longer is taken
/// for a deadlock (0.8.0's system ssh tab never answered at all).
pub const COMMAND_WAIT: Duration = Duration::from_secs(20);

/// How long a session may take to show what a test waits for.
pub const SESSION_WAIT: Duration = Duration::from_secs(30);

/// The cursor position request a terminal is asked (ConPTY starts every
/// program with one and holds it until it is answered).
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// What a terminal answers it with.
const CURSOR_REPORT: &[u8] = b"\x1b[1;1R";

/// The size every test session opens at: wide, so that nothing a test
/// looks for is wrapped.
pub const COLS: u32 = 200;
pub const ROWS: u32 = 30;

/// The process has one saver of key passphrases (#121), and each app
/// installs its own as it starts. An app starts holding this shared; a test
/// that drives the saver holds it alone ([`TestApp::owning_saver`]), so no
/// app starting meanwhile takes the saver over.
static SAVER: RwLock<()> = RwLock::new(());

/// An event that says nothing ([`Heard`]).
const NUDGE: &str = "test-nudge";
const NUDGE_EVERY: Duration = Duration::from_millis(200);

/// What the app says from now on ([`TestApp::hears`]). An event emitted while
/// another thread emits one is put off by Tauri, for listeners in Rust (never
/// for a page), until the next one there is: waiting here sees to a next one.
pub struct Heard<T> {
    main: WebviewWindow,
    heard: Receiver<T>,
}

impl<T> Heard<T> {
    pub fn recv_timeout(&self, within: Duration) -> Result<T, RecvTimeoutError> {
        let until = Instant::now() + within;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.heard.recv_timeout(left.min(NUDGE_EVERY)) {
                Err(RecvTimeoutError::Timeout) if left > NUDGE_EVERY => {
                    self.main.emit(NUDGE, ()).unwrap();
                }
                said => return said,
            }
        }
    }
}

/// Where each channel's messages go: the channel id the "page" made, to
/// the test reading it.
type Routes = Arc<Mutex<HashMap<u32, Sender<InvokeResponseBody>>>>;

/// How a page passes a channel to a command: this and the channel's id.
const CHANNEL_PREFIX: &str = "__CHANNEL__:";

/// Channel ids, as a page's `new Channel()` makes them.
static NEXT_CHANNEL: AtomicU32 = AtomicU32::new(1);

/// The app as `run` builds it, with its main window, on the mock runtime.
pub struct TestApp {
    // In this order: the window, then the app, then its data folder.
    main: WebviewWindow,
    _app: tauri::App<MockRuntime>,
    routes: Routes,
    /// The root of the workspace opened last, as the interface shows it.
    shown: Mutex<Option<String>>,
    _data: TempDir,
}

impl TestApp {
    /// The app with its own empty data folder and its credentials in
    /// memory (never the keychain).
    pub fn start() -> Self {
        Self::start_with(None)
    }

    /// The same, opening serial ports through `ports` (never the
    /// machine's own).
    pub fn with_serial_ports(ports: Arc<dyn SerialPorts>) -> Self {
        Self::start_with(Some(ports))
    }

    /// [`TestApp::start`], with the process's key-passphrase saver its own
    /// until the guard is dropped: no other test's app takes it over.
    pub fn owning_saver() -> (Self, RwLockWriteGuard<'static, ()>) {
        let owned = SAVER.write().unwrap_or_else(PoisonError::into_inner);
        (Self::build(None), owned)
    }

    fn start_with(serial_ports: Option<Arc<dyn SerialPorts>>) -> Self {
        let _starting = SAVER.read().unwrap_or_else(PoisonError::into_inner);
        Self::build(serial_ports)
    }

    /// [`TestApp::start`], with what it takes from the command line and
    /// environment changed by `change` (#98): a run started with `--smoke`.
    pub fn with_launch(change: impl FnOnce(&mut Launch)) -> Self {
        let _starting = SAVER.read().unwrap_or_else(PoisonError::into_inner);
        Self::build_with(None, change)
    }

    fn build(serial_ports: Option<Arc<dyn SerialPorts>>) -> Self {
        Self::build_with(serial_ports, |_| {})
    }

    fn build_with(
        serial_ports: Option<Arc<dyn SerialPorts>>,
        change: impl FnOnce(&mut Launch),
    ) -> Self {
        let data = TempDir::new().unwrap();
        let routes = Routes::default();
        let delivered = routes.clone();
        let builder = mock_builder().channel_interceptor(move |_webview, channel, _index, body| {
            let routes = delivered.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(test) = routes.get(&channel.0) {
                // A test that stopped reading no longer cares.
                let _ = test.send(body.clone());
            }
            true
        });
        let mut launch = Launch {
            data_folder: Some(data.path().to_path_buf()),
            credential_store: Some("memory".into()),
            ..Launch::default()
        };
        change(&mut launch);
        let start = Start {
            launch,
            // Nowhere: a test names its stand-ins in the preferences, and
            // never reaches a real client (#177).
            secret_programs: SecretPrograms::default(),
            serial_ports,
            updater_config: None,
            updater_plugin: false,
            watch_computer: false,
        };
        let mut context = mock_context(noop_assets());
        // Which window may call what, as the app itself is built (#493).
        std::mem::swap(
            context.runtime_authority_mut(),
            crate::context::<MockRuntime>().runtime_authority_mut(),
        );
        let mut app = with_app(builder, start)
            .build(context)
            .expect("the app builds");
        // The app's setup runs with the event loop's first turn; the mock
        // runtime's loop does nothing more.
        #[allow(deprecated)]
        app.run_iteration(|_, _| {});
        let main = app
            .get_webview_window(MAIN_WINDOW)
            .expect("the setup made the main window");
        Self {
            main,
            _app: app,
            routes,
            shown: Mutex::default(),
            _data: data,
        }
    }

    /// The app, for a part of the shell that a test drives itself.
    pub fn handle(&self) -> crate::AppHandle {
        self.main.app_handle().clone()
    }

    /// Calls `command` and returns where its answer will arrive, without
    /// waiting for it: for a command that is meant to wait.
    pub fn invoke_later(&self, command: &str, args: Value) -> Receiver<InvokeResponse> {
        self.invoke_later_in(&self.main, command, args)
    }

    fn invoke_later_in(
        &self,
        window: &WebviewWindow,
        command: &str,
        args: Value,
    ) -> Receiver<InvokeResponse> {
        let (sent, answered) = self.sending(window, command, args);
        // A command that is not `async` runs on the thread that calls it:
        // never the test's own, so that a deadlock cannot hold the test.
        std::thread::spawn(sent);
        answered
    }

    /// The app's main thread, as far as its commands go: one thread that
    /// takes them as the windows send them, each once it is through with the
    /// one before.
    pub fn main_thread(&self) -> MainThread<'_> {
        let (commands, sent) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || {
            for command in sent {
                command();
            }
        });
        MainThread {
            app: self,
            commands,
        }
    }

    /// [`sending`] from `window`.
    fn sending(
        &self,
        window: &WebviewWindow,
        command: &str,
        mut args: Value,
    ) -> (impl FnOnce() + Send + 'static, Receiver<InvokeResponse>) {
        self.say_made_for(command, &mut args);
        sending(window.as_ref().clone(), command, args)
    }

    /// What names something of a workspace says which one it was made for
    /// (#518), as the interface does: the one opened last, unless the test
    /// says another.
    fn say_made_for(&self, command: &str, args: &mut Value) {
        // These name the workspace left, not one something was made for.
        if command.starts_with("session_windows_") {
            return;
        }
        let shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let shown = json!(shown.as_deref().unwrap_or_default());
        let args = match command {
            "session_open" | "log_ticket_needed" => &mut args["target"],
            _ => args,
        };
        if let Some(args) = args.as_object_mut() {
            args.entry("workspace").or_insert(shown);
        }
    }

    /// Calls `command` from the main window with `args` (named as the
    /// interface names them), and returns what it answered. Panics if it
    /// has not answered within [`COMMAND_WAIT`], or ended without
    /// answering (it panicked).
    pub fn invoke(&self, command: &str, args: Value) -> Result<Value, Value> {
        self.invoke_in(&self.main, command, args)
    }

    /// [`Self::invoke`], from the page of the session window `window`.
    pub fn invoke_from(&self, window: u64, command: &str, args: Value) -> Result<Value, Value> {
        let window = self
            .session_window(window)
            .unwrap_or_else(|| panic!("the session window {window} is not open"));
        self.invoke_in(&window, command, args)
    }

    /// Calls `command` from the page of a window labelled `label`, of the
    /// kind that label says. Opened now if it is not there: as far as its
    /// commands go, a window is its label.
    pub fn invoke_from_label(
        &self,
        label: &str,
        command: &str,
        args: Value,
    ) -> Result<Value, Value> {
        let window = self._app.get_webview_window(label).unwrap_or_else(|| {
            crate::pages::window(self._app.handle(), label)
                .build()
                .expect("the window opens")
        });
        self.invoke_in(&window, command, args)
    }

    /// The real window of the session window `window`, if it is open.
    pub fn session_window(&self, window: u64) -> Option<WebviewWindow> {
        self._app.get_webview_window(&format!("session-{window}"))
    }

    fn invoke_in(
        &self,
        window: &WebviewWindow,
        command: &str,
        args: Value,
    ) -> Result<Value, Value> {
        let answer = answer_of(command, &self.invoke_later_in(window, command, args))?;
        if command.starts_with("workspace_") {
            if let Some(root) = answer["root"].as_str() {
                *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(root.into());
            }
        }
        Ok(answer)
    }

    /// Calls `command` and returns its answer, which must not be an error.
    pub fn call(&self, command: &str, args: Value) -> Value {
        self.invoke(command, args)
            .unwrap_or_else(|error| panic!("{command} failed: {error}"))
    }

    /// A channel as a page makes one: the value to pass for it, and where
    /// what is sent on it arrives.
    pub fn channel(&self) -> (Value, Receiver<InvokeResponseBody>) {
        let id = NEXT_CHANNEL.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        self.routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, sender);
        (json!(format!("{CHANNEL_PREFIX}{id}")), receiver)
    }

    /// Where each time the app tells its windows `event` arrives.
    pub fn hears(&self, event: &str) -> Heard<()> {
        self.hears_as(event, |_| ())
    }

    /// [`Self::hears`], with what is said (JSON), whichever window it is
    /// said to.
    pub fn hears_saying(&self, event: &str) -> Heard<String> {
        self.hears_as(event, |payload| payload.to_owned())
    }

    fn hears_as<T: Send + 'static>(&self, event: &str, take: fn(&str) -> T) -> Heard<T> {
        let (said, heard) = mpsc::channel();
        self.main.listen_any(event.to_string(), move |event| {
            let _ = said.send(take(event.payload()));
        });
        self.main.listen_any(NUDGE, |_| {});
        Heard {
            main: self.main.clone(),
            heard,
        }
    }

    /// A new session window showing only `host`'s Files tab, as the core
    /// keeps it (no page runs); returns the tab.
    pub fn files_tab_in_a_session_window(&self, host: &str) -> u64 {
        use enodix_core::layout::View;
        let tabs = self._app.state::<crate::Tabs>();
        let mut windows = tabs.lock();
        let window = windows.open_session_window();
        let files = View::new("files", Some(host.to_owned()));
        let mut layout = windows.layout_mut(window).expect("just opened");
        let tab = layout.open_view(files).expect("Files opens there");
        serde_json::to_value(tab).unwrap().as_u64().unwrap()
    }

    /// The same, in front of the main window's session tabs, which move to
    /// that window.
    pub fn files_tab_over_the_sessions_in_a_session_window(&self, host: &str) {
        use enodix_core::layout::{View, WindowId};
        let tabs = self._app.state::<crate::Tabs>();
        let mut windows = tabs.lock();
        let window = windows.open_session_window();
        for (tab, _) in windows.session_tabs(WindowId::MAIN) {
            windows
                .move_session(WindowId::MAIN, tab, window)
                .expect("the session moves");
        }
        let files = View::new("files", Some(host.to_owned()));
        let mut layout = windows.layout_mut(window).expect("just opened");
        layout.open_view(files).expect("Files opens there");
    }

    /// The main window's tab that shows the session `id`.
    pub fn tab_of(&self, id: u64) -> Value {
        let tabs = self._app.state::<crate::Tabs>();
        let tab = tab_showing(&tabs.lock(), id);
        serde_json::to_value(tab).unwrap()
    }

    /// Moves the session `id` to a new session window, as the core keeps it
    /// (no page runs there).
    pub fn session_to_a_window(&self, id: u64) {
        use enodix_core::layout::WindowId;
        let tabs = self._app.state::<crate::Tabs>();
        let mut windows = tabs.lock();
        let tab = tab_showing(&windows, id);
        let window = windows.open_session_window();
        windows
            .move_session(WindowId::MAIN, tab, window)
            .expect("the session moves");
    }

    /// Moves the main window's tab `tab` to a new session window at `place`,
    /// as the core keeps it (no real window opens); returns that window.
    pub fn tab_to_a_window(&self, tab: u64, place: Value) -> u64 {
        use enodix_core::layout::{TabId, WindowId};
        let tabs = self._app.state::<crate::Tabs>();
        let mut windows = tabs.lock();
        let window = windows.open_session_window();
        windows
            .move_session(WindowId::MAIN, TabId(tab), window)
            .expect("the tab moves");
        windows
            .set_place(window, serde_json::from_value(place).unwrap())
            .expect("the window is there");
        window.0
    }

    /// Moves the main window's tab `tab` to the session window `window`, as
    /// [`Self::tab_to_a_window`].
    pub fn tab_into_window(&self, tab: u64, window: u64) {
        use enodix_core::layout::{TabId, WindowId};
        let tabs = self._app.state::<crate::Tabs>();
        tabs.lock()
            .move_session(WindowId::MAIN, TabId(tab), WindowId(window))
            .expect("the tab moves");
        // As the command that moves one says.
        crate::kept_layouts::keep(self._app.handle());
    }

    /// The main window was closed, as far as what is kept of the windows goes
    /// (the mock runtime closes no window).
    pub fn main_window_goes(&self) {
        self._app.state::<crate::kept_layouts::Keeping>().end();
    }

    /// Tells the app the computer locked or is going to sleep, as the
    /// system would (#96). Whether the vault was locked.
    pub fn computer_event(&self, event: crate::computer_lock::ComputerEvent) -> bool {
        crate::computer_lock::computer_event(self._app.handle(), event)
    }

    /// The app's data folder (where its credential agent listens).
    pub fn data_folder(&self) -> &Path {
        self._data.path()
    }

    /// Runs `action` while the workspace is held, as an import or a save
    /// holds it for as long as the disk takes. What `action` calls must not
    /// wait for the workspace (it would never get it: the deadlock check of
    /// [`Self::invoke`] fails it).
    pub fn while_workspace_is_held<T>(&self, action: impl FnOnce() -> T) -> T {
        let shell = self._app.state::<crate::Shell>();
        let _held = shell.hold_workspace();
        action()
    }

    /// Runs `action` while a change of the preferences is being saved, as
    /// another one does for as long as the disk takes.
    #[cfg(unix)]
    pub fn while_preferences_are_saved<T>(&self, action: impl FnOnce() -> T) -> T {
        let preferred = self._app.state::<crate::preferences::UserPreferences>();
        let _saving = preferred.saving();
        action()
    }

    /// Changes the workspace as an edit does, holding it meanwhile.
    pub fn change_workspace(&self, change: impl FnOnce(&mut Option<crate::Workspace>)) {
        let shell = self._app.state::<crate::Shell>();
        change(&mut shell.hold_workspace());
    }

    /// Waits until everything that was changed is written, the tabs kept for
    /// the next start too.
    pub fn all_written(&self) {
        self._app.state::<crate::InOrder>().finish_with_the_app();
    }

    /// The app quits: what it finishes first (`end_with_the_app`), on a
    /// thread of its own. Told once it is done.
    pub fn quit(&self) -> Receiver<()> {
        let app = self._app.handle().clone();
        let (done, ended) = mpsc::channel();
        std::thread::spawn(move || {
            crate::end_with_the_app(&app);
            let _ = done.send(());
        });
        ended
    }

    /// Opens the workspace folder `root`, as the workspace switcher does.
    pub fn open_workspace(&self, root: &Path) -> Value {
        self.call("workspace_open", json!({ "path": root, "confirmed": true }))
    }

    /// How many sessions the app keeps a record of.
    pub fn sessions_recorded(&self) -> usize {
        self._app.state::<crate::SessionRecords>().all().len()
    }

    /// Reads the open workspace again, as its watcher does once files in it
    /// changed.
    pub fn reload_workspace(&self) {
        let shell = self._app.state::<crate::Shell>();
        let mut workspace = shell.hold_workspace();
        let workspace = workspace.as_mut().expect("a workspace is open");
        workspace.refresh().expect("the workspace can be read");
    }

    /// Whether what is deleted from the open workspace goes to the system's
    /// recycle bin (#516).
    pub fn uses_recycle_bin(&self) -> bool {
        let shell = self._app.state::<crate::Shell>();
        let workspace = shell.workspace();
        workspace
            .as_ref()
            .expect("a workspace is open")
            .uses_recycle_bin()
    }

    /// Looks whether a refresh of the neighbour list is due and starts it,
    /// as its clock does.
    pub fn refresh_neighbours(&self) -> Result<bool, String> {
        crate::neighbours::refresh_now(self._app.handle())
    }

    /// Opens a tab in the main window and returns its id.
    pub fn open_tab(&self) -> u64 {
        let changed = self.call("layout_edit", json!({ "edit": { "kind": "openTab" } }));
        changed["created"]
            .as_u64()
            .unwrap_or_else(|| panic!("no tab was created: {changed}"))
    }

    /// Checks that the workspace still answers: a command left holding it
    /// would make this one wait for ever.
    pub fn workspace_answers(&self) -> Value {
        self.call("workspace_current", json!({}))
    }

    /// Opens a session to `target` (a `ConnectTarget` as the interface
    /// sends it) in a new tab, as a terminal does.
    pub fn open_session(&self, target: Value) -> TestSession<'_> {
        let tab = self.open_tab();
        let (mut args, channels) = self.session_channels();
        args["target"] = target;
        args["tab"] = json!(tab);
        args["name"] = json!("test");
        args["title"] = json!("test");
        let opened = self.call("session_open", args);
        TestSession {
            app: self,
            id: opened["id"].as_u64().expect("an id"),
            consumer: opened["consumer"].as_u64().expect("a consumer key"),
            opened,
            output: channels.output,
            states: channels.states,
            prompts: channels.prompts,
            host_keys: channels.host_keys,
            remote_forwards: channels.remote_forwards,
            seen: Vec::new(),
            answered: 0,
        }
    }

    /// Asks `session_open` for a session to `target` in the tab `tab`, which
    /// may be one that does not take it: the answer as it comes.
    pub fn try_open_session_in(&self, target: Value, tab: u64) -> Result<Value, Value> {
        let (mut args, _channels) = self.session_channels();
        args["target"] = target;
        args["tab"] = json!(tab);
        args["name"] = json!("test");
        args["title"] = json!("test");
        self.invoke("session_open", args)
    }

    /// [`Self::try_open_session_in`], from the page of the session window
    /// `window`.
    pub fn try_open_session_from(
        &self,
        window: u64,
        target: Value,
        tab: u64,
    ) -> Result<Value, Value> {
        let (mut args, _channels) = self.session_channels();
        args["target"] = target;
        args["tab"] = json!(tab);
        args["name"] = json!("test");
        args["title"] = json!("test");
        self.invoke_from(window, "session_open", args)
    }

    /// The size and the channels a terminal passes to
    /// `session_open` and `session_reconnect`, and the ones a test reads.
    pub fn session_channels(&self) -> (Value, Channels) {
        let (on_output, output) = self.channel();
        let (on_state, states) = self.channel();
        let (on_prompt, prompts) = self.channel();
        let (on_host_key, host_keys) = self.channel();
        let (on_agent_forwarding, _) = self.channel();
        let (on_x11_forwarding, _) = self.channel();
        let (on_remote_forward, remote_forwards) = self.channel();
        let (on_algorithms, _) = self.channel();
        let (on_log_failure, _) = self.channel();
        let (on_backup, _) = self.channel();
        let args = json!({
            "size": { "cols": COLS, "rows": ROWS },
            "onOutput": on_output,
            "onState": on_state,
            "onPrompt": on_prompt,
            "onHostKey": on_host_key,
            "onAgentForwarding": on_agent_forwarding,
            "onX11Forwarding": on_x11_forwarding,
            "onRemoteForward": on_remote_forward,
            "onAlgorithms": on_algorithms,
            "onLogFailure": on_log_failure,
            "onBackup": on_backup,
        });
        let channels = Channels {
            output,
            states,
            prompts,
            host_keys,
            remote_forwards,
        };
        (args, channels)
    }
}

/// What sends `command` from the page in `webview`, and where its answer will
/// arrive.
pub fn sending(
    webview: Webview<MockRuntime>,
    command: &str,
    args: Value,
) -> (impl FnOnce() + Send + 'static, Receiver<InvokeResponse>) {
    let url = if cfg!(windows) {
        "https://tauri.localhost/"
    } else {
        "tauri://localhost/"
    };
    let request = InvokeRequest {
        cmd: command.into(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: url.parse().unwrap(),
        body: InvokeBody::Json(args),
        headers: Default::default(),
        invoke_key: INVOKE_KEY.into(),
    };
    let (answer, answered) = mpsc::channel();
    let send = move || {
        webview.on_message(
            request,
            Box::new(move |_, _, response, _, _| {
                let _ = answer.send(response);
            }),
        );
    };
    (send, answered)
}

/// What `command` answered, once it arrives on `answered`. Panics if it has
/// not within [`COMMAND_WAIT`], or the command ended without answering (it
/// panicked).
pub fn answer_of(command: &str, answered: &Receiver<InvokeResponse>) -> Result<Value, Value> {
    match answered.recv_timeout(COMMAND_WAIT) {
        Ok(InvokeResponse::Ok(body)) => Ok(body.deserialize::<Value>().unwrap()),
        Ok(InvokeResponse::Err(error)) => Err(error.0),
        Err(RecvTimeoutError::Timeout) => panic!(
            "{command} did not answer within {COMMAND_WAIT:?}: a lock it waits for is never let \
             go (a deadlock?)"
        ),
        Err(RecvTimeoutError::Disconnected) => {
            panic!("{command} ended without an answer: it panicked (see above)")
        }
    }
}

/// [`TestApp::main_thread`].
pub struct MainThread<'a> {
    app: &'a TestApp,
    commands: Sender<Box<dyn FnOnce() + Send>>,
}

impl MainThread<'_> {
    /// Sends `command` from the main window: it is taken once the ones sent
    /// before are through. Returns where its answer will arrive.
    pub fn send(&self, command: &str, args: Value) -> Receiver<InvokeResponse> {
        let (send, answered) = self.app.sending(&self.app.main, command, args);
        self.commands
            .send(Box::new(send))
            .expect("the main thread runs");
        answered
    }

    /// Sends `command` and returns its answer, which must not be an error.
    pub fn call(&self, command: &str, args: Value) -> Value {
        answer_of(command, &self.send(command, args))
            .unwrap_or_else(|error| panic!("{command} failed: {error}"))
    }
}

/// The main window's tab that shows the session `id`.
fn tab_showing(windows: &enodix_core::layout::Windows, id: u64) -> enodix_core::layout::TabId {
    windows
        .session_tabs(enodix_core::layout::WindowId::MAIN)
        .into_iter()
        .find(|(_, session)| session.0 == id)
        .map(|(tab, _)| tab)
        .expect("the main window shows the session")
}

/// The channels of a session a test reads.
pub struct Channels {
    output: Receiver<InvokeResponseBody>,
    states: Receiver<InvokeResponseBody>,
    prompts: Receiver<InvokeResponseBody>,
    host_keys: Receiver<InvokeResponseBody>,
    remote_forwards: Receiver<InvokeResponseBody>,
}

/// A session opened through `session_open`, read as a terminal reads it:
/// its output acknowledged, the cursor position requests answered.
pub struct TestSession<'a> {
    app: &'a TestApp,
    pub id: u64,
    consumer: u64,
    /// What `session_open` answered.
    pub opened: Value,
    output: Receiver<InvokeResponseBody>,
    states: Receiver<InvokeResponseBody>,
    prompts: Receiver<InvokeResponseBody>,
    host_keys: Receiver<InvokeResponseBody>,
    remote_forwards: Receiver<InvokeResponseBody>,
    /// Every byte of output so far.
    seen: Vec<u8>,
    /// Cursor position requests answered so far.
    answered: usize,
}

impl TestSession<'_> {
    /// The next state the session reports.
    pub fn next_state(&self) -> Value {
        json_of(next(&self.states, "a state"))
    }

    /// Waits until the session is connected; panics if it closes first.
    pub fn connected(&self) {
        loop {
            let state = self.next_state();
            match state["state"].as_str() {
                Some("connected") => return,
                Some("closed") => panic!("the session closed: {state}"),
                _ => {}
            }
        }
    }

    /// Waits until the session closes, and returns its closed state.
    pub fn closed(&self) -> Value {
        loop {
            let state = self.next_state();
            if state["state"] == "closed" {
                return state;
            }
        }
    }

    /// The next login question.
    pub fn prompt(&self) -> Value {
        json_of(next(&self.prompts, "a login question"))
    }

    /// The next host key question.
    pub fn host_key_question(&self) -> Value {
        json_of(next(&self.host_keys, "a host key question"))
    }

    /// The next question whether to open a remote forward.
    pub fn remote_forward_question(&self) -> Value {
        json_of(next(&self.remote_forwards, "a remote forward question"))
    }

    /// Reads output until `text` shows (escape sequences left out), and
    /// returns all the output so far, as text.
    pub fn output_showing(&mut self, text: &str) -> String {
        let until = Instant::now() + SESSION_WAIT;
        loop {
            let shown = String::from_utf8_lossy(&without_escapes(&self.seen)).into_owned();
            if shown.contains(text) {
                return shown;
            }
            let left = until.saturating_duration_since(Instant::now());
            let bytes = match self.output.recv_timeout(left) {
                Ok(InvokeResponseBody::Raw(bytes)) => bytes,
                Ok(InvokeResponseBody::Json(json)) => panic!("output as JSON: {json}"),
                Err(_) => panic!("{text:?} never showed; the output was {shown:?}"),
            };
            self.app.call(
                "session_acknowledge",
                json!({ "id": self.id, "consumer": self.consumer, "bytes": bytes.len() }),
            );
            self.seen.extend_from_slice(&bytes);
            let asked = self
                .seen
                .windows(CURSOR_QUERY.len())
                .filter(|part| *part == CURSOR_QUERY)
                .count();
            while self.answered < asked {
                self.send(CURSOR_REPORT, "reply");
                self.answered += 1;
            }
        }
    }

    /// Types `text` in the terminal, a key at a time as a keyboard does
    /// (several lines at once are no typing, #187).
    pub fn type_text(&self, text: &str) {
        for key in text.chars() {
            let mut bytes = [0; 4];
            self.send(key.encode_utf8(&mut bytes).as_bytes(), "typed");
        }
    }

    pub fn send(&self, bytes: &[u8], origin: &str) {
        self.send_with(bytes, origin, Value::Null);
    }

    /// Sends `bytes` from `origin` with the paste `token` (a plan's, or
    /// null).
    pub fn send_with(&self, bytes: &[u8], origin: &str, token: Value) {
        self.app.call(
            "session_input",
            json!({ "id": self.id, "data": bytes, "origin": origin, "paste": null, "token": token }),
        );
    }

    /// Reconnects the closed session in its tab, as its Reconnect button
    /// does: with new channels, read from then on. Returns what
    /// `session_reconnect` answered, or its refusal.
    pub fn reconnect(&mut self) -> Result<Value, Value> {
        self.reconnect_as(false)
    }

    /// [`Self::reconnect`] as the countdown of the automatic reconnect does
    /// it (#24).
    pub fn reconnect_by_itself(&mut self) -> Result<Value, Value> {
        self.reconnect_as(true)
    }

    /// The window showing the session gives it up and one takes it over, as
    /// when it moves (the main window both times: no other page runs here).
    /// Read from new channels from then on; returns what `session_attach`
    /// answered.
    pub fn hand_over(&mut self) -> Value {
        self.app.call(
            "session_release",
            json!({ "id": self.id, "consumer": self.consumer }),
        );
        let (mut args, channels) = self.app.session_channels();
        args["id"] = json!(self.id);
        let attached = self.app.call("session_attach", args);
        self.consumer = attached["consumer"].as_u64().expect("a consumer key");
        self.read_from(channels);
        attached
    }

    fn reconnect_as(&mut self, automatic: bool) -> Result<Value, Value> {
        let (mut args, channels) = self.app.session_channels();
        args["id"] = json!(self.id);
        args["automatic"] = json!(automatic);
        let reconnected = self.app.invoke("session_reconnect", args)?;
        self.consumer = reconnected["consumer"]
            .as_u64()
            .unwrap_or_else(|| panic!("no consumer key: {reconnected}"));
        self.read_from(channels);
        self.seen.clear();
        self.answered = 0;
        Ok(reconnected)
    }

    fn read_from(&mut self, channels: Channels) {
        self.output = channels.output;
        self.states = channels.states;
        self.prompts = channels.prompts;
        self.host_keys = channels.host_keys;
        self.remote_forwards = channels.remote_forwards;
    }

    /// Closes the session, as closing its tab does.
    pub fn close(&self) {
        self.app.call("session_close", json!({ "id": self.id }));
    }
}

/// The next message on `channel`, which must come within [`SESSION_WAIT`].
fn next(channel: &Receiver<InvokeResponseBody>, what: &str) -> InvokeResponseBody {
    channel
        .recv_timeout(SESSION_WAIT)
        .unwrap_or_else(|_| panic!("{what} never came"))
}

fn json_of(body: InvokeResponseBody) -> Value {
    match body {
        InvokeResponseBody::Json(json) => serde_json::from_str(&json).unwrap(),
        InvokeResponseBody::Raw(bytes) => panic!("raw bytes where JSON was expected: {bytes:?}"),
    }
}

/// `bytes` without the terminal's escape sequences (CSI and OSC), which
/// ConPTY puts between the characters of what a program prints.
fn without_escapes(bytes: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte != 0x1b {
            text.push(byte);
            continue;
        }
        match rest.split_first() {
            // CSI: parameters, then a final byte from `@` to `~`.
            Some((b'[', after)) => {
                let end = after.iter().position(|b| (0x40..=0x7e).contains(b));
                rest = end.map_or(&[][..], |end| &after[end + 1..]);
            }
            // OSC: up to BEL or ST (`ESC \`).
            Some((b']', after)) => {
                let end = after.iter().enumerate().find(|(i, b)| {
                    **b == 0x07 || (**b == 0x1b && after.get(i + 1) == Some(&b'\\'))
                });
                rest = match end {
                    Some((i, 0x07)) => &after[i + 1..],
                    Some((i, _)) => &after[i + 2..],
                    None => &[],
                };
            }
            // Any other escape: the one byte after it.
            Some((_, after)) => rest = after,
            None => {}
        }
    }
    text
}
