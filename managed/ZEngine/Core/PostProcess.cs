using ZEngine.Interop;

namespace ZEngine.Rendering
{
    public enum TonemapMode { None = 0, ACES = 1, Reinhard = 2 }
    public enum GiPreset { Low = 0, Medium = 1, High = 2, Ultra = 3, Extreme = 4, Custom = 5 }
    public enum GiResolution { Quarter = 0, Half = 1, Full = 2 }

    /// Shared runtime post-processing properties exposed on both <see cref="PostProcess"/> and <see cref="Volume"/>.
    public abstract class PostProcessBase : Behaviour
    {
        public float exposure { get => Native.GetFloat(id, "exposure", 1f); set => Native.SetFloat(id, "exposure", value); }
        public bool autoExposure { get => Native.GetBool(id, "autoExposure"); set => Native.SetBool(id, "autoExposure", value); }
        public TonemapMode tonemap { get => (TonemapMode)Native.GetInt(id, "tonemap", 1); set => Native.SetInt(id, "tonemap", (int)value); }

        public bool bloom { get => Native.GetBool(id, "bloom", true); set => Native.SetBool(id, "bloom", value); }
        public float bloomThreshold { get => Native.GetFloat(id, "bloomThreshold", 1f); set => Native.SetFloat(id, "bloomThreshold", value); }
        public float bloomIntensity { get => Native.GetFloat(id, "bloomIntensity", 0.5f); set => Native.SetFloat(id, "bloomIntensity", value); }

        public float saturation { get => Native.GetFloat(id, "saturation", 1f); set => Native.SetFloat(id, "saturation", value); }
        public float contrast { get => Native.GetFloat(id, "contrast", 1f); set => Native.SetFloat(id, "contrast", value); }
        public Color colorFilter { get => Native.GetColor(id, "colorFilter"); set => Native.SetColor(id, "colorFilter", value); }
        public float hueShift { get => Native.GetFloat(id, "hueShift"); set => Native.SetFloat(id, "hueShift", value); }
        public float temperature { get => Native.GetFloat(id, "temperature"); set => Native.SetFloat(id, "temperature", value); }
        public float tint { get => Native.GetFloat(id, "tint"); set => Native.SetFloat(id, "tint", value); }

        public float vignette { get => Native.GetFloat(id, "vignette"); set => Native.SetFloat(id, "vignette", value); }

        public bool depthOfField { get => Native.GetBool(id, "depthOfField"); set => Native.SetBool(id, "depthOfField", value); }
        public float focusDistance { get => Native.GetFloat(id, "focusDistance", 10f); set => Native.SetFloat(id, "focusDistance", value); }
        public float focusRange { get => Native.GetFloat(id, "focusRange", 3f); set => Native.SetFloat(id, "focusRange", value); }
        public float dofMaxBlur { get => Native.GetFloat(id, "dofMaxBlur", 1f); set => Native.SetFloat(id, "dofMaxBlur", value); }

        public bool motionBlur { get => Native.GetBool(id, "motionBlur"); set => Native.SetBool(id, "motionBlur", value); }
        public float motionBlurIntensity { get => Native.GetFloat(id, "motionBlurIntensity", 0.5f); set => Native.SetFloat(id, "motionBlurIntensity", value); }

        public bool ambientOcclusion { get => Native.GetBool(id, "ambientOcclusion"); set => Native.SetBool(id, "ambientOcclusion", value); }
        public float aoRadius { get => Native.GetFloat(id, "aoRadius", 0.6f); set => Native.SetFloat(id, "aoRadius", value); }
        public float aoIntensity { get => Native.GetFloat(id, "aoIntensity", 1f); set => Native.SetFloat(id, "aoIntensity", value); }

