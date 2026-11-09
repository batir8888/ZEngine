//! Per-submission GPU memory for constant buffers and streamed vertices (instances, lines, sprites, particles,
//! UI): data is appended on the CPU, uploaded before the submit, and bound with offsets. Reset after every submit
//! (queued writes are ordered with submissions, so the memory can be reused).

#[cfg(target_os = "emscripten")]
const CHUNK: usize = 4 << 20;

#[cfg(target_os = "emscripten")]
pub struct Chunk {
    pub buffer: wgpu::Buffer,
    cpu: Vec<u8>,
    size: usize,
}

#[cfg(target_os = "emscripten")]
pub struct Arena {
    chunks: Vec<Chunk>,
    current: usize,
    align: usize,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

/// Uniform data bound with dynamic offsets.
#[cfg(target_os = "emscripten")]
pub type UniformArena = Arena;

/// Where a pushed block lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UniformRef {
    pub chunk: u32,
    pub offset: u32,
}

#[cfg(target_os = "emscripten")]
impl Arena {
    /// Constant buffers (offsets aligned for dynamic binding).
    #[cfg(target_os = "emscripten")]
    pub fn uniforms(device: &wgpu::Device) -> Self {
        let align = device.limits().min_uniform_buffer_offset_alignment as usize;
        Self::new(device, wgpu::BufferUsages::UNIFORM, align, "uniforms")
    }

    /// Vertex streams.
    #[cfg(target_os = "emscripten")]
    pub fn vertices(device: &wgpu::Device) -> Self {
        Self::new(device, wgpu::BufferUsages::VERTEX, 16, "vertex stream")
    }

    #[cfg(target_os = "emscripten")]
    fn new(device: &wgpu::Device, usage: wgpu::BufferUsages, align: usize, label: &'static str) -> Self {
        let mut a = Arena { chunks: Vec::new(), current: 0, align, usage: usage | wgpu::BufferUsages::COPY_DST, label };
        a.add_chunk(device, CHUNK);
        a
    }

    #[cfg(target_os = "emscripten")]
    fn add_chunk(&mut self, device: &wgpu::Device, size: usize) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size: size as u64,
            usage: self.usage,
            mapped_at_creation: false,
        });
        self.chunks.push(Chunk { buffer, cpu: Vec::new(), size });
    }

    /// Appends one block; `reserve` is the size the shader declares (the data is zero-padded to it).
    #[cfg(target_os = "emscripten")]
    pub fn push(&mut self, device: &wgpu::Device, data: &[u8], reserve: usize) -> UniformRef {
        let size = data.len().max(reserve).max(4);
        self.place(device, data, size, size)
    }

    /// Appends one block bound with a `range`-byte binding (the size the shader declares) without padding it to
    /// that size: the binding fits in the chunk, but past the data it sees whatever the chunk holds there. For
    /// arrays the shader indexes only as far as the data goes (bone palettes: 256 declared, a few dozen used).
    #[cfg(target_os = "emscripten")]
    pub fn push_bound(&mut self, device: &wgpu::Device, data: &[u8], range: usize) -> UniformRef {
        let size = data.len().max(4);
        self.place(device, data, size, range.max(size))
    }

    /// `data` zero-padded to `size` bytes at the next aligned offset that has `range` bytes left in its chunk.
    #[cfg(target_os = "emscripten")]
    fn place(&mut self, device: &wgpu::Device, data: &[u8], size: usize, range: usize) -> UniformRef {
        loop {
            let c = &mut self.chunks[self.current];
            let start = c.cpu.len().next_multiple_of(self.align);
            if start + range <= c.size {
                c.cpu.resize(start, 0);
                c.cpu.extend_from_slice(data);
                c.cpu.resize(start + size, 0);
                return UniformRef { chunk: self.current as u32, offset: start as u32 };
            }
            self.current += 1;
            if self.current == self.chunks.len() {
                self.add_chunk(device, CHUNK.max(range.next_multiple_of(self.align)));
            }
        }
    }

    #[cfg(target_os = "emscripten")]
    pub fn buffer(&self, chunk: u32) -> &wgpu::Buffer {
        &self.chunks[chunk as usize].buffer
    }

    /// Uploads what was pushed since the last reset.
    #[cfg(target_os = "emscripten")]
    pub fn flush(&mut self, queue: &wgpu::Queue) {
        for c in &mut self.chunks {
            if !c.cpu.is_empty() {
                queue.write_buffer(&c.buffer, 0, &c.cpu);
            }
        }
    }

    pub fn reset(&mut self) {
        for c in &mut self.chunks {
            c.cpu.clear();
        }
        self.current = 0;
    }

    /// Bytes reserved on the GPU (memory profiler).
    pub fn capacity(&self) -> usize {
        self.chunks.iter().map(|c| c.size).sum()
    }
}
