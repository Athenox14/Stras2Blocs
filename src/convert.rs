//! OBJ texturé (une dalle de 250 x 250 m) -> voxels de 1 m -> blocs Minecraft.
//! Port du convertisseur Python (mesh2schem.py) : échantillonnage dense des triangles, couleurs lues dans les
//! textures, classes (sol / toit / mur / végétation), correction des façades chaudes, lissage 3x3x3,
//! affectation au bloc le plus proche en Lab, remplissage du sol.

use crate::blocks::{blocks, is_off, slab_code, stair_code};
use rayon::prelude::*;
use image::RgbImage;
use std::collections::HashMap;

pub const TILE: usize = 250;

// ------------------------------------------------------------------ OBJ / MTL
pub struct Obj {
    pub v: Vec<[f64; 3]>,
    pub vt: Vec<[f32; 2]>,
    pub fv: Vec<[u32; 3]>,
    pub ft: Vec<[u32; 3]>, // u32::MAX = pas de coordonnée de texture
    pub fm: Vec<u16>,
    pub mats: Vec<String>,
}

pub fn parse_obj(text: &str) -> Obj {
    let mut o = Obj { v: vec![], vt: vec![], fv: vec![], ft: vec![], fm: vec![], mats: vec![] };
    let mut cur: u16 = 0;
    o.mats.push(String::new()); // matériau implicite (faces avant tout usemtl)
    for line in text.lines() {
        let mut it = line.split_ascii_whitespace();
        match it.next() {
            Some("v") => {
                let p: Vec<f64> = it.take(3).filter_map(|s| s.parse().ok()).collect();
                if p.len() == 3 { o.v.push([p[0], p[1], p[2]]); }
            }
            Some("vt") => {
                let p: Vec<f32> = it.take(2).filter_map(|s| s.parse().ok()).collect();
                if p.len() == 2 { o.vt.push([p[0], p[1]]); }
            }
            Some("usemtl") => {
                let name = line["usemtl".len()..].trim().to_string();
                cur = match o.mats.iter().position(|m| *m == name) {
                    Some(i) => i as u16,
                    None => { o.mats.push(name); (o.mats.len() - 1) as u16 }
                };
            }
            Some("f") => {
                let mut vs: Vec<(u32, u32)> = Vec::with_capacity(4);
                for tok in it {
                    let mut p = tok.split('/');
                    let vi = p.next().and_then(|s| s.parse::<i64>().ok());
                    let ti = p.next().and_then(|s| if s.is_empty() { None } else { s.parse::<i64>().ok() });
                    if let Some(vi) = vi {
                        let vi = if vi < 0 { o.v.len() as i64 + vi } else { vi - 1 } as u32;
                        let ti = ti.map(|t| if t < 0 { o.vt.len() as i64 + t } else { t - 1 } as u32).unwrap_or(u32::MAX);
                        vs.push((vi, ti));
                    }
                }
                for i in 1..vs.len().saturating_sub(1) {
                    o.fv.push([vs[0].0, vs[i].0, vs[i + 1].0]);
                    o.ft.push([vs[0].1, vs[i].1, vs[i + 1].1]);
                    o.fm.push(cur);
                }
            }
            _ => {}
        }
    }
    o
}

#[derive(Clone, Default)]
pub struct MatInfo { pub kd: [f32; 3], pub map: Option<String> }

pub fn parse_mtl(text: &str) -> HashMap<String, MatInfo> {
    let mut out = HashMap::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(n) = line.strip_prefix("newmtl") {
            let n = n.trim().to_string();
            out.insert(n.clone(), MatInfo { kd: [0.5, 0.5, 0.5], map: None });
            cur = Some(n);
        } else if let (Some(c), Some(rest)) = (&cur, line.strip_prefix("Kd")) {
            let k: Vec<f32> = rest.split_ascii_whitespace().take(3).filter_map(|s| s.parse().ok()).collect();
            if k.len() == 3 { out.get_mut(c).unwrap().kd = [k[0], k[1], k[2]]; }
        } else if let (Some(c), Some(rest)) = (&cur, line.strip_prefix("map_Kd")) {
            out.get_mut(c).unwrap().map = Some(rest.trim().to_string());
        }
    }
    out
}

