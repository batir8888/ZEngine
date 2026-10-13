using PrismEngine;

namespace PrismPackages.Motion
{
    // Circles around a point in the XZ plane.
    public class Orbit : MonoBehaviour
    {
        public Vector3 center;
        public float radius = 3f;
        public float degreesPerSecond = 60f;
        float angle;

        void Update()
        {
            angle += degreesPerSecond * Time.deltaTime;
            float r = angle * Mathf.Deg2Rad;
            transform.position = center + new Vector3(Mathf.Cos(r) * radius, 0f, Mathf.Sin(r) * radius);
        }
    }
}
