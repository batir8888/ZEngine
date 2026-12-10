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
            if (t == typeof(AudioClip)) return "Audio";
            if (t == typeof(Texture2D) || t == typeof(Texture)) return "Texture";
            if (t == typeof(Sprite)) return "Texture";
            if (t == typeof(Font)) return "Font";
            if (t == typeof(Material)) return "Material";
            if (t == typeof(TextAsset)) return "Text";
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
            AudioClip clip => clip.reference,
            Texture2D tex => tex.reference,
            Sprite spr => spr.reference,
            Font font => font.reference,
            Material mat => mat.reference,
            TextAsset txt => txt.reference,
            _ => "",
        };

        internal static object? Load(Type t, string guid)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            if (typeof(TileBase).IsAssignableFrom(t)) return Tile.FromRef(guid) is { } tile && t.IsInstanceOfType(tile) ? tile : null;
            if (t == typeof(AnimationClip)) return AnimationClip.Find(guid);
            if (t == typeof(UIElements.VisualTreeAsset)) return UIElements.VisualTreeAsset.Load(guid);
            if (t == typeof(UIElements.StyleSheet)) return UIElements.StyleSheet.Load(guid);
            if (t == typeof(SceneReference)) return new SceneReference(guid);
            if (typeof(ScriptableObject).IsAssignableFrom(t)) return ScriptableAssets.Load(t, guid);
            if (t == typeof(AudioClip)) return AudioClip.FromRef(guid);
            if (t == typeof(Texture2D) || t == typeof(Texture)) return Texture2D.FromRef(guid);
            if (t == typeof(Sprite)) return Sprite.FromRef(guid);
            if (t == typeof(Font)) return Font.FromRef(guid);
            if (t == typeof(Material)) return Material.FromRef(guid);
            if (t == typeof(TextAsset)) return TextAsset.FromRef(guid);
            return null;
        }
    }
}
