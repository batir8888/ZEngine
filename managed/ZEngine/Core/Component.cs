using System;
using System.Collections.Generic;
using ZEngine.Interop;
using ZEngine.UI;

namespace ZEngine
{
    public unsafe partial class Component : Object
    {
        static readonly Dictionary<uint, Component> s_cache = new();
        // Script components with a running instance. Their wrapper is the MonoBehaviour currently running them, which
        // changes with play mode and code reloads, so it is looked up per call; lookups that walk past a running
        // script (most GetComponent calls on scripted objects in play mode) skip the native type name and the type
        // switch. Only a live instance is trusted: anything else takes the full lookup again.
        static readonly HashSet<uint> s_scripts = new();
        static readonly Dictionary<(Type, string), Component> s_prefabComponents = new();
        internal uint goId;
        internal GameObject? prefabGo;

        internal bool IsPrefabAsset => id == 0 && prefabGo != null && prefabGo.IsPrefabAsset;

        internal override bool Exists => IsPrefabAsset || (id != 0 && Native.Api.CompGetGameObject(id) != 0);

        public GameObject gameObject => IsPrefabAsset ? prefabGo! : GameObject.FromId(goId)!;
        public Transform transform => gameObject.transform;

        public override string name
        {
            get => gameObject.name;
            set => gameObject.name = value;
        }

        public string tag
        {
            get => gameObject.tag;
            set => gameObject.tag = value;
        }

        public bool CompareTag(string t) => gameObject.CompareTag(t);

        public T? GetComponent<T>() where T : Component => gameObject.GetComponent<T>();
        public Component? GetComponent(Type t) => gameObject.GetComponent(t);
        public T[] GetComponents<T>() where T : Component => gameObject.GetComponents<T>();
        public void GetComponents<T>(List<T> results) where T : Component => gameObject.GetComponents(results);
        public T? GetComponentInChildren<T>() where T : Component => gameObject.GetComponentInChildren<T>();
        public T? GetComponentInParent<T>() where T : Component => gameObject.GetComponentInParent<T>();
        public bool TryGetComponent<T>(out T? component) where T : Component => gameObject.TryGetComponent(out component);
        public T[] GetComponentsInChildren<T>(bool includeInactive = false) where T : Component => gameObject.GetComponentsInChildren<T>(includeInactive);
        public void GetComponentsInChildren<T>(List<T> results) where T : Component => gameObject.GetComponentsInChildren(false, results);
        public void GetComponentsInChildren<T>(bool includeInactive, List<T> results) where T : Component => gameObject.GetComponentsInChildren(includeInactive, results);
        public T[] GetComponentsInParent<T>(bool includeInactive = false) where T : Component => gameObject.GetComponentsInParent<T>(includeInactive);
        public void GetComponentsInParent<T>(List<T> results) where T : Component => gameObject.GetComponentsInParent(false, results);
        public void GetComponentsInParent<T>(bool includeInactive, List<T> results) where T : Component => gameObject.GetComponentsInParent(includeInactive, results);
        public T? GetComponentInChildren<T>(bool includeInactive) where T : Component => gameObject.GetComponentInChildren<T>(includeInactive);
        public T? GetComponentInParent<T>(bool includeInactive) where T : Component => gameObject.GetComponentInParent<T>(includeInactive);
        public Component[] GetComponents(Type type) => gameObject.GetComponents(type);
        public Component? GetComponentInChildren(Type type, bool includeInactive = false) => gameObject.GetComponentInChildren(type, includeInactive);
        public Component? GetComponentInParent(Type type, bool includeInactive = false) => gameObject.GetComponentInParent(type, includeInactive);
        public void SendMessage(string methodName, object? value = null) => gameObject.SendMessage(methodName, value);
        public void BroadcastMessage(string methodName, object? value = null) => gameObject.BroadcastMessage(methodName, value);
        public void SendMessageUpwards(string methodName, object? value = null) => gameObject.SendMessageUpwards(methodName, value);

        internal virtual void DestroyComponent()
        {
            Entities.Companions.OnComponentDestroying(this);
            Native.Api.CompDestroy(id);
            Camera.InvalidateMainCache();
        }

