//! Écriture d'un schématique Sponge v2 (.schem) : NBT compressé gzip.

use crate::blocks::{code_count, state_name};
use flate2::{write::GzEncoder, Compression};
use std::io::Write;

fn nstr(s: &str) -> Vec<u8> { let b = s.as_bytes(); let mut v = (b.len() as u16).to_be_bytes().to_vec(); v.extend(b); v }
fn named(tag: u8, name: &str, payload: &[u8]) -> Vec<u8> { let mut v = vec![tag]; v.extend(nstr(name)); v.extend(payload); v }

pub struct Exported {
    pub schem: Vec<u8>,
    pub names: Vec<String>,    // noms de blocs, index 0 = air
    pub counts: Vec<u64>,
}

/// `vol[y][z][x]` en indices (0 = air, 1 + index de BLOCKS) -> .schem ne gardant que les blocs utilisés.
pub fn export(vol: &[u16], w: usize, h: usize, l: usize, name: &str) -> Exported {
    let mut used = vec![false; code_count()];
    used[0] = true;
    for &b in vol { used[b as usize] = true; }
    let mut lut = vec![0u16; used.len()];
    let mut names: Vec<String> = vec![];
    for i in 0..used.len() {
        if used[i] {
            lut[i] = names.len() as u16;
            names.push(state_name(i as u16));
        }
    }
    let vox: Vec<u16> = vol.iter().map(|&b| lut[b as usize]).collect();
    let mut counts = vec![0u64; names.len()];
    for &b in &vox { counts[b as usize] += 1; }

    let mut pal = Vec::new();
    for (i, n) in names.iter().enumerate() { pal.extend(named(3, &format!("minecraft:{n}"), &(i as i32).to_be_bytes())); }
    pal.push(0);
    let mut meta = named(8, "Name", &nstr(name)); meta.push(0);
    let mut raw = Vec::with_capacity(vox.len() * 2);
    for &v in &vox { let mut v = v as u32; while v >= 0x80 { raw.push((v & 0x7F) as u8 | 0x80); v >>= 7; } raw.push(v as u8); } // varint Sponge
    let mut data = (raw.len() as i32).to_be_bytes().to_vec();
    data.extend(raw);
    let mut offset = 3i32.to_be_bytes().to_vec();
    for _ in 0..3 { offset.extend(0i32.to_be_bytes()); }

    let mut body = Vec::new();
    body.extend(named(3, "Version", &2i32.to_be_bytes()));
    body.extend(named(3, "DataVersion", &3465i32.to_be_bytes())); // Minecraft 1.20.1
    body.extend(named(2, "Width", &(w as u16).to_be_bytes()));
    body.extend(named(2, "Height", &(h as u16).to_be_bytes()));
    body.extend(named(2, "Length", &(l as u16).to_be_bytes()));
    body.extend(named(11, "Offset", &offset));
    body.extend(named(3, "PaletteMax", &(names.len() as i32).to_be_bytes()));
    body.extend(named(10, "Palette", &pal));
    body.extend(named(7, "BlockData", &data));
    body.extend(named(10, "Metadata", &meta));
    body.push(0);
    let root = named(10, "Schematic", &body);
    let mut gz = GzEncoder::new(Vec::new(), Compression::new(6));
    gz.write_all(&root).unwrap();
    Exported { schem: gz.finish().unwrap(), names, counts }
}
