// Pi Monitor (Tauri) : le coeur (interrogation du Pi, alertes, journal, icone de barre) tourne en Rust.
// Les fenetres sont detruites a la fermeture : en arriere-plan, il ne reste que ce processus (quelques Mo).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_global_shortcut::{Code, Modifiers, ShortcutState};
use tauri_plugin_notification::NotificationExt;

const BRIDGE: &str = include_str!("bridge.js");
const SEED: &str = include_str!("../../desktop/default-config.json");
// Toutes les fenetres partagent ces options (sinon WebView2 cree un environnement par fenetre) :
// un seul processus de rendu et pas de processus GPU, la ou part l'essentiel de la memoire.
const WV_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu --renderer-process-limit=1";
const KINDS: [(&str, f64, f64, &str); 3] = [("gauges", 380., 350., "Jauges"), ("bar", 520., 76., "Barre"), ("temp", 250., 290., "Température")];

fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
// 52.0 -> "52", comme l'affichage JS
fn num(v: &Value) -> String { match v.as_f64() { Some(f) if f.fract() == 0.0 => format!("{}", f as i64), Some(f) => format!("{f}"), None => "?".into() } }

fn defaults() -> Value {
    json!({ "th": {"t_warn":70,"t_bad":80,"t_ram":85,"t_disk":90,"t_cpu":90,"price":0.25},
            "notif": true, "autostart": false, "theme": "auto", "range": "1h",
            "widgets": {"open": [], "opacity": 0.96, "onTop": true, "pos": {}}, "conn": null })
}

// Fusion d'un niveau comme Core.set en JS : les objets sont completes, le reste remplace ("conn" toujours remplace).
fn merge(s: &mut Value, patch: &Value) {
    let Some(p) = patch.as_object() else { return };
    for (k, v) in p {
        match (s.get_mut(k), v) {
            (Some(Value::Object(cur)), Value::Object(new)) if k != "conn" => { for (a, b) in new { cur.insert(a.clone(), b.clone()); } }
            _ => { s[k] = v.clone(); }
        }
    }
}

struct Core {
    dir: PathBuf, s: Value, seed: Value, log: Vec<Value>,
    active: HashMap<String, u64>, cpu_high: u32, failures: u32,
    route: Option<(String, String)>,
    connected: bool, status: &'static str, route_name: Value, lat: u64, now: Value, hist: Value, alerts: Vec<Value>,
    dirty_s: bool, dirty_log: bool,
}

