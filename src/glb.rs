//! Cache compact d'une tuile : GLB (glTF 2.0) avec géométrie quantifiée sur 14 bits et compressée en meshopt
//! (EXT_meshopt_compression), textures en AVIF (EXT_texture_avif). Environ 3 fois plus petit que l'archive OBJ + JPEG.
//! On écrit et on relit nous-mêmes ce fichier : le lecteur ne gère que ce que l'écrivain produit.

use crate::convert::{MatInfo, Obj};
use image::RgbImage;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::HashMap;

const QMAX: f64 = 16383.0; // positions sur 14 bits : 1,5 cm pour une tuile de 250 m
/// Réglage `ravif` équivalant au « q65 » de libavif/Pillow validé lors du PoC : mêmes PSNR (36–39 dB) et écarts de couleur (dE moyen 1,3–2,0),
/// pour des textures légèrement plus petites. Les deux échelles de qualité ne sont pas identiques.
pub const AVIF_QUALITY: f32 = 80.0;
const AVIF_SPEED: u8 = 6;

fn encode_avif(img: &RgbImage) -> Result<Vec<u8>, String> {
    let px: Vec<ravif::RGB8> = img.pixels().map(|p| ravif::RGB8::new(p[0], p[1], p[2])).collect();
    let r = ravif::Encoder::new().with_quality(AVIF_QUALITY).with_speed(AVIF_SPEED).with_bit_depth(ravif::BitDepth::Eight)
        .encode_rgb(ravif::Img::new(px.as_slice(), img.width() as usize, img.height() as usize)).map_err(|e| format!("AVIF : {e}"))?;
    Ok(r.avif_file)
}

fn decode_avif(bytes: &[u8]) -> Result<RgbImage, String> {
    let img = avif_decode::Decoder::from_avif(bytes).map_err(|e| format!("AVIF : {e}"))?.to_image().map_err(|e| format!("AVIF : {e}"))?;
    let (w, h, raw): (usize, usize, Vec<u8>) = match img {
        avif_decode::Image::Rgb8(i) => (i.width(), i.height(), i.pixels().flat_map(|p| [p.r, p.g, p.b]).collect()),
        avif_decode::Image::Rgba8(i) => (i.width(), i.height(), i.pixels().flat_map(|p| [p.r, p.g, p.b]).collect()),
        _ => return Err("AVIF : format de pixels inattendu".into()),
    };
    RgbImage::from_raw(w as u32, h as u32, raw).ok_or_else(|| "AVIF : dimensions incohérentes".to_string())
}

