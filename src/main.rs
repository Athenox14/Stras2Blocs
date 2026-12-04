//! strasbourg-schem : photomaillage 3D de Strasbourg -> schématique Minecraft 1:1.
//! Application à fenêtre unique (WebView2) : l'interface est servie par un protocole interne à la fenêtre,
//! sans serveur réseau ni port ouvert, et sans fenêtre de terminal.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod blocks;
mod convert;
mod geo;
mod glb;
mod job;
mod schem;

use job::{Cache, Config, Live, LiveShared, Params, Shared, Status, Zone};
use serde_json::json;
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const INDEX_CSV: &[u8] = include_bytes!("tiles.csv");
const PAGE: &str = include_str!("web/index.html");
const THREE: &str = include_str!("web/three.module.js");
const ORBIT: &str = include_str!("web/OrbitControls.js");

struct App { index: Vec<geo::TileInfo>, cfg: Config, status: Shared, live: LiveShared, zone: Mutex<Option<Arc<Zone>>>, cache: Mutex<Option<Arc<Cache>>>, jar: Mutex<Option<zip::ZipArchive<std::fs::File>>> }

/// Jar client Minecraft installé (textures de blocs lues à l'exécution, rien n'est redistribué).
fn find_jar(arg: Option<String>) -> Option<zip::ZipArchive<std::fs::File>> {
    let mut c: Vec<PathBuf> = arg.into_iter().map(PathBuf::from).collect();
    if let Ok(a) = std::env::var("APPDATA") {
        if let Ok(rd) = std::fs::read_dir(PathBuf::from(a).join(".minecraft").join("versions")) {
            let mut v: Vec<PathBuf> = rd.flatten().map(|d| d.path().join(format!("{}.jar", d.file_name().to_string_lossy()))).collect();
            v.sort(); v.reverse(); c.extend(v);
        }
    }
    c.into_iter().find_map(|p| { let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?; z.by_name("assets/minecraft/textures/block/stone.png").ok()?; Some(z) })
}

