//! Explicit per-view render pass graph (backlog A-5): declares passes, resource reads/writes,
//! deterministic topological scheduling across built-in stages and `CameraEvent` hooks, cycle detection,
//! and dead-pass culling for unconsumed internal resources.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Handle to a resource declared in a [`RenderGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ResourceId(pub u32);

/// Classification of a render graph resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Color,
    Depth,
    ShadowMap,
    Buffer,
    External,
}

/// Metadata for a resource declared in a [`RenderGraph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceDecl {
    pub name: &'static str,
    pub kind: ResourceKind,
    /// External resources (swapchain / camera target / persistent history) keep writers alive.
    pub external: bool,
}

/// Ordered stages of a camera view frame, interleaving built-in passes with [`super::CameraEvent`] hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PassStage {
    BeforeShadowMap = 0,
    Shadows = 1,
    AfterShadowMap = 2,
    BeforeForwardOpaque = 3,
    BeforeSkybox = 4,
    Skybox = 5,
    AfterSkybox = 6,
    GBuffer = 7,
    DeferredLight = 8,
    ForwardOpaque = 9,
    AfterForwardOpaque = 10,
    BeforeForwardAlpha = 11,
    ForwardAlpha = 12,
    AfterForwardAlpha = 13,
    Overlays = 14,
    BeforeImageEffects = 15,
    ImageEffects = 16,
    AfterImageEffects = 17,
    AntiAliasing = 18,
    AfterEverything = 19,
}

/// Declaration of one render pass added to a [`RenderGraph`].
#[derive(Clone, Debug)]
pub struct PassDecl {
    pub name: String,
    pub stage: PassStage,
    pub reads: Vec<ResourceId>,
    pub writes: Vec<ResourceId>,
    /// Keep this pass live even if none of its written resources are consumed by downstream passes.
    pub side_effect: bool,
    pub enabled: bool,
}

impl PassDecl {
    pub fn new(name: impl Into<String>, stage: PassStage) -> Self {
        Self { name: name.into(), stage, reads: Vec::new(), writes: Vec::new(), side_effect: false, enabled: true }
    }
}

/// Compiled execution plan produced by [`RenderGraph::compile`].
#[derive(Clone, Debug)]
pub struct CompiledGraph {
    /// Indices into `passes` of live passes in topological execution order.
    pub order: Vec<usize>,
    /// Indices into `passes` of disabled or dead-culled passes.
    pub culled: Vec<usize>,
    pub resources: Vec<ResourceDecl>,
    pub passes: Vec<PassDecl>,
    /// Dependency edges `(from_pass, to_pass)` between enabled passes.
    pub edges: Vec<(usize, usize)>,
}

impl CompiledGraph {
    /// Whether pass `pass_idx` survived culling and is scheduled to execute.
    pub fn contains(&self, pass_idx: usize) -> bool {
        self.order.contains(&pass_idx)
    }

    /// Names of live passes in scheduled execution order.
    pub fn ordered_names(&self) -> Vec<&str> {
        self.order.iter().map(|&i| self.passes[i].name.as_str()).collect()
    }
}

/// Declarative per-view graph of passes and resource dependencies.
#[derive(Default, Debug)]
pub struct RenderGraph {
    resources: Vec<ResourceDecl>,
    passes: Vec<PassDecl>,
    explicit_deps: Vec<(usize, usize)>,
}

