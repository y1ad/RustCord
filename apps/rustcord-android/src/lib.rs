//! RustCord for Android: a touch-first Discord client on RustCord's protocol
//! crate (`crates/discord`: gateway + REST, with the same web-client identity as
//! the desktop app) and egui. The layout follows Discord's Android app: a
//! drawer with the server rail and the channel list, and a full-screen chat.
#![cfg(target_os = "android")]

use discord::gateway::{self, GatewayCommand, GatewayEvent};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use winit::platform::android::activity::AndroidApp;

// ---------------------------------------------------------------- colours ---

const BG_CHAT: Color32 = Color32::from_rgb(0x31, 0x33, 0x38);
const BG_SIDE: Color32 = Color32::from_rgb(0x2b, 0x2d, 0x31);
const BG_RAIL: Color32 = Color32::from_rgb(0x1e, 0x1f, 0x22);
const BG_SEL: Color32 = Color32::from_rgb(0x40, 0x42, 0x49);
const BG_INPUT: Color32 = Color32::from_rgb(0x38, 0x3a, 0x40);
const TEXT: Color32 = Color32::from_rgb(0xdb, 0xde, 0xe1);
const MUTED: Color32 = Color32::from_rgb(0x94, 0x9b, 0xa4);
const BLURPLE: Color32 = Color32::from_rgb(0x58, 0x65, 0xf2);
const LINK: Color32 = Color32::from_rgb(0x00, 0xa8, 0xfc);
const RAIL_W: f32 = 68.0;

// ------------------------------------------------------------------ model ---

#[derive(Clone, Debug)]
struct Chan {
    id: String,
    name: String,
}

#[derive(Clone, Debug)]
struct Section {
    title: Option<String>,
    chans: Vec<Chan>,
}

#[derive(Clone, Debug)]
struct Guild {
    id: String,
    name: String,
    sections: Vec<Section>,
}

#[derive(Clone, Debug)]
struct Dm {
    id: String,
    name: String,
    last: u64,
}

#[derive(Clone, Debug)]
struct Account {
    me_name: String,
    guilds: Vec<Guild>,
    dms: Vec<Dm>,
}

#[derive(Clone, Debug)]
struct Msg {
    id: String,
    channel: String,
    author_id: String,
    author: String,
    content: String,
    reply: Option<String>,
    extras: Vec<String>,
}

enum Cmd {
    Start(String),
    Stop,
    Token(String),
    Load(String),
    Send { channel: String, text: String },
    Subscribe(String),
}

enum Evt {
    Status(String),
    Ready(Account),
    History { channel: String, msgs: Vec<Msg> },
    LoadFailed { channel: String, error: String },
    New(Msg),
    Edited { channel: String, id: String, content: String },
    Deleted { channel: String, id: String },
    Token(String),
    AuthFailed,
    Error(String),
}

struct Backend {
    tx: UnboundedSender<Cmd>,
    rx: Receiver<Evt>,
}

// ---------------------------------------------------------------- parsing ---

