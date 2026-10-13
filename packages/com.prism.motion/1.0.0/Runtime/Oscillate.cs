using PrismEngine;

namespace PrismPackages.Motion
{
    // Moves the object back and forth along an axis.
    public class Oscillate : MonoBehaviour
    {
        public Vector3 axis = new Vector3(0f, 1f, 0f);
        public float distance = 1f;
        public float frequency = 0.5f;
        Vector3 origin;

        void Start() { origin = transform.localPosition; }

        void Update()
        {
            float s = Mathf.Sin(Time.time * frequency * 6.2831853f) * distance;
            transform.localPosition = origin + axis * s;
        }
    }
}
