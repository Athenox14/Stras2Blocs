use std::{collections::HashMap, io::Read, sync::{OnceLock, RwLock}};
// Généré depuis mesh2schem.py : couleurs moyennes approximatives des blocs (sRGB) et classes autorisées.
// Classes : 0 sol, 1 toit, 2 mur, 3 végétation.
#[derive(Clone)]
pub struct Block { pub name: &'static str, pub rgb: [u8; 3], pub allowed: [bool; 4] }

const CURATED: &[Block] = &[
    Block { name: "stone", rgb: [125, 125, 125], allowed: [true, true, true, false] },
    Block { name: "stone_bricks", rgb: [122, 122, 122], allowed: [true, false, true, false] },
    Block { name: "andesite", rgb: [136, 136, 136], allowed: [true, true, true, false] },
    Block { name: "polished_andesite", rgb: [132, 135, 134], allowed: [true, false, false, false] },
    Block { name: "smooth_stone", rgb: [158, 158, 158], allowed: [true, true, true, false] },
    Block { name: "cobblestone", rgb: [127, 127, 127], allowed: [true, false, true, false] },
    Block { name: "diorite", rgb: [188, 188, 188], allowed: [true, false, true, false] },
    Block { name: "calcite", rgb: [223, 224, 220], allowed: [false, true, true, false] },
    Block { name: "light_gray_concrete", rgb: [125, 125, 115], allowed: [true, true, true, false] },
    Block { name: "gray_concrete", rgb: [55, 58, 62], allowed: [true, true, true, false] },
    Block { name: "white_concrete", rgb: [207, 213, 214], allowed: [false, false, true, false] },
    Block { name: "black_concrete", rgb: [8, 10, 15], allowed: [false, true, false, false] },
    Block { name: "smooth_quartz", rgb: [236, 230, 223], allowed: [false, false, true, false] },
    Block { name: "gravel", rgb: [131, 127, 126], allowed: [true, false, false, false] },
    Block { name: "tuff", rgb: [108, 109, 102], allowed: [true, true, true, false] },
    Block { name: "deepslate", rgb: [77, 77, 81], allowed: [true, true, true, false] },
    Block { name: "polished_deepslate", rgb: [72, 72, 73], allowed: [true, true, false, false] },
    Block { name: "deepslate_tiles", rgb: [54, 54, 55], allowed: [false, true, false, false] },
    Block { name: "deepslate_bricks", rgb: [70, 70, 71], allowed: [false, true, false, false] },
    Block { name: "blackstone", rgb: [42, 36, 41], allowed: [false, true, false, false] },
    Block { name: "cobbled_deepslate", rgb: [77, 77, 82], allowed: [false, true, false, false] },
    Block { name: "sandstone", rgb: [216, 203, 155], allowed: [false, false, true, false] },
    Block { name: "smooth_sandstone", rgb: [223, 214, 170], allowed: [false, false, true, false] },
    Block { name: "sand", rgb: [219, 207, 163], allowed: [true, false, false, false] },
    Block { name: "red_sandstone", rgb: [186, 99, 29], allowed: [false, true, true, false] },
    Block { name: "birch_planks", rgb: [192, 175, 121], allowed: [false, false, true, false] },
    Block { name: "oak_planks", rgb: [162, 130, 78], allowed: [false, false, true, false] },
    Block { name: "spruce_planks", rgb: [114, 84, 48], allowed: [false, false, true, false] },
    Block { name: "dark_oak_planks", rgb: [66, 43, 20], allowed: [false, false, true, false] },
    Block { name: "terracotta", rgb: [152, 94, 67], allowed: [false, true, true, false] },
    Block { name: "white_terracotta", rgb: [209, 178, 161], allowed: [false, true, true, false] },
    Block { name: "light_gray_terracotta", rgb: [135, 106, 97], allowed: [true, true, true, false] },
    Block { name: "gray_terracotta", rgb: [57, 42, 35], allowed: [true, true, true, false] },
    Block { name: "brown_terracotta", rgb: [77, 51, 36], allowed: [false, true, true, false] },
    Block { name: "orange_terracotta", rgb: [161, 83, 37], allowed: [false, true, true, false] },
    Block { name: "yellow_terracotta", rgb: [186, 133, 35], allowed: [false, false, true, false] },
    Block { name: "red_terracotta", rgb: [143, 61, 46], allowed: [false, true, true, false] },
    Block { name: "pink_terracotta", rgb: [161, 78, 78], allowed: [false, true, true, false] },
    Block { name: "cyan_terracotta", rgb: [86, 91, 91], allowed: [false, true, true, false] },
    Block { name: "bricks", rgb: [151, 97, 83], allowed: [false, true, true, false] },
    Block { name: "mud_bricks", rgb: [137, 104, 79], allowed: [false, true, true, false] },
    Block { name: "packed_mud", rgb: [143, 107, 80], allowed: [true, false, true, false] },
    Block { name: "dirt", rgb: [134, 96, 67], allowed: [true, false, false, false] },
    Block { name: "coarse_dirt", rgb: [119, 85, 59], allowed: [true, false, false, false] },
    Block { name: "weathered_cut_copper", rgb: [109, 150, 108], allowed: [false, true, false, true] },
    Block { name: "oxidized_cut_copper", rgb: [82, 161, 132], allowed: [false, true, false, true] },
    Block { name: "exposed_cut_copper", rgb: [161, 125, 103], allowed: [false, true, true, false] },
    Block { name: "oak_leaves", rgb: [72, 118, 36], allowed: [false, false, false, true] },
    Block { name: "moss_block", rgb: [89, 109, 45], allowed: [false, false, false, true] },
    Block { name: "azalea_leaves", rgb: [101, 124, 51], allowed: [false, false, false, true] },
    Block { name: "green_terracotta", rgb: [76, 83, 42], allowed: [false, false, false, true] },
    Block { name: "grass_block", rgb: [115, 168, 66], allowed: [false, false, false, true] },
    Block { name: "granite", rgb: [149, 103, 85], allowed: [true, true, true, false] },
    Block { name: "polished_granite", rgb: [154, 106, 89], allowed: [false, false, true, false] },
    Block { name: "dripstone_block", rgb: [134, 107, 92], allowed: [true, true, true, false] },
    Block { name: "brown_concrete", rgb: [96, 60, 32], allowed: [false, true, true, false] },
    Block { name: "jungle_planks", rgb: [160, 115, 81], allowed: [false, false, true, false] },
    Block { name: "acacia_planks", rgb: [168, 90, 50], allowed: [false, true, false, false] },
    Block { name: "mangrove_planks", rgb: [117, 54, 48], allowed: [false, true, true, false] },
    Block { name: "blue_terracotta", rgb: [74, 59, 91], allowed: [false, true, true, false] },
    Block { name: "light_blue_terracotta", rgb: [113, 108, 137], allowed: [false, true, true, false] },
    Block { name: "purple_terracotta", rgb: [118, 70, 86], allowed: [false, true, false, false] },
    Block { name: "cherry_planks", rgb: [227, 178, 172], allowed: [false, false, true, false] },
    Block { name: "end_stone_bricks", rgb: [218, 224, 162], allowed: [false, false, true, false] },
    Block { name: "stripped_birch_log", rgb: [196, 176, 118], allowed: [false, false, true, false] },
    Block { name: "oxidized_copper", rgb: [82, 162, 132], allowed: [false, true, false, true] },
    Block { name: "weathered_copper", rgb: [108, 153, 110], allowed: [false, true, false, true] },
    Block { name: "exposed_copper", rgb: [161, 125, 103], allowed: [false, true, true, false] },
    Block { name: "copper_block", rgb: [192, 107, 80], allowed: [false, true, false, false] },
    Block { name: "prismarine", rgb: [99, 171, 158], allowed: [false, true, false, true] },
    Block { name: "dark_prismarine", rgb: [51, 91, 75], allowed: [false, true, false, true] },
    Block { name: "green_concrete", rgb: [73, 91, 36], allowed: [false, false, false, true] },
    Block { name: "lime_terracotta", rgb: [103, 117, 53], allowed: [false, false, false, true] },
    Block { name: "mossy_cobblestone", rgb: [94, 111, 81], allowed: [true, false, true, false] },
    Block { name: "mossy_stone_bricks", rgb: [115, 121, 105], allowed: [true, false, true, false] },
    Block { name: "polished_diorite", rgb: [193, 193, 195], allowed: [false, false, true, false] },
    Block { name: "polished_blackstone", rgb: [53, 49, 57], allowed: [false, true, false, false] },
    Block { name: "smooth_basalt", rgb: [72, 72, 78], allowed: [true, true, false, false] },
    Block { name: "bone_block", rgb: [229, 225, 207], allowed: [false, false, true, false] },
    Block { name: "quartz_bricks", rgb: [234, 229, 222], allowed: [false, false, true, false] },
    Block { name: "cut_sandstone", rgb: [218, 206, 160], allowed: [false, false, true, false] },
    Block { name: "cut_red_sandstone", rgb: [189, 102, 32], allowed: [false, true, true, false] },
    Block { name: "red_nether_bricks", rgb: [69, 7, 9], allowed: [false, true, false, false] },
    Block { name: "podzol", rgb: [91, 63, 24], allowed: [true, false, false, false] },
    Block { name: "stripped_oak_log", rgb: [177, 144, 86], allowed: [false, false, true, false] },
    Block { name: "stripped_spruce_log", rgb: [115, 89, 52], allowed: [false, false, true, false] },
    Block { name: "light_blue_concrete", rgb: [36, 137, 199], allowed: [false, true, false, false] },
    Block { name: "light_gray_wool", rgb: [142, 142, 135], allowed: [false, false, true, false] },
    Block { name: "gray_wool", rgb: [62, 68, 71], allowed: [false, true, false, false] },
];

static CAT: OnceLock<Vec<Block>> = OnceLock::new();
static TEX: OnceLock<HashMap<String, (String, String)>> = OnceLock::new();
static SHAPES: OnceLock<Vec<Shape>> = OnceLock::new();
static MAPS: OnceLock<(Vec<Option<u16>>, Vec<Option<u16>>)> = OnceLock::new(); // bloc plein -> forme d'escalier / de dalle

/// Bloc non plein (escalier ou dalle), posé à la place d'un bloc plein de même texture.
pub struct Shape { pub name: &'static str, pub stair: bool, pub rgb: [u8; 3] }

/// Blocs pleins : liste choisie à la main + tous les cubes du jar Minecraft (couleur = vraie texture).
pub fn blocks() -> &'static [Block] { CAT.get_or_init(|| CURATED.to_vec()) }
pub fn shapes() -> &'static [Shape] { SHAPES.get_or_init(Vec::new) }
/// textures (dessus, côtés) de chaque bloc connu du jar
pub fn auto_tex() -> &'static HashMap<String, (String, String)> { TEX.get_or_init(HashMap::new) }
pub fn index_of(name: &str) -> usize { blocks().iter().position(|b| b.name == name).unwrap() }

// Codes du volume : 0 air, 1..=N bloc plein, puis 4 codes (orientation nord/est/sud/ouest) par forme.
fn shape_base() -> u16 { 1 + blocks().len() as u16 }
pub fn code_count() -> usize { shape_base() as usize + shapes().len() * 4 }
/// code de base (orientation nord) de l'escalier / dalle correspondant au bloc plein `fi`
fn shape_code(m: &[Option<u16>], fi: usize) -> Option<u16> {
    let s = m.get(fi).copied().flatten()?;
    if is_off(shapes()[s as usize].name) { None } else { Some(shape_base() + s * 4) }
}
pub fn stair_code(fi: usize) -> Option<u16> { shape_code(&MAPS.get()?.0, fi) }
pub fn slab_code(fi: usize) -> Option<u16> { shape_code(&MAPS.get()?.1, fi) }

// Blocs retirés du catalogue par l'utilisateur (persistés dans le cache).
static OFF: RwLock<Vec<String>> = RwLock::new(Vec::new());
pub fn set_off(v: Vec<String>) { *OFF.write().unwrap() = v; }
pub fn off_list() -> Vec<String> { OFF.read().unwrap().clone() }
pub fn is_off(n: &str) -> bool { OFF.read().unwrap().iter().any(|x| x == n) }

/// nom d'état et couleur de chaque code du volume (index = code)
pub fn names_rgb() -> (Vec<String>, Vec<[u8; 3]>) {
    let names: Vec<String> = (0..code_count()).map(|c| state_name(c as u16)).collect();
    let rgb = names.iter().map(|n| rgb_of(n.split('[').next().unwrap_or(n))).collect();
    (names, rgb)
}

/// catalogue complet pour l'interface : blocs pleins, escaliers, dalles, textures, blocs retirés
pub fn catalog_json() -> serde_json::Value {
    let (names, rgb) = names_rgb();
    let entries: Vec<serde_json::Value> = blocks().iter().map(|b| serde_json::json!({ "name": b.name, "kind": "bloc", "rgb": b.rgb }))
        .chain(shapes().iter().map(|s| serde_json::json!({ "name": s.name, "kind": if s.stair { "escalier" } else { "dalle" }, "rgb": s.rgb }))).collect();
    serde_json::json!({ "names": names, "rgb": rgb, "tex": auto_tex(), "entries": entries, "off": off_list() })
}
/// nom d'état Minecraft d'un code (« oak_stairs[facing=west,...] »)
pub fn state_name(code: u16) -> String {
    let nb = blocks().len() as u16;
    if code == 0 { return "air".into(); }
    if code <= nb { return blocks()[code as usize - 1].name.to_string(); }
    let k = (code - nb - 1) as usize;
    let s = &shapes()[k / 4];
    if s.stair { format!("{}[facing={},half=bottom,shape=straight,waterlogged=false]", s.name, ["north", "east", "south", "west"][k % 4]) } else { format!("{}[type=bottom,waterlogged=false]", s.name) }
}
pub fn rgb_of(base: &str) -> [u8; 3] {
    blocks().iter().find(|b| b.name == base).map(|b| b.rgb).or_else(|| shapes().iter().find(|s| s.name == base).map(|s| s.rgb)).unwrap_or([0, 0, 0])
}

/// seuls les blocs techniques / injouables sont exclus ; `powder` tomberait au collage
const SKIP: &[&str] = &["air", "light", "barrier", "structure_void", "structure_block", "jigsaw", "command_block", "chain_command_block", "repeating_command_block", "moving_piston", "test_block", "test_instance_block"];
fn skipped(n: &str) -> bool { SKIP.contains(&n) || n.ends_with("_powder") }
const NATURAL: &[&str] = &["stone", "dirt", "sand", "gravel", "andesite", "diorite", "granite", "tuff", "deepslate", "basalt", "mud", "clay", "podzol", "soil", "rooted", "cobble", "netherrack", "calcite", "dripstone"];

fn read(z: &mut zip::ZipArchive<std::fs::File>, path: &str) -> Option<Vec<u8>> { let mut b = Vec::new(); z.by_name(path).ok()?.read_to_end(&mut b).ok()?; Some(b) }
fn json(z: &mut zip::ZipArchive<std::fs::File>, path: &str) -> Option<serde_json::Value> { serde_json::from_slice(&read(z, path)?).ok() }
fn tref(v: &serde_json::Value) -> Option<String> { let s = v.as_str()?; if s.starts_with('#') { return None; } Some(s.trim_start_matches("minecraft:").trim_start_matches("block/").to_string()) }
/// couleur moyenne (alpha pondéré) de la 1re image carrée de la texture ; None si transparente
fn avg(z: &mut zip::ZipArchive<std::fs::File>, tex: &str) -> Option<[f32; 3]> {
    let img = image::load_from_memory(&read(z, &format!("assets/minecraft/textures/block/{tex}.png"))?).ok()?.to_rgba8();
    let (mut s, mut a, mut n) = ([0f32; 3], 0f32, 0f32);
    for p in img.pixels().take((img.width() * img.width()) as usize) { let al = p.0[3] as f32 / 255.0; for k in 0..3 { s[k] += p.0[k] as f32 * al; } a += al; n += 1.0; }
    if n == 0.0 || a / n < 0.9 { return None; }
    Some([s[0] / a, s[1] / a, s[2] / a])
}

/// Complète le catalogue avec les blocs du jar ; renvoie (blocs pleins, escaliers/dalles).
pub fn init(jar: Option<&mut zip::ZipArchive<std::fs::File>>) -> (usize, usize) {
    let mut cat: Vec<Block> = CURATED.to_vec();
    let mut tex: HashMap<String, (String, String)> = HashMap::new();
    let mut pending: Vec<(String, bool, String, String, [u8; 3])> = vec![]; // escaliers / dalles trouvés
    if let Some(z) = jar {
        let mut names: Vec<String> = z.file_names().filter_map(|n| n.strip_prefix("assets/minecraft/blockstates/")?.strip_suffix(".json").map(String::from)).collect();
        names.sort();
        for n in names {
            if skipped(&n) { continue; }
            let Some(bs) = json(z, &format!("assets/minecraft/blockstates/{n}.json")) else { continue };
            let Some(first) = bs["variants"].as_object().and_then(|v| {
                v.get("").or_else(|| v.get("axis=y")).or_else(|| v.get("type=bottom")).or_else(|| v.get("facing=east,half=bottom,shape=straight")).or_else(|| v.values().next())
            }) else { continue };
            let Some(mid) = first.get("model").or_else(|| first.get(0).and_then(|f| f.get("model"))).and_then(|m| m.as_str()) else { continue };
            let Some(m) = json(z, &format!("assets/minecraft/models/{}.json", mid.trim_start_matches("minecraft:"))) else { continue };
            let parent = m["parent"].as_str().unwrap_or("").trim_start_matches("minecraft:");
            let t = &m["textures"];
            let (top, side) = match parent {
                "block/cube_all" | "block/cube_mirrored_all" => match tref(&t["all"]) { Some(a) => (a.clone(), a), None => continue },
                "block/cube_column" | "block/cube_column_mirrored" => match (tref(&t["end"]), tref(&t["side"])) { (Some(e), Some(s)) => (e, s), _ => continue },
                "block/cube_bottom_top" | "block/stairs" | "block/slab" => match (tref(&t["top"]), tref(&t["side"])) { (Some(e), Some(s)) => (e, s), _ => continue },
                _ => continue,
            };
            tex.insert(n.clone(), (top.clone(), side.clone()));
            let (Some(cs), Some(ct)) = (avg(z, &side), avg(z, &top)) else { continue };
            let rgb = [0, 1, 2].map(|k| ((2.0 * cs[k] + ct[k]) / 3.0).round() as u8);
            if parent == "block/stairs" || parent == "block/slab" { pending.push((n, parent == "block/stairs", top, side, rgb)); continue; }
            if cat.iter().any(|b| b.name == n) { continue; } // bloc de la liste choisie : on garde ses couleurs/classes, on a juste noté sa texture
            let lab = crate::convert::srgb_to_lab([rgb[0] as f32, rgb[1] as f32, rgb[2] as f32]);
            let name: &'static str = Box::leak(n.into_boxed_str());
            cat.push(Block { name, rgb, allowed: [NATURAL.iter().any(|s| name.contains(s)), true, true, lab[1] < -4.0 && lab[0] > 10.0] });
        }
    }
    // escalier / dalle -> bloc plein de même texture (côté, sinon dessus)
    let (mut shapes, mut stair_of, mut slab_of) = (vec![], vec![None; cat.len()], vec![None; cat.len()]);
    for (n, stair, top, side, rgb) in pending {
        let tx = |b: &Block| tex.get(b.name).map(|t| t.1.clone()).unwrap_or_else(|| b.name.to_string());
        let Some(fi) = cat.iter().position(|b| tx(b) == side).or_else(|| cat.iter().position(|b| tx(b) == top)) else { continue };
        let slot = if stair { &mut stair_of[fi] } else { &mut slab_of[fi] };
        if slot.is_some() { continue; }
        *slot = Some(shapes.len() as u16);
        shapes.push(Shape { name: Box::leak(n.into_boxed_str()), stair, rgb });
    }
    let r = (cat.len(), shapes.len());
    let _ = CAT.set(cat);
    let _ = TEX.set(tex);
    let _ = SHAPES.set(shapes);
    let _ = MAPS.set((stair_of, slab_of));
    r
}
