//! The result of a run: typed fields for the report writers, and the JSON that `--json` writes (same keys, same order,
//! same numbers as the JS summary).

use super::*;

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Stats {
    pub materials: u64,
    pub textures: u64,
    pub models: u64,
    pub sounds: u64,
    pub particles: u64,
    pub files: u64,
    pub instances: u64,
    pub in_bsp: u64,
    pub skin_pruned: u64,
    pub pcf_systems: u64,
    pub kept: u64,
    pub written: u64,
    pub stale: u64,
}

/// Bytes per category (in the order the report lists them), then the total.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Bytes {
    pub materials: u64,
    pub textures: u64,
    pub models: u64,
    pub sounds: u64,
    pub particles: u64,
    pub bsp: u64,
    pub other: u64,
    pub total: u64,
}

impl Bytes {
    /// (category, bytes) in report order, total included (what `Object.entries(r.bytes)` gives in JS).
    pub fn entries(&self) -> [(&'static str, u64); 8] {
        [("materials", self.materials), ("textures", self.textures), ("models", self.models), ("sounds", self.sounds), ("particles", self.particles), ("bsp", self.bsp), ("other", self.other), ("total", self.total)]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Largest {
    pub rel: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanInfo {
    pub files: u64,
    pub bytes: u64,
    pub write_files: u64,
    pub write_bytes: u64,
    pub kept_files: u64,
    /// Free bytes on the output disk; None when unknown (JS: Infinity).
    pub free: Option<u64>,
}

/// What changed since the previous run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
    pub added_bytes: u64,
    pub removed_bytes: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OnlyInBsp {
    pub materials: u64,
    pub models: u64,
    pub sounds: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BspInfo {
    pub file: String,
    pub version: i32,
    pub compressed: bool,
    pub pak_files: u64,
    /// What the BSP holds that the VMF does not (None without a VMF).
    pub only_in_bsp: Option<OnlyInBsp>,
    pub older_than_vmf: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BspCompression {
    pub before: u64,
    pub after: u64,
    pub tool: String,
}

/// A workshop item and what the run took from it / needs from it.
#[derive(Clone, Debug, PartialEq)]
pub struct WsEntry {
    pub id: String,
    pub name: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkshopSummary {
    pub addons: u64,
    pub required: Vec<WsEntry>,
    pub extracted: Vec<WsEntry>,
    pub excluded: Vec<WsEntry>,
    pub duplicates: Vec<WsEntry>,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unresolved {
    pub soundscripts: Vec<String>,
    pub soundscapes: Vec<String>,
    pub effects: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Referenced {
    pub materials: u64,
    pub textures: u64,
    pub models: u64,
    pub sounds: u64,
    pub effects: u64,
    pub pcfs: u64,
    pub soundscapes: u64,
    pub soundscripts: u64,
}

#[derive(Clone, Debug)]
pub struct Summary {
    pub mapname: String,
    pub output_dir: String,
    pub search_paths: Vec<String>,
    pub vpk_files: Vec<String>,
    pub stats: Stats,
    pub bytes: Bytes,
    pub largest: Vec<Largest>,
    pub dry_run: bool,
    pub incremental: bool,
    pub plan: PlanInfo,
    pub diff: Option<Diff>,
    pub big_textures: Vec<Largest>,
    pub normal_maps: Vec<String>,
    pub packed: Vec<String>,
    pub not_gma_allowed: Vec<String>,
    pub bsp: Option<BspInfo>,
    pub bsp_compression: Option<BspCompression>,
    /// Sorted.
    pub missing: Vec<String>,
    /// File -> chain of referrers, in the order the files were found missing.
    pub missing_refs: Vec<(String, Vec<ChainRef>)>,
    /// `effect:x` / `soundscape:x` / `soundscript:x` -> chain.
    pub unresolved_refs: Vec<(String, Vec<ChainRef>)>,
    /// Sorted.
    pub stock: Vec<String>,
    /// Sorted.
    pub workshop_missing: Vec<String>,
    /// File -> "id name" of the workshop item that holds it.
    pub workshop_providers: Vec<(String, String)>,
    pub workshop: WorkshopSummary,
    pub incomplete_models: Vec<String>,
    pub unsafe_paths: Vec<String>,
    pub unresolved: Unresolved,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
    pub ms: u64,
    pub timings: Vec<(String, u64)>,
    pub referenced: Referenced,
}

fn j_entity(e: &EntityRef) -> J {
    let mut f = vec![("kind".to_string(), J::from("entity")), ("cls".into(), e.cls.as_str().into()), ("id".into(), e.id.as_str().into()), ("origin".into(), e.origin.as_str().into()), ("name".into(), e.name.as_str().into())];
    if let Some(file) = &e.file {
        f.push(("file".into(), file.as_str().into()));
    }
    J::Obj(f)
}

fn j_ref(r: &ChainRef) -> J {
    match r {
        ChainRef::Text(s) => J::from(s.as_str()),
        ChainRef::Entity(e) => j_entity(e),
        ChainRef::Brush { id, ent } => J::obj([("kind", "brush".into()), ("id", id.as_str().into()), ("ent", ent.as_ref().map_or(J::Null, j_entity))]),
        ChainRef::Bsp(w) => J::obj([("kind", "bsp".into()), ("what", (match w { BspWhat::TexData => "texdata", BspWhat::StaticProps => "staticprops", BspWhat::Pak => "pak" }).into())]),
        ChainRef::Map => J::obj([("kind", "map".into())]),
    }
}

fn j_chains(list: &[(String, Vec<ChainRef>)]) -> J {
    J::Obj(list.iter().map(|(k, c)| (k.clone(), J::Arr(c.iter().map(j_ref).collect()))).collect())
}

fn j_largest(l: &[Largest]) -> J {
    J::Arr(l.iter().map(|f| J::obj([("rel", f.rel.as_str().into()), ("size", f.size.into())])).collect())
}

fn j_ws(l: &[WsEntry]) -> J {
    J::Arr(l.iter().map(|a| J::obj([("id", a.id.as_str().into()), ("name", a.name.as_str().into()), ("files", a.files.into()), ("bytes", a.bytes.into())])).collect())
}

fn j_compression(c: &Option<BspCompression>) -> J {
    c.as_ref().map_or(J::Null, |c| J::obj([("before", c.before.into()), ("after", c.after.into()), ("tool", c.tool.as_str().into())]))
}

impl PlanInfo {
    pub fn to_json(&self) -> J {
        J::obj([
            ("files", self.files.into()),
            ("bytes", self.bytes.into()),
            ("writeFiles", self.write_files.into()),
            ("writeBytes", self.write_bytes.into()),
            ("keptFiles", self.kept_files.into()),
            ("free", self.free.map_or(J::Null, J::from)),
        ])
    }
}

impl Summary {
    /// The object `--json` writes (the caller adds `reports` once the reports exist).
    pub fn to_json(&self) -> J {
        let s = &self.stats;
        let b = &self.bytes;
        J::obj([
            ("mapname", self.mapname.as_str().into()),
            ("outputDir", self.output_dir.as_str().into()),
            ("searchPaths", J::strs(&self.search_paths)),
            ("vpkFiles", J::strs(&self.vpk_files)),
            (
                "stats",
                J::obj([
                    ("materials", s.materials.into()),
                    ("textures", s.textures.into()),
                    ("models", s.models.into()),
                    ("sounds", s.sounds.into()),
                    ("particles", s.particles.into()),
                    ("files", s.files.into()),
                    ("instances", s.instances.into()),
                    ("inBsp", s.in_bsp.into()),
                    ("skinPruned", s.skin_pruned.into()),
                    ("pcfSystems", s.pcf_systems.into()),
                    ("kept", s.kept.into()),
                    ("written", s.written.into()),
                    ("stale", s.stale.into()),
                ]),
            ),
            ("bytes", J::Obj(b.entries().iter().map(|(k, v)| (k.to_string(), (*v).into())).collect())),
            ("largest", j_largest(&self.largest)),
            ("dryRun", self.dry_run.into()),
            ("incremental", self.incremental.into()),
            ("plan", self.plan.to_json()),
            (
                "diff",
                self.diff.as_ref().map_or(J::Null, |d| {
                    J::obj([("added", J::strs(&d.added)), ("removed", J::strs(&d.removed)), ("changed", J::strs(&d.changed)), ("addedBytes", d.added_bytes.into()), ("removedBytes", d.removed_bytes.into())])
                }),
            ),
            ("bigTextures", j_largest(&self.big_textures)),
            ("normalMaps", J::strs(&self.normal_maps)),
            ("packed", J::strs(&self.packed)),
            ("notGmaAllowed", J::strs(&self.not_gma_allowed)),
            (
                "bsp",
                self.bsp.as_ref().map_or(J::Null, |i| {
                    J::obj([
                        ("file", i.file.as_str().into()),
                        ("version", i.version.into()),
                        ("compressed", i.compressed.into()),
                        ("pakFiles", i.pak_files.into()),
                        ("onlyInBsp", i.only_in_bsp.as_ref().map_or(J::Null, |o| J::obj([("materials", o.materials.into()), ("models", o.models.into()), ("sounds", o.sounds.into())]))),
                        ("olderThanVmf", i.older_than_vmf.into()),
                    ])
                }),
            ),
            ("bspCompression", j_compression(&self.bsp_compression)),
            ("missing", J::strs(&self.missing)),
            ("missingRefs", j_chains(&self.missing_refs)),
            ("unresolvedRefs", j_chains(&self.unresolved_refs)),
            ("stock", J::strs(&self.stock)),
            ("workshopMissing", J::strs(&self.workshop_missing)),
            ("workshopProviders", J::Obj(self.workshop_providers.iter().map(|(k, v)| (k.clone(), v.as_str().into())).collect())),
            (
                "workshop",
                J::obj([
                    ("addons", self.workshop.addons.into()),
                    ("required", j_ws(&self.workshop.required)),
                    ("extracted", j_ws(&self.workshop.extracted)),
                    ("excluded", j_ws(&self.workshop.excluded)),
                    ("duplicates", j_ws(&self.workshop.duplicates)),
                    ("errors", J::strs(&self.workshop.errors)),
                ]),
            ),
            ("incompleteModels", J::strs(&self.incomplete_models)),
            ("unsafePaths", J::strs(&self.unsafe_paths)),
            (
                "unresolved",
                J::obj([("soundscripts", J::strs(&self.unresolved.soundscripts)), ("soundscapes", J::strs(&self.unresolved.soundscapes)), ("effects", J::strs(&self.unresolved.effects))]),
            ),
            ("warnings", J::strs(&self.warnings)),
            ("notes", J::strs(&self.notes)),
            ("ms", self.ms.into()),
            ("timings", J::Arr(self.timings.iter().map(|(n, ms)| J::Arr(vec![n.as_str().into(), (*ms).into()])).collect())),
            (
                "referenced",
                J::obj([
                    ("materials", self.referenced.materials.into()),
                    ("textures", self.referenced.textures.into()),
                    ("models", self.referenced.models.into()),
                    ("sounds", self.referenced.sounds.into()),
                    ("effects", self.referenced.effects.into()),
                    ("pcfs", self.referenced.pcfs.into()),
                    ("soundscapes", self.referenced.soundscapes.into()),
                    ("soundscripts", self.referenced.soundscripts.into()),
                ]),
            ),
        ])
    }
}

impl Scraper {
    pub fn output_dir(&self) -> &Path {
        &self.output_dir
    }

    pub(crate) fn summary(&self) -> Summary {
        let (mut missing, mut stock, mut workshop) = (Vec::new(), Vec::new(), Vec::new());
        for (k, r) in self.missing.iter() {
            match r {
                MissingKind::Stock => stock.push(k.to_string()),
                MissingKind::Workshop => workshop.push(k.to_string()),
                MissingKind::Missing => missing.push(k.to_string()),
            }
        }
        let list = |m: &OMap<WsEntry>| {
            let mut v: Vec<WsEntry> = m.values().cloned().collect();
            v.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.files.cmp(&a.files)));
            v
        };
        let missing_refs: Vec<(String, Vec<ChainRef>)> = missing.iter().map(|k| (k.clone(), self.chain_of(k))).collect();
        let mut unresolved_refs = Vec::new();
        for (kind, names) in [("effect", &self.unresolved.effects), ("soundscape", &self.unresolved.soundscapes), ("soundscript", &self.unresolved.soundscripts)] {
            for n in names {
                let k = format!("{kind}:{n}");
                let c = self.chain_of(&k);
                unresolved_refs.push((k, c));
            }
        }
        let sorted = |mut v: Vec<String>| {
            v.sort_by(|a, b| js_cmp(a, b));
            v
        };
        Summary {
            mapname: self.mapname.clone(),
            output_dir: self.output_dir.to_string_lossy().into_owned(),
            search_paths: self.search_paths.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
            vpk_files: self.vpk_files.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
            stats: self.stats.clone(),
            bytes: self.bytes.clone(),
            largest: self.largest.clone(),
            dry_run: self.dry_run,
            incremental: self.prev_state.is_some(),
            plan: self.plan_info.clone().unwrap_or(PlanInfo { files: 0, bytes: 0, write_files: 0, write_bytes: 0, kept_files: 0, free: None }),
            diff: self.diff.clone(),
            big_textures: self.largest.iter().filter(|f| f.rel.ends_with(".vtf") && f.size >= BIG_TEXTURE).cloned().collect(),
            normal_maps: self.normal_maps.to_vec(),
            packed: self.packed.clone(),
            not_gma_allowed: self.not_gma_allowed.clone(),
            bsp: self.bsp_info.clone(),
            bsp_compression: self.bsp_compression.clone(),
            missing: sorted(missing),
            missing_refs,
            unresolved_refs,
            stock: sorted(stock),
            workshop_missing: sorted(workshop),
            workshop_providers: self.workshop_providers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
            workshop: WorkshopSummary {
                addons: self.workshop_addons as u64,
                required: list(&self.ws_required),
                extracted: list(&self.ws_extracted),
                excluded: list(&self.ws_excluded),
                duplicates: list(&self.ws_duplicate),
                errors: self.workshop_errors.clone(),
            },
            incomplete_models: sorted(self.incomplete_models.clone()),
            unsafe_paths: sorted(self.unsafe_paths.to_vec()),
            unresolved: self.unresolved.clone(),
            warnings: self.warnings.clone(),
            notes: self.notes.clone(),
            ms: self.ms,
            timings: self.timings.clone(),
            referenced: Referenced {
                materials: self.materials.len() as u64,
                textures: self.textures.len() as u64,
                models: self.models.len() as u64,
                sounds: self.waves.len() as u64,
                effects: self.effects.len() as u64,
                pcfs: self.pcfs.len() as u64,
                soundscapes: self.soundscapes.len() as u64,
                soundscripts: self.sound_scripts.len() as u64,
            },
        }
    }
}
