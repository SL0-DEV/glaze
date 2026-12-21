//! One independent T3 connection per authorized machine. Only the local connection can
//! issue commands. Machine changes reload the plugin with the new exact-origin permissions.
use crate::machines::{self, Machine, Report};
use std::collections::BTreeMap;

use glaze_plugin_sdk::SizeClass;
use glaze_plugin_sdk::guest::{self, Event, FaceOpen, Plugin, files, http, launch, timers, ui, websocket};
use serde_json::{Value, json};

use crate::auth::{Auth, Outcome};
use crate::t3::{self, ShellEnvelope, ShellItem};
use crate::t3_client::Metadata;
use crate::{Availability, Data, Snapshot, faces};

/// Reconnect after a drop (one timer, not a poll).
const RETRY_MS: u32 = 30_000;

#[derive(Default)]
struct T3 {
    /// Placed faces: instance → (face, size).
    faces: BTreeMap<String, (String, SizeClass)>,
    picks: BTreeMap<String, faces::Pick>,
    /// Each list face's options (show subagents, finished until read, max items).
    options: BTreeMap<String, faces::Options>,
    /// The instance settings' `threadLinks` (thread id → link), merged across faces.
    links: BTreeMap<String, String>,
    local: Server,
    peers: Vec<Server>,
}

#[derive(Default)]
struct Server {
    peer: Option<Machine>,
    report: Option<Report>,
    shell_started: bool,
    usage_dirty: bool,
    needs_pairing: bool,
    availability: Option<Availability>,
    state: t3::Snapshot,
    metadata: Metadata,
    baseline: bool,
    auth: Auth,
    port: u16,
    socket: Option<u64>,
    session_check: Option<u64>,
    /// Refused once already: the next refusal is final until a retry.
    reissued: bool,
    next: u64,
    /// One-shot request ids → the 30 UTC days asked for (usage) or `None` (commands).
    requests: BTreeMap<String, Option<Vec<String>>>,
    last_transition: Option<(String, t3::Status)>,
    notice: Option<String>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn window() -> Vec<String> {
    let today = chrono::Utc::now().date_naive();
    (0..30).rev().map(|back| (today - chrono::Days::new(back)).format("%Y-%m-%d").to_string()).collect()
}

impl Server {
    fn live(&self) -> bool {
        self.baseline && self.socket.is_some() && self.availability == Some(Availability::Live)
    }

    fn retry_timer(&self) -> String {
        self.peer.as_ref().map_or_else(|| "retry".into(), |m| format!("retry:{}", m.id))
    }

    fn fail(&mut self, why: String) {
        guest::log(&format!("T3: {why}"));
        self.availability = Some(if self.baseline { Availability::Stale(why) } else { Availability::Unavailable(why) });
        if let Some(socket) = self.socket.take() {
            websocket::close(socket);
        }
        self.requests.clear();
        self.session_check = None;
        self.shell_started = false;
        if !self.needs_pairing {
            timers::after(&self.retry_timer(), RETRY_MS);
        }
    }

    /// The remote grant is bound to the approved HTTPS origin. Never use the local
    /// process, session issuance or a local fallback for a failed remote connection.
    fn remote_start(&mut self) {
        let Some(machine) = &self.peer else { return };
        let grant = guest::secrets::get(&format!("peer/{}", machine.id)).ok().flatten();
        let Some(token) = grant.and_then(|s| machine.token(&s)) else {
            self.needs_pairing = true;
            return self.fail("Reconnect this machine in Studio".into());
        };
        let request = websocket::ConnectRequest {
            url: format!("wss://{}/ws?orchestrationProtocol=2", &machine.url["https://".len()..]),
            headers: vec![http::Header { name: "Authorization".into(), value: format!("Bearer {token}") }],
            protocols: Vec::new(),
        };
        self.state.permissions = vec!["orchestration:read".into(), "diagnostics:read".into()];
        match websocket::connect_with(&request) {
            Ok(id) => self.socket = Some(id),
            Err(_) => self.fail("Check the paired T3 connection".into()),
        }
    }