impl Core {
    fn load(dir: PathBuf) -> Self {
        let read = |n: &str| std::fs::read_to_string(dir.join(format!("{n}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let mut s = defaults();
        if let Some(saved) = read("settings") { merge(&mut s, &saved); }
        let log = read("alert-log").and_then(|v| v.as_array().cloned()).unwrap_or_default();
        Core { s, log, seed: serde_json::from_str(SEED).unwrap_or(Value::Null), dir,
               active: HashMap::new(), cpu_high: 0, failures: 0, route: None,
               connected: false, status: "connecting", route_name: Value::Null, lat: 0, now: Value::Null, hist: Value::Null,
               alerts: vec![], dirty_s: false, dirty_log: false }
    }
    fn conn(&self) -> Value { if self.s["conn"].is_object() { self.s["conn"].clone() } else { self.seed.clone() } }
    fn flush(&mut self) {
        let _ = std::fs::create_dir_all(&self.dir);
        if self.dirty_s { self.dirty_s = false; let _ = std::fs::write(self.dir.join("settings.json"), serde_json::to_string_pretty(&self.s).unwrap_or_default()); }
        if self.dirty_log { self.dirty_log = false; self.log.truncate(200); let _ = std::fs::write(self.dir.join("alert-log.json"), Value::Array(self.log.clone()).to_string()); }
    }
    fn level(&self) -> &'static str {
        if !self.connected { "off" } else if self.alerts.iter().any(|a| a["lv"] == "bad") { "bad" } else if !self.alerts.is_empty() { "warn" } else { "ok" }
    }
    fn public(&self) -> Value {
        json!({ "connected": self.connected, "status": self.status, "route": self.route_name, "lat": self.lat,
                "now": self.now, "hist": self.hist, "alerts": self.alerts, "log": &self.log[..self.log.len().min(60)],
                "level": self.level(), "settings": self.s, "conn": self.conn() })
    }
    fn compute(&mut self) -> Vec<Value> {
        let mut a = vec![];
        let mut add = |k: String, lv: &str, m: String| a.push(json!({"k": k, "lv": lv, "m": m}));
        let n = if self.connected { self.now.clone() } else { Value::Null };
        if n.is_object() {
            let th = &self.s["th"];
            let f = |v: &Value| v.as_f64().unwrap_or(f64::MAX);
            let t = &n["temp"];
            if let Some(tv) = t.as_f64() {
                if tv >= f(&th["t_bad"]) { add("temp".into(), "bad", format!("Température critique : {} °C", num(t))); }
                else if tv >= f(&th["t_warn"]) { add("temp".into(), "warn", format!("Température élevée : {} °C", num(t))); }
            }
            let tr = &n["throttle"];
            let on = |k: &str| tr[k].as_bool().unwrap_or(false);
            if on("undervolt_now") { add("uv".into(), "bad", "Sous-tension en cours : alimentation insuffisante".into()); }
            else if on("undervolt_past") { add("uvp".into(), "warn", "Sous-tension détectée depuis le démarrage (vérifier le chargeur)".into()); }
            if on("throttled_now") || on("freq_capped_now") { add("thr".into(), "bad", "Le processeur est bridé (chaleur ou alimentation)".into()); }
            else if on("throttled_past") { add("thrp".into(), "warn", "Le processeur a été bridé depuis le démarrage".into()); }
            if n["mem"]["pct"].as_f64().unwrap_or(0.) >= f(&th["t_ram"]) { add("ram".into(), "warn", format!("RAM presque pleine : {} %", num(&n["mem"]["pct"]))); }
            self.cpu_high = if n["cpu"]["pct"].as_f64().unwrap_or(0.) >= f(&th["t_cpu"]) { self.cpu_high + 1 } else { 0 };
            if self.cpu_high >= 30 { add("cpu".into(), "warn", format!("CPU saturé depuis plus d'une minute : {} %", num(&n["cpu"]["pct"]))); }
            for d in n["disks"].as_array().into_iter().flatten() {
                if d["pct"].as_f64().unwrap_or(0.) >= f(&th["t_disk"]) { add(format!("d{}", d["name"].as_str().unwrap_or("")), "warn", format!("{} presque plein : {} %", d["name"].as_str().unwrap_or(""), num(&d["pct"]))); }
            }
            for s in n["services"].as_array().into_iter().flatten() {
                if s["ok"] != true { let name = s["name"].as_str().unwrap_or(""); add(format!("s{name}"), "bad", format!("Service arrêté : {name} ({})", s["state"].as_str().unwrap_or("?"))); }
            }
        }
        if self.failures >= 3 {
            add("off".into(), "bad", if self.status == "auth" { "Jeton refusé par le Pi".into() } else { "Le Pi ne répond plus (réseau local et Tailscale)".into() });
        }
        a
    }
    /// Recalcule les alertes, tient le journal ; renvoie celles a notifier.
    fn recompute(&mut self) -> Vec<Value> {
        let list = self.compute();
        let (now, mut notify) = (now_ms(), vec![]);
        for x in &list {
            let k = x["k"].as_str().unwrap_or("").to_string();
            match self.active.get(&k).copied() {
                None => {
                    self.active.insert(k.clone(), now);
                    self.log.insert(0, json!({"k": k, "lv": x["lv"], "m": x["m"], "t0": now, "t1": null}));
                    notify.push(x.clone());
                }
                Some(last) if now - last > 600_000 => { self.active.insert(k, now); notify.push(x.clone()); }
                _ => {}
            }
        }
        let keys: Vec<String> = self.active.keys().cloned().collect();
        for k in keys {
            if !list.iter().any(|x| x["k"] == k.as_str()) {
                if let Some(e) = self.log.iter_mut().find(|l| l["k"] == k.as_str() && l["t1"].is_null()) { e["t1"] = json!(now); }
                self.active.remove(&k);
            }
        }
        self.dirty_log = true;
        self.alerts = list;
        notify
    }
}

type Shared = Arc<Mutex<Core>>;
enum Wake { Tick, Hist }

struct Net { agent: ureq::Agent }
impl Net {
    fn new() -> Self {
        let mut b = ureq::AgentBuilder::new();
        if let Ok(tls) = native_tls::TlsConnector::new() { b = b.tls_connector(Arc::new(tls)); }
        Net { agent: b.build() }
    }
    fn get(&self, url: &str, token: &str, ms: u64) -> Result<String, u16> {
        match self.agent.get(url).set("Authorization", &format!("Bearer {token}")).timeout(Duration::from_millis(ms)).call() {
            Ok(r) => r.into_string().map_err(|_| 0),
            Err(ureq::Error::Status(c, _)) => Err(c),
            Err(_) => Err(0),
        }
    }
}

fn emit_state(app: &AppHandle, core: &Core) {
    if !app.webview_windows().is_empty() { let _ = app.emit("state", core.public()); }
}

fn notify(app: &AppHandle, list: Vec<Value>, enabled: bool) {
    if !enabled { return; }
    for a in list {
        let title = if a["lv"] == "bad" { "Raspberry Pi : problème" } else { "Raspberry Pi : à surveiller" };
        let _ = app.notification().builder().title(title).body(a["m"].as_str().unwrap_or("")).show();
    }
}

/// Boucle de fond : interroge le Pi toutes les 2 s, l'historique chaque minute ou sur demande.
fn poller(app: AppHandle, core: Shared, wake: std::sync::mpsc::Receiver<Wake>) {
    let net = Net::new();
    let mut last_hist = Instant::now() - Duration::from_secs(3600);
    let mut want_hist = false;
    let mut level = String::new();
    loop {
        let (conn, route) = { let c = core.lock().unwrap(); (c.conn(), c.route.clone()) };
        let token = conn["token"].as_str().unwrap_or("").to_string();
        let route = route.or_else(|| conn["routes"].as_array().into_iter().flatten().find_map(|r| {
            let url = r["url"].as_str()?.trim_end_matches('/').to_string();
            net.get(&format!("{url}/api/health"), &token, 5000).ok().map(|_| (r["name"].as_str().unwrap_or("Pi").to_string(), url))
        }));
        let t0 = Instant::now();
        let res = match &route { Some((_, url)) => net.get(&format!("{url}/api/now"), &token, 10_000), None => Err(0) };
        let lat = t0.elapsed().as_millis() as u64;

        let (alerts, notif) = {
            let mut c = core.lock().unwrap();
            let mut out = None;
            match res.as_deref().ok().and_then(|t| serde_json::from_str::<Value>(t).ok()) {
                Some(now) => {
                    if c.now.is_null() { want_hist = true; }
                    c.failures = 0; c.connected = true; c.status = "ok"; c.lat = lat; c.now = now;
                    c.route_name = json!(route.as_ref().map(|r| r.0.clone())); c.route = route.clone();
                    out = Some(c.recompute());
                }
                None => {
                    if res == Err(401) { c.status = "auth"; }
                    c.failures += 1;
                    if !(c.failures < 3 && !c.now.is_null() && c.status != "auth") { // tolere 2 rates (Wi-Fi instable)
                        c.route = None; c.connected = false;
                        if c.status != "auth" { c.status = "down"; }
                        out = Some(c.recompute());
                    }
                }
            }
            if out.is_some() { emit_state(&app, &c); }
            c.flush();
            (out.unwrap_or_default(), c.s["notif"] == true)
        };
        notify(&app, alerts, notif);
        update_tray(&app, &core, &mut level);

        if want_hist || last_hist.elapsed() >= Duration::from_secs(60) {
            want_hist = false; last_hist = Instant::now();
            let (url, rng) = { let c = core.lock().unwrap(); (c.route.as_ref().map(|r| r.1.clone()), c.s["range"].as_str().unwrap_or("1h").to_string()) };
            if let Some(url) = url {
                if let Some(mut h) = net.get(&format!("{url}/api/history?range={rng}"), &token, 8000).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                    h["range"] = json!(rng);
                    let mut c = core.lock().unwrap(); c.hist = h; emit_state(&app, &c);
                }
            }
        }
        match wake.recv_timeout(Duration::from_secs(2)) {
            Ok(Wake::Hist) => want_hist = true,
            Ok(Wake::Tick) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/* ---------- icone de barre ---------- */
fn tray_image(level: &str) -> Image<'static> {
    let (r, g, b) = match level { "ok" => (52, 211, 153), "warn" => (251, 191, 36), "bad" => (248, 113, 113), _ => (132, 147, 167) };
    const S: usize = 32;
    let c = (S as f64 - 1.) / 2.;
    let mut px = vec![0u8; S * S * 4];
    for y in 0..S { for x in 0..S {
        let d = ((x as f64 - c).powi(2) + (y as f64 - c).powi(2)).sqrt();
        let a = if d <= 14. { 255 } else if d <= 15. { (255. * (15. - d)) as u8 } else { 0 };
        let col = if d <= 6.5 { (255, 255, 255) } else if d > 9. && d <= 11. { (11, 15, 20) } else { (r, g, b) };
        px[(y * S + x) * 4..][..4].copy_from_slice(&[col.0, col.1, col.2, a]);
    }}
    Image::new_owned(px, S as u32, S as u32)
}

fn update_tray(app: &AppHandle, core: &Shared, last: &mut String) {
    let Some(tray) = app.tray_by_id("main") else { return };
    let (lv, tip) = {
        let c = core.lock().unwrap();
        let n = &c.now;
        let tip = if c.connected && n.is_object() {
            format!("Raspberry Pi : {} °C · CPU {:.0} % · RAM {:.0} % · {} W", num(&n["temp"]), n["cpu"]["pct"].as_f64().unwrap_or(0.), n["mem"]["pct"].as_f64().unwrap_or(0.), num(&n["power"]["watts_est"]))
        } else { "Raspberry Pi : injoignable".into() };
        (c.level().to_string(), tip)
    };
    if lv != *last { let _ = tray.set_icon(Some(tray_image(&lv))); *last = lv; }
    let _ = tray.set_tooltip(Some(tip));
}

fn build_menu(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("main") else { return };
    let s = app.state::<Shared>().lock().unwrap().s.clone();
    let m = (|| -> tauri::Result<Menu<_>> {
        let sub = Submenu::with_id(app, "wsub", "Widgets", true)?;
        for (k, _, _, label) in KINDS { sub.append(&CheckMenuItem::with_id(app, format!("w:{k}"), label, true, app.get_webview_window(&format!("w-{k}")).is_some(), None::<&str>)?)?; }
        Menu::with_items(app, &[
            &MenuItem::with_id(app, "open", "Ouvrir Pi Monitor", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?, &sub,
            &CheckMenuItem::with_id(app, "ontop", "Widgets au premier plan", true, s["widgets"]["onTop"] == true, None::<&str>)?,
            &CheckMenuItem::with_id(app, "notif", "Notifications", true, s["notif"] == true, None::<&str>)?,
            &CheckMenuItem::with_id(app, "autostart", "Démarrer avec Windows", true, s["autostart"] == true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "Quitter", true, None::<&str>)?,
        ])
    })();
    if let Ok(m) = m { let _ = tray.set_menu(Some(m)); }
}

/* ---------- fenetres ---------- */
fn show_main(app: &AppHandle, view: Option<&str>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize(); let _ = w.show(); let _ = w.set_focus();
        if let Some(v) = view { let _ = app.emit_to("main", "go", v); }
        return;
    }
    let url = view.map_or("index.html".to_string(), |v| format!("index.html?v={v}"));
    let _ = WebviewWindowBuilder::new(app, "main", WebviewUrl::App(url.into()))
        .title("Pi Monitor").inner_size(1280., 860.).min_inner_size(860., 600.)
        .background_color(tauri::window::Color(8, 11, 16, 255)).theme(Some(tauri::Theme::Dark))
        .initialization_script(BRIDGE).additional_browser_args(WV_ARGS).center().build();
}
// Fermer = detruire la WebView (pas de fenetre cachee qui garde 150 Mo comme Electron).
fn toggle_main(app: &AppHandle) {
    match app.get_webview_window("main") {
        Some(w) if w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) => { let _ = w.close(); }
        _ => show_main(app, None),
    }
}

fn open_widgets_list(app: &AppHandle, core: &Shared) {
    let open: Vec<&str> = KINDS.iter().map(|k| k.0).filter(|k| app.get_webview_window(&format!("w-{k}")).is_some()).collect();
    let mut c = core.lock().unwrap();
    c.s["widgets"]["open"] = json!(open); c.dirty_s = true; emit_state(app, &c);
}

fn open_widget(app: &AppHandle, kind: &str) {
    let Some(&(_, w, h, _)) = KINDS.iter().find(|k| k.0 == kind) else { return };
    let label = format!("w-{kind}");
    if let Some(win) = app.get_webview_window(&label) { let _ = win.show(); return; }
    let core = app.state::<Shared>().inner().clone();
    let (pos, on_top) = { let c = core.lock().unwrap(); (c.s["widgets"]["pos"][kind].clone(), c.s["widgets"]["onTop"] == true) };
    let (mw, mh) = app.primary_monitor().ok().flatten().map(|m| { let s = m.scale_factor(); (m.size().width as f64 / s, m.size().height as f64 / s) }).unwrap_or((1920., 1080.));
    let n = app.webview_windows().keys().filter(|l| l.starts_with("w-")).count() as f64;
    let (x, y) = match (pos["x"].as_f64(), pos["y"].as_f64()) {
        // position sauvee mais gardee dans l'ecran (l'ecran ou l'echelle a pu changer)
        (Some(x), Some(y)) => (x.clamp(0., (mw - w).max(0.)), y.clamp(0., (mh - h).max(0.))),
        _ => (mw - w - 24., 24. + n * 40.),
    };
    let built = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(format!("widget.html?kind={kind}").into()))
        .title("Pi Widget").inner_size(w, h).position(x, y)
        .decorations(false).transparent(true).shadow(false).resizable(false).skip_taskbar(true)
        .always_on_top(on_top).focused(false).initialization_script(BRIDGE).additional_browser_args(WV_ARGS).build();
    let Ok(win) = built else { return };
    let (app2, kind2, win2) = (app.clone(), kind.to_string(), win.clone());
    win.on_window_event(move |e| match e {
        WindowEvent::Moved(p) => {
            let s = win2.scale_factor().unwrap_or(1.);
            let mut c = core.lock().unwrap();
            c.s["widgets"]["pos"][&kind2] = json!({"x": (p.x as f64 / s).round(), "y": (p.y as f64 / s).round()}); c.dirty_s = true;
        }
        WindowEvent::Destroyed => { open_widgets_list(&app2, &core); build_menu(&app2); }
        _ => {}
    });
    open_widgets_list(app, app.state::<Shared>().inner());
    build_menu(app);
}
fn close_widget(app: &AppHandle, kind: &str) { if let Some(w) = app.get_webview_window(&format!("w-{kind}")) { let _ = w.close(); } }
fn toggle_widget(app: &AppHandle, kind: &str) {
    if app.get_webview_window(&format!("w-{kind}")).is_some() { close_widget(app, kind) } else { open_widget(app, kind) }
}
fn apply_widget_prefs(app: &AppHandle) {
    let on_top = app.state::<Shared>().lock().unwrap().s["widgets"]["onTop"] == true;
    for (l, w) in app.webview_windows() { if l.starts_with("w-") { let _ = w.set_always_on_top(on_top); } }
}

/// Applique un reglage partiel et ses effets (meme contrat que pi.set dans Electron).
fn apply_set(app: &AppHandle, patch: Value) -> Value {
    let core = app.state::<Shared>();
    let out = {
        let mut c = core.lock().unwrap();
        merge(&mut c.s, &patch); c.dirty_s = true;
        if patch.get("th").is_some() || patch.get("conn").is_some() { c.route = None; let _ = c.recompute(); }
        c.flush(); emit_state(app, &c); c.public()
    };
    if let Some(on) = patch.get("autostart").and_then(Value::as_bool) {
        let al = app.autolaunch();
        let _ = if on { al.enable() } else { al.disable() };
    }
    if patch.get("range").is_some() { let _ = app.state::<Sender<Wake>>().send(Wake::Hist); }
    if patch.get("conn").is_some() { let _ = app.state::<Sender<Wake>>().send(Wake::Tick); }
    apply_widget_prefs(app);
    build_menu(app);
    out
}

/* ---------- commandes appelees par l'interface (window.pi) ---------- */
#[tauri::command] fn state(core: tauri::State<Shared>) -> Value { core.lock().unwrap().public() }
#[tauri::command] fn set(app: AppHandle, patch: Value) -> Value { apply_set(&app, patch) }
#[tauri::command] fn widget(app: AppHandle, action: String, kind: String) {
    match action.as_str() { "open" => open_widget(&app, &kind), "close" => close_widget(&app, &kind), _ => toggle_widget(&app, &kind) }
}
#[tauri::command] fn open_main(app: AppHandle, view: Option<String>) { show_main(&app, view.as_deref()) }
#[tauri::command] fn clear_log(app: AppHandle, core: tauri::State<Shared>) {
    let mut c = core.lock().unwrap(); c.log.retain(|l| l["t1"].is_null()); c.dirty_log = true; c.flush(); emit_state(&app, &c);
}
#[tauri::command] fn test_notif(app: AppHandle) { let _ = app.notification().builder().title("Pi Monitor").body("Les notifications fonctionnent.").show(); }
#[tauri::command] fn refresh(wake: tauri::State<Sender<Wake>>) { let _ = wake.send(Wake::Hist); }
#[tauri::command] fn menu(app: AppHandle, window: tauri::Window, kind: String) {
    let s = app.state::<Shared>().lock().unwrap().s.clone();
    let m = (|| -> tauri::Result<Menu<_>> {
        let m = Menu::new(&app)?;
        m.append(&MenuItem::with_id(&app, "open", "Ouvrir Pi Monitor", true, None::<&str>)?)?;
        for (k, _, _, label) in KINDS { if k != kind { m.append(&MenuItem::with_id(&app, format!("wo:{k}"), format!("Ouvrir : {label}"), true, None::<&str>)?)?; } }
        m.append(&PredefinedMenuItem::separator(&app)?)?;
        m.append(&CheckMenuItem::with_id(&app, "ontop", "Au premier plan", true, s["widgets"]["onTop"] == true, None::<&str>)?)?;
        let op = Submenu::with_id(&app, "opsub", "Opacité", true)?;
        for o in [1.0, 0.9, 0.75, 0.6] { op.append(&CheckMenuItem::with_id(&app, format!("op:{o}"), format!("{} %", (o * 100.) as u32), true, s["widgets"]["opacity"].as_f64() == Some(o), None::<&str>)?)?; }
        m.append(&op)?;
        m.append(&PredefinedMenuItem::separator(&app)?)?;
        m.append(&MenuItem::with_id(&app, format!("wc:{kind}"), "Fermer ce widget", true, None::<&str>)?)?;
        Ok(m)
    })();
    if let Ok(m) = m { let _ = window.popup_menu(&m); }
}