/// Écriture d'un tampon dans le GLB : données compressées dans le tampon 0, disposition « décompressée » décrite dans le tampon de repli 1.
struct Out { bin: Vec<u8>, views: Vec<Value>, accs: Vec<Value>, fallback: usize }
impl Out {
    fn align(&mut self) { while self.bin.len() % 4 != 0 { self.bin.push(0); } }
    /// vue compressée (meshopt) ; renvoie l'indice de la vue
    fn meshopt_view(&mut self, enc: &[u8], count: usize, stride: usize, mode: &str, target: u32) -> usize {
        self.align();
        let off = self.bin.len();
        self.bin.extend_from_slice(enc);
        self.views.push(json!({ "buffer": 1, "byteOffset": self.fallback, "byteLength": count * stride, "target": target,
            "extensions": { "EXT_meshopt_compression": { "buffer": 0, "byteOffset": off, "byteLength": enc.len(), "byteStride": stride, "mode": mode, "count": count } } }));
        self.fallback += count * stride;
        self.views.len() - 1
    }
    fn plain_view(&mut self, data: &[u8]) -> usize {
        self.align();
        self.views.push(json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": data.len() }));
        self.bin.extend_from_slice(data);
        self.views.len() - 1
    }
}

pub fn write(obj: &Obj, mtl: &HashMap<String, MatInfo>, images: &HashMap<String, RgbImage>, key: &dyn Fn(&str) -> String) -> Result<Vec<u8>, String> {
    if obj.v.is_empty() || obj.fv.is_empty() { return Err("maillage vide".into()); }
    let (mut mn, mut mx) = ([f64::MAX; 3], [f64::MIN; 3]);
    for p in &obj.v { for k in 0..3 { mn[k] = mn[k].min(p[k]); mx[k] = mx[k].max(p[k]); } }
    let ext = [0, 1, 2].map(|k| (mx[k] - mn[k]).max(1e-6));

    // textures : une image par matériau texturé
    let mut tex_of: Vec<Option<usize>> = vec![];
    let mut tex_imgs: Vec<&RgbImage> = vec![];
    for m in &obj.mats {
        match mtl.get(m).and_then(|i| i.map.as_ref()).and_then(|f| images.get(&key(f))) {
            Some(im) => { tex_of.push(Some(tex_imgs.len())); tex_imgs.push(im); }
            None => tex_of.push(None),
        }
    }
    let avifs: Vec<Vec<u8>> = tex_imgs.par_iter().map(|im| encode_avif(im)).collect::<Result<_, _>>()?;

    let mut per_mat: Vec<Vec<usize>> = vec![vec![]; obj.mats.len()];
    for (fi, &m) in obj.fm.iter().enumerate() { per_mat.get_mut(m as usize).ok_or("matériau inconnu")?.push(fi); }

    let mut o = Out { bin: Vec::new(), views: vec![], accs: vec![], fallback: 0 };
    let mut prims: Vec<Value> = vec![];
    for (mi, faces) in per_mat.iter().enumerate() {
        if faces.is_empty() { continue; }
        let textured = tex_of[mi].is_some();
        let mut map: HashMap<(u32, u32), u32> = HashMap::new();
        let (mut pos, mut uv, mut idx): (Vec<[u16; 4]>, Vec<[u16; 2]>, Vec<u32>) = (vec![], vec![], Vec::with_capacity(faces.len() * 3));
        for &fi in faces {
            for c in 0..3 {
                let vi = obj.fv[fi][c];
                let ti = if textured { obj.ft[fi][c] } else { u32::MAX };
                if textured && ti == u32::MAX { return Err("face texturée sans coordonnées de texture".into()); }
                let id = match map.get(&(vi, ti)) {
                    Some(&i) => i,
                    None => {
                        let i = pos.len() as u32;
                        map.insert((vi, ti), i);
                        let p = obj.v[vi as usize];
                        let q = [0, 1, 2].map(|k| (((p[k] - mn[k]) / ext[k]) * QMAX).round() as u16);
                        pos.push([q[0], q[1], q[2], 0]);
                        if textured {
                            let t = obj.vt[ti as usize];
                            if t[0] < -0.001 || t[0] > 1.001 || t[1] < -0.001 || t[1] > 1.001 { return Err("coordonnées de texture hors de [0,1]".into()); }
                            uv.push([(t[0].clamp(0.0, 1.0) * 65535.0).round() as u16, ((1.0 - t[1]).clamp(0.0, 1.0) * 65535.0).round() as u16]);
                        }
                        i
                    }
                };
                idx.push(id);
            }
        }
        // ordre des sommets et des triangles favorable à la compression
        let n = pos.len();
        let idx = meshopt::optimize_vertex_cache(&idx, n);
        let remap = meshopt::optimize_vertex_fetch_remap(&idx, n);
        let idx = meshopt::remap_index_buffer(Some(&idx), n, &remap);
        let pos = meshopt::remap_vertex_buffer(&pos, n, &remap);
        let uv = if textured { meshopt::remap_vertex_buffer(&uv, n, &remap) } else { uv };
        let e_pos = meshopt::encode_vertex_buffer(&pos).map_err(|e| format!("meshopt : {e}"))?;
        let e_idx = meshopt::encode_index_buffer(&idx, n).map_err(|e| format!("meshopt : {e}"))?;
        let v_pos = o.meshopt_view(&e_pos, n, 8, "ATTRIBUTES", 34962);
        let pmin = [0, 1, 2].map(|k| pos.iter().map(|p| p[k]).min().unwrap_or(0));
        let pmax = [0, 1, 2].map(|k| pos.iter().map(|p| p[k]).max().unwrap_or(0));
        o.accs.push(json!({ "bufferView": v_pos, "componentType": 5123, "count": n, "type": "VEC3", "min": pmin, "max": pmax }));
        let mut attrs = json!({ "POSITION": o.accs.len() - 1 });
        if textured {
            let e_uv = meshopt::encode_vertex_buffer(&uv).map_err(|e| format!("meshopt : {e}"))?;
            let v_uv = o.meshopt_view(&e_uv, n, 4, "ATTRIBUTES", 34962);
            o.accs.push(json!({ "bufferView": v_uv, "componentType": 5123, "normalized": true, "count": n, "type": "VEC2" }));
            attrs["TEXCOORD_0"] = json!(o.accs.len() - 1);
        }
        let v_idx = o.meshopt_view(&e_idx, idx.len(), 4, "TRIANGLES", 34963);
        o.accs.push(json!({ "bufferView": v_idx, "componentType": 5125, "count": idx.len(), "type": "SCALAR" }));
        prims.push(json!({ "attributes": attrs, "indices": o.accs.len() - 1, "material": mi, "mode": 4 }));
    }

    let mut images_j = vec![];
    for a in &avifs { let v = o.plain_view(a); images_j.push(json!({ "bufferView": v, "mimeType": "image/avif" })); }
    let textures: Vec<Value> = (0..avifs.len()).map(|i| json!({ "extensions": { "EXT_texture_avif": { "source": i } } })).collect();
    let materials: Vec<Value> = obj.mats.iter().enumerate().map(|(mi, name)| {
        let kd = mtl.get(name).map(|m| m.kd).unwrap_or([0.5; 3]);
        let pbr = match tex_of[mi] {
            Some(t) => json!({ "baseColorTexture": { "index": t }, "metallicFactor": 0.0, "roughnessFactor": 1.0 }),
            None => json!({ "baseColorFactor": [kd[0], kd[1], kd[2], 1.0], "metallicFactor": 0.0, "roughnessFactor": 1.0 }),
        };
        json!({ "name": name, "pbrMetallicRoughness": pbr, "doubleSided": true, "extras": { "kd": kd }, "extensions": { "KHR_materials_unlit": {} } }) // photomaillage : déjà éclairé
    }).collect();
    let scale = [0, 1, 2].map(|k| ext[k] / QMAX);
    let j = json!({
        "asset": { "version": "2.0", "generator": "Stras2blocks" }, "scene": 0, "scenes": [{ "nodes": [0] }],
        "nodes": [ { "rotation": [-0.70710678, 0, 0, 0.70710678], "children": [1] }, { "translation": mn, "scale": scale, "mesh": 0 } ], // z vers le haut -> y vers le haut
        "meshes": [{ "primitives": prims }], "materials": materials, "textures": textures, "images": images_j,
        "accessors": o.accs, "bufferViews": o.views,
        "buffers": [ { "byteLength": o.bin.len() }, { "byteLength": o.fallback, "extensions": { "EXT_meshopt_compression": { "fallback": true } } } ],
        "extensionsUsed": ["KHR_mesh_quantization", "EXT_meshopt_compression", "EXT_texture_avif", "KHR_materials_unlit"],
        "extensionsRequired": ["KHR_mesh_quantization", "EXT_meshopt_compression", "EXT_texture_avif"],
    });
    let mut js = serde_json::to_vec(&j).map_err(|e| e.to_string())?;
    while js.len() % 4 != 0 { js.push(b' '); }
    o.align();
    let total = 12 + 8 + js.len() + 8 + o.bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend(0x46546C67u32.to_le_bytes()); glb.extend(2u32.to_le_bytes()); glb.extend((total as u32).to_le_bytes());
    glb.extend((js.len() as u32).to_le_bytes()); glb.extend(0x4E4F534Au32.to_le_bytes()); glb.extend(&js);
    glb.extend((o.bin.len() as u32).to_le_bytes()); glb.extend(0x004E4942u32.to_le_bytes()); glb.extend(&o.bin);
    Ok(glb)
}

// ------------------------------------------------------------------ lecture
fn parse(bytes: &[u8]) -> Result<(Value, &[u8]), String> {
    let u32at = |o: usize| -> Result<u32, String> { bytes.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "GLB tronqué".to_string()) };
    if u32at(0)? != 0x46546C67 || u32at(4)? != 2 { return Err("pas un GLB 2.0".into()); }
    let jl = u32at(12)? as usize;
    let json: Value = serde_json::from_slice(bytes.get(20..20 + jl).ok_or("GLB tronqué")?).map_err(|e| e.to_string())?;
    let bo = 20 + jl;
    let bl = u32at(bo)? as usize;
    Ok((json, bytes.get(bo + 8..bo + 8 + bl).ok_or("GLB tronqué")?))
}

