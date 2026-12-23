using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;
using ZEngine.Interop;

// Tilemaps (FR-2D-02): Grid, Tilemap layers, tile assets, TilemapRenderer and TilemapCollider2D.
namespace ZEngine
{
    public class GridLayout : Behaviour
    {
        public enum CellLayout { Rectangle = 0, Hexagon = 1, Isometric = 2, HexagonFlat = 3 }

        // The Grid component holding the layout (this object or a parent).
        internal virtual uint LayoutComponent => id;
        public float3 cellSize { get => Native.GetVec3(LayoutComponent, "cellSize"); set => Native.SetVec3(LayoutComponent, "cellSize", value); }
        public float3 cellGap { get => Native.GetVec3(LayoutComponent, "cellGap"); set => Native.SetVec3(LayoutComponent, "cellGap", value); }
        public CellLayout cellLayout { get => (CellLayout)Native.GetInt(LayoutComponent, "cellLayout"); set => Native.SetInt(LayoutComponent, "cellLayout", (int)value); }

        // Conversions use this object's transform: tiles of a Tilemap live in the tilemap's own space.
        public unsafe int3 WorldToCell(float3 world)
        {
            if (Native.Api.BinaryOp != null)
            {
                uint* inp = stackalloc uint[5];
                inp[0] = 1;
                inp[1] = id;
                ((float*)inp)[2] = world.x;
                ((float*)inp)[3] = world.y;
                ((float*)inp)[4] = world.z;
                int* outp = stackalloc int[2];
                return Native.Api.BinaryOp(19, null, null, (byte*)inp, 20, (byte*)outp, 8) != 0
                    ? new int3(outp[0], outp[1], 0)
                    : int3.zero;
            }
            var f = Tiles.Floats(Native.ServiceString("tile.toCell", Tiles.Id(id), Tiles.N(world.x, world.y, world.z)));
            return f.Length >= 2 ? new int3((int)f[0], (int)f[1], 0) : int3.zero;
        }
        public int3 LocalToCell(float3 local) => WorldToCell(transform.TransformPoint(local));
        public unsafe float3 GetCellCenterWorld(int3 cell)
        {
            if (Native.Api.BinaryOp != null)
            {
                int* inp = stackalloc int[4] { 2, unchecked((int)id), cell.x, cell.y };
                float* outp = stackalloc float[3];
                return Native.Api.BinaryOp(19, null, null, (byte*)inp, 16, (byte*)outp, 12) != 0
                    ? new float3(outp[0], outp[1], outp[2])
                    : float3.zero;
            }
            var f = Tiles.Floats(Native.ServiceString("tile.toWorld", Tiles.Id(id), cell.x + " " + cell.y));
            return f.Length >= 3 ? new float3(f[0], f[1], f[2]) : float3.zero;
        }
        public float3 GetCellCenterLocal(int3 cell) => transform.InverseTransformPoint(GetCellCenterWorld(cell));
        // Rectangle grids: the cell's lower-left corner; other layouts: the cell centre (as Unity does).
        public float3 CellToWorld(int3 cell)
        {
            float3 c = GetCellCenterWorld(cell);
            if (cellLayout != CellLayout.Rectangle) return c;
            float3 s = cellSize;
            return c - transform.TransformVector(new float3(s.x * 0.5f, s.y * 0.5f, 0));
        }
        public float3 CellToLocal(int3 cell) => transform.InverseTransformPoint(CellToWorld(cell));
    }

    public sealed class Grid : GridLayout { }

    public abstract class TileBase
    {
        public string reference { get; }
        public string name { get; internal set; } = "";
        protected TileBase(string reference) { this.reference = reference; }
        public override string ToString() => string.IsNullOrEmpty(name) ? reference : name;
    }

    public enum TileKind { Simple = 0, Rule = 1, Animated = 2 }

    public class Tile : TileBase
    {
        public enum ColliderType { None = 0, Sprite = 1, Grid = 2 }
        public TileKind kind { get; }
        public ColliderType colliderType { get; }
        public Color color { get; }
        public string spriteSheet { get; }
        internal Tile(string reference, TileKind kind, ColliderType collider, Color color, string sheet) : base(reference)
        {
            this.kind = kind;
            colliderType = collider;
            this.color = color;
            spriteSheet = sheet;
        }