fn display(u: &Value) -> String {
    u["global_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| u["username"].as_str())
        .unwrap_or("?")
        .to_string()
}

fn short(s: &str) -> String {
    let one: String = s.chars().map(|c| if c == '\n' { ' ' } else { c }).take(60).collect();
    if s.chars().count() > 60 {
        format!("{one}…")
    } else {
        one
    }
}

fn snowflake_ms(id: &str) -> u64 {
    id.parse::<u64>().map(|n| (n >> 22) + 1_420_070_400_000).unwrap_or(0)
}

fn parse_ready(d: &Value) -> Option<Account> {
    d["user"]["id"].as_str()?;
    let me_name = display(&d["user"]);

    // With the compact READY everyone is listed once in `users`.
    let mut users: HashMap<String, String> = HashMap::new();
    for u in d["users"].as_array().into_iter().flatten() {
        if let Some(id) = u["id"].as_str() {
            users.insert(id.to_string(), display(u));
        }
    }

    let mut guilds = Vec::new();
    for g in d["guilds"].as_array().into_iter().flatten() {
        if g["unavailable"].as_bool() == Some(true) {
            continue;
        }
        let Some(id) = g["id"].as_str() else { continue };
        let props = if g["properties"].is_object() { &g["properties"] } else { g };
        let name = props["name"].as_str().unwrap_or("Servidor").to_string();

        // (position, id, name) of categories; (position, parent, channel) of text channels.
        let mut cats: Vec<(i64, String, String)> = Vec::new();
        let mut texts: Vec<(i64, Option<String>, Chan)> = Vec::new();
        for c in g["channels"].as_array().into_iter().flatten() {
            let (Some(cid), Some(cname)) = (c["id"].as_str(), c["name"].as_str()) else { continue };
            // Channels you can't see come without a name.
            if cname.is_empty() {
                continue;
            }
            let pos = c["position"].as_i64().unwrap_or(0);
            match c["type"].as_u64().unwrap_or(0) {
                4 => cats.push((pos, cid.to_string(), cname.to_string())),
                0 | 5 => texts.push((
                    pos,
                    c["parent_id"].as_str().map(String::from),
                    Chan { id: cid.to_string(), name: cname.to_string() },
                )),
                _ => {}
            }
        }
        cats.sort_by_key(|c| c.0);
        texts.sort_by_key(|t| t.0);

        let mut sections = Vec::new();
        let loose: Vec<Chan> = texts
            .iter()
            .filter(|t| t.1.as_ref().map_or(true, |p| !cats.iter().any(|c| &c.1 == p)))
            .map(|t| t.2.clone())
            .collect();
        if !loose.is_empty() {
            sections.push(Section { title: None, chans: loose });
        }
        for (_, cid, cname) in &cats {
            let chans: Vec<Chan> = texts
                .iter()
                .filter(|t| t.1.as_deref() == Some(cid.as_str()))
                .map(|t| t.2.clone())
                .collect();
            if !chans.is_empty() {
                sections.push(Section { title: Some(cname.clone()), chans });
            }
        }
        guilds.push(Guild { id: id.to_string(), name, sections });
    }

    let mut dms = Vec::new();
    for c in d["private_channels"].as_array().into_iter().flatten() {
        let Some(id) = c["id"].as_str() else { continue };
        let mut names: Vec<String> = Vec::new();
        for rid in c["recipient_ids"].as_array().into_iter().flatten() {
            if let Some(n) = rid.as_str().and_then(|r| users.get(r)) {
                names.push(n.clone());
            }
        }
        for r in c["recipients"].as_array().into_iter().flatten() {
            names.push(display(r));
        }
        let name = match c["name"].as_str().filter(|s| !s.is_empty()) {
            Some(n) => n.to_string(),
            None if names.is_empty() => "Mensaje directo".to_string(),
            None => names.join(", "),
        };
        let last = c["last_message_id"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        dms.push(Dm { id: id.to_string(), name, last });
    }
    dms.sort_by(|a, b| b.last.cmp(&a.last));

    Some(Account { me_name, guilds, dms })
}

fn parse_msg(m: &Value) -> Option<Msg> {
    let id = m["id"].as_str()?.to_string();
    let channel = m["channel_id"].as_str()?.to_string();
    let author = &m["author"];
    let mut content = m["content"].as_str().unwrap_or("").to_string();
    let mut extras = Vec::new();
    for a in m["attachments"].as_array().into_iter().flatten() {
        extras.push(format!("📎 {}", a["filename"].as_str().unwrap_or("archivo")));
    }
    if content.is_empty() && m["embeds"].as_array().map_or(false, |e| !e.is_empty()) {
        extras.push("[embed]".to_string());
    }
    if m["sticker_items"].as_array().map_or(false, |e| !e.is_empty()) {
        extras.push("[sticker]".to_string());
    }
    let ty = m["type"].as_u64().unwrap_or(0);
    if ty != 0 && ty != 19 && ty != 20 && content.is_empty() {
        content = "(mensaje del sistema)".to_string();
    }
    let reply = if m["referenced_message"].is_object() {
        let r = &m["referenced_message"];
        Some(format!("{}: {}", display(&r["author"]), short(r["content"].as_str().unwrap_or(""))))
    } else {
        None
    };
    Some(Msg {
        id,
        channel,
        author_id: author["id"].as_str().unwrap_or("").to_string(),
        author: display(author),
        content,
        reply,
        extras,
    })
}

// ---------------------------------------------------------------- backend ---

fn on_gateway(ev: GatewayEvent, tx: &Sender<Evt>, ctx: &egui::Context) {
    match ev {
        GatewayEvent::Connecting => {
            let _ = tx.send(Evt::Status("Conectando…".into()));
        }
        GatewayEvent::Connected => {
            let _ = tx.send(Evt::Status("Conectado".into()));
        }
        GatewayEvent::Dispatch { name, data } => match name.as_str() {
            "READY" => match parse_ready(&data) {
                Some(acc) => {
                    let _ = tx.send(Evt::Ready(acc));
                }
                None => {
                    let _ = tx.send(Evt::Error("No pude leer los datos de la cuenta (READY).".into()));
                }
            },
            "MESSAGE_CREATE" => {
                if let Some(m) = parse_msg(&data) {
                    let _ = tx.send(Evt::New(m));
                }
            }
            "MESSAGE_UPDATE" => {
                if let (Some(id), Some(ch), Some(content)) =
                    (data["id"].as_str(), data["channel_id"].as_str(), data["content"].as_str())
                {
                    let _ = tx.send(Evt::Edited { channel: ch.to_string(), id: id.to_string(), content: content.to_string() });
                }
            }
            "MESSAGE_DELETE" => {
                if let (Some(id), Some(ch)) = (data["id"].as_str(), data["channel_id"].as_str()) {
                    let _ = tx.send(Evt::Deleted { channel: ch.to_string(), id: id.to_string() });
                }
            }
            _ => {}
        },
        GatewayEvent::TokenRefreshed(t) => {
            let _ = tx.send(Evt::Token(t));
        }
        GatewayEvent::Disconnected { reason } => {
            let _ = tx.send(Evt::Status(format!("Reconectando… ({reason})")));
        }
        GatewayEvent::AuthFailed => {
            let _ = tx.send(Evt::AuthFailed);
        }
        GatewayEvent::Fatal(e) => {
            let _ = tx.send(Evt::Error(format!("Discord cerró la conexión: {e}")));
        }
    }
    ctx.request_repaint();
}

fn spawn_backend(ctx: egui::Context) -> Backend {
    let (cmd_tx, mut cmd_rx) = unbounded_channel::<Cmd>();
    let (evt_tx, evt_rx) = channel::<Evt>();

    let spawned = std::thread::Builder::new().name("rustcord-net".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
            Ok(rt) => rt,
            Err(e) => {
                log::error!("tokio runtime: {e}");
                return;
            }
        };
        rt.block_on(async move {
            let mut http: Option<discord::Http> = None;
            let mut gw: Option<UnboundedSender<GatewayCommand>> = None;

            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    Cmd::Start(token) => {
                        if let Some(old) = gw.take() {
                            let _ = old.send(GatewayCommand::Shutdown);
                        }
                        http = Some(discord::Http::new(Some(token.clone())));
                        let (tx, rx) = unbounded_channel::<GatewayCommand>();
                        gw = Some(tx);
                        let evt = evt_tx.clone();
                        let ctx2 = ctx.clone();
                        let presence = gateway::presence_payload("online", None);
                        tokio::spawn(gateway::run(token, presence, rx, move |ev| on_gateway(ev, &evt, &ctx2)));
                    }
                    Cmd::Stop => {
                        if let Some(old) = gw.take() {
                            let _ = old.send(GatewayCommand::Shutdown);
                        }
                        http = None;
                    }
                    Cmd::Token(t) => {
                        if let Some(h) = http.take() {
                            http = Some(h.with_token(t));
                        }
                    }
                    Cmd::Subscribe(guild) => {
                        // Like the web client when you open a server: ask for its live events.
                        if let Some(tx) = &gw {
                            let payload = json!({
                                "op": 37,
                                "d": { "subscriptions": { guild: {
                                    "typing": true,
                                    "threads": true,
                                    "activities": true,
                                    "members": [],
                                    "member_updates": false,
                                    "channels": {},
                                    "thread_member_lists": []
                                } } }
                            });
                            let _ = tx.send(GatewayCommand::Send(payload));
                        }
                    }
                    Cmd::Load(channel) => {
                        if let Some(h) = http.clone() {
                            let tx = evt_tx.clone();
                            let ctx2 = ctx.clone();
                            tokio::spawn(async move {
                                let path = format!("/channels/{channel}/messages?limit=50");
                                match h.request(reqwest::Method::GET, &path, None).await {
                                    Ok(v) => {
                                        let mut msgs: Vec<Msg> = v.as_array().into_iter().flatten().filter_map(parse_msg).collect();
                                        msgs.reverse();
                                        let _ = tx.send(Evt::History { channel, msgs });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(Evt::LoadFailed { channel, error: format!("{e:#}") });
                                    }
                                }
                                ctx2.request_repaint();
                            });
                        }
                    }
                    Cmd::Send { channel, text } => {
                        if let Some(h) = http.clone() {
                            let tx = evt_tx.clone();
                            let ctx2 = ctx.clone();
                            tokio::spawn(async move {
                                let ms = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis() as u64)
                                    .unwrap_or(0);
                                let nonce = (ms.saturating_sub(1_420_070_400_000) << 22).to_string();
                                let body = json!({ "content": text, "nonce": nonce, "tts": false, "flags": 0 });
                                let path = format!("/channels/{channel}/messages");
                                if let Err(e) = h.request(reqwest::Method::POST, &path, Some(body)).await {
                                    let _ = tx.send(Evt::Error(format!("No se pudo enviar: {e:#}")));
                                }
                                ctx2.request_repaint();
                            });
                        }
                    }
                }
            }
        });
    });
    if let Err(e) = spawned {
        log::error!("net thread: {e}");
    }

    Backend { tx: cmd_tx, rx: evt_rx }
}

