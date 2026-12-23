using System;
using System.Buffers;
using System.Collections.Generic;
using System.Globalization;
using ZEngine.Interop;
using ZEngine.Rendering;

namespace ZEngine
{
    // Projection, screen-space conversions and picking rays of a camera. Screen coordinates are pixels with the origin
    // at the bottom-left of the camera's target (the game screen, the same space as Input.mousePosition, or its
    // target texture); z is the distance from the camera plane along its forward axis. Viewport coordinates run 0..1
    // over the camera's rect.
    public sealed partial class Camera
    {
        float? _aspect;
        [ThreadStatic] static List<Camera>? t_cameraScratch;

        readonly struct Snapshot
        {
            public readonly float3 Position;
            public readonly quaternion Rotation;
            public readonly float Fov, Near, Far, OrthoSize;
            public readonly float VpX, VpY, VpW, VpH;
            public readonly bool Orthographic, Physical;
            public readonly GateFitMode GateFit;
            public readonly float FocalLength;
            public readonly float2 SensorSize, LensShift;
            public readonly float TargetW, TargetH;

            public Snapshot(
                float3 pos, quaternion rot, float fov, float near, float far, float orthoSize,
                float vpX, float vpY, float vpW, float vpH, bool ortho, bool physical, GateFitMode gateFit,
                float focalLength, float2 sensorSize, float2 lensShift, float targetW, float targetH)
            {
                Position = pos; Rotation = rot; Fov = fov; Near = near; Far = far; OrthoSize = orthoSize;
                VpX = vpX; VpY = vpY; VpW = vpW; VpH = vpH; Orthographic = ortho; Physical = physical;
                GateFit = gateFit; FocalLength = focalLength; SensorSize = sensorSize; LensShift = lensShift;
                TargetW = targetW; TargetH = targetH;
            }

            public Rect PixelRect()
            {
                float x0 = Math.Clamp(VpX, 0f, 1f), y0 = Math.Clamp(VpY, 0f, 1f);
                float x1 = Math.Clamp(VpX + VpW, x0, 1f), y1 = Math.Clamp(VpY + VpH, y0, 1f);
                return Rect.MinMaxRect(MathF.Round(x0 * TargetW), MathF.Round(y0 * TargetH), MathF.Round(x1 * TargetW), MathF.Round(y1 * TargetH));
            }

            public float Aspect(float? overrideAspect)
            {
                if (overrideAspect.HasValue) return overrideAspect.Value;
                Rect r = PixelRect();
                int h = (int)r.height;
                return h > 0 ? (float)(int)r.width / h : 1f;
            }

            public float EffectiveFov(float a)
            {
                if (!Physical) return Fov;
                float sw = MathF.Max(SensorSize.x, 1e-3f), sh = MathF.Max(SensorSize.y, 1e-3f);
                bool fitHeight = GateFit switch
                {
                    GateFitMode.Horizontal => false,
                    GateFitMode.Fill => sw / sh > a,
                    GateFitMode.Overscan => sw / sh <= a,
                    _ => true,
                };
                return FocalLengthToFieldOfView(FocalLength, fitHeight ? sh : sw / a);
            }

            public void Lens(float a, out float tx, out float ty, out float ox, out float oy)
            {
                ox = oy = 0f;
                if (Physical)
                {
                    ox = 2f * LensShift.x;
                    oy = 2f * LensShift.y;
                    if (GateFit == GateFitMode.None)
                    {
                        float f = MathF.Max(FocalLength, 1e-4f);
                        tx = MathF.Max(SensorSize.x, 1e-3f) / (2f * f);
                        ty = MathF.Max(SensorSize.y, 1e-3f) / (2f * f);
                        return;
                    }
                }
                ty = MathF.Tan(EffectiveFov(a) * math.TORADIANS * 0.5f);
                tx = ty * a;
            }

            public float3 LocalFromNdc(float nx, float ny, float z, float a)
            {
                if (Orthographic)
                    return new float3(nx * OrthoSize * a, ny * OrthoSize, z);
                Lens(a, out float tx, out float ty, out float ox, out float oy);
                return new float3((nx - ox) * tx * z, (ny - oy) * ty * z, z);
            }
        }

