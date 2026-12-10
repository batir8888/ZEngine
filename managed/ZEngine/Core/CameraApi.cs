using System;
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

        public int cullingMask { get => Native.GetInt(id, "cullingMask", -1); set => Native.SetInt(id, "cullingMask", value); }

        // The camera's viewport in pixels of its target.
        public Rect pixelRect
        {
            get
            {
                RenderTexture? t = targetTexture;
                float w = t?.width ?? Screen.width, h = t?.height ?? Screen.height;
                Rect r = rect;
                float x0 = Math.Clamp(r.x, 0f, 1f), y0 = Math.Clamp(r.y, 0f, 1f);
                float x1 = Math.Clamp(r.xMax, x0, 1f), y1 = Math.Clamp(r.yMax, y0, 1f);
                return Rect.MinMaxRect(MathF.Round(x0 * w), MathF.Round(y0 * h), MathF.Round(x1 * w), MathF.Round(y1 * h));
            }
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
            get
            {
                if (_aspect.HasValue) return _aspect.Value;
                int h = pixelHeight;
                return h > 0 ? (float)pixelWidth / h : 1f;
            }
            set => _aspect = value;
        }
        public void ResetAspect() { _aspect = null; }

        // The vertical field of view the camera renders with: a physical camera's comes from its lens, sensor and gate
        // fit at the current aspect.
        float EffectiveFov
        {
            get
            {
                if (!usePhysicalProperties) return fieldOfView;
                float2 s = sensorSize;
                float sw = MathF.Max(s.x, 1e-3f), sh = MathF.Max(s.y, 1e-3f), a = aspect;
                bool fitHeight = gateFit switch
                {
                    GateFitMode.Horizontal => false,
                    GateFitMode.Fill => sw / sh > a,
                    GateFitMode.Overscan => sw / sh <= a,
                    _ => true,
                };
                return FocalLengthToFieldOfView(focalLength, fitHeight ? sh : sw / a);
            }
        }

        float TanHalfFov => MathF.Tan(EffectiveFov * math.TORADIANS * 0.5f);

        // Perspective: tangents of the half field of view across and up, and the image centre in normalized device
        // coordinates (a physical camera's lens shift).
        void Lens(out float tx, out float ty, out float ox, out float oy)
        {
            ox = oy = 0f;
            if (usePhysicalProperties)
            {
                float2 shift = lensShift;
                ox = 2f * shift.x;
                oy = 2f * shift.y;
                if (gateFit == GateFitMode.None)
                {
                    // The sensor stretched to the screen: each axis keeps its own field of view.
                    float2 s = sensorSize;
                    float f = MathF.Max(focalLength, 1e-4f);
                    tx = MathF.Max(s.x, 1e-3f) / (2f * f);
                    ty = MathF.Max(s.y, 1e-3f) / (2f * f);
                    return;
                }
            }
            ty = TanHalfFov;
            tx = ty * aspect;
        }

        // Camera-space offset (x right, y up, z forward) of normalized device coordinates at depth z.
        float3 LocalFromNdc(float nx, float ny, float z)
        {
            if (orthographic)
            {
                float s = orthographicSize;
                return new float3(nx * s * aspect, ny * s, z);
            }
            Lens(out float tx, out float ty, out float ox, out float oy);
            return new float3((nx - ox) * tx * z, (ny - oy) * ty * z, z);
        }

        static float Safe(float v) => MathF.Abs(v) < 1e-8f ? (v < 0f ? -1e-8f : 1e-8f) : v;

        // ---- screen / viewport -> world ---------------------------------------------------------------------
        public float3 ScreenToWorldPoint(float3 position) => ViewportToWorldPoint(ScreenToViewportPoint(position));

        public float3 ViewportToWorldPoint(float3 position)
        {
            Transform tr = transform;
            return tr.position + math.mul(tr.rotation, LocalFromNdc(position.x * 2f - 1f, position.y * 2f - 1f, position.z));
        }

        public float3 ScreenToViewportPoint(float3 position)
        {
            Rect r = pixelRect;
            return new((position.x - r.x) / Safe(r.width), (position.y - r.y) / Safe(r.height), position.z);
        }
        public float3 ViewportToScreenPoint(float3 position)
        {
            Rect r = pixelRect;
            return new(r.x + position.x * r.width, r.y + position.y * r.height, position.z);
        }

        // ---- world -> screen / viewport ---------------------------------------------------------------------
        // Points behind the camera get a negative z.
        public float3 WorldToViewportPoint(float3 position)
        {
            Transform tr = transform;
            float3 local = math.mul(math.inverse(tr.rotation), position - tr.position);
            float a = aspect, nx, ny;
            if (orthographic)
            {
                float s = Safe(orthographicSize);
                nx = local.x / (s * a);
                ny = local.y / s;
            }
            else
            {
                Lens(out float tx, out float ty, out float ox, out float oy);
                float z = Safe(local.z);
                nx = local.x / (z * Safe(tx)) + ox;
                ny = local.y / (z * Safe(ty)) + oy;
            }
            return new float3(nx * 0.5f + 0.5f, ny * 0.5f + 0.5f, local.z);
        }

        public float3 WorldToScreenPoint(float3 position) => ViewportToScreenPoint(WorldToViewportPoint(position));

        // ---- rays ------------------------------------------------------------------------------------------
        // The ray starts on the near clip plane and goes through the point.
        public Ray ScreenPointToRay(float3 pos) => ViewportPointToRay(ScreenToViewportPoint(new float3(pos.x, pos.y, 0f)));

        public Ray ViewportPointToRay(float3 pos)
        {
            float nx = pos.x * 2f - 1f, ny = pos.y * 2f - 1f;
            Transform tr = transform;
            quaternion q = tr.rotation;
            float near = nearClipPlane;
            if (orthographic)
                return new Ray(tr.position + math.mul(q, LocalFromNdc(nx, ny, near)), math.mul(q, math.forward()));
            return new Ray(tr.position + math.mul(q, LocalFromNdc(nx, ny, near)), math.mul(q, LocalFromNdc(nx, ny, 1f)));
        }

        // ---- matrices (OpenGL conventions, like float4x4.PerspectiveFov / OrthoOffCenter) -------------------------------
        public float4x4 worldToCameraMatrix
        {
            get
            {
                Transform tr = transform;
                float4x4 view = math.inverse(float4x4.TRS(tr.position, tr.rotation, new float3(1f)));
                return math.mul(float4x4.Scale(new float3(1f, 1f, -1f)), view);
            }
        }

        public float4x4 cameraToWorldMatrix => math.inverse(worldToCameraMatrix);

        public float4x4 projectionMatrix
        {
            get
            {
                if (orthographic)
                {
                    float s = orthographicSize, a = aspect;
                    return float4x4.OrthoOffCenter(-s * a, s * a, -s, s, nearClipPlane, farClipPlane);
                }
                float4x4 m = float4x4.PerspectiveFov(math.radians(EffectiveFov), aspect, nearClipPlane, farClipPlane);
                if (usePhysicalProperties)
                {
                    // Per-axis fields of view (gate fit None) and the lens shift (column 2: the view looks along -z).
                    Lens(out float tx, out float ty, out float ox, out float oy);
                    m.c0.x = 1f / tx;
                    m.c1.y = 1f / ty;
                    m.c2.x = -ox;
                    m.c2.y = -oy;
                }
                return m;
            }
        }

        public float4x4 cameraToClipMatrix => math.mul(projectionMatrix, worldToCameraMatrix);

        // ---- enumeration -----------------------------------------------------------------------------------
        // Enabled cameras of active objects, lowest depth first.
        public static Camera[] allCameras
        {
            get
            {
                var list = new List<Camera>();
                foreach (GameObject go in GameObject.All())
                {
                    if (!go.activeInHierarchy) continue;
                    Camera? c = go.GetComponent<Camera>();
                    if (c != null && c.enabled) list.Add(c);
                }
                list.Sort((x, y) => x.depth.CompareTo(y.depth));
                return list.ToArray();
            }
        }

        public static int allCamerasCount => allCameras.Length;

        public static int GetAllCameras(Camera[] cameras)
        {
            Camera[] all = allCameras;
            int n = Math.Min(all.Length, cameras.Length);
            Array.Copy(all, cameras, n);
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