// ---------------------------------------------------------------- helpers ---

fn initials(name: &str) -> String {
    let mut out = String::new();
    for w in name.split_whitespace().take(2) {
        if let Some(c) = w.chars().find(|c| c.is_alphanumeric()) {
            out.extend(c.to_uppercase());
        }
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

fn color_for(name: &str) -> Color32 {
    const P: [Color32; 7] = [
        BLURPLE,
        Color32::from_rgb(0x3b, 0xa5, 0x5d),
        Color32::from_rgb(0xfa, 0xa6, 0x1a),
        Color32::from_rgb(0xed, 0x42, 0x45),
        Color32::from_rgb(0xeb, 0x45, 0x9e),
        Color32::from_rgb(0x1a, 0xbc, 0x9c),
        Color32::from_rgb(0x9b, 0x59, 0xb6),
    ];
    let h = name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    P[(h % 7) as usize]
}

/// "14:05", or "03/12 14:05" for older messages, in the phone's time zone.
fn fmt_time(id: &str) -> String {
    let ms = snowflake_ms(id);
    if ms == 0 {
        return String::new();
    }
    let secs = (ms / 1000) as libc::time_t;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&secs, &mut tm);
    }
    if now.saturating_sub(ms / 1000) > 20 * 3600 {
        format!("{:02}/{:02} {:02}:{:02}", tm.tm_mday, tm.tm_mon + 1, tm.tm_hour, tm.tm_min)
    } else {
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

/// Asks MainActivity (Java) to open the Discord login page in a WebView.
fn start_web_login(app: &AndroidApp) {
    let vm = match unsafe { jni::JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) } {
        Ok(vm) => vm,
        Err(e) => {
            log::error!("jni vm: {e}");
            return;
        }
    };
    let mut env = match vm.attach_current_thread() {
        Ok(env) => env,
        Err(e) => {
            log::error!("jni attach: {e}");
            return;
        }
    };
    let activity = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
    if let Err(e) = env.call_method(&activity, "startLogin", "()V", &[]) {
        log::error!("jni startLogin: {e}");
        let _ = env.exception_clear();
    }
}

fn apply_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG_CHAT;
    v.window_fill = BG_SIDE;
    v.extreme_bg_color = BG_INPUT;
    v.widgets.noninteractive.bg_fill = BG_SIDE;
    v.widgets.inactive.bg_fill = BG_INPUT;
    v.widgets.inactive.weak_bg_fill = BG_INPUT;
    v.selection.bg_fill = BLURPLE.linear_multiply(0.6);
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(14.0, 10.0);
    style.spacing.interact_size.y = 40.0;
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(16.0));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(16.0));
    style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.0));
    ctx.set_style(style);
}