// ------------------------------------------------------------------ couleur
pub fn srgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    let lin = |c: f32| { let c = c / 255.0; if c > 0.04045 { ((c + 0.055) / 1.055).powf(2.4) } else { c / 12.92 } };
    let (r, g, b) = (lin(rgb[0]), lin(rgb[1]), lin(rgb[2]));
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

// ------------------------------------------------------------------ aléatoire déterministe (indépendant de l'ordre)
fn splitmix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 = splitmix(self.0); self.0 }
    fn f32(&mut self) -> f32 { (self.next() >> 40) as f32 / 16777216.0 }
}
fn hash3(x: i64, y: i64, z: i64, salt: u64) -> u64 {
    splitmix((x as u64).wrapping_mul(0x9E3779B1) ^ splitmix((y as u64).wrapping_mul(0x85EBCA77) ^ splitmix((z as u64).wrapping_add(salt))))
}
/// bruit ~ N(0, sigma), approximé par 4 uniformes (Irwin-Hall)
fn gauss(h: u64, sigma: f32) -> f32 {
    let s: f32 = (0..4).map(|i| ((h >> (i * 16)) & 0xFFFF) as f32 / 65535.0).sum();
    (s - 2.0) / 0.57735 * sigma
}

// ------------------------------------------------------------------ résultat d'une tuile
/// Repère de la zone : rotation de `angle` degrés (antihoraire vue du dessus) autour de (cx, cy), origine au coin sud-ouest d'une fenêtre w x l.
pub struct Frame { pub cx: f64, pub cy: f64, pub cos: f64, pub sin: f64, pub w: f64, pub l: f64 }
impl Frame {
    pub fn new(cx: f64, cy: f64, angle_deg: f64, w: f64, l: f64) -> Frame { let a = angle_deg.to_radians(); Frame { cx, cy, cos: a.cos(), sin: a.sin(), w, l } }
    pub fn q(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x - self.cx, y - self.cy);
        (self.cos * dx - self.sin * dy + self.w / 2.0, self.sin * dx + self.cos * dy + self.l / 2.0)
    }
}

/// Blocs dans le repère de la zone : fenêtre de w x l cases dont le coin est (gx0, gy0), h cases de haut.
pub struct TileVox {
    pub vol: Vec<u16>, // [y][z][x], indices : 0 = air, 1 + index de BLOCKS
    pub h: usize,
    pub gx0: usize,
    pub gy0: usize,
    pub w: usize,
    pub l: usize,
    /// soleil estimé (azimuth en degrés antihoraire depuis l'est dans le repère non tourné, élévation) ; None si aucune ombre exploitable
    pub sun: Option<(f32, f32)>,
}

pub struct ResolvedMat<'a> { pub kd: [f32; 3], pub tex: Option<&'a RgbImage> }

const CLS_GROUND: u8 = 0;
const CLS_ROOF: u8 = 1;
const CLS_WALL: u8 = 2;
const CLS_FOLIAGE: u8 = 3;
const SAT: f32 = 1.35;
const WEIGHT: [f32; 3] = [1.0, 1.8, 1.8];
/// surface représentée par un échantillon (m²)
const SAMPLE_AREA: f64 = 0.1;

/// origine locale de la tuile (multiples de 250 m), altitude de base et hauteur en voxels
pub fn tile_geom(obj: &Obj) -> Result<(f64, f64, i32, usize), String> {
    if obj.fv.is_empty() || obj.v.is_empty() { return Err("maillage vide".into()); }
    let (mut mn, mut mx) = ([f64::MAX; 3], [f64::MIN; 3]);
    for p in &obj.v { for k in 0..3 { mn[k] = mn[k].min(p[k]); mx[k] = mx[k].max(p[k]); } }
    let t = TILE as f64;
    let ox = (((mn[0] + mx[0]) / 2.0) / t).floor() * t;
    let oy = (((mn[1] + mx[1]) / 2.0) / t).floor() * t;
    let oz = mn[2].floor() as i32;
    Ok((ox, oy, oz, ((mx[2] - oz as f64).floor() as usize) + 1))
}

