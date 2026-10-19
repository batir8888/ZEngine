using System;
using ZEngine.Interop;

// Serialized script fields referencing project assets ({"$asset": guid}), assigned in the Inspector.
namespace ZEngine
{
    internal static class AssetFields
    {
        // Native asset type shown by the Inspector's picker, or null for types that are not asset references.
        internal static string? NativeType(Type t)
        {
            if (typeof(TileBase).IsAssignableFrom(t)) return "Tile";
            if (t == typeof(AnimationClip)) return "AnimationClip";
            if (t == typeof(UIElements.VisualTreeAsset)) return "VisualTreeAsset";
            if (t == typeof(UIElements.StyleSheet)) return "StyleSheet";
            if (t == typeof(SceneReference)) return "Scene";
            if (typeof(ScriptableObject).IsAssignableFrom(t)) return "ScriptableObject";
            return null;
        }

        internal static string RefOf(object? v) => v switch
        {
            TileBase tile => tile.reference,
            AnimationClip clip => clip.reference,
            UIElements.VisualTreeAsset tree => Native.ServiceString("asset.refFromPath", tree.path),
            UIElements.StyleSheet sheet => Native.ServiceString("asset.refFromPath", sheet.path),
            SceneReference scene => scene.guid,
            ScriptableObject so => so ? so.guid : "",
            _ => "",
        };

        internal static object? Load(Type t, string guid)
        {
            if (typeof(TileBase).IsAssignableFrom(t)) return Tile.FromRef(guid) is { } tile && t.IsInstanceOfType(tile) ? tile : null;
            if (t == typeof(AnimationClip)) return AnimationClip.Find(guid);
            if (t == typeof(UIElements.VisualTreeAsset)) return UIElements.VisualTreeAsset.Load(guid);
            if (t == typeof(UIElements.StyleSheet)) return UIElements.StyleSheet.Load(guid);
            if (t == typeof(SceneReference)) return string.IsNullOrEmpty(guid) ? null : new SceneReference(guid);
            if (typeof(ScriptableObject).IsAssignableFrom(t)) return ScriptableAssets.Load(t, guid);
            return null;
        }
    }
}