    /// Finds the server, then gets the key; `connect` follows once it's there.
    fn start(&mut self, force: bool) {
        if self.socket.is_some() || self.auth.busy() {
            return;
        }
        if self.peer.is_some() { return self.remote_start(); }
        #[derive(serde::Deserialize)]
        struct Runtime {
            port: u16,
        }
        let runtime = files::read("~/.t3/userdata/server-runtime.json").ok().flatten().and_then(|b| serde_json::from_slice::<Runtime>(&b).ok());
        let Some(runtime) = runtime else { return self.fail("T3 Code is not running".into()) };
        self.port = runtime.port;
        match self.auth.ensure(force) {
            Outcome::Ready(token) => self.connect(token),
            Outcome::Failed(why) => self.fail(why),
            Outcome::Pending | Outcome::Other => {}
        }
    }

    fn connect(&mut self, token: String) {
        let bearer = format!("Bearer {token}");
        let header = |value: &str| http::Header { name: "Authorization".into(), value: value.into() };
        // The client's own grant (its scopes); a 401 here means the key was revoked.
        let check = http::Request { method: http::Method::Get, url: format!("http://127.0.0.1:{}/api/auth/session", self.port), headers: vec![header(&bearer)], body: None, timeout_ms: Some(5000) };
        self.session_check = http::fetch(&check).ok();
        let request = websocket::ConnectRequest { url: format!("ws://127.0.0.1:{}/ws?orchestrationProtocol=2", self.port), headers: vec![header(&bearer)], protocols: Vec::new() };
        match websocket::connect_with(&request) {
            Ok(id) => self.socket = Some(id),
            Err(e) => self.fail(format!("T3 Code at port {} isn't reachable ({e:?})", self.port)),
        }
    }

    fn send(&mut self, value: Value) {
        if let Some(socket) = self.socket
            && websocket::send(socket, &websocket::Message::Text(value.to_string())).is_err()
        {
            self.fail("T3 disconnected".into());
        }
    }

    fn request(&mut self, tag: &str, payload: Value, days: Option<Vec<String>>) {
        if self.socket.is_none() || (self.peer.is_some() && tag != "server.getUsageSummary") { return; }
        self.next += 1;
        let id = format!("r{}", self.next);
        self.send(json!({"_tag":"Request","id":id,"tag":tag,"payload":payload,"headers":[]}));
        if self.socket.is_some() { self.requests.insert(id, days); }
    }

    fn opened(&mut self) {
        timers::cancel(&self.retry_timer());
        self.baseline = false;
        self.last_transition = None;
        self.shell_started = false;
        self.report = None;
        self.usage_dirty = false;
        self.metadata = Metadata::default();
        self.state = t3::Snapshot { permissions: std::mem::take(&mut self.state.permissions), ..Default::default() };
        self.send(json!({"_tag":"Request","id":"metadata","tag":"server.getConfig","payload":{},"headers":[]}));
        self.send(json!({"_tag":"Request","id":"config","tag":"subscribeServerConfig","payload":{"usageLimitSources":true},"headers":[]}));
    }

    /// The shell stream, after the config told us which omissions the server supports.
    fn subscribe_shell(&mut self) {
        self.shell_started = true;
        let mut payload = json!({"requestCompletionMarker":true});
        if self.state.omit_older_settled {
            payload["omitOlderSettled"] = json!(true);
        }
        if self.state.omit_idle_subagents {
            payload["omitIdleSubagents"] = json!(true);
        }
        self.send(json!({"_tag":"Request","id":"1","tag":"orchestration.subscribeShell","payload":payload,"headers":[]}));
        self.refresh_usage();
    }

    fn refresh_usage(&mut self) {
        if !self.shell_started { return; }
        if self.requests.values().any(Option::is_some) {
            self.usage_dirty = true;
            return;
        }
        if !self.state.permissions.iter().any(|p| p == "diagnostics:read") {
            self.state.usage_notice = Some("Usage is unavailable. Refresh to reconnect.".into());
            return;
        }
        let days = window();
        let payload = json!({"sinceDay":days[0],"untilDay":days[29],"timeZone":"UTC","resolution":"day","awaitRefresh":true});
        self.request("server.getUsageSummary", payload, Some(days));
    }

