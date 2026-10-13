using System;

// Serialized script fields referencing project assets ({"$asset": guid}), assigned in the Inspector.
namespace PrismEngine
{
    internal static class AssetFields
    {
        // Native asset type shown by the Inspector's picker, or null for types that are not asset references.
        internal static string? NativeType(Type t)
        {
            if (typeof(TileBase).IsAssignableFrom(t)) return "Tile";
            if (t == typeof(AnimationClip)) return "AnimationClip";
            return null;
        }

        internal static string RefOf(object? v) => v switch
        {
            TileBase tile => tile.reference,
            AnimationClip clip => clip.reference,
            _ => "",
        };

        internal static object? Load(Type t, string guid)
        {
            if (typeof(TileBase).IsAssignableFrom(t)) return Tile.FromRef(guid) is { } tile && t.IsInstanceOfType(tile) ? tile : null;
            if (t == typeof(AnimationClip)) return AnimationClip.Find(guid);
            return null;
        }
    }
}
