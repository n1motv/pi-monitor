use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    env, fs,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const SVCS: &[&str] = &[
    "crous-bot",
    "pihole-FTL",
    "pi-wol",
    "tailscaled",
    "docker",
    "db-backup.timer",
];
const IFACES: &[(&str, &str)] = &[
    ("eth0", "Ethernet"),
    ("wlan0", "Wi-Fi"),
    ("tailscale0", "Tailscale"),
];
const DISKS: &[(&str, &str)] = &[("Carte SD", "/"), ("SSD", "/mnt/ssd")];
const RETENTION: i64 = 604800;
#[derive(Clone)]
struct Config {
    dir: PathBuf,
    token: String,
}
struct Shared {
    latest: Mutex<Option<Arc<str>>>,
    db: Mutex<Connection>,
    fails: Mutex<HashMap<String, Vec<f64>>>,
}
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn round1(v: f64) -> f64 {
    (v * 10.).round() / 10.
}
fn b64url(b: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((c.get(1).copied().unwrap_or(0) as u32) << 8)
            | c.get(2).copied().unwrap_or(0) as u32;
        o.push(T[((n >> 18) & 63) as usize] as char);
        o.push(T[((n >> 12) & 63) as usize] as char);
        if c.len() > 1 {
            o.push(T[((n >> 6) & 63) as usize] as char)
        }
        if c.len() > 2 {
            o.push(T[(n & 63) as usize] as char)
        }
    }
    o
}
fn token(dir: &Path) -> String {
    let p = dir.join("token");
    if let Ok(s) = fs::read_to_string(&p) {
        return s.trim().into();
    }
    let mut b = [0u8; 32];
    if getrandom::getrandom(&mut b).is_err() {
        return String::new();
    }
    let t = b64url(&b);
    use std::os::unix::fs::OpenOptionsExt;
    if let Ok(mut f) = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&p)
    {
        let _ = writeln!(f, "{t}");
        return t;
    }
    fs::read_to_string(p).unwrap_or_default().trim().into()
}
fn run(args: &[&str]) -> String {
    if args.is_empty() {
        return String::new();
    }
    let mut c = Command::new(args[0]);
    c.args(&args[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    let Ok(mut ch) = c.spawn() else {
        return String::new();
    };
    let end = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        match ch.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < end => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = ch.kill();
                let _ = ch.wait();
                return String::new();
            }
        }
    }
    let mut s = String::new();
    if let Some(mut o) = ch.stdout.take() {
        let _ = o.read_to_string(&mut s);
    }
    s
}
fn cpu_times(src: &str) -> HashMap<String, (u64, u64)> {
    let mut o = HashMap::new();
    for l in src.lines().filter(|x| x.starts_with("cpu")) {
        let mut p = l.split_whitespace();
        let Some(k) = p.next() else { continue };
        let v: Vec<u64> = p.take(8).filter_map(|x| x.parse().ok()).collect();
        if v.len() >= 5 {
            o.insert(k.into(), (v.iter().sum(), v[3] + v[4]));
        }
    }
    o
}
fn throttled(n: u64) -> Value {
    json!({"undervolt_now":n&1!=0,"freq_capped_now":n&2!=0,"throttled_now":n&4!=0,"soft_limit_now":n&8!=0,"undervolt_past":n&65536!=0,"freq_capped_past":n&131072!=0,"throttled_past":n&262144!=0,"soft_limit_past":n&524288!=0})
}
fn bucket(r: &str) -> (i64, i64) {
    let s = match r {
        "6h" => 21600,
        "24h" => 86400,
        "7d" => RETENTION,
        _ => 3600,
    };
    (s, (s / 200).max(15))
}
fn safe_static(web: &Path, url: &str) -> Option<PathBuf> {
    let rel = if url.is_empty() || url == "/" {
        "index.html"
    } else {
        url.trim_start_matches('/')
    };
    let base = web.canonicalize().ok()?;
    let f = base.join(rel).canonicalize().ok()?;
    if f.starts_with(&base) && f.is_file() {
        Some(f)
    } else {
        None
    }
}
fn net_bytes() -> HashMap<String, (u64, u64)> {
    let mut o = HashMap::new();
    if let Ok(s) = fs::read_to_string("/proc/net/dev") {
        for l in s.lines().skip(2) {
            if let Some((n, d)) = l.split_once(':') {
                let n = n.trim();
                if IFACES.iter().any(|(i, _)| *i == n) {
                    let v: Vec<u64> = d
                        .split_whitespace()
                        .filter_map(|x| x.parse().ok())
                        .collect();
                    if v.len() > 8 {
                        o.insert(n.into(), (v[0], v[8]));
                    }
                }
            }
        }
    }
    o
}
fn mem() -> Value {
    let mut m = HashMap::new();
    if let Ok(s) = fs::read_to_string("/proc/meminfo") {
        for l in s.lines() {
            if let Some((k, v)) = l.split_once(':') {
                if let Some(n) = v
                    .split_whitespace()
                    .next()
                    .and_then(|x| x.parse::<u64>().ok())
                {
                    m.insert(k.to_string(), n / 1024);
                }
            }
        }
    }
    let t = *m.get("MemTotal").unwrap_or(&0);
    let a = *m.get("MemAvailable").unwrap_or(&0);
    let st = *m.get("SwapTotal").unwrap_or(&0);
    let sf = *m.get("SwapFree").unwrap_or(&0);
    json!({"total_mb":t,"used_mb":t.saturating_sub(a),"avail_mb":a,"pct":if t>0{round1(100.*t.saturating_sub(a)as f64/t as f64)}else{0.},"swap_total_mb":st,"swap_used_mb":st.saturating_sub(sf)})
}
fn disks() -> Vec<Value> {
    DISKS.iter().filter_map(|(n,path)|{let c=std::ffi::CString::new(*path).ok()?;let mut s=unsafe{std::mem::zeroed::<libc::statvfs>()};if unsafe{libc::statvfs(c.as_ptr(),&mut s)}!=0{return None}let total=s.f_blocks as f64*s.f_frsize as f64;let free=s.f_bavail as f64*s.f_frsize as f64;if total<=0.{return None}Some(json!({"name":n,"mount":path,"total_gb":round1(total/1e9),"used_gb":round1((total-free)/1e9),"pct":round1(100.*(total-free)/total)}))}).collect()
}
fn top_procs() -> Vec<Value> {
    let mut m: HashMap<String, (u64, f64)> = HashMap::new();
    for l in run(&["ps", "-eo", "comm,rss,pcpu", "--no-headers"]).lines() {
        let p: Vec<_> = l.split_whitespace().collect();
        if p.len() >= 3 {
            if let (Ok(r), Ok(c)) = (p[p.len() - 2].parse::<u64>(), p[p.len() - 1].parse::<f64>()) {
                let e = m.entry(p[..p.len() - 2].join(" ")).or_default();
                e.0 += r;
                e.1 += c;
            }
        }
    }
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1 .0));
    v.into_iter().take(6).map(|(n,(r,c))|json!({"name":n,"rss_mb":(r as f64/1024.).round() as u64,"cpu":round1(c)})).collect()
}
fn nextcloud() -> bool {
    let Ok(addrs) = ("127.0.0.1", 8081).to_socket_addrs() else {
        return false;
    };
    for a in addrs {
        if let Ok(mut s) = TcpStream::connect_timeout(&a, Duration::from_secs(2)) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s.write_all(b"GET /status.php HTTP/1.0\r\nHost: localhost\r\n\r\n");
            let mut b = String::new();
            if s.read_to_string(&mut b).is_ok() {
                return b
                    .split("\r\n\r\n")
                    .nth(1)
                    .and_then(|x| serde_json::from_str::<Value>(x).ok())
                    .and_then(|x| x["installed"].as_bool())
                    .unwrap_or(false);
            }
        }
    }
    false
}
fn services() -> Vec<Value> {
    let args: Vec<&str> = std::iter::once("systemctl")
        .chain(std::iter::once("is-active"))
        .chain(SVCS.iter().copied())
        .collect();
    let states = run(&args)
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut v = Vec::new();
    for (n, s) in SVCS.iter().zip(states) {
        v.push(json!({"name":n,"ok":s=="active","state":s}))
    }
    let ok = nextcloud();
    v.push(json!({"name":"nextcloud","ok":ok,"state":if ok{"active"}else{"down"}}));
    v
}
// vcgencmd repond "throttled=0x50005" : le prefixe 0x doit etre retire avant from_str_radix
fn parse_throttled(s: &str) -> Option<u64> {
    let x = s.split('=').nth(1)?.trim();
    u64::from_str_radix(x.trim_start_matches("0x"), 16).ok()
}