        // ---- wrapper factory ---------------------------------------------------------
        internal static string? NativeTypeName(Type t)
        {
            if (t == typeof(Transform)) return "Transform";
            if (t == typeof(Camera)) return "Camera";
            if (t == typeof(Light)) return "Light";
            if (t == typeof(ReflectionProbe)) return "ReflectionProbe";
            if (t == typeof(Rendering.Universal.Light2D)) return "Light2D";
            if (t == typeof(Rendering.Universal.ShadowCaster2D)) return "ShadowCaster2D";
            if (t == typeof(Rendering.PostProcess)) return "PostProcess";
            if (t == typeof(Rendering.Volume)) return "Volume";
            if (t == typeof(MeshRenderer)) return "MeshRenderer";
            if (t == typeof(SkinnedMeshRenderer)) return "SkinnedMeshRenderer";
            if (t == typeof(SpriteRenderer)) return "SpriteRenderer";
            if (t == typeof(Rendering.SortingGroup)) return "SortingGroup";
            if (t == typeof(Rigidbody)) return "Rigidbody";
            if (t == typeof(BoxCollider)) return "BoxCollider";
            if (t == typeof(SphereCollider)) return "SphereCollider";
            if (t == typeof(CapsuleCollider)) return "CapsuleCollider";
            if (t == typeof(AudioSource)) return "AudioSource";
            if (t == typeof(AudioReverbZone)) return "AudioReverbZone";
            if (t == typeof(AudioListener)) return "AudioListener";
            if (t == typeof(Animator)) return "Animator";
            if (t == typeof(ParticleSystem)) return "ParticleSystem";
            if (t == typeof(Cloth)) return "Cloth";
            if (t == typeof(ClothSphereCollider)) return "ClothSphereCollider";
            if (t == typeof(ClothCapsuleCollider)) return "ClothCapsuleCollider";
            if (t == typeof(ClothPlaneCollider)) return "ClothPlaneCollider";
            if (t == typeof(VFX.VisualEffect)) return "VisualEffect";
            if (t == typeof(MeshCollider)) return "MeshCollider";
            if (t == typeof(CharacterController)) return "CharacterController";
            if (t == typeof(FixedJoint)) return "FixedJoint";
            if (t == typeof(HingeJoint)) return "HingeJoint";
            if (t == typeof(SpringJoint)) return "SpringJoint";
            if (t == typeof(RectTransform)) return "RectTransform";
            if (t == typeof(UI.Canvas)) return "Canvas";
            if (t == typeof(UI.CanvasGroup)) return "CanvasGroup";
            if (t == typeof(UI.VerticalLayoutGroup)) return "VerticalLayoutGroup";
            if (t == typeof(UI.HorizontalLayoutGroup)) return "HorizontalLayoutGroup";
            if (t == typeof(UI.ContentSizeFitter)) return "ContentSizeFitter";
            if (t == typeof(UI.LayoutElement)) return "LayoutElement";
            if (t == typeof(UI.RectMask2D)) return "RectMask2D";
            if (t == typeof(UI.Mask)) return "Mask";
            if (t == typeof(UI.ScrollRect)) return "ScrollRect";
            if (t == typeof(UI.Outline)) return "UIOutline";
            if (t == typeof(UI.Shadow)) return "UIShadow";
            if (t == typeof(UI.Image)) return "UIImage";
            if (t == typeof(UI.Text)) return "UIText";
            if (t == typeof(UI.Button)) return "UIButton";
            if (t == typeof(UI.Toggle)) return "UIToggle";
            if (t == typeof(UI.Slider)) return "UISlider";
            if (t == typeof(AI.NavMeshAgent)) return "NavMeshAgent";
            if (t == typeof(AI.NavMeshObstacle)) return "NavMeshObstacle";
            if (t == typeof(AI.NavMeshSurface)) return "NavMeshSurface";
            if (t == typeof(AI.OffMeshLink)) return "OffMeshLink";
            if (t == typeof(Timeline.PlayableDirector)) return "PlayableDirector";
            if (Physics2DTypes.NameOf(t) is { } p2d) return p2d;
            if (t == typeof(Grid)) return "Grid";
            if (t == typeof(UIElements.UIDocument)) return "UIDocument";
            if (t == typeof(Tilemaps.Tilemap)) return "Tilemap";
            if (t == typeof(Tilemaps.TilemapRenderer)) return "TilemapRenderer";
            if (t == typeof(Tilemaps.TilemapCollider2D)) return "TilemapCollider2D";
            return null;
        }