    fn message(&mut self, bytes: &[u8]) -> Result<bool, String> {
        let frames: Vec<ShellEnvelope> = if bytes.first() == Some(&b'[') { serde_json::from_slice(bytes) } else { serde_json::from_slice(bytes).map(|f| vec![f]) }.map_err(|e| format!("unreadable T3 frame: {e}"))?;
        let mut changed = false;
        for frame in frames {
            let id = frame.request_id.as_deref().unwrap_or_default().to_owned();
            match (frame.tag.as_str(), id.as_str()) {
                ("Chunk", "config") => {
                    for item in frame.values {
                        changed |= self.metadata.apply(serde_json::from_str(item.get()).map_err(|e| e.to_string())?);
                    }
                    self.configure()?;
                    self.send(json!({"_tag":"Ack","requestId":"config"}));
                }
                ("Chunk", "1") => {
                    for item in frame.values {
                        let item: ShellItem = serde_json::from_str(item.get()).map_err(|e| e.to_string())?;
                        if !self.baseline && item.kind != "snapshot" {
                            return Err("T3 delta arrived before its baseline".into());
                        }
                        self.state.apply(item).map_err(|e| e.to_string())?;
                        self.baseline = true;
                    }
                    let transition = self.state.transitions.last().filter(|t| !t.attention).map(|t| (t.run_id.clone(), t.status));
                    if transition.is_some() && transition != self.last_transition {
                        self.last_transition = transition;
                        self.refresh_usage();
                    }
                    self.send(json!({"_tag":"Ack","requestId":"1"}));
                    changed = true;
                }
                ("Exit", "metadata") => {
                    // `server.getConfig` is ~2.6 MiB (providers, models, settings, skills). Decode it
                    // straight into `Metadata`: a `Value` tree of it peaked at ~16 MiB of linear
                    // memory, which the guest never gives back.
                    #[derive(serde::Deserialize)]
                    struct Exit {
                        value: Option<Metadata>,
                    }
                    let exit = frame.exit.and_then(|e| serde_json::from_str::<Exit>(e.get()).ok());
                    if let Some(metadata) = exit.and_then(|e| e.value) {
                        self.metadata = Metadata { usage_limit_sources: std::mem::take(&mut self.metadata.usage_limit_sources), ..metadata };
                        self.configure()?;
                    }
                    if self.peer.is_some() && self.state.environment_id.is_none() {
                        return Err("Missing T3 machine identity".into());
                    }
                    self.subscribe_shell();
                }
                ("Exit", "1" | "config") => return Err("T3 subscription ended or was rejected".into()),
                ("Exit", _) => {
                    let mut exit: Value = frame.exit.and_then(|e| serde_json::from_str(e.get()).ok()).unwrap_or_default();
                    let ok = exit["_tag"] == "Success";
                    match self.requests.remove(&id) {
                        Some(Some(days)) if ok => {
                            let today = days[29].clone();
                            let env = self.state.environment_id.as_deref().unwrap_or("local");
                            self.report = Report::read(exit["value"].take(), &days, env);
                            self.state.usage_day = self.report.as_ref().map(|_| today);
                            self.state.usage_notice = self.report.is_none().then(|| "Invalid usage summary".into());
                        }
                        Some(Some(_)) => {
                            self.report = None;
                            self.state.usage_notice = Some("Usage is unavailable. Refresh to try again.".into());
                        }
                        Some(None) if !ok => self.notice = Some("T3 couldn't complete that. Retry in T3 Code.".into()),
                        _ => {}
                    }
                    if std::mem::take(&mut self.usage_dirty) { self.refresh_usage(); }
                    changed = true;
                }
                ("Defect", _) => return Err("T3 could not complete a request".into()),
                _ => {}
            }
        }
        if changed && self.baseline && self.socket.is_some() {
            self.availability = Some(Availability::Live);
            return Ok(true);
        }
        Ok(false)
    }

    fn configure(&mut self) -> Result<(), String> {
        // Only the local composer needs the model catalogs.
        if self.peer.is_some() {
            for provider in &mut self.metadata.providers { provider.models = Vec::new(); }
        }
        self.state.configure(&self.metadata);
        // Config chunks may arrive before getConfig, so tolerate an omitted id until the exit.
        if let (Some(machine), Some(id)) = (&self.peer, &self.state.environment_id)
            && &machine.id != id {
            self.needs_pairing = true;
            return Err("T3 machine identity changed".into());
        }
        Ok(())
    }

