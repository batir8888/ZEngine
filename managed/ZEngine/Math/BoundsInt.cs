using System.Collections.Generic;

namespace ZEngine
{
    // Integer box: position (min corner) and size; `allPositionsWithin` walks every cell (x fastest).
    public struct BoundsInt
    {
        public int3 position, size;
        public BoundsInt(int3 position, int3 size) { this.position = position; this.size = size; }
        public BoundsInt(int x, int y, int z, int sx, int sy, int sz) { position = new int3(x, y, z); size = new int3(sx, sy, sz); }
        public int x => position.x;
        public int y => position.y;
        public int z => position.z;
        public int xMin => position.x;
        public int yMin => position.y;
        public int zMin => position.z;
        public int xMax => position.x + size.x;
        public int yMax => position.y + size.y;
        public int zMax => position.z + size.z;
        public int3 min => position;
        public int3 max => position + size;
        public bool Contains(int3 p) => p.x >= xMin && p.y >= yMin && p.z >= zMin && p.x < xMax && p.y < yMax && p.z < zMax;
        public IEnumerable<int3> allPositionsWithin
        {
            get
            {
                for (int z = zMin; z < zMax; z++)
                    for (int y = yMin; y < yMax; y++)
                        for (int x = xMin; x < xMax; x++) yield return new int3(x, y, z);
            }
        }
        public override string ToString() => $"Position: ({position.x}, {position.y}, {position.z}), Size: ({size.x}, {size.y}, {size.z})";
    }
}