        public bool screenSpaceReflections { get => Native.GetBool(id, "screenSpaceReflections"); set => Native.SetBool(id, "screenSpaceReflections", value); }
        public float ssrIntensity { get => Native.GetFloat(id, "ssrIntensity", 1f); set => Native.SetFloat(id, "ssrIntensity", value); }
        public float ssrMaxDistance { get => Native.GetFloat(id, "ssrMaxDistance", 30f); set => Native.SetFloat(id, "ssrMaxDistance", value); }
        public float ssrThickness { get => Native.GetFloat(id, "ssrThickness", 0.5f); set => Native.SetFloat(id, "ssrThickness", value); }

        public bool globalIllumination { get => Native.GetBool(id, "globalIllumination"); set => Native.SetBool(id, "globalIllumination", value); }
        public GiPreset giPreset { get => (GiPreset)Native.GetInt(id, "giPreset", 1); set => Native.SetInt(id, "giPreset", (int)value); }
        public GiResolution giResolution { get => (GiResolution)Native.GetInt(id, "giResolution", 1); set => Native.SetInt(id, "giResolution", (int)value); }
        public int giRays { get => Native.GetInt(id, "giRays", 8); set => Native.SetInt(id, "giRays", value); }
        public int giSteps { get => Native.GetInt(id, "giSteps", 8); set => Native.SetInt(id, "giSteps", value); }
        public float giRadius { get => Native.GetFloat(id, "giRadius", 8f); set => Native.SetFloat(id, "giRadius", value); }
        public float giThickness { get => Native.GetFloat(id, "giThickness", 0.5f); set => Native.SetFloat(id, "giThickness", value); }
        public float giOcclusionIntensity { get => Native.GetFloat(id, "giOcclusionIntensity", 1f); set => Native.SetFloat(id, "giOcclusionIntensity", value); }
        public float giBounceIntensity { get => Native.GetFloat(id, "giBounceIntensity", 1f); set => Native.SetFloat(id, "giBounceIntensity", value); }
        public bool giBentNormals { get => Native.GetBool(id, "giBentNormals", true); set => Native.SetBool(id, "giBentNormals", value); }
        public bool giDenoise { get => Native.GetBool(id, "giDenoise", true); set => Native.SetBool(id, "giDenoise", value); }

        public float chromaticAberration { get => Native.GetFloat(id, "chromaticAberration"); set => Native.SetFloat(id, "chromaticAberration", value); }
        public float grain { get => Native.GetFloat(id, "grain"); set => Native.SetFloat(id, "grain", value); }
        public float lensDistortion { get => Native.GetFloat(id, "lensDistortion"); set => Native.SetFloat(id, "lensDistortion", value); }
        public float lensDistortionScale { get => Native.GetFloat(id, "lensDistortionScale", 1f); set => Native.SetFloat(id, "lensDistortionScale", value); }
        public float2 lensDistortionCenter { get => Native.GetVec2(id, "lensDistortionCenter"); set => Native.SetVec2(id, "lensDistortionCenter", value); }

