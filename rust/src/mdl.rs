//! Minimal studiomdl header reader (studiohdr_t, MDL versions 44-49):
//! texture names, texture search dirs ($cdmaterials), skin families and $includemodel references.
//! Every offset comes from the file, so all arithmetic is i64 and every read is bounds-checked: a hostile
//! header yields empty values, never a panic.

use std::collections::BTreeSet;

const HDR_SIZE: usize = 408;

/// Bytes -> String the way Node's `toString('latin1')` does (one char per byte).
pub fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct MdlInfo {
    pub version: i32,
    pub name: String,
    /// Index-aligned with the MDL texture table ("" when unreadable).
    pub textures: Vec<String>,
    pub texture_dirs: Vec<String>,
    /// numSkinFamilies rows of numSkinRef texture indices.
    pub skins: Vec<Vec<i32>>,
    pub include_models: Vec<String>,
    pub keyvalues: String,
    /// Material slots the meshes really use; empty = unknown, every slot counts.
    pub mesh_slots: BTreeSet<i32>,
}

/// None when `buf` is not an MDL of a supported version.
pub fn parse_mdl(buf: &[u8]) -> Option<MdlInfo> {
    let len = buf.len() as i64;
    if buf.len() < HDR_SIZE || &buf[0..4] != b"IDST" {
        return None;
    }
    let version = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if !(44..=49).contains(&version) {
        return None;
    }
    // A negative or out-of-range offset (hostile file) reads as 0, never panics.
    let i32_at = |o: i64| -> i64 {
        if o >= 0 && o + 4 <= len {
            let o = o as usize;
            i32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]) as i64
        } else {
            0
        }
    };
    let cstr = |off: i64| -> String {
        if off <= 0 || off >= len {
            return String::new();
        }
        let s = &buf[off as usize..];
        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        latin1(&s[..end])
    };
    let count = |n: i64| -> i64 { if n > 0 && n < 4096 { n } else { 0 } };

    let num_textures = count(i32_at(204));
    let texture_index = i32_at(208);
    let num_cd = count(i32_at(212));
    let cd_index = i32_at(216);
    let num_skin_ref = count(i32_at(220));
    let num_skin_families = count(i32_at(224));
    let skin_index = i32_at(228);
    let num_inc = count(i32_at(336));
    let inc_index = i32_at(340);

    let mut textures = Vec::new();
    for i in 0..num_textures {
        let base = texture_index + i * 64; // sizeof(mstudiotexture_t)
        textures.push(if base + 64 <= len { cstr(base + i32_at(base)) } else { String::new() });
    }
    let mut texture_dirs = Vec::new();
    for i in 0..num_cd {
        let o = cd_index + i * 4;
        if o + 4 > len {
            break;
        }
        texture_dirs.push(cstr(i32_at(o)));
    }
    let mut skins = Vec::new();
    if skin_index > 0 && skin_index + num_skin_families * num_skin_ref * 2 <= len {
        for f in 0..num_skin_families {
            let mut row = Vec::with_capacity(num_skin_ref as usize);
            for r in 0..num_skin_ref {
                let o = (skin_index + (f * num_skin_ref + r) * 2) as usize;
                row.push(i16::from_le_bytes([buf[o], buf[o + 1]]) as i32);
            }
            skins.push(row);
        }
    }
    let mut include_models = Vec::new();
    for i in 0..num_inc {
        let base = inc_index + i * 8; // sizeof(mstudiomodelgroup_t)
        if base + 8 > len {
            break;
        }
        let s = cstr(base + i32_at(base + 4));
        if !s.is_empty() {
            include_models.push(s);
        }
    }

    // Material slots the meshes really use (bodyparts -> models -> meshes). A skin family row has one entry per
    // slot, including the slots that only exist to hold the alternative textures of other skins.
    let mut mesh_slots = BTreeSet::new();
    let walk = |slots: &mut BTreeSet<i32>| -> Option<()> {
        let num_body = count(i32_at(232));
        let body_index = i32_at(236);
        for b in 0..num_body {
            let bp = body_index + b * 16; // mstudiobodyparts_t
            if bp + 16 > len {
                return None;
            }
            let num_models = count(i32_at(bp + 4));
            let model_index = bp + i32_at(bp + 12);
            for m in 0..num_models {
                let mo = model_index + m * 148; // mstudiomodel_t
                if mo + 148 > len {
                    return None;
                }
                let num_meshes = count(i32_at(mo + 72));
                let mesh_index = mo + i32_at(mo + 76);
                for k in 0..num_meshes {
                    let me = mesh_index + k * 116; // mstudiomesh_t, first field = material slot
                    if me + 4 > len {
                        return None;
                    }
                    slots.insert(i32_at(me) as i32);
                }
            }
        }
        Some(())
    };
    if walk(&mut mesh_slots).is_none() {
        mesh_slots.clear(); // unknown layout: every slot counts
    }
    // A slot outside the skin table means we misread the file: do not prune on that basis.
    if mesh_slots.iter().any(|&s| s < 0 || s as i64 >= num_skin_ref.max(1)) {
        mesh_slots.clear();
    }

    // $keyvalues text (prop_data, break / gib models, particle attachments...)
    let kv_index = i32_at(312);
    let kv_size = i32_at(316);
    let keyvalues = if kv_index > 0 && kv_size > 0 && kv_size < (1 << 20) && kv_index + kv_size <= len {
        latin1(&buf[kv_index as usize..(kv_index + kv_size) as usize])
    } else {
        String::new()
    };
    Some(MdlInfo { version, name: cstr(12), textures, texture_dirs, skins, include_models, keyvalues, mesh_slots })
}