        internal static Component? FromId(uint compId)
        {
            if (compId == 0) return null;
            if (s_cache.TryGetValue(compId, out Component? c)) return c;
            if (s_scripts.Contains(compId))
            {
                if (ScriptHost.FindInstance(compId) is { } running) return running;
                s_scripts.Remove(compId);
            }
            string type = Native.Read(Native.Api.CompGetType, compId);
            uint go = Native.Api.CompGetGameObject(compId);
            if (type == "Script")
            {
                if (ScriptHost.FindInstance(compId) is not { } instance) return ScriptHost.EditModeInstance(compId, go);
                if (s_scripts.Count > 20000) s_scripts.Clear();
                s_scripts.Add(compId);
                return instance;
            }
            Component? comp = type switch
            {
                "Transform" => new Transform(),
                "Camera" => new Camera(),
                "Light" => new Light(),
                "ReflectionProbe" => new ReflectionProbe(),
                "Light2D" => new Rendering.Universal.Light2D(),
                "ShadowCaster2D" => new Rendering.Universal.ShadowCaster2D(),
                "PostProcess" => new Rendering.PostProcess(),
                "Volume" => new Rendering.Volume(),
                "MeshRenderer" => new MeshRenderer(),
                "SkinnedMeshRenderer" => new SkinnedMeshRenderer(),
                "SpriteRenderer" => new SpriteRenderer(),
                "SortingGroup" => new Rendering.SortingGroup(),
                "Rigidbody" => new Rigidbody(),
                "BoxCollider" => new BoxCollider(),
                "SphereCollider" => new SphereCollider(),
                "CapsuleCollider" => new CapsuleCollider(),
                "AudioSource" => new AudioSource(),
                "AudioReverbZone" => new AudioReverbZone(),
                "AudioListener" => new AudioListener(),
                "Animator" => new Animator(),
                "ParticleSystem" => new ParticleSystem(),
                "Cloth" => new Cloth(),
                "ClothSphereCollider" => new ClothSphereCollider(),
                "ClothCapsuleCollider" => new ClothCapsuleCollider(),
                "ClothPlaneCollider" => new ClothPlaneCollider(),
                "VisualEffect" => new VFX.VisualEffect(),
                "MeshCollider" => new MeshCollider(),
                "CharacterController" => new CharacterController(),
                "FixedJoint" => new FixedJoint(),
                "HingeJoint" => new HingeJoint(),
                "SpringJoint" => new SpringJoint(),
                "RectTransform" => new RectTransform(),
                "Canvas" => new UI.Canvas(),
                "CanvasGroup" => new UI.CanvasGroup(),
                "VerticalLayoutGroup" => new UI.VerticalLayoutGroup(),
                "HorizontalLayoutGroup" => new UI.HorizontalLayoutGroup(),
                "ContentSizeFitter" => new UI.ContentSizeFitter(),
                "LayoutElement" => new UI.LayoutElement(),
                "RectMask2D" => new UI.RectMask2D(),
                "Mask" => new UI.Mask(),
                "ScrollRect" => new UI.ScrollRect(),
                "UIOutline" => new UI.Outline(),
                "UIShadow" => new UI.Shadow(),
                "UIImage" => new UI.Image(),
                "UIText" => new UI.Text(),
                "UIButton" => new UI.Button(),
                "UIToggle" => new UI.Toggle(),
                "UISlider" => new UI.Slider(),
                "NavMeshAgent" => new AI.NavMeshAgent(),
                "NavMeshObstacle" => new AI.NavMeshObstacle(),
                "NavMeshSurface" => new AI.NavMeshSurface(),
                "OffMeshLink" => new AI.OffMeshLink(),
                "PlayableDirector" => new Timeline.PlayableDirector(),
                "Grid" => new Grid(),
                "UIDocument" => new UIElements.UIDocument(),
                "Tilemap" => new Tilemaps.Tilemap(),
                "TilemapRenderer" => new Tilemaps.TilemapRenderer(),
                "TilemapCollider2D" => new Tilemaps.TilemapCollider2D(),
                _ when Physics2DTypes.Create(type) is { } c2d => c2d,
                _ => null
            };
            // `is null` on purpose: the overloaded == treats not-yet-initialized wrappers as destroyed.
            if (comp is null) return null;
            comp.id = compId;
            comp.goId = go;
            if (s_cache.Count >= s_pruneAt)
            {
                Prune();
                s_pruneAt = Math.Max(20000, s_cache.Count * 2);
            }
            s_cache[compId] = comp;
            return comp;
        }

        static int s_pruneAt = 20000;

        static void Prune()
        {
            var dead = new List<uint>();
            foreach (var kv in s_cache) if (!kv.Value.Exists) dead.Add(kv.Key);
            foreach (uint k in dead) s_cache.Remove(k);
        }

        // Wrapper that was already created for `compId`, or null (never creates one).
        internal static Component? PeekCached(uint compId) => s_cache.TryGetValue(compId, out Component? c) ? c : null;