        public bool volumetricLighting { get => Native.GetBool(id, "volumetricLighting"); set => Native.SetBool(id, "volumetricLighting", value); }
        public float volumetricDensity { get => Native.GetFloat(id, "volumetricDensity", 0.02f); set => Native.SetFloat(id, "volumetricDensity", value); }
        public float volumetricScattering { get => Native.GetFloat(id, "volumetricScattering", 1f); set => Native.SetFloat(id, "volumetricScattering", value); }
        public float volumetricAnisotropy { get => Native.GetFloat(id, "volumetricAnisotropy", 0.6f); set => Native.SetFloat(id, "volumetricAnisotropy", value); }
        public float volumetricMaxDistance { get => Native.GetFloat(id, "volumetricMaxDistance", 100f); set => Native.SetFloat(id, "volumetricMaxDistance", value); }
        public float volumetricHeightFalloff { get => Native.GetFloat(id, "volumetricHeightFalloff"); set => Native.SetFloat(id, "volumetricHeightFalloff", value); }
        public float volumetricBaseHeight { get => Native.GetFloat(id, "volumetricBaseHeight"); set => Native.SetFloat(id, "volumetricBaseHeight", value); }
        public Color volumetricColor { get => Native.GetColor(id, "volumetricColor"); set => Native.SetColor(id, "volumetricColor", value); }
        public float volumetricAmbient { get => Native.GetFloat(id, "volumetricAmbient", 0.15f); set => Native.SetFloat(id, "volumetricAmbient", value); }
        public float volumetricNoiseIntensity { get => Native.GetFloat(id, "volumetricNoiseIntensity"); set => Native.SetFloat(id, "volumetricNoiseIntensity", value); }
        public float volumetricNoiseScale { get => Native.GetFloat(id, "volumetricNoiseScale", 0.08f); set => Native.SetFloat(id, "volumetricNoiseScale", value); }
        public float3 volumetricNoiseSpeed { get => Native.GetVec3(id, "volumetricNoiseSpeed"); set => Native.SetVec3(id, "volumetricNoiseSpeed", value); }
        public string volumetricNoiseTexture { get => Native.GetString(id, "volumetricNoiseTexture"); set => Native.SetString(id, "volumetricNoiseTexture", value ?? ""); }
        public void SetVolumetricNoiseTexture(Texture3D? noise) => volumetricNoiseTexture = noise?.reference ?? "";
    }

    /// Camera-level post-processing component.
    public sealed class PostProcess : PostProcessBase { }

    /// Post-processing volume blended by priority, weight, and distance (global or box-bounded).
    public sealed class Volume : PostProcessBase
    {
        public bool isGlobal { get => Native.GetBool(id, "isGlobal", true); set => Native.SetBool(id, "isGlobal", value); }
        public float priority { get => Native.GetFloat(id, "priority"); set => Native.SetFloat(id, "priority", value); }
        public float weight { get => Native.GetFloat(id, "weight", 1f); set => Native.SetFloat(id, "weight", value); }
        public float blendDistance { get => Native.GetFloat(id, "blendDistance"); set => Native.SetFloat(id, "blendDistance", value); }
        public float3 size { get => Native.GetVec3(id, "size"); set => Native.SetVec3(id, "size", value); }

        public bool overrideExposure { get => Native.GetBool(id, "overrideExposure"); set => Native.SetBool(id, "overrideExposure", value); }
        public bool overrideBloom { get => Native.GetBool(id, "overrideBloom"); set => Native.SetBool(id, "overrideBloom", value); }
        public bool overrideColorGrading { get => Native.GetBool(id, "overrideColorGrading"); set => Native.SetBool(id, "overrideColorGrading", value); }
        public bool overrideVignette { get => Native.GetBool(id, "overrideVignette"); set => Native.SetBool(id, "overrideVignette", value); }
        public bool overrideDepthOfField { get => Native.GetBool(id, "overrideDepthOfField"); set => Native.SetBool(id, "overrideDepthOfField", value); }
        public bool overrideMotionBlur { get => Native.GetBool(id, "overrideMotionBlur"); set => Native.SetBool(id, "overrideMotionBlur", value); }
        public bool overrideAmbientOcclusion { get => Native.GetBool(id, "overrideAmbientOcclusion"); set => Native.SetBool(id, "overrideAmbientOcclusion", value); }
        public bool overrideScreenSpaceReflections { get => Native.GetBool(id, "overrideScreenSpaceReflections"); set => Native.SetBool(id, "overrideScreenSpaceReflections", value); }
        public bool overrideGlobalIllumination { get => Native.GetBool(id, "overrideGlobalIllumination"); set => Native.SetBool(id, "overrideGlobalIllumination", value); }
        public bool overrideLens { get => Native.GetBool(id, "overrideLens"); set => Native.SetBool(id, "overrideLens", value); }
        public bool overrideVolumetricLighting { get => Native.GetBool(id, "overrideVolumetricLighting"); set => Native.SetBool(id, "overrideVolumetricLighting", value); }
    }
}
