using System;
using ZEngine.Interop;

namespace ZEngine.Rendering
{
    // Instances of mesh renderers that compute kernels trace rays through (Unity's RayTracingAccelerationStructure).
    // Kernels are WGSL (`#pragma language wgsl`, `enable wgpu_ray_query;`) with a `var name: acceleration_structure`
    // set by ComputeShader.SetRayTracingAccelerationStructure; needs the Ray Tracing project setting on a DX12 or
    // Vulkan GPU (SystemInfo.supportsInlineRayTracing). Skinned meshes are traced in their pose when built or updated.
    public sealed unsafe class RayTracingAccelerationStructure : IDisposable
    {
        // Manual: instances added one by one (transforms taken when added or updated). Automatic: every enabled
        // MeshRenderer, SkinnedMeshRenderer and Terrain of the scene on a layer of the layer mask, gathered again by
        // each Build.
        public enum ManagementMode { Manual = 0, Automatic = 1 }

        [Flags]
        public enum RayTracingModeMask { Nothing = 0, Static = 1, DynamicTransform = 2, DynamicGeometry = 4, Everything = 7 }

        public struct Settings
        {
            public ManagementMode managementMode;
            public RayTracingModeMask rayTracingModeMask;
            public int layerMask;

            public Settings(ManagementMode sceneManagementMode, RayTracingModeMask rayTracingModeMask, int layerMask)
            {
                managementMode = sceneManagementMode;
                this.rayTracingModeMask = rayTracingModeMask;
                this.layerMask = layerMask;
            }
        }

        internal int handle;

        internal static int Call(int op, int a = 0, int b = 0, int c = 0, int d = 0)
        {
            if (Native.Api.ComputeCall == null) return -1;
            int* p = stackalloc int[4] { a, b, c, d };
            return Native.Api.ComputeCall(op, null, null, p, 4, null, 0, null, 0, null);
        }

        public RayTracingAccelerationStructure() : this(new Settings(ManagementMode.Manual, RayTracingModeMask.Everything, -1)) { }

        public RayTracingAccelerationStructure(Settings settings)
        {
            handle = Call(11, settings.managementMode == ManagementMode.Automatic ? 1 : 0, settings.layerMask);
            if (handle <= 0) throw new InvalidOperationException("Acceleration structures need a graphics device (not available in batch mode)");
        }

        // `id` is the instance's custom data in the kernel (24 bits); 0xFFFFFFFF: its index in the structure.
        // Returns the instance handle, -1 when the renderer has no traceable mesh.
        public int AddInstance(Renderer targetRenderer, uint mask = 0xFF, uint id = 0xFFFFFFFF)
        {
            if (targetRenderer == null) throw new ArgumentNullException(nameof(targetRenderer));
            return Call(13, handle, (int)targetRenderer.goId, (int)(mask & 0xFF), (int)id);
        }

        public void RemoveInstance(Renderer targetRenderer) => Call(14, handle, 0, (int)targetRenderer.goId);
        public void RemoveInstance(int handle) => Call(14, this.handle, handle);
        public void UpdateInstanceTransform(Renderer renderer) => Call(15, handle, (int)renderer.goId);
        public void UpdateInstanceMask(Renderer renderer, uint mask) => Call(15, handle, (int)renderer.goId, 1, (int)(mask & 0xFF));
        public void UpdateInstanceID(Renderer renderer, uint instanceID) => Call(15, handle, (int)renderer.goId, 2, (int)instanceID);
        public void ClearInstances() => Call(16, handle);

        // Makes the structure kernels trace (again): call after adding, removing or updating instances.
        public void Build()
        {
            if (Call(17, handle) != 1) Debug.LogError("RayTracingAccelerationStructure.Build failed; see the log for details");
        }

        // Instances of the last build.
        public uint GetInstanceCount() => (uint)Math.Max(0, Call(18, handle));

        public void Release()
        {
            if (handle > 0) Call(12, handle);
            handle = 0;
        }

        public void Dispose() => Release();
    }
}