        internal static Component? FromPrefabRef(Type type, string? guid)
        {
            if (string.IsNullOrEmpty(guid) || !typeof(Component).IsAssignableFrom(type) || type.IsAbstract) return null;
            var key = (type, guid);
            if (s_prefabComponents.TryGetValue(key, out Component? cached)) return cached;
            GameObject? go = GameObject.FromPrefabRef(guid);
            if (go == null) return null;
            Component? comp = null;
            try { comp = Activator.CreateInstance(type, nonPublic: true) as Component; }
            catch (Exception) { }
            comp ??= System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(type) as Component;
            if (comp == null) return null;
            comp.id = 0;
            comp.goId = 0;
            comp.prefabGo = go;
            s_prefabComponents[key] = comp;
            return comp;
        }

        internal static void ClearCache()
        {
            s_cache.Clear();
            s_pruneAt = 20000;
            s_scripts.Clear();
            s_prefabComponents.Clear();
            Camera.InvalidateMainCache();
            Sprite.ClearCache();
            AudioClip.ClearCache();
            Font.ClearCache();
        }
    }

    public unsafe class Behaviour : Component
    {
        public bool enabled
        {
            get => Native.Api.CompGetEnabled(id) != 0;
            set
            {
                Native.Api.CompSetEnabled(id, value ? 1 : 0);
                if (this is Camera) Camera.InvalidateMainCache();
            }
        }
        public bool isActiveAndEnabled => enabled && gameObject.activeInHierarchy;
    }

    public sealed partial class Camera : Behaviour
    {
        static Camera? s_mainCache;
        static int s_mainCacheFrame = int.MinValue;
        internal static void InvalidateMainCache()
        {
            s_mainCache = null;
            s_mainCacheFrame = int.MinValue;
        }

        public static unsafe Camera? main
        {
            get
            {
                if (Time.s_frameSyncActive && s_mainCacheFrame == Time.s_frameCount)
                    return s_mainCache;
                Camera? cam = null;
                if (Native.Api.BinaryOp != null)
                {
                    uint cid = unchecked((uint)Native.Api.BinaryOp(9, null, null, null, 0, null, 0));
                    if (cid != 0) cam = Component.FromId(cid) as Camera;
                }
                else
                {
                    GameObject? go = GameObject.FindWithTag("MainCamera");
                    if (go != null) cam = go.GetComponent<Camera>();
                    else
                    {
                        foreach (GameObject g in GameObject.All())
                        {
                            Camera? c = g.GetComponent<Camera>();
                            if (c != null) { cam = c; break; }
                        }
                    }
                }
                if (Time.s_frameSyncActive)
                {
                    s_mainCache = cam;
                    s_mainCacheFrame = Time.s_frameCount;
                }
                return cam;
            }
        }

        public float fieldOfView { get => Native.GetFloat(id, "fieldOfView", 60f); set => Native.SetFloat(id, "fieldOfView", value); }
        public float nearClipPlane { get => Native.GetFloat(id, "nearClip", 0.1f); set => Native.SetFloat(id, "nearClip", value); }
        public float farClipPlane { get => Native.GetFloat(id, "farClip", 1000f); set => Native.SetFloat(id, "farClip", value); }
        public bool orthographic { get => Native.GetBool(id, "orthographic"); set => Native.SetBool(id, "orthographic", value); }
        public float orthographicSize { get => Native.GetFloat(id, "orthoSize", 5f); set => Native.SetFloat(id, "orthoSize", value); }
        public Color backgroundColor { get => Native.GetColor(id, "background"); set => Native.SetColor(id, "background", value); }
        // Cameras draw in increasing depth; a Depth Only camera draws over the image of the cameras before it.
        public int depth { get => Native.GetInt(id, "depth"); set => Native.SetInt(id, "depth", value); }
        public CameraClearFlags clearFlags
        {
            get => (CameraClearFlags)(Native.GetInt(id, "clearFlags") + 1);
            set => Native.SetInt(id, "clearFlags", Math.Clamp((int)value, 1, 4) - 1);
        }
        // Normalized viewport: (0, 0, 1, 1) is the whole target, origin at the bottom left.
        public Rect rect
        {
            get => new(Native.GetVec2(id, "viewportPosition"), Native.GetVec2(id, "viewportSize"));
            set
            {
                Native.SetVec2(id, "viewportPosition", value.position);
                Native.SetVec2(id, "viewportSize", value.size);
            }
        }
        // The camera draws into this texture instead of the screen (null: the screen).
        public RenderTexture? targetTexture
        {
            get => RenderTexture.FromReference(Native.GetString(id, "targetTexture"));
            set => Native.SetString(id, "targetTexture", value?.reference ?? "");
        }
        // Objects hidden behind what the camera draws are not drawn (found on the GPU each frame).
        public bool useOcclusionCulling { get => Native.GetBool(id, "useOcclusionCulling", true); set => Native.SetBool(id, "useOcclusionCulling", value); }
        // How the camera's edges are smoothed (Default: QualitySettings.antiAliasing). A switched-off PostProcess
        // turns it off. TAA gives SMAA to a camera of a part of the screen, of a texture or drawing over another.
        public AntiAliasingMode antiAliasing
        {
            get => (AntiAliasingMode)Native.GetInt(id, "antialiasing");
            set => Native.SetInt(id, "antialiasing", Math.Clamp((int)value, 0, 5));
        }
        // The display (0 = Display 1) the camera draws on when it has no target texture.
        public int targetDisplay { get => Native.GetInt(id, "targetDisplay"); set => Native.SetInt(id, "targetDisplay", Math.Clamp(value, 0, 7)); }

