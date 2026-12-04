//! Index des tuiles (CSV data.strasbourg.eu), sélection par zone, géoréférencement affine WGS84 <-> repère local.

use serde_json::Value;

#[derive(Clone, Debug)]
pub struct TileInfo {
    pub id: String,
    pub url: String,
    pub ring: Vec<[f64; 2]>, // [lon, lat] x4
    pub bbox: [f64; 4],      // lon0, lat0, lon1, lat1
    pub xi: i32,
    pub yi: i32,
}

pub const M_PER_DEG_LAT: f64 = 111_320.0;

pub fn read_index(csv_bytes: &[u8]) -> Result<Vec<TileInfo>, String> {
    let bytes = csv_bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(csv_bytes);
    let mut rd = csv::ReaderBuilder::new().delimiter(b';').from_reader(bytes);
    let headers = rd.headers().map_err(|e| e.to_string())?.clone();
    let col = |n: &str| headers.iter().position(|h| h.trim() == n).ok_or(format!("colonne « {n} » absente du CSV"));
    let (ishape, iid, iurl) = (col("Geo Shape")?, col("REPDALLE")?, col("obj")?);
    let mut out = Vec::new();
    for rec in rd.records() {
        let rec = rec.map_err(|e| e.to_string())?;
        let id = rec.get(iid).unwrap_or("").trim().to_string();
        if id.len() < 6 { continue; }
        let shape: Value = serde_json::from_str(rec.get(ishape).unwrap_or("")).map_err(|e| e.to_string())?;
        let ring: Vec<[f64; 2]> = shape["coordinates"][0].as_array().ok_or("polygone invalide")?.iter().take(4)
            .map(|p| [p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0)]).collect();
        let lons = ring.iter().map(|p| p[0]); let lats = ring.iter().map(|p| p[1]);
        let bbox = [lons.clone().fold(f64::MAX, f64::min), lats.clone().fold(f64::MAX, f64::min), lons.fold(f64::MIN, f64::max), lats.fold(f64::MIN, f64::max)];
        let (xi, yi) = match (i32::from_str_radix(&id[2..4], 16), i32::from_str_radix(&id[4..6], 16)) { (Ok(a), Ok(b)) => (a, b), _ => continue };
        out.push(TileInfo { id, url: rec.get(iurl).unwrap_or("").trim().to_string(), ring, bbox, xi, yi });
    }
    if out.is_empty() { return Err("index de tuiles vide".into()); }
    Ok(out)
}

pub fn zone_bbox(lat: f64, lon: f64, radius: f64) -> [f64; 4] {
    let dlat = radius / M_PER_DEG_LAT;
    let dlon = radius / (M_PER_DEG_LAT * lat.to_radians().cos());
    [lon - dlon, lat - dlat, lon + dlon, lat + dlat]
}

/// Tuiles dont le quadrilatère recoupe le carré (±radius) centré sur le point, mesuré dans le repère de la tuile.
pub fn select_tiles(index: &[TileInfo], lat: f64, lon: f64, radius: f64) -> Vec<TileInfo> {
    let kx = M_PER_DEG_LAT * lat.to_radians().cos();
    let m = |p: &[f64; 2]| [(p[0] - lon) * kx, (p[1] - lat) * M_PER_DEG_LAT];
    let mut v: Vec<TileInfo> = index.iter().filter(|t| {
        if t.ring.len() < 4 { return false; }
        let (sw, se, nw) = (m(&t.ring[0]), m(&t.ring[1]), m(&t.ring[3]));
        let (eu, ev) = ([se[0] - sw[0], se[1] - sw[1]], [nw[0] - sw[0], nw[1] - sw[1]]);
        let (lu, lv) = (eu[0].hypot(eu[1]), ev[0].hypot(ev[1]));
        // position du centre (origine) dans le repère de la tuile, en mètres
        let cu = (-sw[0] * eu[0] - sw[1] * eu[1]) / lu;
        let cv = (-sw[0] * ev[0] - sw[1] * ev[1]) / lv;
        let r = radius + 2.0;
        cu + r > 0.0 && cu - r < lu && cv + r > 0.0 && cv - r < lv
    }).cloned().collect();
    v.sort_by_key(|t| (-t.yi, t.xi));
    v
}

/// Transformation affine (lon, lat) -> (X, Y) locaux, ajustée par moindres carrés sur les coins des tuiles.
pub struct Affine { lon0: f64, lat0: f64, kx: f64, m: [[f64; 2]; 3], pub max_err: f64 }

impl Affine {
    pub fn fit(pairs: &[([f64; 2], [f64; 2])]) -> Option<Affine> {
        let n = pairs.len() as f64;
        let lon0 = pairs.iter().map(|p| p.0[0]).sum::<f64>() / n;
        let lat0 = pairs.iter().map(|p| p.0[1]).sum::<f64>() / n;
        let kx = M_PER_DEG_LAT * lat0.to_radians().cos();
        // coordonnées centrées en mètres : le système reste bien conditionné
        let rows: Vec<[f64; 3]> = pairs.iter().map(|p| [(p.0[0] - lon0) * kx, (p.0[1] - lat0) * M_PER_DEG_LAT, 1.0]).collect();
        let mut ata = [[0f64; 3]; 3];
        let mut atb = [[0f64; 2]; 3];
        for (r, p) in rows.iter().zip(pairs) {
            for i in 0..3 { for j in 0..3 { ata[i][j] += r[i] * r[j]; } atb[i][0] += r[i] * p.1[0]; atb[i][1] += r[i] * p.1[1]; }
        }
        let inv = inv3(&ata)?;
        let mut m = [[0f64; 2]; 3];
        for i in 0..3 { for k in 0..2 { m[i][k] = (0..3).map(|j| inv[i][j] * atb[j][k]).sum(); } }
        let a = Affine { lon0, lat0, kx, m, max_err: 0.0 };
        let err = pairs.iter().map(|p| { let q = a.to_local(p.0[0], p.0[1]); (q[0] - p.1[0]).abs().max((q[1] - p.1[1]).abs()) }).fold(0.0, f64::max);
        Some(Affine { max_err: err, ..a })
    }

    pub fn to_local(&self, lon: f64, lat: f64) -> [f64; 2] {
        let r = [(lon - self.lon0) * self.kx, (lat - self.lat0) * M_PER_DEG_LAT, 1.0];
        [0, 1].map(|k| r[0] * self.m[0][k] + r[1] * self.m[1][k] + self.m[2][k])
    }
}

fn inv3(a: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if det.abs() < 1e-12 { return None; }
    let c = |r1: usize, c1: usize, r2: usize, c2: usize| a[r1][c1] * a[r2][c2] - a[r1][c2] * a[r2][c1];
    Some([
        [c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det],
        [-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det],
        [c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det],
    ])
}