impl RenderGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a named resource in this graph and returns its handle.
    pub fn declare_resource(&mut self, name: &'static str, kind: ResourceKind, external: bool) -> ResourceId {
        let id = ResourceId(self.resources.len() as u32);
        self.resources.push(ResourceDecl { name, kind, external });
        id
    }

    /// Appends a pass declaration and returns its index.
    pub fn add_pass(&mut self, decl: PassDecl) -> usize {
        let idx = self.passes.len();
        self.passes.push(decl);
        idx
    }

    /// Adds an explicit ordering/data dependency requiring pass `from` to execute before pass `to`.
    pub fn add_dependency(&mut self, from: usize, to: usize) {
        if from != to {
            self.explicit_deps.push((from, to));
        }
    }

    /// Resolves dependencies, checks for cycles, culls dead passes, and returns the scheduled plan.
    pub fn compile(self) -> Result<CompiledGraph, String> {
        let n_res = self.resources.len();
        let n_pass = self.passes.len();
        let mut enabled_passes: Vec<usize> = (0..n_pass).filter(|&i| self.passes[i].enabled).collect();
        enabled_passes.sort_by_key(|&i| (self.passes[i].stage, i));

        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n_pass];
        let mut indegree = vec![0usize; n_pass];
        // Data dependencies (RAW, WAW, and explicit dependencies) propagate liveness backward from outputs.
        let mut data_preds: Vec<Vec<usize>> = vec![Vec::new(); n_pass];
        let mut edges: Vec<(usize, usize)> = Vec::new();
        let mut add_edge = |from: usize, to: usize, is_data: bool| {
            if from == to || !self.passes[from].enabled || !self.passes[to].enabled {
                return;
            }
            if !adj[from].contains(&to) {
                adj[from].push(to);
                indegree[to] += 1;
                edges.push((from, to));
            }
            if is_data && !data_preds[to].contains(&from) {
                data_preds[to].push(from);
            }
        };

        // 1. Explicit dependencies (`from -> to`).
        for &(from, to) in &self.explicit_deps {
            if from < n_pass && to < n_pass {
                add_edge(from, to, true);
            }
        }

        // 2. Resource RAW / WAW / WAR dependencies in stage-sorted pass order.
        let mut last_writer: Vec<Option<usize>> = vec![None; n_res];
        let mut last_readers: Vec<Vec<usize>> = vec![Vec::new(); n_res];
        for &p in &enabled_passes {
            for &r in &self.passes[p].reads {
                if let Some(writer) = last_writer.get(r.0 as usize).copied().flatten() {
                    add_edge(writer, p, true);
                }
                if let Some(readers) = last_readers.get_mut(r.0 as usize)
                    && !readers.contains(&p)
                {
                    readers.push(p);
                }
            }
            for &r in &self.passes[p].writes {
                let idx = r.0 as usize;
                if let Some(writer) = last_writer.get(idx).copied().flatten() {
                    add_edge(writer, p, true);
                }
                if let Some(readers) = last_readers.get_mut(idx) {
                    for &reader in readers.iter() {
                        if reader != p {
                            add_edge(reader, p, false);
                        }
                    }
                    readers.clear();
                }
                if let Some(slot) = last_writer.get_mut(idx) {
                    *slot = Some(p);
                }
            }
        }

        // 3. Stage-order edges between consecutive non-empty stages so CameraEvent hooks keep strict frame order.
        let mut prev_stage_tail: Option<usize> = None;
        let mut cur_stage: Option<PassStage> = None;
        let mut prev_group: Vec<usize> = Vec::new();
        let mut cur_group: Vec<usize> = Vec::new();
        for &p in &enabled_passes {
            let st = self.passes[p].stage;
            if cur_stage != Some(st) {
                if !cur_group.is_empty() {
                    if let Some(anchor) = prev_stage_tail {
                        for &dst in &cur_group {
                            add_edge(anchor, dst, false);
                        }
                    }
                    prev_group = std::mem::take(&mut cur_group);
                    prev_stage_tail = prev_group.last().copied();
                }
                cur_stage = Some(st);
            }
            if !prev_group.is_empty() && cur_group.is_empty() {
                for &src in &prev_group {
                    add_edge(src, p, false);
                }
            }
            cur_group.push(p);
        }
        if !cur_group.is_empty()
            && let Some(anchor) = prev_stage_tail
        {
            for &dst in &cur_group {
                add_edge(anchor, dst, false);
            }
        }

        // 4. Deterministic Kahn topological sort ordered by (PassStage, declaration index).
        let mut heap: BinaryHeap<Reverse<(PassStage, usize)>> = BinaryHeap::new();
        for &p in &enabled_passes {
            if indegree[p] == 0 {
                heap.push(Reverse((self.passes[p].stage, p)));
            }
        }
        let mut scheduled = Vec::with_capacity(enabled_passes.len());
        while let Some(Reverse((_, u))) = heap.pop() {
            scheduled.push(u);
            for &v in &adj[u] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    heap.push(Reverse((self.passes[v].stage, v)));
                }
            }
        }
        if scheduled.len() != enabled_passes.len() {
            return Err("render graph contains a cycle".into());
        }

        // 5. Dead-pass culling: keep passes with side_effect or writing an external resource, plus their data
        //    producers.
        let mut live = vec![false; n_pass];
        let mut stack: Vec<usize> = Vec::new();
        for &p in &enabled_passes {
            let decl = &self.passes[p];
            let writes_external =
                decl.writes.iter().any(|r| self.resources.get(r.0 as usize).is_some_and(|d| d.external));
            if decl.side_effect || writes_external {
                live[p] = true;
                stack.push(p);
            }
        }
        while let Some(p) = stack.pop() {
            for &pred in &data_preds[p] {
                if !live[pred] {
                    live[pred] = true;
                    stack.push(pred);
                }
            }
        }

        let mut order = Vec::with_capacity(scheduled.len());
        let mut culled = Vec::new();
        for p in scheduled {
            if live[p] {
                order.push(p);
            } else {
                culled.push(p);
            }
        }
        for (i, pass) in self.passes.iter().enumerate() {
            if !pass.enabled {
                culled.push(i);
            }
        }

        Ok(CompiledGraph { order, culled, resources: self.resources, passes: self.passes, edges })
    }
}