        // ---- physical camera: the field of view comes from the lens and the sensor --------------------------------
        public bool usePhysicalProperties { get => Native.GetBool(id, "physicalCamera"); set => Native.SetBool(id, "physicalCamera", value); }
        // Millimetres.
        public float focalLength { get => Native.GetFloat(id, "focalLength", 50f); set => Native.SetFloat(id, "focalLength", value); }
        public float2 sensorSize { get => Native.GetVec2(id, "sensorSize"); set => Native.SetVec2(id, "sensorSize", value); }
        // Image centre offset in fractions of the sensor.
        public float2 lensShift { get => Native.GetVec2(id, "lensShift"); set => Native.SetVec2(id, "lensShift", value); }
        public GateFitMode gateFit { get => (GateFitMode)Native.GetInt(id, "gateFit", 2); set => Native.SetInt(id, "gateFit", (int)value); }
        // f-number; with the focus distance it sets the depth of field of the camera's post-processing.
        public float aperture { get => Native.GetFloat(id, "aperture", 16f); set => Native.SetFloat(id, "aperture", value); }
        public float focusDistance { get => Native.GetFloat(id, "focusDistance", 10f); set => Native.SetFloat(id, "focusDistance", value); }
        public int iso { get => Native.GetInt(id, "iso", 200); set => Native.SetInt(id, "iso", value); }
        // Seconds.
        public float shutterSpeed { get => Native.GetFloat(id, "shutterSpeed", 0.005f); set => Native.SetFloat(id, "shutterSpeed", value); }

        public enum GateFitMode { None = 0, Vertical = 1, Horizontal = 2, Fill = 3, Overscan = 4 }

        public static float FocalLengthToFieldOfView(float focalLength, float sensorSize)
            => 2f * MathF.Atan(sensorSize / (2f * MathF.Max(focalLength, 1e-4f))) * math.TODEGREES;
        public static float FieldOfViewToFocalLength(float fieldOfView, float sensorSize)
            => sensorSize / (2f * MathF.Tan(Math.Clamp(fieldOfView, 1e-3f, 179.9f) * math.TORADIANS * 0.5f));

        // Draws the camera into its target with the next frame, also when the camera is disabled (render on demand).
        public void Render() => Native.Service("render.cameraRender", id.ToString(System.Globalization.CultureInfo.InvariantCulture));
    }

    public enum CameraClearFlags { Skybox = 1, Color = 2, SolidColor = 2, Depth = 3, Nothing = 4 }

    // Default: of a camera, the project's setting; of the project, SMAA on automatically lit 3D cameras. TAA is
    // FSR 3.1 at full resolution (WebGL 2 draws SMAA instead).
    public enum AntiAliasingMode { Default = 0, Off = 1, FXAA = 2, SMAA = 3, TAA = 4, FastTAA = 5, MSAA4x = 6 }

    // Rectangle and Disc are area lights: baked only (lightmaps and probes), as in Unity's built-in pipeline.
    public enum LightType { Directional = 0, Point = 1, Spot = 2, Rectangle = 3, Disc = 4 }

