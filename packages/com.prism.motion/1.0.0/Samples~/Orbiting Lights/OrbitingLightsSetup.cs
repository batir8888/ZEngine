using PrismEngine;
using PrismPackages.Motion;

// Sample: add to an empty object; it spawns three orbiting objects at start.
public class OrbitingLightsSetup : MonoBehaviour
{
    public int count = 3;

    void Start()
    {
        for (int i = 0; i < count; i++)
        {
            var go = new GameObject("Orbiter " + i);
            var o = go.AddComponent<Orbit>();
            o.radius = 2f + i;
            o.degreesPerSecond = 40f + 20f * i;
        }
    }
}
