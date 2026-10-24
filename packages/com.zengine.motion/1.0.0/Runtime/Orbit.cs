using ZEngine;

namespace ZEnginePackages.Motion
{
    // Circles around a point in the XZ plane.
    public class Orbit : MonoBehaviour
    {
        public float3 center;
        public float radius = 3f;
        public float degreesPerSecond = 60f;
        float angle;

        void Update()
        {
            angle += degreesPerSecond * Time.deltaTime;
            float r = angle * math.TORADIANS;
            transform.position = center + new float3(math.cos(r) * radius, 0f, math.sin(r) * radius);
        }
    }
}
