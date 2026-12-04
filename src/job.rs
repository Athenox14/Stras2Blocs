//! Chaîne complète : zone -> tuiles -> téléchargement (parallèle) -> repère commun -> conversion -> assemblage -> export.
//! Publie au fil de l'eau (struct `Live`) la maquette texturée de chaque tuile puis ses blocs, pour l'affichage progressif.

use crate::convert::{self, MatInfo, Obj, ResolvedMat, TileVox, TILE};
use crate::geo::{self, Affine, TileInfo};
use crate::{glb, schem};
use image::RgbImage;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Default)]
pub struct Status {
    pub state: String, pub text: String, pub progress: f64, pub error: String, pub log: Vec<String>, pub tiles: Vec<String>,
    pub frame: serde_json::Value, pub meshes_ready: Vec<usize>, pub chunks_ready: Vec<usize>,
}
pub type Shared = Arc<Mutex<Status>>;

/// Données publiées pendant la génération (maquette par tuile, textures, blocs par tuile).
#[derive(Default)]
pub struct Live { pub meshes: Vec<Option<Vec<u8>>>, pub textures: Vec<Vec<u8>>, pub chunks: Vec<Option<Vec<u8>>> }
pub type LiveShared = Arc<Mutex<Live>>;

fn set(s: &Shared, text: &str, progress: f64) { let mut g = s.lock().unwrap(); g.text = text.to_string(); g.progress = progress; }
pub fn log(s: &Shared, line: &str) {
    println!("{line}");
    // journal fichier (diagnostic d'un arrêt brutal) : dossier temporaire, stras2blocks.log
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("stras2blocks.log")) { let _ = writeln!(f, "{line}"); } let mut g = s.lock().unwrap(); g.log.push(line.to_string()); if g.log.len() > 200 { g.log.remove(0); } }

#[derive(Clone)]
pub struct Config { pub cache: PathBuf, pub mirror: Option<PathBuf>, pub base_url: Option<String> }

#[derive(Clone)]
pub struct Params { pub lat: f64, pub lon: f64, pub radius: f64, pub angle: f64, pub shade: f32, pub warm: f32, pub tiles: Option<Vec<String>> }

/// `vox` : volume creux (voir `sparse`) ; le volume dense (jusqu'à 200 Mo) n'existe que le temps d'un calcul ou d'un enregistrement
pub struct Zone { pub meta: String, pub vox: Vec<u8>, pub dims: (usize, usize, usize), pub name: String, pub filename: String }
impl Zone {
    /// le .schem n'est écrit (gzip) qu'à l'enregistrement : la rotation reste instantanée
    pub fn schem(&self) -> Vec<u8> {
        let n = self.dims.0 * self.dims.1 * self.dims.2;
        let mut vol = vec![0u16; n];
        let cnt = u32::from_le_bytes(self.vox[0..4].try_into().unwrap()) as usize;
        let (idx, codes) = (&self.vox[4..4 + 4 * cnt], &self.vox[4 + 4 * cnt..]);
        for k in 0..cnt {
            let i = u32::from_le_bytes(idx[4 * k..4 * k + 4].try_into().unwrap()) as usize;
            vol[i] = u16::from_le_bytes(codes[2 * k..2 * k + 2].try_into().unwrap());
        }
        schem::export(&vol, self.dims.0, self.dims.1, self.dims.2, &self.name).schem
    }
}