    fn command_id(&mut self) -> String {
        self.next += 1;
        format!("glaze-{}-{}", now_ms(), self.next)
    }

    /// A `process.run` result for `auth`, or the session check.
    fn http(&mut self, id: u64, outcome: Result<http::Response, guest::Error>) {
        if self.session_check == Some(id) {
            self.session_check = None;
            match outcome {
                Ok(r) if matches!(r.status, 401 | 403) => self.refused(),
                Ok(r) if r.status == 200 => {
                    let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
                    let scopes = body.get("permissions").unwrap_or(&body["scopes"]);
                    self.state.permissions = scopes.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
                    // HTTP and WebSocket metadata race on first open.
                    if self.shell_started && self.report.is_none() && !self.requests.values().any(Option::is_some) {
                        self.refresh_usage();
                    }
                }
                _ => {}
            }
            return;
        }
        let outcome = outcome.map(|r| (r.status, r.body)).map_err(|e| format!("{e:?}"));
        match self.auth.reply(id, &outcome) {
            Outcome::Ready(token) => self.connect(token),
            Outcome::Failed(why) => self.fail(why),
            Outcome::Pending | Outcome::Other => {}
        }
    }

    /// The server dropped our grant (revoked or expired early): re-issue once.
    fn refused(&mut self) {
        if let Some(socket) = self.socket.take() {
            websocket::close(socket);
        }
        if std::mem::replace(&mut self.reissued, true) {
            return self.fail("T3 Code no longer accepts Glaze's access".into());
        }
        self.start(true);
    }
}

impl T3 {
    fn servers(&self) -> impl Iterator<Item=&Server> {
        std::iter::once(&self.local).chain(self.peers.iter())
    }

    fn server_mut(&mut self, socket: u64) -> Option<&mut Server> {
        std::iter::once(&mut self.local).chain(self.peers.iter_mut()).find(|s| s.socket == Some(socket))
    }

    fn snapshot(&self) -> Snapshot {
        let now = now_ms();
        let days = window();
        let live = self.servers().any(Server::live);
        if !live && !self.local.baseline {
            return Snapshot {
                availability: self.local.availability.clone().unwrap_or(Availability::Connecting), data: None,
            };
        }
        let mut state = if self.local.live() || !live { self.local.state.clone() } else { t3::Snapshot::default() };
        if !self.local.live() { state.permissions.clear(); }
        for server in self.peers.iter().filter(|s| s.live()) {
            if let Some(peer) = &server.peer {
                peer.append(&mut state, &server.state, now);
            }
        }
        if !self.peers.is_empty() { machines::pool(&mut state.limits); }
        let reports = self.servers().filter(|s| s.live() || !live && s.peer.is_none())
            .filter(|s| s.state.usage_day.as_ref() == days.last()).filter_map(|s| s.report.as_ref());
        state.history = machines::combined(reports, &days);
        state.usage_day = state.history.as_ref().and_then(|_| days.last().cloned());
        Snapshot {
            availability: if live { Availability::Live } else {
                self.local.availability.clone().unwrap_or(Availability::Connecting)
            },
            data: Some(Data::T3(state)),
        }
    }

    fn coverage(&self, face: &str) -> String {
        let total = self.peers.len()+1;
        let mut missing = Vec::new();
        let mut pair = false;
        let mut partial = false;
        let today = chrono::Utc::now().date_naive().to_string();
        for s in self.servers() {
            let has_usage = s.report.is_some() && s.state.usage_day.as_deref() == Some(&today);
            if !s.live() || (face == "usage" && !has_usage) {
                missing.push(s.peer.as_ref().map_or("This PC", |p| p.label.as_str()));
                pair |= s.needs_pairing;
            }
            partial |= face == "usage" && s.live() && s.report.as_ref().is_some_and(|r| r.partial);
        }
        let ready = total - missing.len();
        if let Some(first) = missing.first() {
            if pair { return format!("{ready}/{total} · Reconnect in Studio → T3"); }
            let detail = if missing.len() == 1 { format!("Missing {first}") } else { "Partial".into() };
            return format!("{ready}/{total} machines · {detail}");
        }
        if partial { return format!("{ready} machines · Partial usage"); }
        if face == "usage" { return format!("{ready} machines · 30 days · UTC"); }
        format!("{ready} machines")
    }

