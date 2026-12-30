//! Optional mesh shader and Work Graph paths for the opaque depth prepass.
use super::*;

pub struct Geometry {
    program: Program,
    // Drop the COM objects before releasing the driver teardown guard's owner.
    _device: Arc<Inner>,
}

enum Program {
    Mesh(ID3D12PipelineState),
    Graph {
        state: ID3D12StateObject,
        program: D3D12_PROGRAM_IDENTIFIER,
        memory: Option<ID3D12Resource>,
        ready: Arc<AtomicBool>,
    },
}

// Pipeline stream subobjects start on pointer boundaries, including the ones with a four-byte payload.
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);
#[repr(C)]
struct Stream {
    root: Sub<ManuallyDrop<Option<ID3D12RootSignature>>>,
    amplification: Sub<D3D12_SHADER_BYTECODE>,
    shader: Sub<D3D12_SHADER_BYTECODE>,
    topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    format: Sub<DXGI_FORMAT>,
    depth: Sub<D3D12_DEPTH_STENCIL_DESC>,
}

impl Device {
    pub fn meshlet_program(&self, source: &str, graph: bool) -> Result<Option<Geometry>, String> {
        self.geometry_program(source, graph, false)
    }

    pub fn instanced_meshlet_program(&self, source: &str) -> Result<Option<Geometry>, String> {
        self.geometry_program(source, false, true)
    }

    fn geometry_program(&self, source: &str, graph: bool, batch: bool) -> Result<Option<Geometry>, String> {
        let d = &self.inner.device;
        // SAFETY: all feature blocks have the corresponding ABI and size. Descriptors borrow locals
        // through synchronous creation calls. The root signature stays alive with the device.
        unsafe {
            if !graph {
                let mut caps = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
                if d.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    (&raw mut caps).cast(),
                    size_of_val(&caps) as u32,
                )
                .is_err()
                    || caps.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED
                {
                    return Ok(None);
                }
                let device: ID3D12Device2 = check("mesh device", d.cast())?;
                let mut defines = vec!["MESH_STAGE=1".into()];
                let amplification = if batch {
                    defines.push("INSTANCE_BATCH=1".into());
                    Some(crate::dxc::dxil(source, "ASDepth", "as_6_5", &defines, &[])?.0)
                } else {
                    None
                };
                let (dxil, _) = crate::dxc::dxil(source, "MSDepth", "ms_6_5", &defines, &[])?;
                let face = D3D12_DEPTH_STENCILOP_DESC {
                    StencilFailOp: D3D12_STENCIL_OP_KEEP,
                    StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
                    StencilPassOp: D3D12_STENCIL_OP_KEEP,
                    StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
                };
                let depth = D3D12_DEPTH_STENCIL_DESC {
                    DepthEnable: true.into(),
                    DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                    DepthFunc: D3D12_COMPARISON_FUNC_GREATER_EQUAL,
                    FrontFace: face,
                    BackFace: face,
                    ..Default::default()
                };
                let mut stream = Stream {
                    root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, borrowed(&self.inner.root)),
                    amplification: Sub(
                        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_AS,
                        amplification.as_ref().map(|code| bytecode(code)).unwrap_or_default(),
                    ),
                    shader: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, bytecode(&dxil)),
                    topology: Sub(
                        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                        D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                    ),
                    format: Sub(
                        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
                        dxgi(crate::rhi::DEPTH_FORMAT),
                    ),
                    depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, depth),
                };
                let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
                    SizeInBytes: size_of_val(&stream),
                    pPipelineStateSubobjectStream: (&raw mut stream).cast(),
                };
                return check("mesh shader pipeline", device.CreatePipelineState(&desc))
                    .map(|p| Some(Geometry { program: Program::Mesh(p), _device: self.inner.clone() }));
            }

            let mut caps = D3D12_FEATURE_DATA_D3D12_OPTIONS21::default();
            if d.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS21, (&raw mut caps).cast(), size_of_val(&caps) as u32)
                .is_err()
                || caps.WorkGraphsTier == D3D12_WORK_GRAPHS_TIER_NOT_SUPPORTED
            {
                return Ok(None);
            }
            let device: ID3D12Device5 = check("work graph device", d.cast())?;
            let (dxil, _) = crate::dxc::dxil(source, "Cull", "lib_6_8", &["WORK_GRAPH=1".into()], &[])?;
            let name = windows::core::w!("CullMeshlets");
            let lib = D3D12_DXIL_LIBRARY_DESC { DXILLibrary: bytecode(&dxil), ..Default::default() };
            let root = D3D12_GLOBAL_ROOT_SIGNATURE { pGlobalRootSignature: borrowed(&self.inner.root) };
            let graph = D3D12_WORK_GRAPH_DESC {
                ProgramName: name,
                Flags: D3D12_WORK_GRAPH_FLAG_INCLUDE_ALL_AVAILABLE_NODES,
                ..Default::default()
            };
            let sub = [
                D3D12_STATE_SUBOBJECT { Type: D3D12_STATE_SUBOBJECT_TYPE_DXIL_LIBRARY, pDesc: (&raw const lib).cast() },
                D3D12_STATE_SUBOBJECT {
                    Type: D3D12_STATE_SUBOBJECT_TYPE_GLOBAL_ROOT_SIGNATURE,
                    pDesc: (&raw const root).cast(),
                },
                D3D12_STATE_SUBOBJECT { Type: D3D12_STATE_SUBOBJECT_TYPE_WORK_GRAPH, pDesc: (&raw const graph).cast() },
            ];
            let state: ID3D12StateObject = check(
                "work graph",
                device.CreateStateObject(&D3D12_STATE_OBJECT_DESC {
                    Type: D3D12_STATE_OBJECT_TYPE_EXECUTABLE,
                    NumSubobjects: sub.len() as u32,
                    pSubobjects: sub.as_ptr(),
                }),
            )?;
            let ids: ID3D12StateObjectProperties1 = check("program identifiers", state.cast())?;
            let props: ID3D12WorkGraphProperties = check("graph properties", state.cast())?;
            let program = ids.GetProgramIdentifier(name);
            let mut req = D3D12_WORK_GRAPH_MEMORY_REQUIREMENTS::default();
            props.GetWorkGraphMemoryRequirements(props.GetWorkGraphIndex(name), &mut req);
            let memory = (req.MaxSizeInBytes > 0)
                .then(|| {
                    buffer_with_flags(
                        d,
                        D3D12_HEAP_TYPE_DEFAULT,
                        req.MaxSizeInBytes,
                        D3D12_RESOURCE_STATE_COMMON,
                        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    )
                })
                .transpose()?;
            let ready = Arc::new(AtomicBool::new(false));
            Ok(Some(Geometry {
                program: Program::Graph { state, program, memory, ready },
                _device: self.inner.clone(),
            }))
        }
    }
}