/// Échantillon de surface (~1 pour 0,04 m²) : position relative au centre de la zone (z relatif à la base), couleur, |nz|.
/// Ce nuage de points colorés est conservé : tourner la zone ne demande plus de relire les textures.
#[derive(Clone, Copy)]
#[repr(C)] // 16 octets sans remplissage : écrit / relu tel quel sur disque (job.rs)
pub struct Pt { pub x: f32, pub y: f32, pub z: f32, pub rgb: [u8; 3], pub nz: u8 }

/// Échantillonne les triangles situés dans le disque de rayon `rad` autour de (cx, cy) ; en parallèle, déterministe.
pub fn sample_tile(obj: &Obj, mats: &[ResolvedMat], seed: u64, cx: f64, cy: f64, minoz: i32, rad: f64) -> Vec<Pt> {
    let r2 = rad * rad;
    (0..obj.fv.len()).into_par_iter().flat_map_iter(|i| {
        let mut out: Vec<Pt> = Vec::new();
        let [a, b, c] = obj.fv[i];
        let (pa, pb, pc) = (obj.v[a as usize], obj.v[b as usize], obj.v[c as usize]);
        // rectangle englobant le triangle contre le disque : rejet immédiat des triangles hors zone
        let (mnx, mxx) = (pa[0].min(pb[0]).min(pc[0]) - cx, pa[0].max(pb[0]).max(pc[0]) - cx);
        let (mny, mxy) = (pa[1].min(pb[1]).min(pc[1]) - cy, pa[1].max(pb[1]).max(pc[1]) - cy);
        let dx = if mnx > 0.0 { mnx } else if mxx < 0.0 { -mxx } else { 0.0 };
        let dy = if mny > 0.0 { mny } else if mxy < 0.0 { -mxy } else { 0.0 };
        if dx * dx + dy * dy > r2 { return out.into_iter(); }
        let (e1, e2) = ([pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]], [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]]);
        let cr = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let len = (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt();
        if len < 1e-12 { return out.into_iter(); }
        let area = 0.5 * len;
        let nz = ((cr[2] / len).abs() * 255.0).round() as u8;
        let n = ((area / SAMPLE_AREA).ceil() as usize).clamp(1, 300);
        let m = &mats[obj.fm[i] as usize];
        let ft = obj.ft[i];
        let uvs = if ft[0] != u32::MAX { Some([obj.vt[ft[0] as usize], obj.vt[ft[1] as usize], obj.vt[ft[2] as usize]]) } else { None };
        let mut rng = Rng(splitmix(seed ^ (i as u64).wrapping_mul(0x9E3779B97F4A7C15)));
        for _ in 0..n {
            let (mut r1, mut r2_) = (rng.f32(), rng.f32());
            if r1 + r2_ > 1.0 { r1 = 1.0 - r1; r2_ = 1.0 - r2_; }
            let (r1d, r2d) = (r1 as f64, r2_ as f64);
            let p = [pa[0] + r1d * e1[0] + r2d * e2[0], pa[1] + r1d * e1[1] + r2d * e2[1], pa[2] + r1d * e1[2] + r2d * e2[2]];
            let (ddx, ddy, z) = (p[0] - cx, p[1] - cy, p[2] - minoz as f64);
            if ddx * ddx + ddy * ddy > r2 || z < 0.0 { continue; }
            let rgb: [u8; 3] = match (m.tex, uvs) {
                (Some(img), Some(uv)) => {
                    let u = (uv[0][0] + r1 * (uv[1][0] - uv[0][0]) + r2_ * (uv[2][0] - uv[0][0])).rem_euclid(1.0);
                    let v = (uv[0][1] + r1 * (uv[1][1] - uv[0][1]) + r2_ * (uv[2][1] - uv[0][1])).rem_euclid(1.0);
                    let (iw, ih) = (img.width() as f32, img.height() as f32);
                    let px = (u * (iw - 1.0)).round().clamp(0.0, iw - 1.0) as u32;
                    let py = ((1.0 - v) * (ih - 1.0)).round().clamp(0.0, ih - 1.0) as u32;
                    img.get_pixel(px, py).0
                }
                _ => [(m.kd[0] * 255.0) as u8, (m.kd[1] * 255.0) as u8, (m.kd[2] * 255.0) as u8],
            };
            out.push(Pt { x: ddx as f32, y: ddy as f32, z: z as f32, rgb, nz });
        }
        out.into_iter()
    }).collect()
}