    fn draw(&self, instance: &str, snapshot: &Snapshot) {
        let Some((face, size)) = self.faces.get(instance) else { return };
        let pick = self.picks.get(instance).cloned().unwrap_or_default();
        let options = self.options.get(instance).cloned().unwrap_or_default();
        let mut view = faces::face_with(face, *size, snapshot, &pick, &options, now_ms());
        if face != "new" && !self.peers.is_empty() {
            let coverage = self.coverage(face);
            if face == "status" {
                if let glaze_plugin_sdk::View::Text { text, .. } = &mut view.body {
                    let ready = self.servers().filter(|s| s.live()).count();
                    if ready <= self.peers.len() { text.push_str(&format!(" · {}/{}", ready, self.peers.len()+1)); }
                }
            } else if snapshot.data.is_some() {
                view.footer = Some(coverage);
            }
        } else if face == "usage" && self.peers.is_empty() && self.local.live() {
            view.footer = Some("This PC · 30 days · UTC".into());
        }
        if face == "new" && !self.local.live() && !self.peers.is_empty() {
            view.body = glaze_plugin_sdk::View::empty("terminal", "This PC is disconnected", "Open T3 Code here to start a new thread.");
        }
        if let Some(notice) = &self.local.notice && face != "usage" && face != "limits" {
            view.footer = Some(notice.clone());
        }
        ui::set_view(instance, view);
    }

    fn draw_all(&self) {
        let snapshot = self.snapshot();
        for instance in self.faces.keys() {
            self.draw(instance, &snapshot);
        }
    }

    fn open(&mut self, open: &FaceOpen) {
        let settings = guest::settings(open);
        self.options.insert(open.instance.clone(), faces::Options::from_settings(&settings));
        if let Some(links) = settings["threadLinks"].as_object() {
            self.links.extend(links.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))));
        }
        if self.faces.is_empty() {
            // Countdowns in Limits move without server events: redraw each minute.
            let _ = timers::every("minute", 60_000);
        }
        let size = match open.size {
            guest::SizeClass::Small => SizeClass::Small,
            guest::SizeClass::Medium => SizeClass::Medium,
            guest::SizeClass::Large => SizeClass::Large,
        };
        self.faces.insert(open.instance.clone(), (open.face.clone(), size));
        if self.peers.is_empty() {
            self.peers = Machine::list(&settings).into_iter().map(|peer| Server { peer: Some(peer), ..Default::default() }).collect();
            for peer in &mut self.peers { peer.start(false); }
        }
        self.local.start(false);
        self.draw(&open.instance, &self.snapshot());
    }

    fn action(&mut self, instance: &str, action: &str, value: Option<String>) {
        match action.split_once(':') {
            Some((verb @ ("approve" | "deny"), target)) => {
                if self.local.live() && self.local.state.can_operate()
                    && let Some((thread, request)) = self.local.state.threads.iter().find_map(|t| {
                        let r = t.pending_runtime_request.as_ref()?;
                        (r.approvable() && format!("{}:{}", t.id, r.id) == target).then(|| (t.id.clone(), r.id.clone()))
                    }) {
                    let payload = json!({"type":"runtime-request.respond","commandId":self.local.command_id(),"threadId":thread,"requestId":request,
                        "decision":if verb == "approve" {"accept"} else {"decline"}});
                    self.local.request("orchestration.dispatchCommand", payload, None);
                }
            }
            Some(("thread", thread)) => {
                let link = if thread.starts_with('@') {
                    self.peers.iter().filter(|s| s.live()).find_map(|s| {
                        let id = thread.strip_prefix(&format!("@{}/", s.peer.as_ref()?.id))?;
                        s.state.thread_link(id)
                    })
                } else {
                    self.links.get(thread).cloned().or_else(|| self.local.state.thread_link(thread))
                };
                let opened = link.ok_or_else(|| "Refresh to load the T3 thread link.".to_owned()).and_then(|link| launch::open(&link).map_err(|e| format!("{e:?}")));
                if let Err(e) = &opened {
                    guest::log(&format!("T3: couldn't open thread {thread}: {e}"));
                }
                self.local.notice = opened.err().map(|e| format!("Couldn't open the thread · {e}"));
            }
            None if action == "project" || action == "model" => {
                let pick = self.picks.entry(instance.to_owned()).or_default();
                if action == "project" {
                    pick.project = value;
                } else {
                    pick.model = value;
                }
            }
            None if action == "send" => {
                let pick = self.picks.get(instance).cloned().unwrap_or_default();
                let (project, model) = pick.resolve(&self.local.state);
                let (project, model) = (project.cloned(), model.cloned());
                match (value.filter(|p| !p.trim().is_empty() && p.len() <= 32 * 1024), project, model) {
                    (Some(prompt), Some(project), Some(model)) => {
                        let payload = json!({"commandId":self.local.command_id(),"projectId":project,"title":prompt.trim().chars().take(80).collect::<String>(),
                            "generateTitle":true,"modelSelection":{"instanceId":model.provider,"model":model.model},
                            "runtimeMode":"approval-required","interactionMode":"default","workspaceStrategy":{"type":"root"},
                            "initialMessage":{"text":prompt,"attachments":[]}});
                        self.local.request("orchestration.launchThread", payload, None);
                    }
                    _ => self.local.notice = Some("Write a prompt of up to 32 KiB, in a project.".into()),
                }
            }
            None if action == "retry" || action == "refresh" => {
                self.local.notice = None;
                for s in std::iter::once(&mut self.local).chain(self.peers.iter_mut()) {
                    s.reissued = false;
                    s.needs_pairing = false;
                    if s.socket.is_some() { s.refresh_usage(); } else {
                        timers::cancel(&s.retry_timer());
                        s.start(false);
                    }
                }
            }
            _ => {}
        }
        self.draw_all();
    }

}