/// Texture indices actually used by a set of skins (None = every texture).
pub fn textures_for_skins(info: &MdlInfo, used_skins: Option<&[i32]>) -> Option<BTreeSet<usize>> {
    let used = used_skins?;
    if info.skins.is_empty() {
        return None;
    }
    let slots = if info.mesh_slots.is_empty() { None } else { Some(&info.mesh_slots) };
    let mut out = BTreeSet::new();
    for &s in used {
        if s < 0 {
            return None; // unknown skin: keep everything
        }
        let row = &info.skins[if (s as usize) < info.skins.len() { s as usize } else { 0 }];
        for (slot, &t) in row.iter().enumerate() {
            if slots.is_none_or(|sl| sl.contains(&(slot as i32))) && t >= 0 && (t as usize) < info.textures.len() {
                out.insert(t as usize);
            }
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Material names a .vtx swaps in for its lower LODs ($lod ... replacematerial): needed whatever the skin.
pub fn vtx_replacement_materials(buf: &[u8]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let _ = vtx_collect(buf, &mut out); // an odd vtx keeps what was read so far
    let mut seen = std::collections::HashSet::new();
    out.retain(|n| seen.insert(n.clone()));
    out
}

fn vtx_collect(buf: &[u8], out: &mut Vec<String>) -> Option<()> {
    let len = buf.len() as i64;
    if buf.len() < 36 {
        return Some(());
    }
    // Like Buffer.readInt32LE: out of range is an error that stops everything.
    let rd = |o: i64| -> Option<i64> {
        if o >= 0 && o + 4 <= len {
            let o = o as usize;
            Some(i32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]) as i64)
        } else {
            None
        }
    };
    let num_lods = rd(20)?;
    let list = rd(24)?;
    if num_lods <= 0 || num_lods > 32 || list <= 0 {
        return Some(());
    }
    for l in 0..num_lods {
        let h = list + l * 8;
        if h + 8 > len {
            break;
        }
        let n = rd(h)?;
        let base = h + rd(h + 4)?;
        let mut i = 0;
        while i < n && i < 256 {
            let r = base + i * 6; // packed { short materialID; int nameOffset }
            i += 1;
            if r + 6 > len {
                break;
            }
            let at = r + rd(r + 2)?;
            if at <= 0 || at >= len {
                continue;
            }
            let s = &buf[at as usize..];
            let Some(end) = s.iter().position(|&c| c == 0) else { continue };
            if end > 260 {
                continue;
            }
            if end > 0 {
                out.push(latin1(&s[..end]));
            }
        }
    }
    Some(())
}