        // Fetches all camera projection, viewport, target-size and transform parameters in a single FFI crossing.
        unsafe Snapshot ReadSnapshot()
        {
            if (Native.Api.BinaryOp != null)
            {
                float* v = stackalloc float[23];
                if (Native.Api.BinaryOp(7, null, null, null, unchecked((int)id), (byte*)v, 23 * sizeof(float)) != 0)
                {
                    uint flags = unchecked((uint)BitConverter.SingleToInt32Bits(v[15]));
                    return new Snapshot(
                        new float3(v[0], v[1], v[2]),
                        new quaternion(v[3], v[4], v[5], v[6]),
                        v[7], v[8], v[9], v[10],
                        v[11], v[12], v[13], v[14],
                        (flags & 1u) != 0,
                        (flags & 2u) != 0,
                        (GateFitMode)((flags >> 2) & 0xFu),
                        v[16],
                        new float2(v[17], v[18]),
                        new float2(v[19], v[20]),
                        v[21], v[22]);
                }
            }
            Transform tr = transform;
            RenderTexture? t = targetTexture;
            Rect r = rect;
            bool phys = usePhysicalProperties;
            return new Snapshot(
                tr.position, tr.rotation, fieldOfView, nearClipPlane, farClipPlane, orthographicSize,
                r.x, r.y, r.width, r.height, orthographic, phys, phys ? gateFit : GateFitMode.Horizontal,
                phys ? focalLength : 50f, phys ? sensorSize : new float2(36f, 24f), phys ? lensShift : default,
                t?.width ?? Screen.width, t?.height ?? Screen.height);
        }

        public int cullingMask { get => Native.GetInt(id, "cullingMask", -1); set => Native.SetInt(id, "cullingMask", value); }

        // The camera's viewport in pixels of its target.
        public Rect pixelRect
        {
            get => ReadSnapshot().PixelRect();
            set
            {
                RenderTexture? t = targetTexture;
                float w = t?.width ?? Screen.width, h = t?.height ?? Screen.height;
                if (w > 0f && h > 0f)
                    rect = new Rect(value.x / w, value.y / h, value.width / w, value.height / h);
            }
        }
        public int pixelWidth => (int)pixelRect.width;
        public int pixelHeight => (int)pixelRect.height;
        public int scaledPixelWidth => pixelWidth;
        public int scaledPixelHeight => pixelHeight;

        // Width over height of the game screen unless it was set explicitly.
        public float aspect
        {
            get => _aspect ?? ReadSnapshot().Aspect(null);
            set => _aspect = value;
        }
        public void ResetAspect() { _aspect = null; }

        static float Safe(float v) => MathF.Abs(v) < 1e-8f ? (v < 0f ? -1e-8f : 1e-8f) : v;

        // ---- screen / viewport -> world ---------------------------------------------------------------------
        public float3 ScreenToWorldPoint(float3 position)
        {
            Snapshot s = ReadSnapshot();
            Rect r = s.PixelRect();
            float vx = (position.x - r.x) / Safe(r.width);
            float vy = (position.y - r.y) / Safe(r.height);
            float a = s.Aspect(_aspect);
            return s.Position + math.mul(s.Rotation, s.LocalFromNdc(vx * 2f - 1f, vy * 2f - 1f, position.z, a));
        }

        public float3 ViewportToWorldPoint(float3 position)
        {
            Snapshot s = ReadSnapshot();
            float a = s.Aspect(_aspect);
            return s.Position + math.mul(s.Rotation, s.LocalFromNdc(position.x * 2f - 1f, position.y * 2f - 1f, position.z, a));
        }

        public float3 ScreenToViewportPoint(float3 position)
        {
            Rect r = ReadSnapshot().PixelRect();
            return new((position.x - r.x) / Safe(r.width), (position.y - r.y) / Safe(r.height), position.z);
        }
        public float3 ViewportToScreenPoint(float3 position)
        {
            Rect r = ReadSnapshot().PixelRect();
            return new(r.x + position.x * r.width, r.y + position.y * r.height, position.z);
        }

        // ---- world -> screen / viewport ---------------------------------------------------------------------
        // Points behind the camera get a negative z.
        static float3 WorldToViewport(in Snapshot s, float? overrideAspect, float3 position)
        {
            float3 local = math.mul(math.inverse(s.Rotation), position - s.Position);
            float a = s.Aspect(overrideAspect), nx, ny;
            if (s.Orthographic)
            {
                float sz = Safe(s.OrthoSize);
                nx = local.x / (sz * a);
                ny = local.y / sz;
            }
            else
            {
                s.Lens(a, out float tx, out float ty, out float ox, out float oy);
                float z = Safe(local.z);
                nx = local.x / (z * Safe(tx)) + ox;
                ny = local.y / (z * Safe(ty)) + oy;
            }
            return new float3(nx * 0.5f + 0.5f, ny * 0.5f + 0.5f, local.z);
        }

        public float3 WorldToViewportPoint(float3 position)
        {
            Snapshot s = ReadSnapshot();
            return WorldToViewport(in s, _aspect, position);
        }