fn view_bytes<'a>(j: &Value, bin: &'a [u8], v: usize) -> Result<(&'a [u8], usize, String), String> {
    let e = &j["bufferViews"][v]["extensions"]["EXT_meshopt_compression"];
    let (off, len, count) = (e["byteOffset"].as_u64().ok_or("vue invalide")? as usize, e["byteLength"].as_u64().ok_or("vue invalide")? as usize, e["count"].as_u64().ok_or("vue invalide")? as usize);
    Ok((bin.get(off..off + len).ok_or("GLB tronqué")?, count, e["mode"].as_str().unwrap_or("").to_string()))
}

/// Maillage + matériaux ; les matériaux texturés reçoivent `map = "<nom>.avif"` (les images se lisent à part).
pub fn read_mesh(bytes: &[u8]) -> Result<(Obj, HashMap<String, MatInfo>), String> {
    let (j, bin) = parse(bytes)?;
    let node = &j["nodes"][1];
    let f3 = |v: &Value| -> Result<[f64; 3], String> { Ok([0, 1, 2].map(|k| v[k].as_f64().unwrap_or(0.0))) };
    let (tr, sc) = (f3(&node["translation"])?, f3(&node["scale"])?);
    let mut obj = Obj { v: vec![], vt: vec![], fv: vec![], ft: vec![], fm: vec![], mats: vec![] };
    let mut mtl = HashMap::new();
    for m in j["materials"].as_array().ok_or("pas de matériaux")? {
        let name = m["name"].as_str().unwrap_or("").to_string();
        let textured = m["pbrMetallicRoughness"].get("baseColorTexture").is_some();
        let kd = [0, 1, 2].map(|k| m["extras"]["kd"][k].as_f64().unwrap_or(0.5) as f32);
        mtl.insert(name.clone(), MatInfo { kd, map: if textured { Some(format!("{name}.avif")) } else { None } });
        obj.mats.push(name);
    }
    for p in j["meshes"][0]["primitives"].as_array().ok_or("pas de primitives")? {
        let mat = p["material"].as_u64().ok_or("matériau manquant")? as usize;
        let acc = |name: &str| p["attributes"].get(name).and_then(|a| a.as_u64()).map(|a| a as usize);
        let pa = acc("POSITION").ok_or("POSITION manquante")?;
        let (pb, n, _) = view_bytes(&j, bin, j["accessors"][pa]["bufferView"].as_u64().ok_or("vue manquante")? as usize)?;
        let pos: Vec<[u16; 4]> = meshopt::decode_vertex_buffer(pb, n).map_err(|e| format!("meshopt : {e}"))?;
        let base = obj.v.len() as u32;
        for q in &pos { obj.v.push([0, 1, 2].map(|k| tr[k] + q[k] as f64 * sc[k])); }
        let textured = acc("TEXCOORD_0");
        if let Some(ua) = textured {
            let (ub, un, _) = view_bytes(&j, bin, j["accessors"][ua]["bufferView"].as_u64().ok_or("vue manquante")? as usize)?;
            let uv: Vec<[u16; 2]> = meshopt::decode_vertex_buffer(ub, un).map_err(|e| format!("meshopt : {e}"))?;
            for t in &uv { obj.vt.push([t[0] as f32 / 65535.0, 1.0 - t[1] as f32 / 65535.0]); }
        }
        let ia = p["indices"].as_u64().ok_or("indices manquants")? as usize;
        let (ib, icount, _) = view_bytes(&j, bin, j["accessors"][ia]["bufferView"].as_u64().ok_or("vue manquante")? as usize)?;
        let idx: Vec<u32> = meshopt::decode_index_buffer(ib, icount).map_err(|e| format!("meshopt : {e}"))?;
        for t in idx.chunks_exact(3) {
            let f = [base + t[0], base + t[1], base + t[2]];
            obj.fv.push(f); obj.ft.push(if textured.is_some() { f } else { [u32::MAX; 3] }); obj.fm.push(mat as u16);
        }
    }
    Ok((obj, mtl))
}

/// Textures décodées, indexées par « <nom du matériau>.avif » en minuscules.
pub fn read_textures(bytes: &[u8]) -> Result<HashMap<String, RgbImage>, String> {
    let (j, bin) = parse(bytes)?;
    let mut jobs: Vec<(String, &[u8])> = vec![];
    for m in j["materials"].as_array().ok_or("pas de matériaux")? {
        let Some(t) = m["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64() else { continue };
        let src = j["textures"][t as usize]["extensions"]["EXT_texture_avif"]["source"].as_u64().ok_or("texture invalide")? as usize;
        let v = &j["bufferViews"][j["images"][src]["bufferView"].as_u64().ok_or("image invalide")? as usize];
        let (off, len) = (v["byteOffset"].as_u64().unwrap_or(0) as usize, v["byteLength"].as_u64().ok_or("image invalide")? as usize);
        jobs.push((format!("{}.avif", m["name"].as_str().unwrap_or("")).to_lowercase(), bin.get(off..off + len).ok_or("GLB tronqué")?));
    }
    jobs.into_par_iter().map(|(k, b)| decode_avif(b).map(|im| (k, im))).collect()
}