fn rail_button(ui: &mut egui::Ui, label: &str, color: Color32, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    let painter = ui.painter();
    let rounding = if selected { 16.0 } else { 24.0 };
    painter.rect_filled(rect, rounding, if selected { BLURPLE } else { color });
    painter.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(16.0), Color32::WHITE);
    if selected {
        let pill = Rect::from_center_size(pos2(rect.left() - 8.0, rect.center().y), vec2(4.0, 32.0));
        painter.rect_filled(pill, 2.0, Color32::WHITE);
    }
    ui.add_space(6.0);
    resp
}

fn channel_row(ui: &mut egui::Ui, text: &str, selected: bool, avatar: Option<(String, Color32)>) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
    let painter = ui.painter_at(rect);
    if selected || resp.is_pointer_button_down_on() {
        painter.rect_filled(rect, 8.0, BG_SEL);
    }
    let mut x = rect.left() + 12.0;
    if let Some((ini, col)) = avatar {
        let c = pos2(x + 16.0, rect.center().y);
        painter.circle_filled(c, 16.0, col);
        painter.text(c, Align2::CENTER_CENTER, ini, FontId::proportional(13.0), Color32::WHITE);
        x += 44.0;
    }
    let color = if selected { Color32::WHITE } else { TEXT };
    painter.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, FontId::proportional(16.0), color);
    resp
}