/// Volume creux : u32 n, puis n indices u32, puis n codes u16 (little-endian). Le sol étant creux, c'est ~100 fois plus petit que le volume dense.
fn sparse(vol: &[u16]) -> Vec<u8> {
    let parts: Vec<(Vec<u32>, Vec<u16>)> = vol.par_chunks(1 << 20).enumerate().map(|(ci, ch)| {
        let (mut ix, mut cs) = (Vec::new(), Vec::new());
        for (k, &c) in ch.iter().enumerate() { if c != 0 { ix.push(((ci << 20) + k) as u32); cs.push(c); } }
        (ix, cs)
    }).collect();
    let n: usize = parts.iter().map(|p| p.0.len()).sum();
    let mut out = Vec::with_capacity(4 + 6 * n);
    out.extend((n as u32).to_le_bytes());
    for p in &parts { for i in &p.0 { out.extend(i.to_le_bytes()); } }
    for p in &parts { for c in &p.1 { out.extend(c.to_le_bytes()); } }
    out
}

/// Mémoire d'une génération : nuage de points colorés de la zone, pour la refaire à un autre angle sans rien relire.
/// Les points vivent sur disque (cache/zone.pts) et ne sont chargés en mémoire que le temps d'un calcul : ~0 Mo au repos.
pub struct Cache {
    pub pts_file: PathBuf, pub npts: usize, pub wc: usize, pub lc: usize, pub hg: usize, pub name: String, pub tiles: Vec<String>,
    pub lat: f64, pub lon: f64, pub radius: f64, pub meshes: usize, pub textures: usize, pub note: String,
    /// direction du soleil estimée à la 1re voxélisation (repère non tourné), réutilisée à chaque rotation
    pub sun: Mutex<Option<(f32, f32)>>,
}
impl Cache {
    fn load(&self) -> Result<Vec<convert::Pt>, String> {
        let mut f = File::open(&self.pts_file).map_err(|e| format!("points de la zone : {e}"))?;
        let mut v: Vec<convert::Pt> = Vec::with_capacity(self.npts);
        // Pt est un type de données brutes (#[repr(C)], 16 octets, toute valeur d'octets valide) : lecture directe
        let buf = unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, self.npts * std::mem::size_of::<convert::Pt>()) };
        f.read_exact(buf).map_err(|e| format!("points de la zone : {e}"))?;
        unsafe { v.set_len(self.npts); }
        Ok(v)
    }
}
fn write_pts(w: &mut impl Write, pts: &[convert::Pt]) -> std::io::Result<()> {
    w.write_all(unsafe { std::slice::from_raw_parts(pts.as_ptr() as *const u8, std::mem::size_of_val(pts)) })
}

// ------------------------------------------------------------------ téléchargement
fn valid_zip(p: &Path) -> bool { File::open(p).ok().and_then(|f| zip::ZipArchive::new(f).ok()).is_some() }

type Dl = Mutex<Vec<(f64, f64)>>; // (reçu, total) par tuile
fn dl_set(st: &Shared, dl: &Dl, i: usize, got: f64, total: f64) {
    let mut v = dl.lock().unwrap();
    v[i] = (got, total);
    let (g, t) = v.iter().fold((0.0, 0.0), |a, x| (a.0 + x.0, a.1 + x.1));
    drop(v);
    set(st, &format!("Téléchargement : {:.0} / {:.0} Mo", g / 1e6, t / 1e6), 0.35 * (g / t.max(1.0)).min(1.0));
}

/// GLB compact d'une tuile (voir glb.rs) : en-tête « glTF »
fn is_glb(p: &Path) -> bool {
    let mut h = [0u8; 4];
    File::open(p).and_then(|mut f| f.read_exact(&mut h)).is_ok() && &h == b"glTF"
}
/// l'archive a pu être remplacée par son GLB compact entre-temps
fn resolve(p: &Path) -> PathBuf { if p.exists() { p.to_path_buf() } else { p.with_extension("glb") } }