    public sealed class Light : Behaviour
    {
        public LightType type { get => (LightType)Native.GetInt(id, "type"); set => Native.SetInt(id, "type", (int)value); }
        public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
        public float intensity { get => Native.GetFloat(id, "intensity", 1f); set => Native.SetFloat(id, "intensity", value); }
        public float range { get => Native.GetFloat(id, "range", 10f); set => Native.SetFloat(id, "range", value); }
        public float spotAngle { get => Native.GetFloat(id, "spotAngle", 40f); set => Native.SetFloat(id, "spotAngle", value); }
        // Full angle at full strength, from there the light fades to spotAngle. Negative: 70 % of spotAngle.
        public float innerSpotAngle { get => Native.GetFloat(id, "innerSpotAngle", -1f); set => Native.SetFloat(id, "innerSpotAngle", value); }
        public bool shadows { get => Native.GetBool(id, "shadows", true); set => Native.SetBool(id, "shadows", value); }
        // 0 = the light casts no visible shadow .. 1 = fully dark.
        public float shadowStrength { get => Native.GetFloat(id, "shadowStrength", 1f); set => Native.SetFloat(id, "shadowStrength", value); }
        // Normal-offset scale of spot and point shadows in shadow-map texels.
        public float shadowBias { get => Native.GetFloat(id, "shadowBias", 1f); set => Native.SetFloat(id, "shadowBias", value); }
        // Area lights: width and height (Rectangle) or radius in x (Disc).
        public float2 areaSize { get => Native.GetVec2(id, "areaSize"); set => Native.SetVec2(id, "areaSize", value); }
        // Soft shadows (realtime and baked): radius of a point or spot light, angular diameter (degrees) of a
        // directional light; 0 keeps them hard.
        public float shadowRadius { get => Native.GetFloat(id, "shadowRadius"); set => Native.SetFloat(id, "shadowRadius", value); }
        public float shadowAngle { get => Native.GetFloat(id, "shadowAngle"); set => Native.SetFloat(id, "shadowAngle", value); }
        // How the light takes part in baked lighting: Realtime (not baked), Mixed (realtime direct light, baked
        // bounces) or Baked (direct and bounced light baked, no realtime light).
        public LightmapBakeType lightmapBakeType
        {
            get => Native.GetInt(id, "lightmapping", 1) switch { 0 => LightmapBakeType.Realtime, 2 => LightmapBakeType.Baked, _ => LightmapBakeType.Mixed };
            set => Native.SetInt(id, "lightmapping", value switch { LightmapBakeType.Realtime => 0, LightmapBakeType.Baked => 2, _ => 1 });
        }
    }

    public enum LightmapBakeType { Mixed = 1, Baked = 2, Realtime = 4 }

    // What the mesh renderers share (GetComponent<Renderer>() finds either kind).
    public abstract class Renderer : Behaviour
    {
        // Multiplied with the material's base color.
        public Color color { get => Native.GetColor(id, "tint"); set => Native.SetColor(id, "tint", value); }
        public bool castShadows { get => Native.GetBool(id, "castShadows", true); set => Native.SetBool(id, "castShadows", value); }
        public bool receiveShadows { get => Native.GetBool(id, "receiveShadows", true); set => Native.SetBool(id, "receiveShadows", value); }
        // Asset references: "builtin:<Name>" or an asset GUID.
        public string mesh { get => Native.GetString(id, "mesh"); set => Native.SetString(id, "mesh", value); }
        public string material { get => Native.GetString(id, "material"); set => Native.SetString(id, "material", value); }
    }

    public sealed class MeshRenderer : Renderer
    {
        // Assign a runtime-constructed `Mesh` (auto-uploads to the GPU if not uploaded yet).
        public Mesh? sharedMesh
        {
            set => SetMesh(value);
        }
        public void SetMesh(Mesh? value)
        {
            if (value == null)
            {
                Native.SetString(id, "mesh", "");
                return;
            }
            if (string.IsNullOrEmpty(value.runtimeRef)) value.UploadMeshData();
            Native.SetString(id, "mesh", value.reference);
        }

