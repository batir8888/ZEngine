using System;
using System.Collections.Generic;
using ZEngine.Interop;

namespace ZEngine.Rendering
{
    public enum RenderPassKind
    {
        Shadows,
        Skybox,
        Opaque,
        Transparent,
        Overlays,
        PostProcessing,
    }

    /// <summary>
    /// Base class for custom C# render pipeline features injected into the Forward render graph
    /// at a <see cref="CameraEvent"/> stage through <see cref="CommandBuffer"/>.
    /// </summary>
    public abstract class ScriptableRendererFeature
    {
        public string name { get; set; }
        public bool isActive { get; set; } = true;
        public CameraEvent renderPassEvent { get; set; } = CameraEvent.AfterForwardOpaque;

        protected ScriptableRendererFeature()
        {
            name = GetType().Name;
        }

        public virtual void Create() { }
        public abstract void Record(CommandBuffer cmd);
    }

    /// <summary>
    /// Runtime control over the active customizable <c>.rpipeline</c> asset, built-in pass toggles,
    /// and global C# <see cref="ScriptableRendererFeature"/> hooks.
    /// </summary>
    public static class RenderPipelineManager
    {
        static readonly List<ScriptableRendererFeature> s_features = new();

        public static string activePipelineAsset
        {
            get => Native.ServiceString("pipeline.getAsset", "", "");
            set => Native.Service("pipeline.setAsset", value ?? "", "");
        }

        static string PassKey(RenderPassKind pass) => pass switch
        {
            RenderPassKind.Shadows => "shadows",
            RenderPassKind.Skybox => "skybox",
            RenderPassKind.Opaque => "opaque",
            RenderPassKind.Transparent => "transparent",
            RenderPassKind.Overlays => "overlays",
            RenderPassKind.PostProcessing => "postProcessing",
            _ => "",
        };

        public static bool IsPassEnabled(RenderPassKind pass) =>
            Native.ServiceFloat("pipeline.getPassEnabled", PassKey(pass), 1f) != 0f;

        public static void SetPassEnabled(RenderPassKind pass, bool enabled) =>
            Native.Service("pipeline.setPassEnabled", PassKey(pass), "", enabled ? 1f : 0f);

        public static void AddFeature(ScriptableRendererFeature feature)
        {
            if (feature == null) return;
            feature.Create();
            s_features.RemoveAll(f => f.name == feature.name && f.renderPassEvent == feature.renderPassEvent);
            s_features.Add(feature);
            SubmitFeature(feature);
        }

        public static void RefreshFeature(ScriptableRendererFeature feature)
        {
            if (feature == null) return;
            SubmitFeature(feature);
        }

        public static bool RemoveFeature(string name)
        {
            if (string.IsNullOrEmpty(name)) return false;
            s_features.RemoveAll(f => f.name == name);
            return Native.Service("pipeline.removeFeature", name, "");
        }

        public static void ClearFeatures()
        {
            s_features.Clear();
            Native.Service("pipeline.clearFeatures", "", "");
        }

        public static IReadOnlyList<ScriptableRendererFeature> features => s_features;

        static void SubmitFeature(ScriptableRendererFeature feature)
        {
            if (!feature.isActive)
            {
                Native.Service("pipeline.removeFeature", feature.name, "");
                return;
            }
            var cmd = new CommandBuffer { name = feature.name };
            feature.Record(cmd);
            Native.Service("pipeline.registerFeature", feature.name, cmd.ToJson(), (int)feature.renderPassEvent);
        }
    }
}
