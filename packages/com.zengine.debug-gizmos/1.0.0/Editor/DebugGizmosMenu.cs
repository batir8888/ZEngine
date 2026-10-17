using ZEngine;
using ZEngineEditor;

namespace ZEnginePackages.DebugGizmos.Editor
{
    static class DebugGizmosMenu
    {
        [MenuItem("Tools/Debug Gizmos/Add Axis Gizmo")]
        static void AddAxis()
        {
            foreach (GameObject go in Selection.gameObjects) go.AddComponent<AxisGizmo>();
        }
    }
}