        // Lightmap texels relative to the bake's texels per unit; 0: no lightmap (baked light from the probes).
        public float scaleInLightmap { get => Native.GetFloat(id, "scaleInLightmap", 1f); set => Native.SetFloat(id, "scaleInLightmap", value); }
        // Per-renderer values for custom shader properties (they win over the material and global values).
        public void SetPropertyBlock(MaterialPropertyBlock? block)
            => Native.Service("render.setBlock", id.ToString(System.Globalization.CultureInfo.InvariantCulture), block?.ToJson() ?? "{}");
        public void GetPropertyBlock(MaterialPropertyBlock block)
            => block.FromJson(Native.ServiceStringLarge("render.getBlock", id.ToString(System.Globalization.CultureInfo.InvariantCulture)));
        public unsafe bool HasPropertyBlock()
            => Native.Api.BinaryOp != null
                ? Native.Api.BinaryOp(6, null, null, null, unchecked((int)id), null, 0) != 0
                : Native.ServiceStringLarge("render.getBlock", id.ToString(System.Globalization.CultureInfo.InvariantCulture)) is { Length: > 2 };
        // Keywords enabled for this renderer only (in addition to the material's and the global ones).
        public void EnableKeyword(string keyword) => Native.Service("render.keyword", id.ToString(System.Globalization.CultureInfo.InvariantCulture), keyword + "|1");
        public void DisableKeyword(string keyword) => Native.Service("render.keyword", id.ToString(System.Globalization.CultureInfo.InvariantCulture), keyword + "|0");
    }

    // A mesh deformed by bone objects (models with skeletal animation get one per skinned mesh).
    public sealed unsafe class SkinnedMeshRenderer : Renderer
    {
        // One Transform per joint of the mesh's skin (null where the bone object is gone).
        public Transform?[] bones
        {
            get
            {
                string text = Native.ServiceStringLarge("render.getBones", id.ToString(System.Globalization.CultureInfo.InvariantCulture));
                if (text.Length == 0) return Array.Empty<Transform?>();
                string[] ids = text.Split(' ');
                var result = new Transform?[ids.Length];
                for (int i = 0; i < ids.Length; i++)
                    result[i] = uint.TryParse(ids[i], out uint go) ? GameObject.FromId(go)?.transform : null;
                return result;
            }
            set
            {
                var ids = new System.Text.StringBuilder();
                foreach (Transform? t in value ?? Array.Empty<Transform?>())
                {
                    if (ids.Length > 0) ids.Append(' ');
                    ids.Append(t is null ? 0u : t.goId);
                }
                Native.Service("render.setBones", id.ToString(System.Globalization.CultureInfo.InvariantCulture), ids.ToString());
            }
        }

        // Blend shapes (morph targets) of the mesh, and this renderer's weights of them: 1 is the full target, any
        // sign or size works. Instantiating a model sets the weights of its file. They go through one direct function
        // (NativeApi.BlendShapes): scripts set them every frame; set in Update or LateUpdate, they show the same frame.
        public int blendShapeCount => Shapes(0, 0, null, 0);
        public string GetBlendShapeName(int index) => ReadString(1, index);
        string ReadString(int op, int index)
        {
            byte* buf = stackalloc byte[256];
            int n = Native.Api.BlendShapes(id, op, index, null, 0, buf, 256);
            if (n < 0) throw new ArgumentOutOfRangeException(nameof(index));
            if (n < 256) return Native.FromUtf8(buf);
            byte[] big = new byte[n + 1];
            fixed (byte* b = big)
            {
                Native.Api.BlendShapes(id, op, index, null, 0, b, big.Length);
                return Native.FromUtf8(b);
            }
        }
        // The index of the shape called `name`, -1 without one.
        public int GetBlendShapeIndex(string name)
        {
            fixed (byte* n = Native.Id(name)) return Native.Api.BlendShapes(id, 2, 0, null, 0, n, 0);
        }
        public float GetBlendShapeWeight(int index)
        {
            float w = 0f;
            if (Shapes(3, index, &w, 1) != 1) throw new ArgumentOutOfRangeException(nameof(index));
            return w;
        }
        public void SetBlendShapeWeight(int index, float weight)
        {
            if (Shapes(4, index, &weight, 1) != 1) throw new ArgumentOutOfRangeException(nameof(index));
        }
        // Weights of the shapes from `start` on, in one call (as many as there are shapes past it); how many were set.
        public int SetBlendShapeWeights(ReadOnlySpan<float> weights, int start = 0)
        {
            fixed (float* w = weights) return Math.Max(0, Shapes(4, start, w, weights.Length));
        }
        // The weights from `start` on into `weights`; how many were written.
        public int GetBlendShapeWeights(Span<float> weights, int start = 0)
        {
            fixed (float* w = weights) return Math.Max(0, Shapes(3, start, w, weights.Length));
        }

        int Shapes(int op, int index, float* values, int count) => Native.Api.BlendShapes(id, op, index, values, count, null, 0);

