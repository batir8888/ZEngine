//! Plan one graph per compatible mesh run or entire multi-LOD batch. Counters precede all
//! commands so one small clear resets the whole view. No CPU readback is needed to draw.
use super::super::instance_cull::{self, InstanceCull};
use super::super::meshlets::{Clusters, GraphParams as Params, Pass};
use super::items::Draw;
use super::*;
use crate::renderer::frame::Item;
use crate::renderer::occlusion::BatchParams;
use crate::rhi::BufferUsage;
use zengine_core::FastSet;

const MAX_BINS: usize = 16;
const MAX_DRAWS: u32 = 3_000_000;

struct Job<'a, B: RenderBackend> {
    run: usize,
    meshes: SmallVec<[&'a Clusters<B>; 4]>,
    expanded: Option<Arc<B::Buffer>>,
    params: Params,
}

pub(super) struct Plan<'a, B: RenderBackend> {
    jobs: Vec<Job<'a, B>>,
    ranges: FastMap<usize, (usize, std::ops::Range<usize>)>,
    batches: FastSet<u32>,
    bins: Vec<[u32; 4]>,
    args: Option<&'a B::Buffer>,
}

impl<'a, B: RenderBackend> Plan<'a, B> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        device: &B::Device,
        list: &mut B::CommandList,
        cull: &mut InstanceCull<B>,
        scratch: &'a mut Option<B::Buffer>,
        draws: &'a [Draw<'_, B>],
        runs: &[(&[Item], bool)],
        view: &Mat4,
        camera: [f32; 4],
        enabled: bool,
        clusters: &[Option<&'a Clusters<B>>],
        material: impl Fn(&Item) -> Option<u32>,
    ) -> Result<Self, String> {
        let mut plan = Self {
            jobs: Vec::new(),
            ranges: FastMap::default(),
            batches: FastSet::default(),
            bins: Vec::new(),
            args: None,
        };
        if !enabled {
            return Ok(plan);
        }
        let mut batches: FastMap<u32, Vec<usize>> = FastMap::default();
        for (k, (run, _)) in runs.iter().enumerate() {
            if let Some(c) = &draws[run[0].rec].r.instances {
                batches.entry(c.batch).or_default().push(k);
            }
        }
        let mut total = 0u32;
        for (k, &(run, transparent)) in runs.iter().enumerate() {
            if transparent || clusters[k].is_none() {
                continue;
            }
            let r = draws[run[0].rec].r;
            let mut params = Params { batch: BatchParams::new(view, camera, r), ..bytemuck::Zeroable::zeroed() };
            let mut slots = SmallVec::<[usize; 4]>::new();
            let mut bins = SmallVec::<[(u32, u32); 4]>::new();
            let mut meshes = SmallVec::<[&Clusters<B>; 4]>::new();
            let count;
            if let Some(c) = &r.instances {
                // All LODs must be available. Never mix the stock and graph draws for a batch.
                if c.lod != 0 || !instance_cull::on_gpu(r) {
                    continue;
                }
                let group = &batches[&c.batch];
                if group.len() != params.batch.cull.lod_count as usize || group.iter().any(|&i| clusters[i].is_none()) {
                    continue;
                }
                slots.extend_from_slice(group);
                slots.sort_by_key(|&i| {
                    draws[runs[i].0[0].rec].r.instances.as_ref().expect("grouped instance batch").lod
                });
                for (lod, &i) in slots.iter().enumerate() {
                    let rec = draws[runs[i].0[0].rec].r;
                    if rec.instances.as_ref().expect("grouped instance batch").lod as usize != lod {
                        break;
                    }
                    let mesh = clusters[i].expect("eligible cluster mesh");
                    meshes.push(mesh);
                    bins.push((material(&runs[i].0[0]).unwrap_or(0), c.total.saturating_mul(mesh.count)));
                }
                if meshes.len() != slots.len() {
                    continue;
                }
                count = c.total;
            } else {
                let mesh = clusters[k].expect("eligible cluster mesh");
                // Bindless instances encode the same material ID in normal[3] as the colour pass.
                for it in run {
                    let id = material(it).unwrap_or(0);
                    if let Some(bin) = bins.iter_mut().find(|b| b.0 == id) {
                        bin.1 = bin.1.saturating_add(mesh.count);
                    } else {
                        bins.push((id, mesh.count));
                        if bins.len() > MAX_BINS {
                            break;
                        }
                    }
                }
                if bins.len() > MAX_BINS {
                    continue;
                }
                params.materials = bins.len() as u32;
                meshes.push(mesh);
                slots.push(k);
                count = run.len() as u32;
            }
            let required = bins.iter().fold(0u32, |n, v| n.saturating_add(v.1));
            if count == 0 || count > 65535 * 64 || required > MAX_DRAWS - total {
                continue;
            }
            params.batch.cull.count = count;
            let expanded = if let Some(c) = &r.instances {
                plan.batches.insert(c.batch);
                Some(cull.ensure_expanded(list, device, r)?.expanded)
            } else {
                None
            };
            for (dst, m) in params.counts.iter_mut().zip(&meshes) {
                *dst = m.count;
            }
            let start = plan.bins.len();
            for (b, (id, capacity)) in bins.into_iter().enumerate() {
                let idx = plan.bins.len();
                let bin = [id, idx as u32, 5 * total, capacity];
                params.bins[b] = bin;
                plan.bins.push(bin);
                if expanded.is_some() {
                    plan.ranges.insert(slots[b], (plan.jobs.len(), idx..idx + 1));
                }
                total += capacity;
            }
            if expanded.is_none() {
                plan.ranges.insert(k, (plan.jobs.len(), start..plan.bins.len()));
            }
            plan.jobs.push(Job { run: k, meshes, expanded, params });
        }
        if total != 0 {
            let counters = plan.bins.len() as u32;
            for bin in &mut plan.bins {
                bin[2] += counters;
            }
            for job in &mut plan.jobs {
                for bin in &mut job.params.bins {
                    bin[2] += counters;
                }
            }
            let bytes = 4 * u64::from(counters + total * 5);
            if scratch.as_ref().is_none_or(|b| b.size() < bytes) {
                *scratch = Some(
                    device.create_buffer(bytes.next_power_of_two(), BufferUsage::STORAGE | BufferUsage::INDIRECT)?,
                );
            }
            plan.args = scratch.as_ref();
        }
        Ok(plan)
    }
    pub(super) fn batch(&self, id: u32) -> bool {
        self.batches.contains(&id)
    }
    pub(super) fn contains(&self, k: usize) -> bool {
        self.ranges.contains_key(&k)
    }
    pub(super) fn active(&self) -> bool {
        self.args.is_some()
    }
    pub(super) fn dispatch(
        &self,
        list: &mut B::CommandList,
        pass: &Pass<B>,
        vb: Option<&B::Buffer>,
        packed: &[Option<(u32, u32)>],
        depth: Option<&B::View>,
    ) -> Result<(), String> {
        let Some(args) = self.args else { return Ok(()) };
        list.clear_buffer(args, 0, self.bins.len() as u64 * 4)?;
        for job in &self.jobs {
            let mut params = job.params;
            let instances = if let Some(expanded) = &job.expanded {
                expanded.as_ref()
            } else {
                params.first = packed[job.run].expect("graph instance range").0;
                vb.expect("packed instances")
            };
            params.depth = u32::from(depth.is_some());
            pass.dispatch_graph(list, &params, &job.meshes, instances, depth, args)?;
        }
        Ok(())
    }
    pub(super) fn draw(&self, list: &mut B::CommandList, k: usize, packed: Option<&B::Buffer>) {
        let (job, range) = self.ranges[&k].clone();
        let args = self.args.expect("allocated graph command stream");
        let instances = self.jobs[job].expanded.as_deref().or(packed).expect("graph instances");
        list.set_vertex_buffer(1, instances, 0);
        for &[_, counter, at, capacity] in &self.bins[range] {
            B::draw_counted(list, args, u64::from(at) * 4, u64::from(counter) * 4, capacity);
        }
    }
}