        public float3 WorldToScreenPoint(float3 position)
        {
            Snapshot s = ReadSnapshot();
            float3 vp = WorldToViewport(in s, _aspect, position);
            Rect r = s.PixelRect();
            return new(r.x + vp.x * r.width, r.y + vp.y * r.height, vp.z);
        }

        // ---- rays ------------------------------------------------------------------------------------------
        // The ray starts on the near clip plane and goes through the point.
        public Ray ScreenPointToRay(float3 pos)
        {
            Snapshot s = ReadSnapshot();
            Rect r = s.PixelRect();
            float vx = (pos.x - r.x) / Safe(r.width);
            float vy = (pos.y - r.y) / Safe(r.height);
            return ViewportRay(in s, _aspect, vx, vy);
        }

        public Ray ViewportPointToRay(float3 pos)
        {
            Snapshot s = ReadSnapshot();
            return ViewportRay(in s, _aspect, pos.x, pos.y);
        }

        static Ray ViewportRay(in Snapshot s, float? overrideAspect, float vx, float vy)
        {
            float nx = vx * 2f - 1f, ny = vy * 2f - 1f;
            float a = s.Aspect(overrideAspect);
            if (s.Orthographic)
                return new Ray(s.Position + math.mul(s.Rotation, s.LocalFromNdc(nx, ny, s.Near, a)), math.mul(s.Rotation, math.forward()));
            return new Ray(s.Position + math.mul(s.Rotation, s.LocalFromNdc(nx, ny, s.Near, a)), math.mul(s.Rotation, s.LocalFromNdc(nx, ny, 1f, a)));
        }

        // ---- matrices (OpenGL conventions, like float4x4.PerspectiveFov / OrthoOffCenter) -------------------------------
        static float4x4 BuildWorldToCamera(in Snapshot s)
        {
            float4x4 view = math.inverse(float4x4.TRS(s.Position, s.Rotation, new float3(1f)));
            return math.mul(float4x4.Scale(new float3(1f, 1f, -1f)), view);
        }

        static float4x4 BuildProjection(in Snapshot s, float? overrideAspect)
        {
            float a = s.Aspect(overrideAspect);
            if (s.Orthographic)
            {
                float sz = s.OrthoSize;
                return float4x4.OrthoOffCenter(-sz * a, sz * a, -sz, sz, s.Near, s.Far);
            }
            float4x4 m = float4x4.PerspectiveFov(math.radians(s.EffectiveFov(a)), a, s.Near, s.Far);
            if (s.Physical)
            {
                // Per-axis fields of view (gate fit None) and the lens shift (column 2: the view looks along -z).
                s.Lens(a, out float tx, out float ty, out float ox, out float oy);
                m.c0.x = 1f / tx;
                m.c1.y = 1f / ty;
                m.c2.x = -ox;
                m.c2.y = -oy;
            }
            return m;
        }

        public float4x4 worldToCameraMatrix
        {
            get
            {
                Snapshot s = ReadSnapshot();
                return BuildWorldToCamera(in s);
            }
        }

        public float4x4 cameraToWorldMatrix => math.inverse(worldToCameraMatrix);

        public float4x4 projectionMatrix
        {
            get
            {
                Snapshot s = ReadSnapshot();
                return BuildProjection(in s, _aspect);
            }
        }

        public float4x4 cameraToClipMatrix
        {
            get
            {
                Snapshot s = ReadSnapshot();
                return math.mul(BuildProjection(in s, _aspect), BuildWorldToCamera(in s));
            }
        }

        // ---- enumeration -----------------------------------------------------------------------------------
        static readonly byte[] s_cameraTypeUtf8 = Native.Utf8("Camera");
        static readonly byte[] s_zeroUtf8 = Native.Utf8("0");