/// (code HTTP, type MIME, corps)
type Out = (u16, &'static str, Vec<u8>);
fn ok(ctype: &'static str, body: Vec<u8>) -> Out { (200, ctype, body) }
fn jok(v: serde_json::Value) -> Out { ok("application/json", v.to_string().into_bytes()) }
fn err(code: u16, msg: &str) -> Out { (code, "application/json", json!({ "error": msg }).to_string().into_bytes()) }

fn handle(method: &str, path: &str, body: &[u8], app: &Arc<App>) -> Out {
    if path != "/api/status" && path.starts_with("/api/") { job::log(&app.status, &format!("requête {method} {path}")); }
    let idx = |pre: &str, suf: &str| path.strip_prefix(pre).and_then(|s| s.strip_suffix(suf)).and_then(|s| s.parse::<usize>().ok());
    match (method, path) {
        ("GET", "/") => ok("text/html; charset=utf-8", PAGE.as_bytes().to_vec()),
        ("GET", "/three.module.js") => ok("text/javascript", THREE.as_bytes().to_vec()),
        ("GET", "/OrbitControls.js") => ok("text/javascript", ORBIT.as_bytes().to_vec()),
        ("GET", "/api/status") => {
            let s = app.status.lock().unwrap().clone();
            jok(json!({ "state": s.state, "text": s.text, "progress": s.progress, "error": s.error, "log": s.log, "tiles": s.tiles,
                        "frame": s.frame, "meshes_ready": s.meshes_ready, "chunks_ready": s.chunks_ready }))
        }
        ("GET", "/api/catalog") => jok(blocks::catalog_json()),
        ("POST", "/api/disabled") => {
            let Ok(v) = serde_json::from_slice::<Vec<String>>(body) else { return err(400, "requête invalide") };
            let _ = std::fs::write(app.cfg.cache.join("disabled.txt"), v.join("\n"));
            blocks::set_off(v);
            jok(json!({ "ok": true }))
        }
        ("POST", "/api/generate") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return err(400, "requête invalide") };
            let (lat, lon) = (v["lat"].as_f64().unwrap_or(f64::NAN), v["lon"].as_f64().unwrap_or(f64::NAN));
            let radius = v["radius"].as_f64().unwrap_or(150.0);
            let warm = v["warm"].as_f64().unwrap_or(1.0) as f32;
            let angle = v["angle"].as_f64().unwrap_or(0.0).clamp(-90.0, 90.0);
            let shade = v["shade"].as_f64().unwrap_or(0.5).clamp(0.0, 1.0) as f32;
            if !(lat.is_finite() && lon.is_finite()) || !(48.0..49.0).contains(&lat) || !(7.0..8.5).contains(&lon) {
                return err(400, "Coordonnées hors de la région de Strasbourg (latitude 48.4–48.7, longitude 7.5–7.9).");
            }
            if !(20.0..=400.0).contains(&radius) { return err(400, "Le rayon doit être compris entre 20 et 400 m."); }
            {
                let mut s = app.status.lock().unwrap();
                if s.state == "running" { return err(409, "Une génération est déjà en cours."); }
                *s = Status { state: "running".into(), text: "Démarrage…".into(), ..Default::default() };
            }
            *app.zone.lock().unwrap() = None;
            *app.cache.lock().unwrap() = None;
            *app.live.lock().unwrap() = Live::default();
            let a = app.clone();
            std::thread::spawn(move || {
                let p = Params { lat, lon, radius, angle, shade, warm, tiles: None };
                match job::run(&a.index, &a.cfg, &p, &a.status, &a.live) {
                    Ok((z, c)) => {
                        let ids = c.tiles.clone();
                        *a.zone.lock().unwrap() = Some(Arc::new(z)); *a.cache.lock().unwrap() = Some(Arc::new(c)); a.status.lock().unwrap().state = "done".into(); trim_memory();
                        // en arrière-plan : chaque archive utilisée est remplacée par son GLB compact (l'interface est déjà disponible)
                        for id in &ids {
                            match job::compact_tile(&a.cfg, id, false) { Ok(m) => job::log(&a.status, &m), Err(e) => job::log(&a.status, &format!("compactage impossible, archive conservée : {e}")) }
                        }
                        trim_memory();
                    }
                    Err(e) => { job::log(&a.status, &format!("ERREUR : {e}")); let mut s = a.status.lock().unwrap(); s.state = "error".into(); s.error = e; }
                }
            });
            jok(json!({ "ok": true }))
        }
        ("POST", "/api/rotate") => {
            // même zone, autre angle : revoxélisation du nuage de points en mémoire
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return err(400, "requête invalide") };
            let angle = v["angle"].as_f64().unwrap_or(0.0).clamp(-90.0, 90.0);
            let shade = v["shade"].as_f64().unwrap_or(0.5).clamp(0.0, 1.0) as f32;
            if app.status.lock().unwrap().state == "running" { return err(409, "Une génération est en cours."); }
            let Some(c) = app.cache.lock().unwrap().clone() else { return err(404, "Aucune zone générée.") };
            match job::finish(&c, angle, 1.0, shade) {
                Ok(z) => { let meta = z.meta.clone(); *app.zone.lock().unwrap() = Some(Arc::new(z)); trim_memory(); ok("application/json", meta.into_bytes()) }
                Err(e) => err(500, &e),
            }
        }
        ("POST", "/api/save") => {
            let Some(z) = app.zone.lock().unwrap().clone() else { return err(404, "Aucune zone générée.") };
            let dir = std::env::var("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_else(|_| std::env::temp_dir());
            let p = dir.join(&z.filename);
            match std::fs::write(&p, z.schem()) { Ok(_) => jok(json!({ "path": p.display().to_string() })), Err(e) => err(500, &format!("écriture impossible : {e}")) }
        }
        ("GET", "/api/meta") | ("GET", "/api/vox.bin") => {
            let Some(z) = app.zone.lock().unwrap().clone() else { return err(404, "Aucune zone générée.") };
            if path == "/api/meta" { ok("application/json", z.meta.clone().into_bytes()) } else { ok("application/octet-stream", z.vox.clone()) }
        }
        ("GET", p) if p.starts_with("/api/mc/") => {
            let name = p["/api/mc/".len()..].strip_suffix(".png").unwrap_or("");
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') { return err(400, "nom invalide"); }
            let mut buf = Vec::new();
            let found = match app.jar.lock().unwrap().as_mut().map(|z| z.by_name(&format!("assets/minecraft/textures/block/{name}.png")).map(|mut f| std::io::Read::read_to_end(&mut f, &mut buf))) { Some(Ok(Ok(_))) => true, _ => false };
            if found { ok("image/png", buf) } else { err(404, "texture absente") }
        }
        ("GET", _) if idx("/api/mesh/", ".bin").is_some() => match app.live.lock().unwrap().meshes.get(idx("/api/mesh/", ".bin").unwrap()).cloned().flatten() { Some(m) => ok("application/octet-stream", m), None => err(404, "maillage inconnu") },
        ("GET", _) if idx("/api/chunk/", ".bin").is_some() => match app.live.lock().unwrap().chunks.get(idx("/api/chunk/", ".bin").unwrap()).cloned().flatten() { Some(m) => ok("application/octet-stream", m), None => err(404, "blocs inconnus") },
        ("GET", _) if idx("/api/tex/", ".jpg").is_some() => match app.live.lock().unwrap().textures.get(idx("/api/tex/", ".jpg").unwrap()).cloned() { Some(t) => ok("image/jpeg", t), None => err(404, "texture inconnue") },
        _ => err(404, "introuvable"),
    }
}