        // Slots follow glTF primitive order. Visibility never changes vertex indices, bones or morph weights.
        // Slot zero uses Renderer.material. Each slot's color multiplies Renderer.color and the material color.
        public int subMeshCount => Math.Max(0, Shapes(5, 0, null, 0));
        public bool GetSubMeshVisible(int index) => Slot(6, index) != 0;
        public void SetSubMeshVisible(int index, bool visible) => Slot(7, index, null, visible ? 1 : 0);
        public string GetSubMeshMaterial(int index) => ReadString(8, index);
        public void SetSubMeshMaterial(int index, string material)
        {
            fixed (byte* name = Native.Id(material))
                if (Native.Api.BlendShapes(id, 9, index, null, 0, name, 0) < 0)
                    throw new ArgumentOutOfRangeException(nameof(index));
        }
        public Color GetSubMeshColor(int index)
        {
            Color color = default;
            Slot(10, index, (float*)&color, 4);
            return color;
        }
        public void SetSubMeshColor(int index, Color color) => Slot(11, index, (float*)&color, 4);

        int Slot(int op, int index, float* values = null, int count = 0)
        {
            int result = Shapes(op, index, values, count);
            return result < 0 ? throw new ArgumentOutOfRangeException(nameof(index)) : result;
        }

        // The renderer's mesh as imported (no blend shapes, deformer or bones), in mesh space: what a deformer is
        // bound to. The importer's order and axes, not the model file's.
        public int vertexCount => MeshData(0, 0, null, 0);
        public int indexCount => MeshData(1, 0, null, 0);
        // The vertex positions from `start` on into `into`; how many were written.
        public int GetVertices(Span<float3> into, int start = 0)
        {
            fixed (float3* p = into) return MeshData(2, start, p, into.Length);
        }
        public int GetNormals(Span<float3> into, int start = 0)
        {
            fixed (float3* p = into) return MeshData(3, start, p, into.Length);
        }
        // Three indices a triangle, from index `start` on; how many indices were written.
        public int GetTriangles(Span<int> into, int start = 0)
        {
            fixed (int* p = into) return MeshData(4, start, p, into.Length);
        }

        int MeshData(int what, int start, void* buffer, int count) => Math.Max(0, Native.Api.MeshData(id, what, start, buffer, count));

        // A sparse deformer: a few nodes the script moves every frame, each vertex following some of them. A vertex
        // moves by the sum of its nodes' offsets times their weights, in mesh space, after the blend shapes and before
        // the bones. It belongs to this renderer and its current mesh and lives only at runtime: copies of the object,
        // scene loads and another mesh start without one.
        public int deformerNodeCount => Math.Max(0, Deform(3, 0, 0));
        // Binds a deformer of `nodeCount` nodes (up to 65536), all at rest, replacing the one there was. Entry i makes
        // vertex vertices[i] follow node nodes[i] by weights[i]; entries come in any order, entries of one vertex and
        // node add up, a vertex without any does not move.
        public void SetDeformer(int nodeCount, ReadOnlySpan<int> vertices, ReadOnlySpan<int> nodes, ReadOnlySpan<float> weights)
        {
            if (nodes.Length != vertices.Length || weights.Length != vertices.Length)
                throw new ArgumentException("vertices, nodes and weights need the same length");
            int bound;
            fixed (int* v = vertices)
            fixed (int* n = nodes)
            fixed (float* w = weights)
                bound = Native.Api.Deformer(id, 0, nodeCount, vertices.Length, v, n, w, null, null);
            if (bound != 1)
                throw new ArgumentException("no skinned mesh, a node count out of range, a vertex or node out of range or a weight that is not finite");
        }
        // The position offsets of the nodes from `start` on, and with `normals` (as many; empty keeps them) their normal
        // offsets: added to the vertex normals the same way, then renormalized. How many nodes were set (0 without a
        // deformer). Offsets set in Update or LateUpdate show the same frame.
        public int SetDeformerOffsets(ReadOnlySpan<float3> positions, ReadOnlySpan<float3> normals = default, int start = 0)
        {
            if (!normals.IsEmpty && normals.Length != positions.Length)
                throw new ArgumentException("normals need the length of positions", nameof(normals));
            int set;
            fixed (float3* p = positions)
            fixed (float3* n = normals)
                set = Native.Api.Deformer(id, 1, start, positions.Length, null, null, null, (float*)p, (float*)n);
            if (set < 0 && start < 0) throw new ArgumentOutOfRangeException(nameof(start));
            if (set < 0) throw new ArgumentException("an offset is not finite, or the renderer is destroyed");
            return set;
        }
        public void ClearDeformer() => Deform(2, 0, 0);

        int Deform(int op, int start, int count) => Native.Api.Deformer(id, op, start, count, null, null, null, null, null);
    }
}