fn draw_message(ui: &mut egui::Ui, m: &Msg, compact: bool) {
    if !compact {
        ui.add_space(10.0);
    }
    if let Some(r) = &m.reply {
        ui.horizontal(|ui| {
            ui.add_space(44.0);
            ui.add(egui::Label::new(RichText::new(format!("↩ {r}")).size(12.0).color(MUTED)).selectable(false));
        });
    }
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(36.0, if compact { 1.0 } else { 36.0 }), Sense::hover());
        if !compact {
            let c = rect.center();
            ui.painter().circle_filled(c, 18.0, color_for(&m.author));
            ui.painter().text(c, Align2::CENTER_CENTER, initials(&m.author), FontId::proportional(14.0), Color32::WHITE);
        }
        ui.add_space(4.0);
        ui.vertical(|ui| {
            if !compact {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&m.author).strong().color(Color32::WHITE)).selectable(false));
                    ui.add(egui::Label::new(RichText::new(fmt_time(&m.id)).size(11.0).color(MUTED)).selectable(false));
                });
            }
            if !m.content.is_empty() {
                ui.add(egui::Label::new(RichText::new(&m.content).color(TEXT)).selectable(false));
            }
            for e in &m.extras {
                ui.add(egui::Label::new(RichText::new(e).color(LINK)).selectable(false));
            }
        });
    });
}

// -------------------------------------------------------------------- app ---

struct RustCordApp {
    backend: Backend,
    data_dir: PathBuf,
    app: AndroidApp,
    token_input: String,
    status: String,
    error: Option<String>,
    logged_in: bool,
    account: Option<Arc<Account>>,
    guild_idx: Option<usize>,
    channel: Option<(String, String)>,
    messages: HashMap<String, Vec<Msg>>,
    loading: HashSet<String>,
    load_errors: HashMap<String, String>,
    subscribed: HashSet<String>,
    input: String,
    drawer: bool,
    swipe_start: Option<egui::Pos2>,
    swipe_last: Option<egui::Pos2>,
    last_token_poll: f64,
}

impl RustCordApp {
    fn new(cc: &eframe::CreationContext<'_>, data_dir: PathBuf, app: AndroidApp) -> Self {
        apply_style(&cc.egui_ctx);
        let backend = spawn_backend(cc.egui_ctx.clone());
        let mut me = Self {
            backend,
            data_dir,
            app,
            token_input: String::new(),
            status: String::new(),
            error: None,
            logged_in: false,
            account: None,
            guild_idx: None,
            channel: None,
            messages: HashMap::new(),
            loading: HashSet::new(),
            load_errors: HashMap::new(),
            subscribed: HashSet::new(),
            input: String::new(),
            drawer: false,
            swipe_start: None,
            swipe_last: None,
            last_token_poll: 0.0,
        };
        if let Some(t) = me.read_token() {
            me.start(t);
        }
        me
    }

    fn token_path(&self) -> PathBuf {
        self.data_dir.join("token")
    }

    fn read_token(&self) -> Option<String> {
        std::fs::read_to_string(self.token_path())
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn save_token(&self, token: &str) {
        if let Err(e) = std::fs::write(self.token_path(), token) {
            log::error!("saving the login: {e}");
        }
    }

    fn start(&mut self, token: String) {
        self.save_token(&token);
        self.logged_in = true;
        self.error = None;
        self.status = "Conectando…".into();
        let _ = self.backend.tx.send(Cmd::Start(token));
    }

    fn logout(&mut self) {
        let _ = self.backend.tx.send(Cmd::Stop);
        let _ = std::fs::remove_file(self.token_path());
        self.logged_in = false;
        self.account = None;
        self.guild_idx = None;
        self.channel = None;
        self.messages.clear();
        self.loading.clear();
        self.load_errors.clear();
        self.subscribed.clear();
        self.drawer = false;
        self.token_input.clear();
    }

    fn pump(&mut self) {
        while let Ok(ev) = self.backend.rx.try_recv() {
            match ev {
                Evt::Status(s) => self.status = s,
                Evt::Ready(acc) => {
                    self.status = "Conectado".into();
                    self.account = Some(Arc::new(acc));
                    if self.channel.is_none() {
                        self.drawer = true;
                    }
                }
                Evt::History { channel, msgs } => {
                    self.loading.remove(&channel);
                    self.load_errors.remove(&channel);
                    self.messages.insert(channel, msgs);
                }
                Evt::LoadFailed { channel, error } => {
                    self.loading.remove(&channel);
                    self.load_errors.insert(channel, error);
                }
                Evt::New(m) => {
                    if let Some(list) = self.messages.get_mut(&m.channel) {
                        if !list.iter().any(|x| x.id == m.id) {
                            list.push(m);
                            if list.len() > 400 {
                                list.remove(0);
                            }
                        }
                    }
                }
                Evt::Edited { channel, id, content } => {
                    if let Some(list) = self.messages.get_mut(&channel) {
                        if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                            m.content = content;
                        }
                    }
                }
                Evt::Deleted { channel, id } => {
                    if let Some(list) = self.messages.get_mut(&channel) {
                        list.retain(|m| m.id != id);
                    }
                }
                Evt::Token(t) => {
                    self.save_token(&t);
                    let _ = self.backend.tx.send(Cmd::Token(t));
                }
                Evt::AuthFailed => {
                    self.logout();
                    self.error = Some("Discord rechazó el token. Inicia sesión de nuevo.".into());
                }
                Evt::Error(e) => self.error = Some(e),
            }
        }
    }

