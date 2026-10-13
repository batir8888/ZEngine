using PrismEngine;

namespace PrismPackages.DebugGizmos
{
    // Draws the object's local axes in the Scene view.
    public class AxisGizmo : MonoBehaviour
    {
        public float length = 1f;

        void OnDrawGizmos()
        {
            Vector3 p = transform.position;
            Gizmos.color = Color.red;
            Gizmos.DrawLine(p, p + transform.right * length);
            Gizmos.color = Color.green;
            Gizmos.DrawLine(p, p + transform.up * length);
            Gizmos.color = Color.blue;
            Gizmos.DrawLine(p, p + transform.forward * length);
        }
    }
}