/// Nuage de points -> blocs, dans le repère `fr` (rotation + fenêtre de la zone). Chaque étape est parallèle ou linéaire :
/// c'est ce qui permet de refaire la zone en une fraction de seconde quand l'angle change.
pub fn voxelize(pts: &[Pt], fr: &Frame, hg: usize, warm: f32, seed: u64, full: bool, shade: f32, sun_local: Option<(f32, f32)>) -> TileVox {
    let empty = || TileVox { vol: vec![], h: hg, gx0: 0, gy0: 0, w: 0, l: 0, sun: None };
    if pts.is_empty() { return empty(); }
    let (ca, sa, hw, hl) = (fr.cos as f32, fr.sin as f32, fr.w as f32 / 2.0, fr.l as f32 / 2.0);
    let q = |p: &Pt| (ca * p.x - sa * p.y + hw, sa * p.x + ca * p.y + hl);
    // zone entière : fenêtre connue ; sinon (une tuile seule) fenêtre = emprise de ses points
    let (gx0, gx1, gy0, gy1) = if full { (0, fr.w as usize, 0, fr.l as usize) } else {
        let (mnx, mxx, mny, mxy) = pts.par_iter().map(|p| { let (x, y) = q(p); (x, x, y, y) })
            .reduce(|| (f32::MAX, f32::MIN, f32::MAX, f32::MIN), |u, v| (u.0.min(v.0), u.1.max(v.1), u.2.min(v.2), u.3.max(v.3)));
        (mnx.max(0.0).floor() as usize, mxx.min(fr.w as f32).ceil().max(0.0) as usize, mny.max(0.0).floor() as usize, mxy.min(fr.l as f32).ceil().max(0.0) as usize)
    };
    if gx1 <= gx0 || gy1 <= gy0 { return empty(); }
    let (w, l) = (gx1 - gx0, gy1 - gy0);
    let hh = hg;
    let ncell = w * l * hh;

    // --- cases touchées : clé (x, y, z) triée, puis agrégation linéaire (ordre x, y, z)
    let mut keys: Vec<(u32, u32, u8)> = pts.par_iter().filter_map(|p| {
        let (x, y) = q(p);
        let (xi, yi, zi) = (x.floor() as i64 - gx0 as i64, y.floor() as i64 - gy0 as i64, p.z.floor() as i64);
        if xi < 0 || yi < 0 || zi < 0 || xi >= w as i64 || yi >= l as i64 || zi >= hh as i64 { return None; }
        Some(((((xi as usize * l) + yi as usize) * hh + zi as usize) as u32, u32::from_le_bytes([p.rgb[0], p.rgb[1], p.rgb[2], p.nz]), ((p.z - p.z.floor()) * 255.0) as u8))
    }).collect();
    keys.par_sort_unstable_by_key(|k| k.0);

    struct Vx { x: u16, y: u16, z: u16, rgb: [f32; 3], vh: f32, fz: f32 }
    let mut vx: Vec<Vx> = Vec::new();
    let mut index = vec![0u32; ncell]; // 0 = vide, sinon i+1
    let mut k = 0;
    while k < keys.len() {
        let key = keys[k].0;
        let (mut sum, mut cnt, mut sn, mut sf) = ([0f32; 3], 0f32, 0f32, 0f32);
        while k < keys.len() && keys[k].0 == key {
            let b = keys[k].1.to_le_bytes();
            for c in 0..3 { sum[c] += b[c] as f32; }
            cnt += 1.0; sn += b[3] as f32 / 255.0; sf += keys[k].2 as f32 / 255.0;
            k += 1;
        }
        let kk = key as usize;
        let (z, yx) = (kk % hh, kk / hh);
        let (y, x) = (yx % l, yx / l);
        vx.push(Vx { x: x as u16, y: y as u16, z: z as u16, rgb: [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt], vh: sn / cnt, fz: sf / cnt });
        index[kk] = vx.len() as u32;
    }
    drop(keys);
    if vx.is_empty() { return empty(); }

    // --- hauteur au-dessus du sol local (minimum local de la colonne la plus basse, fenêtre 25 x 25)
    let mut colmin = vec![f32::NAN; w * l];
    for v in &vx { let k = v.x as usize * l + v.y as usize; if colmin[k].is_nan() || (v.z as f32) < colmin[k] { colmin[k] = v.z as f32; } }
    let fill = colmin.iter().cloned().filter(|c| !c.is_nan()).fold(f32::MIN, f32::max);
    for c in colmin.iter_mut() { if c.is_nan() { *c = fill; } }
    let ground = min_filter_2d(&colmin, w, l, 12);

    // --- Lab, saturation, classes
    let mut lab: Vec<[f32; 3]> = vx.par_iter().map(|v| { let mut q = srgb_to_lab(v.rgb); q[1] *= SAT; q[2] *= SAT; q }).collect();
    let cls: Vec<u8> = (0..vx.len()).into_par_iter().map(|i| {
        let v = &vx[i];
        let hag = v.z as f32 - ground[v.x as usize * l + v.y as usize];
        let mut c = CLS_WALL;
        if v.vh >= 0.3 { c = CLS_ROOF; }
        if v.vh >= 0.75 && hag < 1.5 { c = CLS_GROUND; }
        if lab[i][1] < -6.0 && lab[i][0] > 10.0 { c = CLS_FOLIAGE; }
        c
    }).collect();

    // --- correction des façades chaudes (grès rose terni par la photogrammétrie aérienne)
    if warm > 0.0 {
        lab.par_iter_mut().enumerate().for_each(|(i, lb)| {
            if cls[i] != CLS_WALL { return; }
            let [ll, a, b] = *lb;
            let ang = b.atan2(a).to_degrees();
            let chr = (a * a + b * b).sqrt();
            let wgt = (1.0 - (ang - 45.0).abs() / 45.0).clamp(0.0, 1.0) * ((chr - 2.0) / 4.0).clamp(0.0, 1.0) * ((ll - 30.0) / 20.0).clamp(0.0, 1.0) * warm;
            let chr2 = chr * (1.0 + 1.3 * wgt);
            let ang2 = (ang - 12.0 * wgt).to_radians();
            *lb = [(ll + 8.0 * wgt).clamp(0.0, 100.0), chr2 * ang2.cos(), chr2 * ang2.sin()];
        });
    }

    // --- atténuation des ombres : les ombres portées sont calculées sur la géométrie (rayons vers le soleil dans le modèle d'élévation).
    // La direction du soleil est estimée une fois (celle qui sépare le mieux sols/toits sombres et clairs), puis l'ombre est éclaircie
    // du contraste mesuré entre zones ombrées et éclairées, avant le lissage qui adoucit les bords.
    let mut sun_out = sun_local;
    if shade > 0.0 {
        let angle_deg = fr.sin.atan2(fr.cos).to_degrees() as f32;
        let mut top = vec![0u16; w * l]; // hauteur du modèle par colonne
        for v in &vx { let k = v.x as usize * l + v.y as usize; top[k] = top[k].max(v.z + 1); }
        let maxtop = top.iter().copied().max().unwrap_or(0) as f32;
        let in_shadow = |v: &Vx, az: f32, tan_el: f32| -> bool {
            let (c, s) = (az.cos(), az.sin());
            let (x0, y0, z0) = (v.x as f32 + 0.5, v.y as f32 + 0.5, v.z as f32 + 0.5);
            let mut t = 1.0f32;
            loop {
                let (px, py, pz) = (x0 + t * c, y0 + t * s, z0 + t * tan_el);
                if pz > maxtop || px < 0.0 || py < 0.0 || px >= w as f32 || py >= l as f32 { return false; }
                if top[px as usize * l + py as usize] as f32 > pz + 0.5 { return true; }
                t += 1.0;
            }
        };
        let flat: Vec<usize> = (0..vx.len()).filter(|&i| vx[i].vh >= 0.75 && (cls[i] == CLS_GROUND || cls[i] == CLS_ROOF)).collect();
        if sun_out.is_none() && flat.len() > 500 {
            let sample: Vec<usize> = flat.iter().step_by((flat.len() / 20000).max(1)).copied().collect();
            let ls: Vec<f32> = sample.iter().map(|&i| lab[i][0]).collect();
            let mean = ls.iter().sum::<f32>() / ls.len() as f32;
            let std = (ls.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / ls.len() as f32).sqrt().max(1.0);
            let cands: Vec<(f32, f32)> = (0..36).flat_map(|a| [25.0f32, 35.0, 45.0, 55.0, 65.0].map(|e| (a as f32 * 10.0, e))).collect();
            let best = cands.par_iter().map(|&(az_deg, el)| {
                let (az, te) = (az_deg.to_radians(), el.to_radians().tan());
                let (mut ns, mut sl, mut nl, mut ll) = (0f32, 0f32, 0f32, 0f32);
                for (k, &i) in sample.iter().enumerate() { if in_shadow(&vx[i], az, te) { ns += 1.0; sl += ls[k]; } else { nl += 1.0; ll += ls[k]; } }
                let n = ns + nl;
                if ns < 0.03 * n || nl < 0.2 * n { return (f32::MIN, az_deg, el); }
                ((ll / nl - sl / ns) / std * (ns * nl / n).sqrt(), az_deg, el) // écart de luminosité ombre/lumière, pondéré par les effectifs
            }).reduce(|| (f32::MIN, 0.0, 0.0), |a, b| if b.0 > a.0 { b } else { a });
            if best.0 > 5.0 { sun_out = Some(((best.1 - angle_deg).rem_euclid(360.0), best.2)); }
        }
        if let Some((az_l, el)) = sun_out {
            let (az, te) = ((az_l + angle_deg).to_radians(), el.to_radians().tan());
            let mask: Vec<bool> = vx.par_iter().map(|v| in_shadow(v, az, te)).collect();
            let (mut ns, mut sl, mut nl, mut ll) = (0f32, 0f32, 0f32, 0f32);
            for &i in &flat { if mask[i] { ns += 1.0; sl += lab[i][0]; } else { nl += 1.0; ll += lab[i][0]; } }
            if ns > 0.0 && nl > 0.0 {
                let d = (ll / nl - sl / ns).clamp(0.0, 35.0) * shade;
                lab.par_iter_mut().zip(mask.par_iter()).for_each(|(lb, &m)| if m { lb[0] = (lb[0] + d).min(100.0); });
            }
        }
    }

    // --- lissage 3x3x3 entre voxels de surface
    let before = lab;
    let lab: Vec<[f32; 3]> = (0..vx.len()).into_par_iter().map(|i| {
        let v = &vx[i];
        let (mut s, mut n) = ([0f32; 3], 0f32);
        for dx in -1i32..=1 { for dy in -1i32..=1 { for dz in -1i32..=1 {
            let (nx, ny, nz) = (v.x as i32 + dx, v.y as i32 + dy, v.z as i32 + dz);
            if nx < 0 || ny < 0 || nz < 0 || nx >= w as i32 || ny >= l as i32 || nz >= hh as i32 { continue; }
            let j = index[(nx as usize * l + ny as usize) * hh + nz as usize];
            if j > 0 { let q = before[j as usize - 1]; s[0] += q[0]; s[1] += q[1]; s[2] += q[2]; n += 1.0; }
        } } }
        [0, 1, 2].map(|k| 0.45 * before[i][k] + 0.55 * (s[k] / n))
    }).collect();

    // --- affectation au bloc le plus proche de sa classe (blocs retirés ignorés)
    let bl = blocks();
    let blab: Vec<[f32; 3]> = bl.iter().map(|b| srgb_to_lab([b.rgb[0] as f32, b.rgb[1] as f32, b.rgb[2] as f32])).collect();
    let off: Vec<bool> = bl.iter().map(|b| is_off(b.name)).collect();
    let assign: Vec<usize> = (0..vx.len()).into_par_iter().map(|i| {
        let (v, c) = (&vx[i], cls[i] as usize);
        let mut best = (f32::MAX, 0usize);
        for (j, b) in bl.iter().enumerate() {
            if off[j] || !b.allowed[c] { continue; }
            let d2 = ((lab[i][0] - blab[j][0]) * WEIGHT[0]).powi(2) + ((lab[i][1] - blab[j][1]) * WEIGHT[1]).powi(2) + ((lab[i][2] - blab[j][2]) * WEIGHT[2]).powi(2);
            let lim = best.0 + 4.0; // le bruit (sigma 0,9) ne dépasse pas ~4 : inutile de le calculer
            if d2 > lim * lim { continue; }
            let h = hash3(v.x as i64 + gx0 as i64, v.y as i64 + gy0 as i64, v.z as i64, j as u64 * 7919 + seed);
            let d = d2.sqrt() + gauss(h, 0.9);
            if d < best.0 { best = (d, j); }
        }
        best.1
    }).collect();

    // --- volume [y][z][x], z = sud (+) / nord (-), sol rempli jusqu'à la base
    let mut vol = vec![0u16; hh * l * w];
    let at = |y: usize, z: usize, x: usize| (y * l + z) * w + x;
    for (i, v) in vx.iter().enumerate() { vol[at(v.z as usize, l - 1 - v.y as usize, v.x as usize)] = assign[i] as u16 + 1; }

    // --- toits : marches -> escaliers, surfaces plates basses -> dalles
    let nb = bl.len();
    let solid = |vol: &[u16], y: i64, z: i64, x: i64| y >= 0 && z >= 0 && x >= 0 && y < hh as i64 && z < l as i64 && x < w as i64 && vol[at(y as usize, z as usize, x as usize)] != 0;
    const DIRS: [(i64, i64); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)]; // nord, est, sud, ouest (dx, dz)
    for (i, v) in vx.iter().enumerate() {
        if cls[i] != CLS_ROOF && cls[i] != CLS_GROUND { continue; }
        let (y, z, x) = (v.z as i64, (l - 1 - v.y as usize) as i64, v.x as i64);
        let k = at(y as usize, z as usize, x as usize);
        let code = vol[k] as usize;
        if code == 0 || code > nb || solid(&vol, y + 1, z, x) { continue; }
        if cls[i] == CLS_ROOF {
            if let Some(sc) = stair_code(code - 1) {
                // marche : bloc plus haut d'un côté (l'escalier monte vers lui), vide de l'autre
                let hits: Vec<usize> = (0..4).filter(|&f| { let (dx, dz) = DIRS[f]; solid(&vol, y + 1, z + dz, x + dx) && !solid(&vol, y, z - dz, x - dx) }).collect();
                if hits.len() == 1 { vol[k] = sc + hits[0] as u16; continue; }
            }
        }
        if v.vh >= 0.8 && v.fz < 0.4 { if let Some(sl) = slab_code(code - 1) { vol[k] = sl; } }
    }
    TileVox { vol, h: hh, gx0, gy0, w, l, sun: sun_out }
}

