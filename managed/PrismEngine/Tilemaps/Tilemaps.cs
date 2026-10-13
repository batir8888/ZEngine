using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;
using PrismEngine.Interop;

// Tilemaps (FR-2D-02): Grid, Tilemap layers, tile assets, TilemapRenderer and TilemapCollider2D.
namespace PrismEngine
{
    public class GridLayout : Behaviour
    {
        public enum CellLayout { Rectangle = 0, Hexagon = 1, Isometric = 2, HexagonFlat = 3 }

        // The Grid component holding the layout (this object or a parent).
        internal virtual uint LayoutComponent => id;
        public Vector3 cellSize { get => Native.GetVec3(LayoutComponent, "cellSize"); set => Native.SetVec3(LayoutComponent, "cellSize", value); }
        public Vector3 cellGap { get => Native.GetVec3(LayoutComponent, "cellGap"); set => Native.SetVec3(LayoutComponent, "cellGap", value); }
        public CellLayout cellLayout { get => (CellLayout)Native.GetInt(LayoutComponent, "cellLayout"); set => Native.SetInt(LayoutComponent, "cellLayout", (int)value); }

        // Conversions use this object's transform: tiles of a Tilemap live in the tilemap's own space.
        public Vector3Int WorldToCell(Vector3 world)
        {
            var f = Tiles.Floats(Native.ServiceString("tile.toCell", Tiles.Id(id), Tiles.N(world.x, world.y, world.z)));
            return f.Length >= 2 ? new Vector3Int((int)f[0], (int)f[1], 0) : Vector3Int.zero;
        }
        public Vector3Int LocalToCell(Vector3 local) => WorldToCell(transform.TransformPoint(local));
        public Vector3 GetCellCenterWorld(Vector3Int cell)
        {
            var f = Tiles.Floats(Native.ServiceString("tile.toWorld", Tiles.Id(id), cell.x + " " + cell.y));
            return f.Length >= 3 ? new Vector3(f[0], f[1], f[2]) : Vector3.zero;
        }
        public Vector3 GetCellCenterLocal(Vector3Int cell) => transform.InverseTransformPoint(GetCellCenterWorld(cell));
        // Rectangle grids: the cell's lower-left corner; other layouts: the cell centre (as Unity does).
        public Vector3 CellToWorld(Vector3Int cell)
        {
            Vector3 c = GetCellCenterWorld(cell);
            if (cellLayout != CellLayout.Rectangle) return c;
            Vector3 s = cellSize;
            return c - transform.TransformVector(new Vector3(s.x * 0.5f, s.y * 0.5f, 0));
        }
        public Vector3 CellToLocal(Vector3Int cell) => transform.InverseTransformPoint(CellToWorld(cell));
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
            public Vector3 tileAnchor { get => Native.GetVec3(id, "tileAnchor"); set => Native.SetVec3(id, "tileAnchor", value); }
            public Grid? layoutGrid => GetComponentInParent<Grid>();

            public void SetTile(Vector3Int position, TileBase? tile) => Native.Service("tile.set", Me, $"{position.x} {position.y} 0 {tile?.reference ?? ""}");
            public void SetTiles(Vector3Int[] positions, TileBase?[] tiles)
            {
                var sb = new StringBuilder();
                for (int i = 0; i < positions.Length && i < tiles.Length; i++)
                    sb.Append(positions[i].x).Append(' ').Append(positions[i].y).Append(" 0 ").Append(tiles[i]?.reference ?? "-").Append(';');
                Native.Service("tile.setMany", Me, sb.ToString());
            }
            public TileBase? GetTile(Vector3Int position) => Tile.FromRef(Native.ServiceString("tile.get", Me, position.x + " " + position.y));
            public T? GetTile<T>(Vector3Int position) where T : TileBase => GetTile(position) as T;
            public bool HasTile(Vector3Int position) => !string.IsNullOrEmpty(Native.ServiceString("tile.get", Me, position.x + " " + position.y));
            public void BoxFill(Vector3Int position, TileBase? tile, int startX, int startY, int endX, int endY)
                => Native.Service("tile.box", Me, $"{position.x + startX} {position.y + startY} {position.x + endX} {position.y + endY} 0 {tile?.reference ?? ""}");
            public void FloodFill(Vector3Int position, TileBase? tile) => Native.ServiceValue("tile.flood", Me, $"{position.x} {position.y} 0 {tile?.reference ?? ""}");
            public void SwapTile(TileBase changeTile, TileBase newTile) => Native.ServiceValue("tile.swap", Me, changeTile.reference + " " + newTile.reference);
            public void ClearAllTiles() => Native.Service("tile.clear", Me);
            public int GetUsedTilesCount() => (int)Native.ServiceValue("tile.count", Me, "");
            public void CompressBounds() { }
            public void RefreshAllTiles() { }
            public void RefreshTile(Vector3Int position) { }

            // Extent of the painted cells (empty bounds when there are none).
            public BoundsInt cellBounds
            {
                get
                {
                    var f = Tiles.Floats(Native.ServiceString("tile.bounds", Me));
                    if (f.Length < 4) return new BoundsInt(0, 0, 0, 0, 0, 1);
                    return new BoundsInt((int)f[0], (int)f[1], 0, (int)f[2] - (int)f[0] + 1, (int)f[3] - (int)f[1] + 1, 1);
                }
            }

            public Color GetColor(Vector3Int position)
            {
                var f = Tiles.Floats(Native.ServiceString("tile.cell", Me, position.x + " " + position.y));
                return f.Length >= 5 ? new Color(f[1], f[2], f[3], f[4]) : Color.white;
            }
            public void SetColor(Vector3Int position, Color color)
                => Native.Service("tile.setColor", Me, $"{position.x} {position.y} {Tiles.N(color.r, color.g, color.b, color.a)}");

            // Per-cell orientation: quarter turns counter-clockwise and flips.
            public void SetTileOrientation(Vector3Int position, int quarterTurns, bool flipX = false, bool flipY = false)
            {
                int flags = (((quarterTurns % 4) + 4) % 4) | (flipX ? 4 : 0) | (flipY ? 8 : 0);
                Native.Service("tile.setFlags", Me, $"{position.x} {position.y} {flags}");
            }
            public (int quarterTurns, bool flipX, bool flipY) GetTileOrientation(Vector3Int position)
            {
                var f = Tiles.Floats(Native.ServiceString("tile.cell", Me, position.x + " " + position.y));
                int flags = f.Length >= 1 ? (int)f[0] : 0;
                return (flags & 3, (flags & 4) != 0, (flags & 8) != 0);
            }
            public void SetTransformMatrix(Vector3Int position, Matrix4x4 m)
            {
                // Quarter turns from the X axis direction, flips from the sign of the scale.
                Vector3 ax = m.MultiplyVector(Vector3.right), ay = m.MultiplyVector(Vector3.up);
                bool flipped = ax.x * ay.y - ax.y * ay.x < 0;
                if (flipped) ax = new Vector3(-ax.x, -ax.y, 0);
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
        internal static uint GridOf(Component c) => (uint)Native.ServiceValue("tile.grid", Id(c.id), "");
    }
}
