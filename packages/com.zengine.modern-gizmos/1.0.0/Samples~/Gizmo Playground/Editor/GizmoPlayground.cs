using ZEngine;
using ZEngineEditor;

namespace ZEnginePackages.ModernGizmos.Sample;

internal static class GizmoPlayground
{
    [MenuItem("Tools/Modern Gizmos/Create Playground")]
    static void Create()
    {
        var root = new GameObject("Gizmo Playground");
        Undo.RegisterCreatedObjectUndo(root, "Create Gizmo Playground");

        GameObject Spawn(string name, float3 offset, PrimitiveType? shape = null)
        {
            var obj = shape.HasValue ? GameObject.CreatePrimitive(shape.Value) : new GameObject(name);
            obj.name = name;
            obj.transform.SetParent(root.transform, false);
            obj.transform.localPosition = offset;
            return obj;
        }

        var cube = Spawn("Gizmo Box", new float3(0, 0.75f, 0), PrimitiveType.Cube);
        cube.transform.localEulerAngles = new float3(0, 25, 0);
        cube.transform.localScale = new float3(1.25f, 1.5f, 1);
        if (!cube.GetComponent<BoxCollider>()) cube.AddComponent<BoxCollider>();

        var ball = Spawn("Gizmo Ball", new float3(2, 1.8f, 0), PrimitiveType.Sphere);
        var trigger = ball.GetComponent<SphereCollider>() ?? ball.AddComponent<SphereCollider>();
        trigger.isTrigger = true;
        trigger.radius = 0.7f;

        var light = Spawn("Gizmo Spot", new float3(-2, 3, -1)).AddComponent<Light>();
        light.type = LightType.Spot;
        light.range = 4;
        light.spotAngle = 38;
        light.transform.LookAt(cube.transform.position);
        light.enabled = false;

        var camera = Spawn("Gizmo Camera", new float3(2, 2, -4)).AddComponent<Camera>();
        camera.transform.LookAt(cube.transform.position);
        camera.enabled = false;
        Selection.activeGameObject = cube;
    }
}