        static unsafe void CollectActiveCameras(List<Camera> into)
        {
            into.Clear();
            if (Native.Api.BinaryOp != null)
            {
                const int StackCap = 32;
                uint* stackIds = stackalloc uint[StackCap];
                int total;
                fixed (byte* tn = s_cameraTypeUtf8)
                fixed (byte* inc = s_zeroUtf8)
                    total = Native.Api.BinaryOp(2, tn, inc, null, 0, (byte*)stackIds, StackCap * sizeof(uint));
                if (total <= 0) return;
                if (total <= StackCap)
                {
                    for (int i = 0; i < total; i++)
                        if (Component.FromId(stackIds[i]) is Camera c && c.enabled) into.Add(c);
                }
                else
                {
                    uint[] rented = ArrayPool<uint>.Shared.Rent(total);
                    try
                    {
                        int n;
                        fixed (byte* tn = s_cameraTypeUtf8)
                        fixed (byte* inc = s_zeroUtf8)
                        fixed (uint* p = rented)
                            n = Math.Min(Native.Api.BinaryOp(2, tn, inc, null, 0, (byte*)p, total * sizeof(uint)), total);
                        for (int i = 0; i < n; i++)
                            if (Component.FromId(rented[i]) is Camera c && c.enabled) into.Add(c);
                    }
                    finally { ArrayPool<uint>.Shared.Return(rented); }
                }
                if (into.Count > 1) into.Sort((x, y) => x.depth.CompareTo(y.depth));
                return;
            }
            foreach (GameObject go in GameObject.All())
            {
                if (!go.activeInHierarchy) continue;
                Camera? c = go.GetComponent<Camera>();
                if (c != null && c.enabled) into.Add(c);
            }
            if (into.Count > 1) into.Sort((x, y) => x.depth.CompareTo(y.depth));
        }

        // Enabled cameras of active objects, lowest depth first.
        public static Camera[] allCameras
        {
            get
            {
                List<Camera> list = t_cameraScratch ??= new List<Camera>(8);
                CollectActiveCameras(list);
                return list.Count == 0 ? Array.Empty<Camera>() : list.ToArray();
            }
        }

        public static unsafe int allCamerasCount
        {
            get
            {
                if (Native.Api.BinaryOp != null)
                {
                    const int StackCap = 32;
                    uint* stackIds = stackalloc uint[StackCap];
                    int total;
                    fixed (byte* tn = s_cameraTypeUtf8)
                    fixed (byte* inc = s_zeroUtf8)
                        total = Native.Api.BinaryOp(2, tn, inc, null, 0, (byte*)stackIds, StackCap * sizeof(uint));
                    if (total <= 0) return 0;
                    int count = 0;
                    if (total <= StackCap)
                    {
                        for (int i = 0; i < total; i++)
                            if (Native.Api.CompGetEnabled(stackIds[i]) != 0) count++;
                        return count;
                    }
                    uint[] rented = ArrayPool<uint>.Shared.Rent(total);
                    try
                    {
                        int n;
                        fixed (byte* tn = s_cameraTypeUtf8)
                        fixed (byte* inc = s_zeroUtf8)
                        fixed (uint* p = rented)
                            n = Math.Min(Native.Api.BinaryOp(2, tn, inc, null, 0, (byte*)p, total * sizeof(uint)), total);
                        for (int i = 0; i < n; i++)
                            if (Native.Api.CompGetEnabled(rented[i]) != 0) count++;
                        return count;
                    }
                    finally { ArrayPool<uint>.Shared.Return(rented); }
                }
                List<Camera> list = t_cameraScratch ??= new List<Camera>(8);
                CollectActiveCameras(list);
                return list.Count;
            }
        }

        public static int GetAllCameras(Camera[] cameras)
        {
            if (cameras == null || cameras.Length == 0) return 0;
            List<Camera> list = t_cameraScratch ??= new List<Camera>(8);
            CollectActiveCameras(list);
            int n = Math.Min(list.Count, cameras.Length);
            for (int i = 0; i < n; i++) cameras[i] = list[i];
            return n;
        }

        // The camera that renders the game view.
        public static Camera? current => main;

        // ---- scriptable command buffers -------------------------------------------------------------------
        public void AddCommandBuffer(CameraEvent evt, CommandBuffer buffer)
        {
            if (buffer == null) return;
            Native.Service("render.camAddCmdBuf", $"{id} {(int)evt}", buffer.ToJson());
        }

        public void RemoveCommandBuffer(CameraEvent evt, CommandBuffer buffer)
        {
            if (buffer == null) return;
            Native.Service("render.camRemoveCmdBuf", $"{id} {(int)evt}", buffer.name ?? "");
        }

        public void RemoveCommandBuffers(CameraEvent evt) =>
            Native.Service("render.camRemoveAllCmdBufs", id.ToString(CultureInfo.InvariantCulture), ((int)evt).ToString(CultureInfo.InvariantCulture));

        public void RemoveAllCommandBuffers() =>
            Native.Service("render.camRemoveAllCmdBufs", id.ToString(CultureInfo.InvariantCulture), "");

        public int GetCommandBuffersCount(CameraEvent evt) =>
            (int)Native.ServiceFloat("render.camCmdBufCount", $"{id} {(int)evt}");

        public int commandBufferCount =>
            (int)Native.ServiceFloat("render.camCmdBufCount", id.ToString(CultureInfo.InvariantCulture));
    }
}