    fn open_channel(&mut self, id: String, title: String, guild: Option<String>) {
        self.channel = Some((id.clone(), title));
        self.drawer = false;
        if let Some(g) = guild {
            if self.subscribed.insert(g.clone()) {
                let _ = self.backend.tx.send(Cmd::Subscribe(g));
            }
        }
        if !self.messages.contains_key(&id) && !self.loading.contains(&id) {
            self.loading.insert(id.clone());
            let _ = self.backend.tx.send(Cmd::Load(id));
        }
    }

    fn send_current(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        if let Some((cid, _)) = &self.channel {
            let _ = self.backend.tx.send(Cmd::Send { channel: cid.clone(), text });
            self.input.clear();
        }
    }

    /// Swipe right from the left edge opens the drawer; swipe left closes it.
    fn gestures(&mut self, ctx: &egui::Context) {
        let (pressed, down, released, pos) = ctx.input(|i| {
            (i.pointer.any_pressed(), i.pointer.primary_down(), i.pointer.any_released(), i.pointer.latest_pos())
        });
        if pressed {
            self.swipe_start = pos;
            self.swipe_last = pos;
        } else if down {
            if let Some(p) = pos {
                self.swipe_last = Some(p);
            }
        }
        if released {
            if let (Some(s), Some(e)) = (self.swipe_start.take(), self.swipe_last.take()) {
                let d = e - s;
                if d.x.abs() > 90.0 && d.x.abs() > d.y.abs() * 1.6 {
                    if d.x > 0.0 && s.x < 48.0 && !self.drawer {
                        self.drawer = true;
                    } else if d.x < 0.0 && self.drawer {
                        self.drawer = false;
                    }
                }
            }
        }
    }

    // ---- screens