fn hardware() -> (Option<f64>, u64, u64, f64) {
    let t = run(&["vcgencmd", "measure_temp"]);
    let r = run(&["vcgencmd", "get_throttled"]);
    let c = run(&["vcgencmd", "measure_clock", "arm"]);
    let v = run(&["vcgencmd", "measure_volts", "core"]);
    let num = |s: &str| {
        s.chars()
            .skip_while(|x| !x.is_ascii_digit() && *x != '.')
            .take_while(|x| x.is_ascii_digit() || *x == '.')
            .collect::<String>()
            .parse::<f64>()
            .ok()
    };
    let raw = parse_throttled(&r);
    let mhz = c
        .split('=')
        .nth(1)
        .and_then(|x| x.trim().parse::<u64>().ok())
        .map(|x| x / 1_000_000);
    match (num(&t), raw, mhz, num(&v)) {
        (Some(t), Some(r), Some(c), Some(v)) => (Some(t), r, c, v),
        _ => (None, 0, 0, 0.),
    }
}
fn sample(sh: Arc<Shared>, host: String) {
    let mut pc = cpu_times(&fs::read_to_string("/proc/stat").unwrap_or_default());
    let mut pn = net_bytes();
    let mut pt = now();
    let (mut ht, mut dt) = (0., 0.);
    let mut heavy = json!({});
    thread::sleep(Duration::from_secs(1));
    loop {
        let start = std::time::Instant::now();
        let t = now();
        let cc = cpu_times(&fs::read_to_string("/proc/stat").unwrap_or_default());
        let mut keys: Vec<_> = cc.keys().cloned().collect();
        keys.sort_by(|a, b| {
            if a == "cpu" {
                std::cmp::Ordering::Less
            } else if b == "cpu" {
                std::cmp::Ordering::Greater
            } else {
                a.cmp(b)
            }
        });
        let (mut total, mut cores) = (0., Vec::new());
        for k in keys {
            if let Some(&(ct, ci)) = cc.get(&k) {
                let (a, b) = pc.get(&k).copied().unwrap_or((ct, ci));
                let d = ct.saturating_sub(a);
                let pct = if d > 0 {
                    round1(100. * (1. - ci.saturating_sub(b) as f64 / d as f64))
                } else {
                    0.
                };
                if k == "cpu" {
                    total = pct
                } else {
                    cores.push(pct)
                }
            }
        }
        let nc = net_bytes();
        let el = (t - pt).max(0.001);
        let net:Vec<Value>=IFACES.iter().filter_map(|(i,_)|nc.get_key_value(*i)).map(|(i,(r,x))|{let(a,b)=pn.get(i).copied().unwrap_or((*r,*x));json!({"iface":i,"label":IFACES.iter().find(|z|z.0==i).map(|z|z.1).unwrap_or(""),"rx_bps":((*r as f64-a as f64)/el).round() as i64,"tx_bps":(((*x as f64-b as f64)/el).round() as i64)})}).collect();
        pc = cc;
        pn = nc;
        pt = t;
        let (temp, raw, mhz, volts) = hardware();
        if t - ht > 15. {
            heavy = json!({"procs":top_procs(),"services":services(),"disks":disks()});
            ht = t
        }
        let power = (3.7 + 3.5 * total / 100.).round2();
        let up = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.);
        let load: Vec<f64> = fs::read_to_string("/proc/loadavg")
            .unwrap_or_default()
            .split_whitespace()
            .take(3)
            .filter_map(|x| x.parse().ok())
            .collect();
        let th = throttled(raw);
        let mut snap = json!({"ts":t as i64,"host":host,"uptime_s":up as i64,"load":load,"cpu":{"pct":total,"cores":cores,"freq_mhz":mhz,"volts":volts},"temp":temp,"throttle":{"raw":raw,"undervolt_now":th["undervolt_now"],"freq_capped_now":th["freq_capped_now"],"throttled_now":th["throttled_now"],"soft_limit_now":th["soft_limit_now"],"undervolt_past":th["undervolt_past"],"freq_capped_past":th["freq_capped_past"],"throttled_past":th["throttled_past"],"soft_limit_past":th["soft_limit_past"]},"mem":mem(),"net":net,"power":{"watts_est":power,"estimated":true}});
        if let (Some(a), Some(b)) = (snap.as_object_mut(), heavy.as_object()) {
            for (k, v) in b {
                a.insert(k.clone(), v.clone());
            }
        }
        let body = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into());
        if let Ok(mut x) = sh.latest.lock() {
            *x = Some(Arc::from(body))
        }
        if t - dt >= 15. {
            dt = t;
            let rx = net
                .iter()
                .filter(|x| x["iface"] != "tailscale0")
                .map(|x| x["rx_bps"].as_f64().unwrap_or(0.))
                .sum::<f64>();
            let tx = net
                .iter()
                .filter(|x| x["iface"] != "tailscale0")
                .map(|x| x["tx_bps"].as_f64().unwrap_or(0.))
                .sum::<f64>();
            if let Ok(db) = sh.db.lock() {
                let _ = db.execute(
                    "INSERT OR REPLACE INTO s VALUES(?,?,?,?,?,?,?)",
                    params![
                        t as i64,
                        total,
                        snap["mem"]["pct"].as_f64().unwrap_or(0.),
                        temp,
                        rx,
                        tx,
                        power
                    ],
                );
                if (t as i64) % 3600 < 15 {
                    let _ = db.execute("DELETE FROM s WHERE ts<?", params![t as i64 - RETENTION]);
                }
            }
        }
        thread::sleep(Duration::from_secs_f64(
            (5. - start.elapsed().as_secs_f64()).max(0.5),
        ))
    }
}
trait Round2 {
    fn round2(self) -> f64;
}
impl Round2 for f64 {
    fn round2(self) -> f64 {
        (self * 100.).round() / 100.
    }
}
fn history(db: &Connection, r: &str) -> Value {
    let (sec, b) = bucket(r);
    let since = now() as i64 - sec;
    let (mut rows, mut temps) = (Vec::new(), Vec::new());
    if let Ok(mut q)=db.prepare("SELECT (ts/?1)*?2,AVG(cpu),AVG(ram),MAX(temp),AVG(rx),AVG(tx),AVG(pw) FROM s WHERE ts>?3 GROUP BY 1 ORDER BY 1"){if let Ok(it)=q.query_map(params![b,b,since],|x|Ok((x.get::<_,i64>(0)?,x.get::<_,Option<f64>>(1)?,x.get::<_,Option<f64>>(2)?,x.get::<_,Option<f64>>(3)?,x.get::<_,Option<f64>>(4)?,x.get::<_,Option<f64>>(5)?,x.get::<_,Option<f64>>(6)?))){rows=it.filter_map(Result::ok).collect::<Vec<_>>();}}
    for x in &rows {
        if let Some(t) = x.3 {
            temps.push(t)
        }
    }
    let points: Vec<Value> = rows
        .iter()
        .map(|x| {
            json!([
                x.0,
                x.1.map(round1),
                x.2.map(round1),
                x.3.map(round1),
                x.4.map(round1),
                x.5.map(round1),
                x.6.map(round1)
            ])
        })
        .collect();
    let kwh = rows.iter().filter_map(|x| x.6).sum::<f64>() * b as f64 / 3_600_000.;
    json!({"range":r,"bucket_s":b,"points":points,"temp_min":temps.iter().copied().reduce(f64::min),"temp_max":temps.iter().copied().reduce(f64::max),"temp_avg":if temps.is_empty(){None}else{Some(round1(temps.iter().sum::<f64>()/temps.len()as f64))},"energy_kwh_est":(kwh*10000.).round()/10000.})
}
fn h(n: &str, v: &str) -> Header {
    Header::from_bytes(n.as_bytes(), v.as_bytes()).unwrap()
}
fn jr(code: u16, s: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(s)
        .with_status_code(StatusCode(code))
        .with_header(h("Content-Type", "application/json; charset=utf-8"))
        .with_header(h("Cache-Control", "no-store"))
        .with_header(h("Access-Control-Allow-Origin", "*"))
}
fn ct(a: &[u8], b: &[u8]) -> bool {
    let mut d = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        d |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as usize
    }
    d == 0
}
fn reply(req: Request, cfg: &Config, sh: &Shared) {
    let method = req.method().clone();
    let url = req.url().to_owned();
    if method == Method::Options {
        let _ = req.respond(
            Response::empty(204)
                .with_header(h("Access-Control-Allow-Origin", "*"))
                .with_header(h("Access-Control-Allow-Headers", "Authorization")),
        );
        return;
    }
    if method != Method::Get {
        let _ = req.respond(jr(404, json!({"error":"introuvable"}).to_string()));
        return;
    }
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    if !path.starts_with("/api/") {
        let decoded = path.replace("%20", " ").replace("%2e", ".");
        if let Some(f) = safe_static(&cfg.dir.join("web"), &decoded) {
            if let Ok(data) = fs::read(&f) {
                let ext = f.extension().and_then(|x| x.to_str()).unwrap_or("");
                let mime = match ext {
                    "html" => "text/html; charset=utf-8",
                    "js" => "text/javascript; charset=utf-8",
                    "css" => "text/css; charset=utf-8",
                    "webmanifest" => "application/manifest+json; charset=utf-8",
                    "svg" => "image/svg+xml; charset=utf-8",
                    "png" => "image/png",
                    "woff2" => "font/woff2",
                    "ico" => "image/vnd.microsoft.icon",
                    "json" => "application/json",
                    _ => "application/octet-stream",
                };
                let _ = req.respond(
                    Response::from_data(data)
                        .with_header(h("Content-Type", mime))
                        .with_header(h("Cache-Control", "no-cache")),
                );
                return;
            }
        }
        let _ = req.respond(jr(404, json!({"error":"introuvable"}).to_string()));
        return;
    }
    if path == "/api/health" {
        let _ = req.respond(jr(200, json!({"ok":true}).to_string()));
        return;
    }
    let peer = req
        .remote_addr()
        .map(|x| x.ip().to_string())
        .unwrap_or_default();
    let mut ip = peer.clone();
    let auth = req
        .headers()
        .iter()
        .find(|x| x.field.equiv("Authorization"))
        .map(|x| x.value.as_str())
        .unwrap_or("");
    if peer == "127.0.0.1" {
        if let Some(x) = req
            .headers()
            .iter()
            .find(|x| x.field.equiv("X-Forwarded-For"))
        {
            ip = x
                .value
                .as_str()
                .split(',')
                .last()
                .unwrap_or("127.0.0.1")
                .trim()
                .into()
        }
    }
    let now = now();
    let mut fails = sh.fails.lock().unwrap_or_else(|e| e.into_inner());
    let recent = fails.entry(ip).or_default();
    recent.retain(|t| now - *t < 60.);
    if recent.len() >= 10 {
        let _ = req.respond(jr(
            429,
            json!({"error":"trop d'essais, reessaie dans une minute"}).to_string(),
        ));
        return;
    }
    let given = auth.strip_prefix("Bearer ").unwrap_or(auth);
    if !ct(given.as_bytes(), cfg.token.as_bytes()) {
        recent.push(now);
        let _ = req.respond(jr(401, json!({"error":"jeton invalide"}).to_string()));
        return;
    }
    drop(fails);
    let (code, body) = match path {
        "/api/now" => match sh.latest.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            Some(x) => (200, x.to_string()),
            None => (503, json!({"error":"demarrage"}).to_string()),
        },
        "/api/history" => {
            let r = query
                .split('&')
                .find_map(|x| x.strip_prefix("range="))
                .unwrap_or("1h")
                .replace("%7C", "|");
            let db = sh.db.lock().unwrap_or_else(|e| e.into_inner());
            (200, history(&db, &r).to_string())
        }
        _ => (404, json!({"error":"introuvable"}).to_string()),
    };
    let _ = req.respond(jr(code, body));
}
fn main() {
    let dir =
        PathBuf::from(env::var("PI_MONITOR_DIR").unwrap_or_else(|_| "/mnt/ssd/pi-monitor".into()));
    let port = env::var("PI_MONITOR_PORT")
        .unwrap_or_else(|_| "8095".into())
        .parse()
        .unwrap_or(8095);
    let bind = env::var("PI_MONITOR_BIND").unwrap_or_else(|_| "0.0.0.0".into());
    let cfg = Config {
        token: token(&dir),
        dir: dir.clone(),
    };
    let Ok(db) = Connection::open(dir.join("history.db")) else {
        return;
    };
    if db.execute("CREATE TABLE IF NOT EXISTS s(ts INTEGER PRIMARY KEY, cpu REAL, ram REAL, temp REAL, rx REAL, tx REAL, pw REAL)",[]).is_err(){return}
    let sh = Arc::new(Shared {
        latest: Mutex::new(None),
        db: Mutex::new(db),
        fails: Mutex::new(HashMap::new()),
    });
    let sampler = sh.clone();
    let mut hn = [0 as libc::c_char; 256];
    let host = if unsafe { libc::gethostname(hn.as_mut_ptr(), hn.len()) } == 0 {
        unsafe { std::ffi::CStr::from_ptr(hn.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    } else {
        String::new()
    };
    thread::spawn(move || sample(sampler, host));
    let Ok(server) = Server::http(format!("{bind}:{port}")) else {
        return;
    };
    let server = Arc::new(server);
    let mut ws = Vec::new();
    for _ in 0..3 {
        let srv = server.clone();
        let c = cfg.clone();
        let s = sh.clone();
        ws.push(thread::spawn(move || loop {
            if let Ok(req) = srv.recv() {
                reply(req, &c, &s)
            }
        }))
    }
    for w in ws {
        let _ = w.join();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64() {
        assert_eq!(b64url(&[251, 255, 255]), "-___");
        assert_eq!(b64url(b"f"), "Zg")
    }
    #[test]
    fn stat_parse() {
        let x = cpu_times("cpu 10 2 3 40 5 6 7 8\ncpu0 1 0 1 8 0 0 0 0\n");
        assert_eq!(x["cpu"], (81, 45));
        assert_eq!(x["cpu0"], (10, 8))
    }
    #[test]
    fn hex_prefix() {
        assert_eq!(parse_throttled("throttled=0x50005\n"), Some(0x50005));
    }
    #[test]
    fn throttle() {
        let x = throttled(0x50005);
        assert_eq!(x["undervolt_now"], true);
        assert_eq!(x["throttled_past"], true)
    }
    #[test]
    fn buckets() {
        assert_eq!(bucket("1h"), (3600, 18));
        assert_eq!(bucket("7d"), (604800, 3024))
    }
    #[test]
    fn traversal() {
        let d = env::temp_dir().join(format!("pi-monitor-{}", std::process::id()));
        let _ = fs::create_dir_all(d.join("web"));
        assert!(safe_static(&d.join("web"), "/../../etc/passwd").is_none());
        let _ = fs::remove_dir_all(d);
    }
}