fn get_zip(t: &TileInfo, cfg: &Config, st: &Shared, dl: &Dl, i: usize) -> Result<PathBuf, String> {
    for d in cfg.mirror.iter().chain(std::iter::once(&cfg.cache)) {
        let p = d.join(format!("{}.glb", t.id));
        if p.is_file() && is_glb(&p) { log(st, &format!("{} : tuile compacte déjà disponible", t.id)); dl_set(st, dl, i, 1.0, 1.0); return Ok(p); }
    }
    let name = format!("{}.zip", t.id);
    for d in cfg.mirror.iter().chain(std::iter::once(&cfg.cache)) {
        let p = d.join(&name);
        if p.is_file() && valid_zip(&p) { log(st, &format!("{} : archive déjà disponible", t.id)); dl_set(st, dl, i, 1.0, 1.0); return Ok(p); }
    }
    std::fs::create_dir_all(&cfg.cache).map_err(|e| format!("dossier de cache : {e}"))?;
    let url = match &cfg.base_url { Some(b) => format!("{}/{}", b.trim_end_matches('/'), name), None => t.url.clone() };
    let dest = cfg.cache.join(&name);
    let part = cfg.cache.join(format!("{name}.part"));
    let agent = ureq::AgentBuilder::new()
        .tls_connector(Arc::new(native_tls::TlsConnector::new().map_err(|e| e.to_string())?))
        .timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(60)).user_agent("strasbourg-schem/1.0").build();
    let mut last = String::new();
    for attempt in 1..=3 {
        log(st, &format!("{} : téléchargement ({attempt}/3) {url}", t.id));
        match (|| -> Result<(), String> {
            let resp = agent.get(&url).call().map_err(|e| e.to_string())?;
            let total: f64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let mut rd = resp.into_reader();
            let mut f = File::create(&part).map_err(|e| e.to_string())?;
            let (mut buf, mut got) = (vec![0u8; 1 << 20], 0f64);
            loop {
                let n = rd.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 { break; }
                f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                got += n as f64;
                dl_set(st, dl, i, got, if total > 0.0 { total } else { got.max(100e6) });
            }
            drop(f);
            if !valid_zip(&part) { return Err("archive invalide ou incomplète".into()); }
            std::fs::rename(&part, &dest).map_err(|e| e.to_string())
        })() {
            Ok(()) => return Ok(dest),
            Err(e) => { last = e; log(st, &format!("  échec : {last}")); std::thread::sleep(Duration::from_secs(2 * attempt)); }
        }
    }
    let _ = std::fs::remove_file(&part);
    Err(format!("Téléchargement impossible de {} ({last}). Télécharge le zip à la main ({}) et place-le dans {}", t.id, t.url, cfg.cache.display()))
}

// ------------------------------------------------------------------ lecture d'une archive de tuile
fn base_lower(p: &str) -> String { p.rsplit(['/', '\\']).next().unwrap_or(p).to_lowercase() }

fn read_entry(ar: &mut zip::ZipArchive<File>, i: usize) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    ar.by_index(i).map_err(|e| e.to_string())?.read_to_end(&mut v).map_err(|e| e.to_string())?;
    Ok(v)
}

