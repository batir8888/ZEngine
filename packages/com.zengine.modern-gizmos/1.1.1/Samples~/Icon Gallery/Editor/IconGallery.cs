using ZEngine;
using ZEngineEditor;
using Light2D = ZEngine.Rendering.Universal.Light2D;
using Volume = ZEngine.Rendering.Volume;

namespace ZEnginePackages.ModernGizmos.Samples;

internal static class IconGallery
{
    [MenuItem("Tools/Modern Gizmos/Create Icon Gallery")]
    static void Create()
    {
        var root = new GameObject("Icon Gallery");
        Undo.RegisterCreatedObjectUndo(root, "Create Icon Gallery");

        T Place<T>(int column, int row, string name) where T : Component
        {
            var obj = new GameObject(name);
            obj.transform.SetParent(root.transform, false);
            obj.transform.localPosition = new float3((column - 1.5f) * 3.85f, 4.1f - row * 1.7f, 0);
            return obj.AddComponent<T>();
        }

        void Lamp(int x, int y, string name, LightType type)
        {
            var light = Place<Light>(x, y, name);
            light.type = type;
            light.intensity = 0;
            light.range = 2.4f;
            light.spotAngle = 44;
            light.transform.localEulerAngles = new float3(40, 25, 0);
        }

        var camera = Place<Camera>(0, 0, "Camera");
        camera.enabled = false;
        camera.transform.localEulerAngles = new float3(35, 40, 0);
        Lamp(1, 0, "Directional", LightType.Directional);
        Lamp(2, 0, "Point", LightType.Point);
        Lamp(3, 0, "Spot", LightType.Spot);
        Lamp(0, 1, "Rectangle", LightType.Rectangle);
        Lamp(1, 1, "Disc", LightType.Disc);
        Place<Light2D>(2, 1, "Light 2D").intensity = 0;
        Place<ParticleSystem>(3, 1, "Particles").emissionRate = 0;
        var source = Place<AudioSource>(0, 2, "Audio Source");
        source.playOnAwake = false;
        source.spatialBlend = 1;
        source.minDistance = 0.7f;
        source.maxDistance = 1.7f;
        Place<AudioListener>(1, 2, "Listener").enabled = false;
        var zone = Place<AudioReverbZone>(2, 2, "Reverb");
        zone.minDistance = 0.75f;
        zone.maxDistance = 1.5f;
        zone.wet = 0;
        var probe = Place<ReflectionProbe>(3, 2, "Reflection");
        probe.size = new float3(2);
        probe.blendDistance = 0.25f;
        var volume = Place<Volume>(0, 3, "Volume");
        volume.isGlobal = false;
        volume.size = new float3(1.8f);
        Place<BoxCollider>(1, 3, "Box").isTrigger = true;
        Place<SphereCollider>(2, 3, "Sphere").radius = 0.65f;
        Place<CapsuleCollider>(3, 3, "Capsule").height = 1.7f;
        Selection.activeGameObject = root;
    }
}
