using PrismEngine;

namespace PrismPackages.Motion
{
    // Keeps the object facing another one.
    public class LookAtTarget : MonoBehaviour
    {
        public Transform target;

        void LateUpdate()
        {
            if (target != null) transform.LookAt(target.position);
        }
    }
}