        static readonly Dictionary<string, Tile> s_cache = new();

        // A .tile asset by project path or GUID.
        public static Tile? Load(string pathOrGuid)
        {
            string guid = pathOrGuid.Contains('/') || pathOrGuid.Contains('.') ? Native.ServiceString("asset.refFromPath", pathOrGuid) : pathOrGuid;
            return FromRef(guid);
        }

        internal static Tile? FromRef(string guid)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            if (s_cache.TryGetValue(guid, out Tile? t)) return t;
            string info = Native.ServiceStringLarge("tile.info", guid);
            if (string.IsNullOrEmpty(info)) return null;
            var f = info.Split('|');
            if (f.Length < 7) return null;
            var c = Tiles.Floats(f[2]);
            t = new Tile(guid, (TileKind)int.Parse(f[0], CultureInfo.InvariantCulture), (ColliderType)int.Parse(f[1], CultureInfo.InvariantCulture),
                         c.Length >= 4 ? new Color(c[0], c[1], c[2], c[3]) : Color.white, f[3]) { name = f[6] };
            s_cache[guid] = t;
            return t;
        }

        // A runtime tile showing cell `frame` of a sprite sheet texture (path or GUID; columns x rows cells).
        public static Tile Create(string spriteSheet, int columns = 1, int rows = 1, int frame = 0, ColliderType collider = ColliderType.Sprite, Color? color = null)
        {
            string sheet = spriteSheet.Contains('/') || spriteSheet.Contains('.') ? Native.ServiceString("asset.refFromPath", spriteSheet) : spriteSheet;
            Color c = color ?? Color.white;
            string json = "{\"kind\":\"tile\",\"sprite\":\"" + sheet + "\",\"columns\":" + columns + ",\"rows\":" + rows + ",\"frames\":[" + frame +
                          "],\"collider\":\"" + (collider == ColliderType.None ? "none" : collider == ColliderType.Grid ? "grid" : "sprite") +
                          "\",\"color\":[" + Tiles.N(c.r, c.g, c.b, c.a).Replace(' ', ',') + "]}";
            string guid = Native.ServiceString("tile.create", "", json);
            var t = new Tile(guid, TileKind.Simple, collider, c, sheet) { name = "Runtime Tile" };
            s_cache[guid] = t;
            return t;
        }
    }

    namespace Tilemaps
    {
        public sealed class Tilemap : GridLayout
        {
            internal override uint LayoutComponent => Tiles.GridOf(this);
            string Me => Tiles.Id(id);

            public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
            public float animationFrameRate { get => Native.GetFloat(id, "animationFrameRate", 1); set => Native.SetFloat(id, "animationFrameRate", value); }
            public float3 tileAnchor { get => Native.GetVec3(id, "tileAnchor"); set => Native.SetVec3(id, "tileAnchor", value); }
            public Grid? layoutGrid => GetComponentInParent<Grid>();

            public unsafe void SetTile(int3 position, TileBase? tile)
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[5] { 10, unchecked((int)id), position.x, position.y, 0 };
                    byte* sp = stackalloc byte[256];
                    string rf = tile?.reference ?? "";
                    if (Native.TryUtf8(rf, new Span<byte>(sp, 256)))
                        Native.Api.BinaryOp(19, sp, null, (byte*)inp, 20, null, 0);
                    else
                        fixed (byte* p = Native.Utf8(rf))
                            Native.Api.BinaryOp(19, p, null, (byte*)inp, 20, null, 0);
                    return;
                }
                Native.Service("tile.set", Me, $"{position.x} {position.y} 0 {tile?.reference ?? ""}");
            }
            public void SetTiles(int3[] positions, TileBase?[] tiles)
            {
                var sb = new StringBuilder();
                for (int i = 0; i < positions.Length && i < tiles.Length; i++)
                    sb.Append(positions[i].x).Append(' ').Append(positions[i].y).Append(" 0 ").Append(tiles[i]?.reference ?? "-").Append(';');
                Native.Service("tile.setMany", Me, sb.ToString());
            }
            public unsafe TileBase? GetTile(int3 position)
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[4] { 9, unchecked((int)id), position.x, position.y };
                    byte* buf = stackalloc byte[256];
                    int n = Native.Api.BinaryOp(19, null, null, (byte*)inp, 16, buf, 256);
                    if (n <= 0) return null;
                    string rf = n < 256 ? Encoding.UTF8.GetString(buf, n) : Native.ServiceString("tile.get", Me, position.x + " " + position.y);
                    return Tile.FromRef(rf);
                }
                return Tile.FromRef(Native.ServiceString("tile.get", Me, position.x + " " + position.y));
            }
            public T? GetTile<T>(int3 position) where T : TileBase => GetTile(position) as T;
            public unsafe bool HasTile(int3 position)
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[4] { 7, unchecked((int)id), position.x, position.y };
                    return Native.Api.BinaryOp(19, null, null, (byte*)inp, 16, null, 0) != 0;
                }
                return !string.IsNullOrEmpty(Native.ServiceString("tile.get", Me, position.x + " " + position.y));
            }
            public void BoxFill(int3 position, TileBase? tile, int startX, int startY, int endX, int endY)
                => Native.Service("tile.box", Me, $"{position.x + startX} {position.y + startY} {position.x + endX} {position.y + endY} 0 {tile?.reference ?? ""}");
            public void FloodFill(int3 position, TileBase? tile) => Native.ServiceValue("tile.flood", Me, $"{position.x} {position.y} 0 {tile?.reference ?? ""}");
            public void SwapTile(TileBase changeTile, TileBase newTile) => Native.ServiceValue("tile.swap", Me, changeTile.reference + " " + newTile.reference);
            public unsafe void ClearAllTiles()
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[2] { 11, unchecked((int)id) };
                    Native.Api.BinaryOp(19, null, null, (byte*)inp, 8, null, 0);
                    return;
                }
                Native.Service("tile.clear", Me);
            }
            public unsafe int GetUsedTilesCount()
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[2] { 8, unchecked((int)id) };
                    return Native.Api.BinaryOp(19, null, null, (byte*)inp, 8, null, 0);
                }
                return (int)Native.ServiceValue("tile.count", Me, "");
            }
            public void CompressBounds() { }
            public void RefreshAllTiles() { }
            public void RefreshTile(int3 position) { }

            // Extent of the painted cells (empty bounds when there are none).
            public unsafe BoundsInt cellBounds
            {
                get
                {
                    if (Native.Api.BinaryOp != null)
                    {
                        int* inp = stackalloc int[2] { 3, unchecked((int)id) };
                        int* outp = stackalloc int[4];
                        return Native.Api.BinaryOp(19, null, null, (byte*)inp, 8, (byte*)outp, 16) != 0
                            ? new BoundsInt(outp[0], outp[1], 0, outp[2] - outp[0] + 1, outp[3] - outp[1] + 1, 1)
                            : new BoundsInt(0, 0, 0, 0, 0, 1);
                    }
                    var f = Tiles.Floats(Native.ServiceString("tile.bounds", Me));
                    if (f.Length < 4) return new BoundsInt(0, 0, 0, 0, 0, 1);
                    return new BoundsInt((int)f[0], (int)f[1], 0, (int)f[2] - (int)f[0] + 1, (int)f[3] - (int)f[1] + 1, 1);
                }
            }

            public unsafe Color GetColor(int3 position)
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[4] { 4, unchecked((int)id), position.x, position.y };
                    float* outp = stackalloc float[5];
                    return Native.Api.BinaryOp(19, null, null, (byte*)inp, 16, (byte*)outp, 20) != 0
                        ? new Color(outp[1], outp[2], outp[3], outp[4])
                        : Color.white;
                }
                var f = Tiles.Floats(Native.ServiceString("tile.cell", Me, position.x + " " + position.y));
                return f.Length >= 5 ? new Color(f[1], f[2], f[3], f[4]) : Color.white;
            }
            public unsafe void SetColor(int3 position, Color color)
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[8];
                    inp[0] = 5; inp[1] = unchecked((int)id); inp[2] = position.x; inp[3] = position.y;
                    ((float*)inp)[4] = color.r; ((float*)inp)[5] = color.g; ((float*)inp)[6] = color.b; ((float*)inp)[7] = color.a;
                    Native.Api.BinaryOp(19, null, null, (byte*)inp, 32, null, 0);
                    return;
                }
                Native.Service("tile.setColor", Me, $"{position.x} {position.y} {Tiles.N(color.r, color.g, color.b, color.a)}");
            }

            // Per-cell orientation: quarter turns counter-clockwise and flips.
            public unsafe void SetTileOrientation(int3 position, int quarterTurns, bool flipX = false, bool flipY = false)
            {
                int flags = (((quarterTurns % 4) + 4) % 4) | (flipX ? 4 : 0) | (flipY ? 8 : 0);
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[5] { 6, unchecked((int)id), position.x, position.y, flags };
                    Native.Api.BinaryOp(19, null, null, (byte*)inp, 20, null, 0);
                    return;
                }
                Native.Service("tile.setFlags", Me, $"{position.x} {position.y} {flags}");
            }
            public unsafe (int quarterTurns, bool flipX, bool flipY) GetTileOrientation(int3 position)
            {
                if (Native.Api.BinaryOp != null)
                {
                    int* inp = stackalloc int[4] { 4, unchecked((int)id), position.x, position.y };
                    float* outp = stackalloc float[5];
                    int fl = Native.Api.BinaryOp(19, null, null, (byte*)inp, 16, (byte*)outp, 20) != 0
                        ? BitConverter.SingleToInt32Bits(outp[0])
                        : 0;
                    return (fl & 3, (fl & 4) != 0, (fl & 8) != 0);
                }
                var f = Tiles.Floats(Native.ServiceString("tile.cell", Me, position.x + " " + position.y));
                int flags = f.Length >= 1 ? (int)f[0] : 0;
                return (flags & 3, (flags & 4) != 0, (flags & 8) != 0);
            }
            public void SetTransformMatrix(int3 position, float4x4 m)
            {
                // Quarter turns from the X axis direction, flips from the sign of the scale.
                float3 ax = math.rotate(m, math.right()), ay = math.rotate(m, math.up());
                bool flipped = ax.x * ay.y - ax.y * ay.x < 0;
                if (flipped) ax = new float3(-ax.x, -ax.y, 0);
                int turns = (int)MathF.Round(MathF.Atan2(ax.y, ax.x) / (MathF.PI * 0.5f));
                SetTileOrientation(position, turns, flipped, false);
            }
        }

        public sealed class TilemapRenderer : Behaviour
        {
            public string sortingLayerName { get => Native.GetString(id, "sortingLayer"); set => Native.SetString(id, "sortingLayer", value); }
            public int sortingOrder { get => Native.GetInt(id, "sortingOrder"); set => Native.SetInt(id, "sortingOrder", value); }
        }

        public sealed class TilemapCollider2D : Collider2D { }
    }

    internal static class Tiles
    {
        internal static string Id(uint id) => id.ToString(CultureInfo.InvariantCulture);
        internal static string N(params float[] v) => string.Join(' ', Array.ConvertAll(v, x => x.ToString("R", CultureInfo.InvariantCulture)));
        internal static float[] Floats(string s)
        {
            string[] p = s.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            var r = new float[p.Length];
            for (int i = 0; i < p.Length; i++) r[i] = float.Parse(p[i], CultureInfo.InvariantCulture);
            return r;
        }
        internal static unsafe uint GridOf(Component c)
        {
            if (Native.Api.BinaryOp != null)
            {
                int* inp = stackalloc int[2] { 0, unchecked((int)c.id) };
                return unchecked((uint)Native.Api.BinaryOp(19, null, null, (byte*)inp, 8, null, 0));
            }
            return (uint)Native.ServiceValue("tile.grid", Id(c.id), "");
        }
    }
}