/// minimum glissant séparable, fenêtre (2r+1)^2, bords répliqués
fn min_filter_2d(a: &[f32], w: usize, l: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0f32; a.len()];
    for x in 0..w { for y in 0..l {
        let mut m = f32::MAX;
        for k in y.saturating_sub(r)..=(y + r).min(l - 1) { m = m.min(a[x * l + k]); }
        // bord répliqué : une fenêtre qui dépasse retombe sur la valeur du bord (déjà incluse)
        tmp[x * l + y] = m;
    } }
    let mut out = vec![0f32; a.len()];
    for x in 0..w { for y in 0..l {
        let mut m = f32::MAX;
        for k in x.saturating_sub(r)..=(x + r).min(w - 1) { m = m.min(tmp[k * l + y]); }
        out[x * l + y] = m;
    } }
    out
}

// ------------------------------------------------------------------ maillage source pour le visualiseur
/// Binaire little-endian : u32 nmat ; par matériau : i32 texture, u32 nverts, u32 nidx, positions f32x3, uv f32x2, indices u32.
/// `tf` convertit un point du repère local (X, Y, Z) vers l'espace voxel (x, y, z) ; seuls les triangles proches de `[lo, hi]` sont gardés.
pub fn build_mesh_bin(obj: &Obj, tex_ids: &[i32], tf: &dyn Fn([f64; 3]) -> [f32; 3], lo: [f32; 2], hi: [f32; 2]) -> Vec<u8> {
    struct Mat { tex: i32, pos: Vec<f32>, uv: Vec<f32>, idx: Vec<u32>, map: HashMap<(u32, u32), u32> }
    let mut mm: Vec<Mat> = tex_ids.iter().map(|&t| Mat { tex: t, pos: vec![], uv: vec![], idx: vec![], map: HashMap::new() }).collect();
    for i in 0..obj.fv.len() {
        let f = obj.fv[i];
        let p: Vec<[f32; 3]> = f.iter().map(|&k| tf(obj.v[k as usize])).collect();
        let (minx, maxx) = (p.iter().map(|q| q[0]).fold(f32::MAX, f32::min), p.iter().map(|q| q[0]).fold(f32::MIN, f32::max));
        let (minz, maxz) = (p.iter().map(|q| q[2]).fold(f32::MAX, f32::min), p.iter().map(|q| q[2]).fold(f32::MIN, f32::max));
        if maxx < lo[0] - 2.0 || minx > hi[0] + 2.0 || maxz < lo[1] - 2.0 || minz > hi[1] + 2.0 { continue; }
        let Mat { pos, uv, idx, map, .. } = &mut mm[obj.fm[i] as usize];
        for k in 0..3 {
            let key = (f[k], obj.ft[i][k]);
            let id = match map.get(&key) {
                Some(&id) => id,
                None => {
                    let n = (pos.len() / 3) as u32;
                    pos.extend_from_slice(&p[k]);
                    uv.extend_from_slice(&if key.1 != u32::MAX { obj.vt[key.1 as usize] } else { [0.0, 0.0] });
                    map.insert(key, n);
                    n
                }
            };
            idx.push(id);
        }
    }
    let mm: Vec<&Mat> = mm.iter().filter(|m| !m.idx.is_empty()).collect();
    let mut out: Vec<u8> = Vec::new();
    out.extend((mm.len() as u32).to_le_bytes());
    for m in mm {
        out.extend(m.tex.to_le_bytes());
        out.extend(((m.pos.len() / 3) as u32).to_le_bytes());
        out.extend((m.idx.len() as u32).to_le_bytes());
        for v in &m.pos { out.extend(v.to_le_bytes()); }
        for v in &m.uv { out.extend(v.to_le_bytes()); }
        for v in &m.idx { out.extend(v.to_le_bytes()); }
    }
    out
}