impl Plugin for T3 {
    fn on_event(&mut self, event: Event) {
        match event {
            Event::Open(open) | Event::Resize(open) => self.open(&open),
            // Changed from the widget's Options… or Studio: redraw that face in place.
            Event::Options(open) => {
                self.options.insert(open.instance.clone(), faces::Options::from_settings(&guest::settings(&open)));
                self.draw(&open.instance, &self.snapshot());
            }
            Event::Close(instance) => {
                self.faces.remove(&instance);
                self.options.remove(&instance);
                self.picks.remove(&instance);
                if self.faces.is_empty() {
                    timers::cancel("minute");
                }
            }
            Event::Action(action) => self.action(&action.instance, &action.action, action.value),
            Event::Timer(id) if id == "minute" => {
                let today = chrono::Utc::now().date_naive().to_string();
                for s in std::iter::once(&mut self.local).chain(self.peers.iter_mut()) {
                    if s.live() && s.state.usage_day.as_ref().is_some_and(|day| day != &today) {
                        s.refresh_usage();
                    }
                }
                self.draw_all();
            }
            Event::Timer(id) => {
                if let Some(s) = std::iter::once(&mut self.local).chain(self.peers.iter_mut()).find(|s| s.retry_timer() == id) {
                    s.start(false);
                }
            }
            Event::Http(reply) => {
                self.local.http(reply.id, reply.outcome);
                self.draw_all();
            }
            Event::Socket(websocket::SocketEvent::Opened(id)) => {
                if let Some(s) = self.server_mut(id) { s.opened(); }
            }
            Event::Socket(websocket::SocketEvent::Message((id, message))) => {
                let Some(s) = self.server_mut(id) else { return };
                let result = match &message {
                    websocket::Message::Text(text) => s.message(text.as_bytes()),
                    websocket::Message::Binary(bytes) => s.message(bytes),
                };
                match result {
                    Ok(false) => return,
                    Err(why) => s.fail(why),
                    Ok(true) => {}
                }
                self.draw_all();
            }
            Event::Socket(websocket::SocketEvent::Closed((id, reason))) => {
                if let Some(s) = self.server_mut(id) {
                    s.socket = None;
                    let reason = reason.unwrap_or_else(|| "T3 disconnected".into());
                    s.needs_pairing = s.peer.is_some() && (reason.contains("HTTP 401") || reason.contains("HTTP 403"));
                    s.fail(reason);
                    self.draw_all();
                }
            }
            _ => {}
        }
    }
}

glaze_plugin_sdk::export!(T3);