fn default_cache() -> PathBuf {
    if let Ok(d) = std::env::var("LOCALAPPDATA") { return PathBuf::from(d).join("StrasbourgSchem").join("cache"); }
    if let Ok(h) = std::env::var("HOME") { return PathBuf::from(h).join(".cache").join("strasbourg-schem"); }
    std::env::temp_dir().join("strasbourg-schem")
}

/// Mode console (--help, --headless) : rattache la console du parent, l'application étant sans console.
#[cfg(windows)]
fn console_utf8() { extern "system" { fn SetConsoleOutputCP(id: u32) -> i32; fn AttachConsole(pid: u32) -> i32; } unsafe { AttachConsole(u32::MAX); SetConsoleOutputCP(65001); } }
#[cfg(not(windows))]
fn console_utf8() {}

/// Rend à Windows les pages mémoire libérées (volumes temporaires de plusieurs centaines de Mo) : la mémoire résidente retombe au repos.
#[cfg(windows)]
fn trim_memory() {
    extern "system" { fn GetCurrentProcess() -> isize; fn SetProcessWorkingSetSize(h: isize, min: usize, max: usize) -> i32; }
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX); }
}
#[cfg(not(windows))]
fn trim_memory() {}

/// Erreur fatale visible même sans console (boîte de dialogue + fichier crash.log dans le cache).
#[cfg(windows)]
fn fail(msg: &str) {
    extern "system" { fn MessageBoxW(h: isize, text: *const u16, cap: *const u16, ty: u32) -> i32; }
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe { MessageBoxW(0, w(msg).as_ptr(), w("Stras2blocks").as_ptr(), 0x10); }
}
#[cfg(not(windows))]
fn fail(msg: &str) { eprintln!("{msg}"); }
fn die(msg: &str) -> ! {
    let _ = std::fs::write(default_cache().join("crash.log"), msg);
    fail(msg);
    std::process::exit(1)
}