impl Geometry {
    /// A mesh program draws immediately. A graph emits indexed arguments for the following ExecuteIndirect.
    pub fn record(
        &self,
        list: &mut CommandList,
        cb: &[u8],
        resources: &[Bind],
        output: Bind,
        count: u32,
    ) -> Result<(), String> {
        list.compute = matches!(self.program, Program::Graph { .. });
        list.set_constants(3, cb)?;
        list.set_resources(resources)?;
        if list.compute {
            list.set_storage(&[output])?;
        }
        list.storage_barrier();
        list.flush_barriers();
        list.pipeline = None;
        // SAFETY: the command list retains each program and backing store through its submission fence.
        // The graph has one CPU entry with one uint3 record, copied at DispatchGraph time.
        unsafe {
            match &self.program {
                Program::Mesh(state) => {
                    let cmd: ID3D12GraphicsCommandList6 = check("mesh command list", list.list.cast())?;
                    list.resources.keep.push(Keep::of(state.clone()));
                    cmd.SetPipelineState(state);
                    cmd.DispatchMesh(count, 1, 1);
                }
                Program::Graph { state, program, memory, ready } => {
                    let cmd: ID3D12GraphicsCommandList10 = check("graph command list", list.list.cast())?;
                    list.resources.keep.push(Keep::of(state.clone()));
                    if let Some(mem) = memory {
                        list.resources.keep.push(Keep::of(mem.clone()));
                    }
                    // A discarded list must not leave the store marked ready. Concurrent first lists
                    // can be submitted in either order, so order only their initialization writes.
                    let flags =
                        if ready.load(Ordering::Acquire) || list.graph_inits.iter().any(|r| Arc::ptr_eq(r, ready)) {
                            D3D12_SET_WORK_GRAPH_FLAG_NONE
                        } else {
                            if let Some(mem) = memory {
                                cmd.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                                        UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: borrowed(mem) }),
                                    },
                                }]);
                            }
                            list.graph_inits.push(ready.clone());
                            D3D12_SET_WORK_GRAPH_FLAG_INITIALIZE
                        };
                    set_graph(&cmd, *program, memory.as_ref(), flags);
                    let grid = [count.div_ceil(64), 1, 1];
                    let input = D3D12_NODE_CPU_INPUT {
                        EntrypointIndex: 0,
                        NumRecords: 1,
                        pRecords: grid.as_ptr().cast(),
                        RecordStrideInBytes: 12,
                    };
                    cmd.DispatchGraph(&D3D12_DISPATCH_GRAPH_DESC {
                        Mode: D3D12_DISPATCH_MODE_NODE_CPU_INPUT,
                        Anonymous: D3D12_DISPATCH_GRAPH_DESC_0 { NodeCPUInput: input },
                    });
                    list.bind_for_draws();
                }
            }
        }
        Ok(())
    }
}

fn set_graph(
    cmd: &ID3D12GraphicsCommandList10,
    program: D3D12_PROGRAM_IDENTIFIER,
    memory: Option<&ID3D12Resource>,
    flags: D3D12_SET_WORK_GRAPH_FLAGS,
) {
    // SAFETY: the calling list retains both the graph state and its dedicated backing allocation.
    unsafe {
        let mut desc = D3D12_SET_WORK_GRAPH_DESC { ProgramIdentifier: program, Flags: flags, ..Default::default() };
        if let Some(mem) = memory {
            desc.BackingMemory = D3D12_GPU_VIRTUAL_ADDRESS_RANGE {
                StartAddress: mem.GetGPUVirtualAddress(),
                SizeInBytes: mem.GetDesc().Width,
            };
        }
        cmd.SetProgram(&D3D12_SET_PROGRAM_DESC {
            Type: D3D12_PROGRAM_TYPE_WORK_GRAPH,
            Anonymous: D3D12_SET_PROGRAM_DESC_0 { WorkGraph: desc },
        });
    }
}

impl CommandList {
    /// A compact stream and its GPU-produced count share one indirect buffer.
    pub fn draw_indexed_counted(&mut self, args: &Buffer, offset: u64, count_offset: u64, capacity: u32) {
        self.transition_buffer(args, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT);
        self.before_draw();
        // SAFETY: both offsets are word aligned. ExecuteIndirect clamps the count to the reserved range.
        unsafe {
            self.list.ExecuteIndirect(
                &self.inner.draw_indexed_signature,
                capacity,
                &args.resource,
                offset,
                Some(&args.resource),
                count_offset,
            );
        }
    }
}
