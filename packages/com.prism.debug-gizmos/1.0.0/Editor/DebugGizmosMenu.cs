using PrismEngine;
using PrismEditor;

namespace PrismPackages.DebugGizmos.Editor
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