/// maillage + matériaux (sans les textures, lues plus tard)
fn load_head(zip_path: &Path) -> Result<(Obj, HashMap<String, MatInfo>), String> {
    let zip_path = &resolve(zip_path);
    if zip_path.extension().is_some_and(|e| e == "glb") { return glb::read_mesh(&std::fs::read(zip_path).map_err(|e| e.to_string())?); }
    let mut ar = zip::ZipArchive::new(File::open(zip_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let (mut obj_i, mut obj_size, mut mtl_i) = (None, 0u64, None);
    for i in 0..ar.len() {
        let f = ar.by_index(i).map_err(|e| e.to_string())?;
        let n = f.name().to_lowercase();
        if n.ends_with(".obj") && f.size() >= obj_size { obj_i = Some(i); obj_size = f.size(); }
        if n.ends_with(".mtl") && mtl_i.is_none() { mtl_i = Some(i); }
    }
    let obj_i = obj_i.ok_or("aucun fichier .obj dans l'archive")?;
    let obj = convert::parse_obj(&String::from_utf8_lossy(&read_entry(&mut ar, obj_i)?));
    let mtl = match mtl_i { Some(i) => convert::parse_mtl(&String::from_utf8_lossy(&read_entry(&mut ar, i)?)), None => HashMap::new() };
    Ok((obj, mtl))
}

/// textures utilisées par les matériaux, décodées en parallèle
fn load_images(zip_path: &Path, mtl: &HashMap<String, MatInfo>) -> Result<HashMap<String, RgbImage>, String> {
    let zip_path = &resolve(zip_path);
    if zip_path.extension().is_some_and(|e| e == "glb") { return glb::read_textures(&std::fs::read(zip_path).map_err(|e| e.to_string())?); }
    let mut ar = zip::ZipArchive::new(File::open(zip_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let wanted: HashSet<String> = mtl.values().filter_map(|m| m.map.as_ref().map(|s| base_lower(s))).collect();
    let mut raw: Vec<(String, Vec<u8>)> = vec![];
    for i in 0..ar.len() {
        let n = base_lower(ar.by_index(i).map_err(|e| e.to_string())?.name());
        if wanted.contains(&n) && !raw.iter().any(|r| r.0 == n) { raw.push((n, read_entry(&mut ar, i)?)); }
    }
    raw.into_par_iter().map(|(n, b)| image::load_from_memory(&b).map(|im| (n.clone(), im.to_rgb8())).map_err(|e| format!("texture {n} : {e}"))).collect()
}

fn thumb_jpeg(img: &RgbImage, max: u32) -> Vec<u8> {
    let small;
    let src = if img.width() > max {
        small = image::imageops::resize(img, max, max * img.height() / img.width(), image::imageops::FilterType::Triangle);
        &small
    } else { img };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(src).ok();
    out
}

/// Remplace l'archive d'une tuile (OBJ + JPEG, ~22 Mo) par son GLB compact (géométrie meshopt + textures AVIF q65).
/// L'archive n'est supprimée qu'après relecture complète du GLB (nombre de triangles, emprise, dimensions et couleurs des textures).
/// `dry_run` : écrit dans le dossier temporaire et garde l'archive (essai). Renvoie un compte rendu.
pub fn compact_tile(cfg: &Config, id: &str, dry_run: bool) -> Result<String, String> {
    let zip = cfg.cache.join(format!("{id}.zip"));
    let dest = if dry_run { std::env::temp_dir().join(format!("{id}.glb")) } else { cfg.cache.join(format!("{id}.glb")) };
    if !zip.is_file() { return Ok(format!("{id} : pas d'archive à compacter")); }
    if !dry_run && dest.is_file() { let _ = std::fs::remove_file(&zip); return Ok(format!("{id} : déjà compacte")); }
    let t0 = std::time::Instant::now();
    let (obj, mtl) = load_head(&zip)?;
    let images = load_images(&zip, &mtl)?;
    let bytes = glb::write(&obj, &mtl, &images, &base_lower)?;
    let t_write = t0.elapsed().as_secs_f32();

    // vérification : on relit ce qu'on vient d'écrire
    let t1 = std::time::Instant::now();
    let (o2, _) = glb::read_mesh(&bytes)?;
    let back = glb::read_textures(&bytes)?;
    let t_read = t1.elapsed().as_secs_f32();
    if o2.fv.len() != obj.fv.len() { return Err(format!("{id} : nombre de triangles différent ({} / {})", o2.fv.len(), obj.fv.len())); }
    let bbox = |o: &Obj| { let (mut mn, mut mx) = ([f64::MAX; 3], [f64::MIN; 3]); for p in &o.v { for k in 0..3 { mn[k] = mn[k].min(p[k]); mx[k] = mx[k].max(p[k]); } } (mn, mx) };
    let ((a0, a1), (b0, b1)) = (bbox(&obj), bbox(&o2));
    let dev = (0..3).map(|k| (a0[k] - b0[k]).abs().max((a1[k] - b1[k]).abs())).fold(0.0, f64::max);
    if dev > 0.05 { return Err(format!("{id} : emprise décalée de {:.1} cm après compression", dev * 100.0)); }
    let mut worst = 0f64;
    for (k, im) in &images {
        let stem = k.rsplit_once('.').map_or(k.as_str(), |s| s.0);
        let dec = back.get(&format!("{stem}.avif")).ok_or_else(|| format!("{id} : texture {k} absente du GLB"))?;
        if dec.dimensions() != im.dimensions() { return Err(format!("{id} : texture {k} de taille différente")); }
        let (mut s, mut n) = (0f64, 0f64);
        for (p, q) in im.as_raw().iter().zip(dec.as_raw().iter()).step_by(97) { s += (*p as f64 - *q as f64).abs(); n += 1.0; }
        worst = worst.max(s / n.max(1.0));
    }
    if worst > 6.0 { return Err(format!("{id} : couleurs des textures trop éloignées après AVIF (écart moyen {worst:.1}/255)")); }

    let tmp = dest.with_extension("glb.part");
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    let (zs, gs) = (std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0), bytes.len() as u64);
    if !dry_run { std::fs::remove_file(&zip).map_err(|e| format!("{id} : suppression de l'archive : {e}"))?; }
    Ok(format!("{id} : {:.1} Mo -> {:.1} Mo ({:.0} %), écriture {t_write:.1}s, relecture {t_read:.1}s, emprise {:.2} cm, écart couleur {worst:.2}/255",
        zs as f64 / 1e6, gs as f64 / 1e6, gs as f64 / zs.max(1) as f64 * 100.0, dev * 100.0))
}

struct Head { info: TileInfo, zip: PathBuf, obj: Obj, mtl: HashMap<String, MatInfo>, geom: (f64, f64, i32, usize) }

/// blocs d'une tuile dans la zone : 6 i32 (x, y, z, nx, ny, nz) puis u16 [y][z][x]
fn make_chunk(v: &TileVox, lc: usize) -> Vec<u8> {
    let z0 = if v.w == 0 { 0 } else { lc - v.gy0 - v.l };
    let mut out: Vec<u8> = Vec::new();
    for k in [v.gx0, 0, z0, v.w, if v.w == 0 { 0 } else { v.h }, v.l] { out.extend((k as i32).to_le_bytes()); }
    out.extend(sparse(&v.vol)); // cases non vides seulement : (indice dans la fenêtre, code)
    out
}

/// Zone complète à l'angle voulu, à partir du nuage de points : étapes parallèles, bien en dessous de la seconde.
pub fn finish(c: &Cache, angle: f64, warm: f32, shade: f32) -> Result<Zone, String> {
    let (wc, lc, hg) = (c.wc, c.lc, c.hg);
    let fr = convert::Frame::new(0.0, 0.0, angle, wc as f64, lc as f64);
    let sun = *c.sun.lock().unwrap();
    let pts = c.load()?;
    let v = convert::voxelize(&pts, &fr, hg, warm, 7, true, shade, sun);
    drop(pts);
    if sun.is_none() { *c.sun.lock().unwrap() = v.sun; }
    if v.w == 0 { return Err("Zone vide : aucun bloc dans ce rectangle.".into()); }
    let mut cvol = if v.w == wc && v.l == lc { v.vol } else {
        let mut full = vec![0u16; hg * lc * wc];
        let z0 = lc - v.gy0 - v.l;
        for y in 0..v.h { for z in 0..v.l {
            let o = (y * lc + z0 + z) * wc + v.gx0;
            full[o..o + v.w].copy_from_slice(&v.vol[(y * v.l + z) * v.w..(y * v.l + z + 1) * v.w]);
        } }
        full
    };
    let top = (0..hg).rev().find(|&y| cvol[y * lc * wc..(y + 1) * lc * wc].iter().any(|&b| b != 0)).map_or(0, |y| y + 1);
    if top == 0 { return Err("Zone vide : aucun bloc dans ce rectangle.".into()); }
    cvol.truncate(top * lc * wc);
    let hc = top;
    let mut hist = vec![0u64; crate::blocks::code_count()];
    for &b in &cvol { hist[b as usize] += 1; }
    let counts: Vec<serde_json::Value> = hist.iter().enumerate().filter(|(i, &n)| *i == 0 || n > 0).map(|(i, n)| serde_json::json!([crate::blocks::state_name(i as u16), n])).collect();
    let (names, rgb) = crate::blocks::names_rgb();
    let meta = serde_json::json!({
        "rgb": rgb, "w": wc, "h": hc, "l": lc, "names": names, "counts": counts, "tiles": c.tiles,
        "crop": format!("{wc} x {lc} m, rotation {angle:.1}°, {}", c.note), "meshes": c.meshes, "textures": c.textures,
        "lat": c.lat, "lon": c.lon, "radius": c.radius, "angle": angle,
    }).to_string();
    Ok(Zone { meta, vox: sparse(&cvol), dims: (wc, hc, lc), name: c.name.clone(), filename: format!("{}.schem", c.name) })
}

// ------------------------------------------------------------------ pipeline
pub fn run(index: &[TileInfo], cfg: &Config, p: &Params, st: &Shared, live: &LiveShared) -> Result<(Zone, Cache), String> {
    // 1. tuiles
    // un carré tourné tient dans un cercle de rayon r*sqrt(2) : on prend ces tuiles pour pouvoir tourner la zone ensuite sans rien retélécharger
    let mut sel_r = p.radius * std::f64::consts::SQRT_2;
    let tiles: Vec<TileInfo> = match &p.tiles {
        Some(ids) => {
            let mut v = vec![];
            for id in ids { v.push(index.iter().find(|t| t.id.eq_ignore_ascii_case(id)).cloned().ok_or(format!("tuile {id} absente de l'index"))?); }
            v
        }
        None => {
            let big = geo::select_tiles(index, p.lat, p.lon, sel_r);
            if big.len() <= 16 { big } else { sel_r = p.radius; geo::select_tiles(index, p.lat, p.lon, sel_r) }
        }
    };
    if tiles.is_empty() { return Err("Aucune tuile ne couvre ces coordonnées (hors du périmètre du photomaillage de Strasbourg ?).".into()); }
    if tiles.len() > 16 { return Err(format!("{} tuiles nécessaires : zone trop grande (maximum 16). Réduis le rayon.", tiles.len())); }
    { let mut g = st.lock().unwrap(); g.tiles = tiles.iter().map(|t| t.id.clone()).collect(); }
    log(st, &format!("{} tuile(s) : {}", tiles.len(), tiles.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(", ")));
    let n = tiles.len();

    // 2. téléchargements en parallèle + lecture des maillages
    let dl: Dl = Mutex::new(vec![(0.0, 100e6); n]);
    let io = rayon::ThreadPoolBuilder::new().num_threads(n.min(4)).build().map_err(|e| e.to_string())?;
    let heads: Vec<Result<Head, String>> = io.install(|| tiles.par_iter().enumerate().map(|(i, t)| {
        let zip = get_zip(t, cfg, st, &dl, i)?;
        let (obj, mtl) = load_head(&zip).map_err(|e| format!("{} : {e}", t.id))?;
        let geom = convert::tile_geom(&obj).map_err(|e| format!("{} : {e}", t.id))?;
        Ok(Head { info: t.clone(), zip, obj, mtl, geom })
    }).collect());
    let heads: Vec<Head> = heads.into_iter().collect::<Result<_, _>>()?;

    // 3. repère de la zone : fenêtre tournée de `angle`, connue dès maintenant (l'affichage peut commencer)
    set(st, "Préparation de la zone…", 0.36);
    let t = TILE as f64;
    let offs: HashSet<(i64, i64)> = heads.iter().map(|h| (((h.geom.0 / t).round() as i64) - h.info.xi as i64, ((h.geom.1 / t).round() as i64) - h.info.yi as i64)).collect();
    if offs.len() > 1 { log(st, &format!("ATTENTION : décalage identifiant/repère local non constant {offs:?} : tuiles possiblement mal placées entre elles")); }
    let (bx0, bx1) = (heads.iter().map(|h| h.geom.0).fold(f64::MAX, f64::min), heads.iter().map(|h| h.geom.0).fold(f64::MIN, f64::max) + t);
    let (by0, by1) = (heads.iter().map(|h| h.geom.1).fold(f64::MAX, f64::min), heads.iter().map(|h| h.geom.1).fold(f64::MIN, f64::max) + t);
    let minoz = heads.iter().map(|h| h.geom.2).min().unwrap();
    let hg = heads.iter().map(|h| (h.geom.2 - minoz) as usize + h.geom.3).max().unwrap();
    let (mut cx, mut cy, mut wc, mut lc) = ((bx0 + bx1) / 2.0, (by0 + by1) / 2.0, (bx1 - bx0) as usize, (by1 - by0) as usize);
    let (mut angle, mut note) = (0.0, "tuiles entières".to_string());
    if p.tiles.is_none() {
        let mut pairs = vec![];
        for h in &heads {
            if h.info.ring.len() < 4 { continue; }
            let (ox, oy) = (h.geom.0, h.geom.1);
            let local = [[ox, oy], [ox + t, oy], [ox + t, oy + t], [ox, oy + t]];
            for k in 0..4 { pairs.push((h.info.ring[k], local[k])); }
        }
        match Affine::fit(&pairs) {
            Some(af) if af.max_err <= 3.0 => {
                let [xc, yc] = af.to_local(p.lon, p.lat);
                (cx, cy, wc, lc, angle) = (xc, yc, (2.0 * p.radius).ceil() as usize, (2.0 * p.radius).ceil() as usize, p.angle);
                note = format!("{wc} x {lc} m, rotation {angle:.1}° (erreur de géoréférencement {:.2} m)", af.max_err);
            }
            Some(af) => log(st, &format!("ATTENTION : géoréférencement incertain ({:.1} m) : tuiles entières conservées", af.max_err)),
            None => log(st, "ATTENTION : géoréférencement impossible : tuiles entières conservées"),
        }
    }
    let rad = if p.tiles.is_none() && angle == p.angle && wc as f64 == (2.0 * p.radius).ceil() { sel_r + 2.0 } else { (wc as f64).hypot(lc as f64) / 2.0 + 2.0 };
    let fr0 = convert::Frame::new(cx, cy, 0.0, wc as f64, lc as f64); // maquette : repère non tourné, la rotation se fait à l'affichage
    let bound = (rad - wc.min(lc) as f64 / 2.0).max(0.0) + 2.0;
    let fy = minoz as f64;
    log(st, &format!("zone : {wc} x {hg} x {lc}, rotation {angle:.1}°, {note}"));
    *live.lock().unwrap() = Live { meshes: vec![None; n], textures: vec![], chunks: vec![None; n] };
    st.lock().unwrap().frame = serde_json::json!({ "w": wc, "h": hg, "l": lc, "tiles": n });

    // 4. tuile par tuile : maquette texturée, puis échantillonnage et blocs (parallèles sur tous les coeurs)
    set(st, "Conversion des tuiles en blocs…", 0.40);
    let pts_file = cfg.cache.join("zone.pts");
    std::fs::create_dir_all(&cfg.cache).map_err(|e| format!("dossier de cache : {e}"))?;
    let mut pts_w = std::io::BufWriter::new(File::create(&pts_file).map_err(|e| format!("points de la zone : {e}"))?);
    let mut npts = 0usize;
    // résolution des textures de la maquette selon le nombre de tuiles : garde la mémoire de l'affichage raisonnable
    let tmax: u32 = if n <= 4 { 1536 } else if n <= 9 { 1024 } else { 768 };
    let fr = convert::Frame::new(0.0, 0.0, angle, wc as f64, lc as f64);
    for (i, h) in heads.iter().enumerate() {
        let id = &h.info.id;
        let images = load_images(&h.zip, &h.mtl).map_err(|e| format!("{id} : {e}"))?;
        let thumbs: Vec<(&String, Vec<u8>)> = images.par_iter().map(|(k, im)| (k, thumb_jpeg(im, tmax))).collect();
        let mats: Vec<MatInfo> = h.obj.mats.iter().map(|m| h.mtl.get(m).cloned().unwrap_or(MatInfo { kd: [0.5; 3], map: None })).collect();
        let ids: HashMap<&String, i32> = { let mut lv = live.lock().unwrap(); thumbs.iter().map(|(k, b)| { lv.textures.push(b.clone()); (*k, lv.textures.len() as i32 - 1) }).collect() };
        let tex_ids: Vec<i32> = mats.iter().map(|m| m.map.as_ref().and_then(|s| ids.get(&base_lower(s)).copied()).unwrap_or(-1)).collect();
        let mesh = convert::build_mesh_bin(&h.obj, &tex_ids, &|q: [f64; 3]| { let (x, y) = fr0.q(q[0], q[1]); [x as f32, (q[2] - fy) as f32, (lc as f64 - y) as f32] }, [-bound as f32, -bound as f32], [wc as f32 + bound as f32, lc as f32 + bound as f32]);
        live.lock().unwrap().meshes[i] = Some(mesh);
        st.lock().unwrap().meshes_ready.push(i);
        let resolved: Vec<ResolvedMat> = mats.iter().map(|m| ResolvedMat { kd: m.kd, tex: m.map.as_ref().and_then(|s| images.get(&base_lower(s))) }).collect();
        let pts = convert::sample_tile(&h.obj, &resolved, 7 + i as u64, cx, cy, minoz, rad);
        log(st, &format!("{id} : {} échantillons", pts.len()));
        let vox = convert::voxelize(&pts, &fr, hg, p.warm, 7, false, 0.0, None); // aperçu par tuile : sans correction d'ombre
        live.lock().unwrap().chunks[i] = Some(make_chunk(&vox, lc));
        st.lock().unwrap().chunks_ready.push(i);
        write_pts(&mut pts_w, &pts).map_err(|e| format!("points de la zone : {e}"))?;
        npts += pts.len();
        drop(pts);
        set(st, &format!("Conversion : {}/{} tuiles", i + 1, n), 0.40 + 0.50 * (i + 1) as f64 / n as f64);
    }
    drop(heads);
    pts_w.flush().map_err(|e| format!("points de la zone : {e}"))?;
    drop(pts_w);

    // 5. zone finale (une seule voxélisation pour toutes les tuiles : pas de raccord) + mémoire pour la rotation
    set(st, "Assemblage…", 0.95);
    let name = match &p.tiles { Some(v) => v.join("_"), None => format!("strasbourg_{:.5}_{:.5}", p.lat, p.lon) };
    let ntex = live.lock().unwrap().textures.len();
    let cache = Cache { pts_file, npts, wc, lc, hg, name, tiles: tiles.iter().map(|t| t.id.clone()).collect(), lat: p.lat, lon: p.lon, radius: p.radius, meshes: n, textures: ntex, note, sun: Mutex::new(None) };
    let zone = finish(&cache, angle, p.warm, p.shade)?;
    log(st, &format!("zone finale : {} x {} x {} blocs", zone.dims.0, zone.dims.1, zone.dims.2));
    set(st, "Terminé", 1.0);
    Ok((zone, cache))
}