fn on_menu(app: &AppHandle, id: &str) {
    let s = app.state::<Shared>().lock().unwrap().s.clone();
    match id {
        "open" => show_main(app, None),
        "quit" => { app.state::<Shared>().lock().unwrap().flush(); app.exit(0) }
        "ontop" => { apply_set(app, json!({"widgets": {"onTop": s["widgets"]["onTop"] != true}})); }
        "notif" => { apply_set(app, json!({"notif": s["notif"] != true})); }
        "autostart" => { apply_set(app, json!({"autostart": s["autostart"] != true})); }
        _ => match id.split_once(':') {
            Some(("w", k)) => toggle_widget(app, k),
            Some(("wo", k)) => open_widget(app, k),
            Some(("wc", k)) => close_widget(app, k),
            Some(("op", o)) => { if let Ok(o) = o.parse::<f64>() { apply_set(app, json!({"widgets": {"opacity": o}})); } }
            _ => {}
        },
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app, None)))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(tauri_plugin_global_shortcut::Builder::new()
            .with_shortcuts(["ctrl+alt+p", "ctrl+alt+w"]).expect("raccourcis")
            .with_handler(|app, sc, ev| {
                if ev.state != ShortcutState::Pressed { return; }
                if sc.matches(Modifiers::CONTROL | Modifiers::ALT, Code::KeyP) { toggle_main(app); }
                else {
                    let open: Vec<String> = app.webview_windows().keys().filter(|l| l.starts_with("w-")).cloned().collect();
                    if open.is_empty() { open_widget(app, "gauges") } else { for l in open { close_widget(app, &l[2..]) } }
                }
            }).build())
        .invoke_handler(tauri::generate_handler![state, set, widget, open_main, clear_log, test_notif, refresh, menu])
        .on_menu_event(|app, e| on_menu(app, e.id().as_ref()))
        .setup(|app| {
            let h = app.handle().clone();
            let dir = app.path().app_config_dir()?;
            // Reprise des reglages (jeton compris) de l'ancienne appli Electron
            if !dir.join("settings.json").exists() {
                if let Some(old) = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Pi Monitor")) {
                    let _ = std::fs::create_dir_all(&dir);
                    for f in ["settings.json", "alert-log.json"] { let _ = std::fs::copy(old.join(f), dir.join(f)); }
                }
            }
            let core: Shared = Arc::new(Mutex::new(Core::load(dir)));
            let (tx, rx) = channel();
            app.manage(core.clone());
            app.manage(tx);
            TrayIconBuilder::with_id("main").icon(tray_image("off")).tooltip("Raspberry Pi : connexion…")
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|t, e| if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { toggle_main(t.app_handle()) })
                .build(app)?;
            build_menu(&h);
            if !std::env::args().any(|a| a == "--hidden") { show_main(&h, None); }
            let open: Vec<String> = core.lock().unwrap().s["widgets"]["open"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
            for k in open { open_widget(&h, &k); }
            std::thread::spawn(move || poller(h, core, rx));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("demarrage de Pi Monitor")
        .run(|app, e| if let RunEvent::ExitRequested { api, code: None, .. } = e {
            api.prevent_exit(); // l'appli vit dans la barre des taches
            app.state::<Shared>().lock().unwrap().flush();
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn core() -> Core { Core::load(std::env::temp_dir().join("pi-monitor-test-none")) }

    #[test]
    fn merge_like_js() {
        let mut s = defaults();
        merge(&mut s, &json!({"th": {"t_warn": 60}, "notif": false, "conn": {"token": "x"}}));
        assert_eq!(s["th"]["t_warn"], 60);
        assert_eq!(s["th"]["t_bad"], 80);
        assert_eq!(s["notif"], false);
        assert_eq!(s["conn"], json!({"token": "x"}));
    }

    #[test]
    fn alerts_and_log() {
        let mut c = core();
        c.connected = true;
        c.now = json!({"temp": 82.0, "throttle": {"undervolt_past": true}, "mem": {"pct": 40}, "cpu": {"pct": 5},
                       "disks": [{"name": "SSD", "pct": 95}], "services": [{"name": "docker", "ok": false, "state": "failed"}]});
        let n = c.recompute();
        let keys: Vec<&str> = n.iter().map(|a| a["k"].as_str().unwrap()).collect();
        assert_eq!(keys, ["temp", "uvp", "dSSD", "sdocker"]);
        assert_eq!(n[0]["m"], "Température critique : 82 °C");
        assert_eq!(c.level(), "bad");
        assert!(c.recompute().is_empty(), "pas de re-notification immediate");
        c.now["temp"] = json!(50);
        c.recompute();
        let t = c.log.iter().find(|l| l["k"] == "temp").unwrap();
        assert!(t["t1"].is_u64(), "alerte resolue fermee dans le journal");
    }

    #[test]
    fn offline_after_three_failures() {
        let mut c = core();
        c.failures = 3;
        let n = c.recompute();
        assert_eq!(n[0]["k"], "off");
        assert_eq!(c.level(), "off");
    }
}