    fn login_ui(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if now - self.last_token_poll > 1.0 {
            self.last_token_poll = now;
            // The login page (LoginActivity) leaves the token in a file.
            if let Some(t) = self.read_token() {
                self.start(t);
                return;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(1000));

        let frame = egui::Frame::none().fill(BG_RAIL).inner_margin(egui::Margin::same(24.0));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(48.0);
                    ui.label(RichText::new("RustCord").size(38.0).strong().color(Color32::WHITE));
                    ui.label(RichText::new("Cliente nativo de Discord para Android").color(MUTED));
                    ui.add_space(32.0);

                    let w = ui.available_width().min(420.0);
                    let login = egui::Button::new(RichText::new("Iniciar sesión con Discord").size(17.0).color(Color32::WHITE))
                        .fill(BLURPLE)
                        .rounding(8.0);
                    if ui.add_sized([w, 50.0], login).clicked() {
                        start_web_login(&self.app);
                    }

                    ui.add_space(24.0);
                    ui.label(RichText::new("o pega un token").size(13.0).color(MUTED));
                    ui.add_space(4.0);
                    ui.add_sized(
                        [w, 44.0],
                        egui::TextEdit::singleline(&mut self.token_input).password(true).hint_text("Token de la cuenta"),
                    );
                    ui.add_space(8.0);
                    if ui.add_sized([w, 44.0], egui::Button::new("Entrar con el token")).clicked() {
                        let t = self.token_input.trim().to_string();
                        if t.len() >= 16 {
                            self.token_input.clear();
                            self.start(t);
                        } else {
                            self.error = Some("Ese token no parece válido.".into());
                        }
                    }

                    if let Some(e) = &self.error {
                        ui.add_space(16.0);
                        ui.label(RichText::new(e).color(Color32::from_rgb(0xf2, 0x3f, 0x42)));
                    }

                    ui.add_space(28.0);
                    ui.label(
                        RichText::new(
                            "RustCord no es de Discord ni está respaldado por Discord. Los clientes de terceros van \
                             contra sus Términos de Servicio y tu cuenta podría ser marcada: úsalo bajo tu propio \
                             riesgo. Tu sesión se guarda solo en el almacenamiento privado de esta app y solo se \
                             envía a discord.com.",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                });
            });
        });
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::none().fill(BG_SIDE).inner_margin(egui::Margin::symmetric(8.0, 6.0));
        egui::TopBottomPanel::top("top").frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
                let c = rect.center();
                for dy in [-7.0f32, 0.0, 7.0] {
                    let r = Rect::from_center_size(pos2(c.x, c.y + dy), vec2(20.0, 2.5));
                    ui.painter().rect_filled(r, 1.0, TEXT);
                }
                if resp.clicked() {
                    self.drawer = true;
                }
                let title = match &self.channel {
                    Some((_, t)) => t.clone(),
                    None => "RustCord".to_string(),
                };
                ui.label(RichText::new(title).strong().size(18.0).color(Color32::WHITE));
                if !self.status.is_empty() && self.status != "Conectado" {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(&self.status).size(12.0).color(MUTED));
                    });
                }
            });
        });
    }

    fn input_bar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::none().fill(BG_CHAT).inner_margin(egui::Margin::symmetric(8.0, 8.0));
        let mut send = false;
        egui::TopBottomPanel::bottom("input").frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 56.0).max(80.0);
                let resp = ui.add(
                    egui::TextEdit::multiline(&mut self.input)
                        .desired_rows(1)
                        .desired_width(w)
                        .hint_text("Enviar mensaje")
                        .text_color(TEXT),
                );
                let (rect, b) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
                let c = rect.center();
                ui.painter().circle_filled(c, 22.0, BLURPLE);
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![pos2(c.x - 7.0, c.y - 9.0), pos2(c.x + 10.0, c.y), pos2(c.x - 7.0, c.y + 9.0)],
                    Color32::WHITE,
                    egui::Stroke::NONE,
                ));
                if b.clicked() {
                    send = true;
                    resp.request_focus();
                }
            });
        });
        if send {
            self.send_current();
        }
    }

    fn messages_ui(&mut self, ui: &mut egui::Ui) {
        let Some((cid, _)) = self.channel.clone() else {
            ui.vertical_centered(|ui| {
                ui.add_space(120.0);
                ui.label(RichText::new("Elige un canal").size(22.0).strong().color(Color32::WHITE));
                ui.label(RichText::new("Abre el menú o desliza desde el borde izquierdo").color(MUTED));
                ui.add_space(16.0);
                if ui.add(egui::Button::new("Abrir menú").fill(BLURPLE)).clicked() {
                    self.drawer = true;
                }
            });
            return;
        };

        if let Some(err) = self.load_errors.get(&cid).cloned() {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.label(RichText::new("No se pudo cargar el canal").size(18.0).strong().color(Color32::WHITE));
                ui.label(RichText::new(err).size(13.0).color(MUTED));
                ui.add_space(12.0);
                if ui.button("Reintentar").clicked() {
                    self.load_errors.remove(&cid);
                    self.loading.insert(cid.clone());
                    let _ = self.backend.tx.send(Cmd::Load(cid.clone()));
                }
            });
            return;
        }

        if self.loading.contains(&cid) {
            ui.vertical_centered(|ui| {
                ui.add_space(100.0);
                ui.spinner();
            });
            return;
        }

        let empty: Vec<Msg> = Vec::new();
        let list = self.messages.get(&cid).unwrap_or(&empty);
        let start = list.len().saturating_sub(150);
        let visible = &list[start..];
        ui.push_id(&cid, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                ui.add_space(8.0);
                let mut prev: Option<&Msg> = None;
                for m in visible {
                    let compact = prev.map_or(false, |p| {
                        p.author_id == m.author_id
                            && m.reply.is_none()
                            && snowflake_ms(&m.id).saturating_sub(snowflake_ms(&p.id)) < 7 * 60 * 1000
                    });
                    draw_message(ui, m, compact);
                    prev = Some(m);
                }
                ui.add_space(8.0);
            });
        });
    }

    fn drawer_ui(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let w = (screen.width() * 0.88).min(380.0);
        let h = screen.height();
        let acc = self.account.clone();
        let mut close = false;
        let mut logout = false;
        let mut pick_guild: Option<Option<usize>> = None;
        let mut open: Option<(String, String, Option<String>)> = None;

        egui::Area::new(egui::Id::new("scrim"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(150));
                if resp.clicked() {
                    close = true;
                }
            });

        egui::Area::new(egui::Id::new("drawer"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (full, _) = ui.allocate_exact_size(vec2(w, h), Sense::click());
                let painter = ui.painter().clone();
                painter.rect_filled(full, 0.0, BG_SIDE);
                let rail = Rect::from_min_size(full.min, vec2(RAIL_W, h));
                painter.rect_filled(rail, 0.0, BG_RAIL);

                // Server rail.
                let rail_inner = Rect::from_min_size(rail.min + vec2(10.0, 10.0), vec2(RAIL_W - 20.0, h - 20.0));
                ui.allocate_ui_at_rect(rail_inner, |ui| {
                    ui.push_id("rail", |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    if rail_button(ui, "DM", BLURPLE, self.guild_idx.is_none()).clicked() {
                                        pick_guild = Some(None);
                                    }
                                    if let Some(acc) = &acc {
                                        for (i, g) in acc.guilds.iter().enumerate() {
                                            let sel = self.guild_idx == Some(i);
                                            if rail_button(ui, &initials(&g.name), color_for(&g.name), sel).clicked() {
                                                pick_guild = Some(Some(i));
                                            }
                                        }
                                    }
                                });
                            });
                    });
                });

                // Channel list.
                let list = Rect::from_min_max(pos2(rail.max.x + 12.0, full.min.y + 12.0), pos2(full.max.x - 12.0, full.max.y - 12.0));
                ui.allocate_ui_at_rect(list, |ui| {
                    let header = match (&acc, self.guild_idx) {
                        (Some(a), Some(i)) => a.guilds.get(i).map(|g| g.name.clone()).unwrap_or_default(),
                        (Some(_), None) => "Mensajes directos".to_string(),
                        _ => "Conectando…".to_string(),
                    };
                    ui.label(RichText::new(header).strong().size(19.0).color(Color32::WHITE));
                    ui.add_space(6.0);
                    ui.push_id("channels", |ui| {
                        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((list.height() - 120.0).max(60.0)).show(ui, |ui| {
                            let Some(acc) = &acc else { return };
                            match self.guild_idx.and_then(|i| acc.guilds.get(i)) {
                                Some(g) => {
                                    for s in &g.sections {
                                        if let Some(t) = &s.title {
                                            ui.add_space(10.0);
                                            ui.label(RichText::new(t.to_uppercase()).size(12.0).strong().color(MUTED));
                                        }
                                        for c in &s.chans {
                                            let sel = self.channel.as_ref().map_or(false, |(id, _)| id == &c.id);
                                            let title = format!("# {}", c.name);
                                            if channel_row(ui, &title, sel, None).clicked() {
                                                open = Some((c.id.clone(), title, Some(g.id.clone())));
                                            }
                                        }
                                    }
                                }
                                None => {
                                    for d in &acc.dms {
                                        let sel = self.channel.as_ref().map_or(false, |(id, _)| id == &d.id);
                                        let av = Some((initials(&d.name), color_for(&d.name)));
                                        if channel_row(ui, &d.name, sel, av).clicked() {
                                            open = Some((d.id.clone(), d.name.clone(), None));
                                        }
                                    }
                                }
                            }
                        });
                    });

                    ui.add_space(8.0);
                    if let Some(a) = &acc {
                        ui.label(RichText::new(format!("Sesión: {}", a.me_name)).size(13.0).color(MUTED));
                    }
                    if ui.add(egui::Button::new(RichText::new("Cerrar sesión").color(Color32::from_rgb(0xf2, 0x3f, 0x42)))).clicked() {
                        logout = true;
                    }
                });
            });

        if let Some(g) = pick_guild {
            self.guild_idx = g;
        }
        if let Some((id, title, guild)) = open {
            self.open_channel(id, title, guild);
        }
        if logout {
            self.logout();
        }
        if close {
            self.drawer = false;
        }
    }

    fn main_ui(&mut self, ctx: &egui::Context) {
        self.top_bar(ctx);
        if self.channel.is_some() {
            self.input_bar(ctx);
        }
        if let Some(e) = self.error.clone() {
            let frame = egui::Frame::none().fill(Color32::from_rgb(0x5c, 0x22, 0x24)).inner_margin(egui::Margin::symmetric(12.0, 8.0));
            egui::TopBottomPanel::top("error").frame(frame).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(e).size(13.0).color(Color32::WHITE));
                    if ui.small_button("OK").clicked() {
                        self.error = None;
                    }
                });
            });
        }
        egui::CentralPanel::default().frame(egui::Frame::none().fill(BG_CHAT)).show(ctx, |ui| {
            self.messages_ui(ui);
        });
        if self.drawer {
            self.drawer_ui(ctx);
        }
    }
}

impl eframe::App for RustCordApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump();
        if !self.logged_in {
            self.login_ui(ctx);
            return;
        }
        self.gestures(ctx);
        self.main_ui(ctx);
    }
}

// ------------------------------------------------------------------ entry ---

#[no_mangle]
fn android_main(app: AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("rustcord"));
    // rustls needs a crypto provider chosen once per process.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let data_dir = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
    let options = eframe::NativeOptions { android_app: Some(app.clone()), ..Default::default() };
    let result = eframe::run_native(
        "RustCord",
        options,
        Box::new(move |cc| Ok(Box::new(RustCordApp::new(cc, data_dir, app)))),
    );
    if let Err(e) = result {
        log::error!("RustCord stopped: {e}");
    }
}
