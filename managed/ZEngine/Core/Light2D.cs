using ZEngine.Interop;

namespace ZEngine.Rendering.Universal
{
    // A light for sprites and tilemaps (Unity's Light2D). Without enabled 2D lights in view sprites are unlit; with
    // some, a sorting layer that a light targets is lit by the sum of its lights and the others stay unlit.
    public sealed class Light2D : Behaviour
    {
        // Parametric is not used and Freeform lights are not drawn.
        public enum LightType { Parametric = 0, Freeform = 1, Sprite = 2, Point = 3, Global = 4 }
        public enum NormalMapQuality { Fast = 0, Accurate = 1, Disabled = 2 }

        public LightType lightType { get => (LightType)Native.GetInt(id, "lightType", 3); set => Native.SetInt(id, "lightType", (int)value); }
        public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
        public float intensity { get => Native.GetFloat(id, "intensity", 1f); set => Native.SetFloat(id, "intensity", value); }
        // Point lights: full intensity inside the inner radius and angle, fading out to the outer ones (degrees, the
        // whole cone along the object's up axis; 360 = all around).
        public float pointLightInnerRadius { get => Native.GetFloat(id, "pointLightInnerRadius"); set => Native.SetFloat(id, "pointLightInnerRadius", value); }
        public float pointLightOuterRadius { get => Native.GetFloat(id, "pointLightOuterRadius", 1f); set => Native.SetFloat(id, "pointLightOuterRadius", value); }
        public float pointLightInnerAngle { get => Native.GetFloat(id, "pointLightInnerAngle", 360f); set => Native.SetFloat(id, "pointLightInnerAngle", value); }
        public float pointLightOuterAngle { get => Native.GetFloat(id, "pointLightOuterAngle", 360f); set => Native.SetFloat(id, "pointLightOuterAngle", value); }
        public float falloffIntensity { get => Native.GetFloat(id, "falloffIntensity", 0.5f); set => Native.SetFloat(id, "falloffIntensity", value); }
        /// Cookie sprite for Sprite lights.
        public Sprite? lightCookieSprite
        {
            get
            {
                string r = Native.GetString(id, "lightCookieSprite");
                return string.IsNullOrEmpty(r) ? null : Sprite.FromRef(r);
            }
            set => Native.SetString(id, "lightCookieSprite", value?.reference ?? "");
        }
        /// Direct access to the cookie sprite asset reference string.
        public string lightCookieSpriteRef { get => Native.GetString(id, "lightCookieSprite"); set => Native.SetString(id, "lightCookieSprite", value ?? ""); }
        // Sorting layer names, comma separated, or "All".
        public string targetSortingLayers { get => Native.GetString(id, "targetSortingLayers"); set => Native.SetString(id, "targetSortingLayers", value); }
        public bool shadowsEnabled { get => Native.GetBool(id, "shadowsEnabled"); set => Native.SetBool(id, "shadowsEnabled", value); }
        public float shadowIntensity { get => Native.GetFloat(id, "shadowIntensity", 0.75f); set => Native.SetFloat(id, "shadowIntensity", value); }
        public bool volumetricEnabled { get => Native.GetBool(id, "volumetricEnabled"); set => Native.SetBool(id, "volumetricEnabled", value); }
        public bool volumeIntensityEnabled { get => volumetricEnabled; set => volumetricEnabled = value; }
        public float volumeIntensity { get => Native.GetFloat(id, "volumeIntensity", 1f); set => Native.SetFloat(id, "volumeIntensity", value); }
        public float shadowVolumeIntensity { get => Native.GetFloat(id, "shadowVolumeIntensity", 0.75f); set => Native.SetFloat(id, "shadowVolumeIntensity", value); }
        public NormalMapQuality normalMapQuality { get => (NormalMapQuality)Native.GetInt(id, "normalMapQuality", 2); set => Native.SetInt(id, "normalMapQuality", (int)value); }
        public float normalMapDistance { get => Native.GetFloat(id, "normalMapDistance", 3f); set => Native.SetFloat(id, "normalMapDistance", value); }
        // Freeform lights: the polygon (object space; z is ignored) and how far the light fades out around it.
        public float3[] shapePath => ShapePath.Get(id);
        public void SetShapePath(float3[] path) => ShapePath.Set(id, path);
        public float shapeLightFalloffSize { get => Native.GetFloat(id, "shapeLightFalloffSize", 0.5f); set => Native.SetFloat(id, "shapeLightFalloffSize", value); }
    }

    // Shape paths of 2D lights and shadow casters through the collider points service.
    static class ShapePath
    {
        public static float3[] Get(uint id)
        {
            var list = new System.Collections.Generic.List<float3>();
            foreach (string p in Native.ServiceStringLarge("p2d.points", P2D.Id(id)).Split(';', System.StringSplitOptions.RemoveEmptyEntries))
            {
                var f = P2D.Floats(p);
                if (f.Length >= 2) list.Add(new float3(f[0], f[1], 0f));
            }
            return list.ToArray();
        }
        public static void Set(uint id, float3[] path)
        {
            var sb = new System.Text.StringBuilder();
            foreach (float3 p in path) sb.Append(P2D.F(p.x)).Append(' ').Append(P2D.F(p.y)).Append(';');
            Native.Service("p2d.points", P2D.Id(id), sb.ToString());
        }
    }

    // Makes the object's shape cast 2D shadows from point lights with shadows enabled (its sprite's rectangle, or
    // the shape path set in the scene).
    public sealed class ShadowCaster2D : Behaviour
    {
        public bool castsShadows { get => Native.GetBool(id, "castsShadows", true); set => Native.SetBool(id, "castsShadows", value); }
        public bool selfShadows { get => Native.GetBool(id, "selfShadows"); set => Native.SetBool(id, "selfShadows", value); }
        // The polygon that casts shadows (object space); empty: the sprite's rectangle.
        public float3[] shapePath => ShapePath.Get(id);
        public void SetShapePath(float3[] path) => ShapePath.Set(id, path);
    }
}