fn main() {
    let _ = std::fs::create_dir_all(default_cache());
    std::panic::set_hook(Box::new(|i| die(&format!("Erreur interne : {i}"))));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--help" || a == "-h" || a == "--headless") { console_utf8(); }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("strasbourg-schem : application à fenêtre.\n  --jar FICHIER     jar Minecraft pour les textures (défaut : détection dans %APPDATA%\\.minecraft)\n  --cache DIR       dossier des archives téléchargées\n  --mirror DIR      dossier de zips déjà téléchargés (PCxxxx.zip)\n  --base-url URL    serveur alternatif des zips\n  Mode sans interface : --headless --lat L --lon L --radius M [--angle DEG] [--shade 0..1] --out fichier.schem   (ou --tiles PC4145,PC4245 --out ...)");
        return;
    }
    let mut jar = find_jar(arg("--jar"));
    let (nb, ns) = blocks::init(jar.as_mut());
    let index = geo::read_index(INDEX_CSV).unwrap_or_else(|e| die(&format!("index des tuiles : {e}")));
    let cfg = Config { cache: arg("--cache").map(PathBuf::from).unwrap_or_else(default_cache), mirror: arg("--mirror").map(PathBuf::from), base_url: arg("--base-url") };
    if let Ok(t) = std::fs::read_to_string(cfg.cache.join("disabled.txt")) { blocks::set_off(t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()); }
    let status: Shared = Arc::new(Mutex::new(Status { state: "idle".into(), ..Default::default() }));
    let live: LiveShared = Arc::new(Mutex::new(Live::default()));
    println!("catalogue : {nb} blocs pleins + {ns} escaliers/dalles");

    if let Some(id) = arg("--glb-test") { // essai du compactage d'une tuile du cache, compte rendu dans %TEMP%\stras2blocks-glb.txt (l'archive est conservée)
        let r = job::compact_tile(&cfg, &id, true).unwrap_or_else(|e| format!("ERREUR : {e}"));
        let _ = std::fs::write(std::env::temp_dir().join("stras2blocks-glb.txt"), &r);
        println!("{r}");
        return;
    }
    if args.iter().any(|a| a == "--headless") {
        let out = arg("--out").unwrap_or_else(|| "zone.schem".into());
        let p = Params {
            lat: arg("--lat").and_then(|v| v.parse().ok()).unwrap_or(48.5836), lon: arg("--lon").and_then(|v| v.parse().ok()).unwrap_or(7.7455),
            radius: arg("--radius").and_then(|v| v.parse().ok()).unwrap_or(150.0), angle: arg("--angle").and_then(|v| v.parse().ok()).unwrap_or(0.0), shade: arg("--shade").and_then(|v| v.parse().ok()).unwrap_or(0.5), warm: arg("--warm").and_then(|v| v.parse().ok()).unwrap_or(1.0),
            tiles: arg("--tiles").map(|t| t.split(',').map(|s| s.trim().to_string()).collect()),
        };
        match job::run(&index, &cfg, &p, &status, &live) {
            Ok((z, c)) => {
                if args.iter().any(|a| a == "--bench") { // temps de rotation (revoxélisation du nuage de points)
                    let mut rep = String::new();
                    for ang in [10.0, -35.0, 80.0, 0.0] { let t = std::time::Instant::now(); let r = job::finish(&c, ang, 1.0, p.shade); rep += &format!("rotation {ang:>5}° : {} ms ({} points, {})
", t.elapsed().as_millis(), c.npts, if r.is_ok() { "ok" } else { "ERREUR" }); }
                    rep += &format!("soleil estimé (azimut, élévation) : {:?}\n", *c.sun.lock().unwrap());
                    for sh in [0.0f32, 0.5, 1.0] { // blocs dominants selon la force de correction
                        let t = std::time::Instant::now();
                        if let Ok(z) = job::finish(&c, 0.0, 1.0, sh) {
                            let m: serde_json::Value = serde_json::from_str(&z.meta).unwrap();
                            let mut cnt: Vec<(String, u64)> = m["counts"].as_array().unwrap().iter().skip(1).map(|e| (e[0].as_str().unwrap().split('[').next().unwrap().to_string(), e[1].as_u64().unwrap())).collect();
                            cnt.sort_by_key(|e| std::cmp::Reverse(e.1));
                            rep += &format!("ombres {sh} ({} ms) : {}\n", t.elapsed().as_millis(), cnt.iter().take(8).map(|e| format!("{}={}", e.0, e.1)).collect::<Vec<_>>().join(", "));
                        }
                    }
                    let _ = std::fs::write(format!("{out}.bench.txt"), rep);
                }
                let b = z.schem(); std::fs::write(&out, &b).expect("écriture"); println!("écrit {out} ({} Ko)", b.len() / 1024); }
            Err(e) => { eprintln!("ERREUR : {e}"); std::process::exit(1); }
        }
        return;
    }

    let cache = cfg.cache.clone();
    let app = Arc::new(App { index, cfg, status, live, zone: Mutex::new(None), cache: Mutex::new(None), jar: Mutex::new(jar) });

    if let Some(a) = arg("--auto") { // diagnostic : lance la génération au démarrage, « lat,lon,rayon[,angle] »
        let v: Vec<f64> = a.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if v.len() >= 3 { handle("POST", "/api/generate", json!({ "lat": v[0], "lon": v[1], "radius": v[2], "angle": v.get(3).copied().unwrap_or(0.0) }).to_string().as_bytes(), &app); }
    }

    use tao::{dpi::LogicalSize, event::{Event, WindowEvent}, event_loop::{ControlFlow, EventLoop}, window::WindowBuilder};
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new().with_title("Stras2blocks").with_inner_size(LogicalSize::new(1400.0, 900.0)).build(&event_loop).unwrap_or_else(|e| die(&format!("Fenêtre impossible : {e}")));
    let mut ctx = wry::WebContext::new(Some(cache.join("webview")));
    let handler_app = app.clone();
    let _view = wry::WebViewBuilder::new_with_web_context(&mut ctx)
        .with_asynchronous_custom_protocol("app".into(), move |_id, req, responder| {
            let a = handler_app.clone();
            std::thread::spawn(move || {
                let (code, ctype, body) = handle(req.method().as_str(), req.uri().path(), req.body(), &a);
                let resp = wry::http::Response::builder().status(code).header("Content-Type", ctype).header("Cache-Control", "no-store")
                    .body(Cow::Owned(body)).unwrap();
                responder.respond(resp);
            });
        })
        .with_url(if cfg!(windows) { "http://app.localhost/" } else { "app://localhost/" });
    #[cfg(windows)]
    let _view = { // arguments du moteur web : STRAS_ARGS permet d'en tester sans recompiler
        use wry::WebViewBuilderExtWindows;
        _view.with_additional_browser_args(std::env::var("STRAS_ARGS").unwrap_or_else(|_| "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".into()))
    };
    let _view = _view
        .build(&window)
        .unwrap_or_else(|e| die(&format!("WebView2 indisponible : {e}\nInstalle le runtime Microsoft Edge WebView2.")));
    event_loop.run(move |ev, _, cf| {
        *cf = ControlFlow::Wait;
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = ev { *cf = ControlFlow::Exit; }
    });
}
