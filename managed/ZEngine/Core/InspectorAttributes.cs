using System;
using System.Collections.Generic;

// Inspector attributes in the spirit of Odin Inspector: layout, groups, conditions, validation, value drawers and
// buttons for the default inspector of scripts and ScriptableObjects. They only change how the Inspector shows a
// member, never what is serialized. Members named by conditions ("member") are serialized fields of the same object
// (evaluated by the editor from the stored values), or fields, properties and parameterless methods of the script
// (evaluated on the instance: the running one while playing, else the edit-mode one). A leading "!" negates.
namespace ZEngine
{
    public enum InfoMessageType { None, Info, Warning, Error }

    public enum ButtonSizes { Small = 0, Medium = 22, Large = 31, Gigantic = 62 }

    // ------------------------------------------------------------------ labels and layout

    // Replaces the field's label ("$member": the text is read from a member).
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = false)]
    public sealed class LabelTextAttribute : Attribute
    {
        public readonly string text;
        public LabelTextAttribute(string text) { this.text = text; }
    }

    // The field takes the whole row: no label.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class HideLabelAttribute : Attribute { }

    // Width of the label column in pixels.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class LabelWidthAttribute : Attribute
    {
        public readonly float width;
        public LabelWidthAttribute(float width) { this.width = width; }
    }

    // A bold title with an optional subtitle and a line under it, above the field.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class TitleAttribute : Attribute
    {
        public readonly string title;
        public string? subtitle;
        public bool horizontalLine = true;
        public bool bold = true;
        public TitleAttribute(string title, string? subtitle = null, bool horizontalLine = true, bool bold = true)
        {
            this.title = title; this.subtitle = subtitle; this.horizontalLine = horizontalLine; this.bold = bold;
        }
    }

    // Space before and after the field in pixels.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method)]
    public sealed class PropertySpaceAttribute : Attribute
    {
        public readonly float spaceBefore, spaceAfter;
        public PropertySpaceAttribute() { spaceBefore = 8f; }
        public PropertySpaceAttribute(float spaceBefore, float spaceAfter = 0f) { this.spaceBefore = spaceBefore; this.spaceAfter = spaceAfter; }
    }

    // Indents the field by `indentLevel` steps.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class IndentAttribute : Attribute
    {
        public readonly int indentLevel;
        public IndentAttribute(int indentLevel = 1) { this.indentLevel = indentLevel; }
    }

    // Position among the members (lower first; declaration order otherwise; buttons default to after the fields).
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method)]
    public sealed class PropertyOrderAttribute : Attribute
    {
        public readonly float order;
        public PropertyOrderAttribute(float order) { this.order = order; }
    }

    // Tints the field.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method)]
    public sealed class GUIColorAttribute : Attribute
    {
        public readonly Color color;
        public GUIColorAttribute(float r, float g, float b, float a = 1f) { color = new Color(r, g, b, a); }
    }

    // ------------------------------------------------------------------ groups
    // A group is named by a path ("Settings", "Settings/Advanced"); members of the same path share the group, a path
    // under another group's path nests in it. Group attributes may be repeated with the same path on several members:
    // the first one sets the options.

    public abstract class PropertyGroupAttribute : Attribute
    {
        public readonly string groupId;
        public float order;
        protected PropertyGroupAttribute(string groupId, float order) { this.groupId = groupId.Trim('/'); this.order = order; }
    }

    // A foldout section.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class FoldoutGroupAttribute : PropertyGroupAttribute
    {
        public bool expanded;
        public FoldoutGroupAttribute(string groupName, float order = 0) : base(groupName, order) { }
        public FoldoutGroupAttribute(string groupName, bool expanded, float order = 0) : base(groupName, order) { this.expanded = expanded; }
    }

    // A framed box with a title.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class BoxGroupAttribute : PropertyGroupAttribute
    {
        public bool showLabel = true;
        public bool centerLabel;
        public BoxGroupAttribute(string group = "_DefaultBoxGroup", bool showLabel = true, bool centerLabel = false, float order = 0) : base(group, order)
        {
            this.showLabel = showLabel; this.centerLabel = centerLabel;
        }
    }

    // Tabs: [TabGroup("Tabs", "General")]; members of a tab may be grouped further under "Tabs/General/...".
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class TabGroupAttribute : PropertyGroupAttribute
    {
        public readonly string tabName;
        public TabGroupAttribute(string tab) : this("_DefaultTabGroup", tab) { }
        public TabGroupAttribute(string group, string tab, float order = 0) : base(group, order) { tabName = tab; }
    }

    // Members side by side; `width` > 1 is pixels, 0..1 a fraction of the row, 0 an equal share.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class HorizontalGroupAttribute : PropertyGroupAttribute
    {
        public float width;
        public float labelWidth;
        public string? title;
        public HorizontalGroupAttribute(string group = "_DefaultHorizontalGroup", float width = 0, float order = 0) : base(group, order) { this.width = width; }
    }

    // ------------------------------------------------------------------ conditions

    public abstract class InspectorConditionAttribute : Attribute
    {
        public readonly string condition;
        public readonly object? value;
        public readonly bool hasValue;
        protected InspectorConditionAttribute(string condition) { this.condition = condition; }
        // True when the member equals `value` (an enum value, number, string or bool); flag enums: when it has the flag.
        protected InspectorConditionAttribute(string condition, object? value) { this.condition = condition; this.value = value; hasValue = true; }
    }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class ShowIfAttribute : InspectorConditionAttribute
    {
        public ShowIfAttribute(string condition) : base(condition) { }
        public ShowIfAttribute(string condition, object? optionalValue) : base(condition, optionalValue) { }
    }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class HideIfAttribute : InspectorConditionAttribute
    {
        public HideIfAttribute(string condition) : base(condition) { }
        public HideIfAttribute(string condition, object? optionalValue) : base(condition, optionalValue) { }
    }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class EnableIfAttribute : InspectorConditionAttribute
    {
        public EnableIfAttribute(string condition) : base(condition) { }
        public EnableIfAttribute(string condition, object? optionalValue) : base(condition, optionalValue) { }
    }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class DisableIfAttribute : InspectorConditionAttribute
    {
        public DisableIfAttribute(string condition) : base(condition) { }
        public DisableIfAttribute(string condition, object? optionalValue) : base(condition, optionalValue) { }
    }

    // Shown but not editable. On a native container field of a job it declares read-only access (the job system lets
    // jobs that only read a container run in parallel, and writes to it throw).
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Parameter)]
    public sealed class ReadOnlyAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method)]
    public sealed class HideInPlayModeAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method)]
    public sealed class HideInEditorModeAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method)]
    public sealed class DisableInPlayModeAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method)]
    public sealed class DisableInEditorModeAttribute : Attribute { }

    // ------------------------------------------------------------------ messages and validation

    // A message box above the field, shown always or while the `visibleIf` member is true.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property | AttributeTargets.Method, AllowMultiple = true)]
    public sealed class InfoBoxAttribute : Attribute
    {
        public readonly string message;
        public readonly InfoMessageType infoMessageType;
        public readonly string? visibleIf;
        public InfoBoxAttribute(string message, InfoMessageType infoMessageType = InfoMessageType.Info, string? visibleIfMemberName = null)
        {
            this.message = message; this.infoMessageType = infoMessageType; visibleIf = visibleIfMemberName;
        }
        public InfoBoxAttribute(string message, string visibleIfMemberName) : this(message, InfoMessageType.Info, visibleIfMemberName) { }
    }

    // An error under the field while it is empty (no object / asset, empty string).
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class RequiredAttribute : Attribute
    {
        public readonly string? errorMessage;
        public readonly InfoMessageType messageType = InfoMessageType.Error;
        public RequiredAttribute() { }
        public RequiredAttribute(string errorMessage, InfoMessageType messageType = InfoMessageType.Error) { this.errorMessage = errorMessage; this.messageType = messageType; }
        public RequiredAttribute(InfoMessageType messageType) { this.messageType = messageType; }
    }

    // A message under the field while `method(value)` returns false. The method may also take `ref string message`
    // to set the text.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class ValidateInputAttribute : Attribute
    {
        public readonly string condition;
        public readonly string? defaultMessage;
        public readonly InfoMessageType messageType;
        public ValidateInputAttribute(string condition, string? defaultMessage = null, InfoMessageType messageType = InfoMessageType.Error)
        {
            this.condition = condition; this.defaultMessage = defaultMessage; this.messageType = messageType;
        }
    }

    // Lower / upper limit of a number or of each vector component.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class MinValueAttribute : Attribute
    {
        public readonly double minValue;
        public MinValueAttribute(double minValue) { this.minValue = minValue; }
    }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class MaxValueAttribute : Attribute
    {
        public readonly double maxValue;
        public MaxValueAttribute(double maxValue) { this.maxValue = maxValue; }
    }

    // A slider (as [Range]).
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class PropertyRangeAttribute : Attribute
    {
        public readonly double min, max;
        public PropertyRangeAttribute(double min, double max) { this.min = min; this.max = max; }
    }

    // ------------------------------------------------------------------ value drawers

    // A unit after the value ("m/s", "%").
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class SuffixLabelAttribute : Attribute
    {
        public readonly string label;
        public SuffixLabelAttribute(string label, bool overlay = false) { this.label = label; }
    }

    // A number drawn as a bar between min and max (drag it to change the value).
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class ProgressBarAttribute : Attribute
    {
        public readonly double min, max;
        public readonly Color color;
        public bool segmented;
        public ProgressBarAttribute(double min, double max, float r = 0.15f, float g = 0.47f, float b = 0.74f)
        {
            this.min = min; this.max = max; color = new Color(r, g, b, 1f);
        }
    }

    // An enum drawn as a row of buttons (flag enums toggle each flag).
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class EnumToggleButtonsAttribute : Attribute { }

    // A Vector2 / Vector2Int edited as a min-max range between the limits.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class MinMaxSliderAttribute : Attribute
    {
        public readonly float minValue, maxValue;
        public readonly bool showFields;
        public MinMaxSliderAttribute(float minValue, float maxValue, bool showFields = false)
        {
            this.minValue = minValue; this.maxValue = maxValue; this.showFields = showFields;
        }
    }

    // The value as plain text.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class DisplayAsStringAttribute : Attribute { }

    // A dropdown of the values a member returns (IEnumerable of values or of ValueDropdownItem).
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class ValueDropdownAttribute : Attribute
    {
        public readonly string valuesGetter;
        public ValueDropdownAttribute(string valuesGetter) { this.valuesGetter = valuesGetter; }
    }

    public interface IValueDropdownItem
    {
        string GetText();
        object? GetValue();
    }

    public struct ValueDropdownItem<T> : IValueDropdownItem
    {
        public string Text;
        public T Value;
        public ValueDropdownItem(string text, T value) { Text = text; Value = value; }
        public string GetText() => Text;
        public object? GetValue() => Value;
        public override string ToString() => Text ?? Value?.ToString() ?? "";
    }

    public class ValueDropdownList<T> : List<ValueDropdownItem<T>>
    {
        public void Add(string text, T value) => Add(new ValueDropdownItem<T>(text, value));
        public void Add(T value) => Add(new ValueDropdownItem<T>(value?.ToString() ?? "", value));
    }

    // Unity's color options: no alpha channel, HDR.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class ColorUsageAttribute : Attribute
    {
        public readonly bool showAlpha = true, hdr;
        public ColorUsageAttribute(bool showAlpha) { this.showAlpha = showAlpha; }
        public ColorUsageAttribute(bool showAlpha, bool hdr) { this.showAlpha = showAlpha; this.hdr = hdr; }
    }

    // A small button after the field that calls a method of the script.
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property, AllowMultiple = true)]
    public sealed class InlineButtonAttribute : Attribute
    {
        public readonly string action;
        public readonly string? label;
        public InlineButtonAttribute(string action, string? label = null) { this.action = action; this.label = label; }
    }

    // ------------------------------------------------------------------ lists

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class ListDrawerSettingsAttribute : Attribute
    {
        public bool ShowIndexLabels = true;
        public bool HideAddButton;
        public bool HideRemoveButton;
        public bool IsReadOnly;
        public bool DefaultExpandedState;
        public bool DraggableItems = true;
        public bool ShowItemCount = true;
        public int NumberOfItemsPerPage;
        // Element labels read from a string field of struct elements ("" = the first string field).
        public string? ListElementLabelName;
    }

    // A list of [Serializable] structs / classes as a table: one column per field.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class TableListAttribute : Attribute
    {
        public bool IsReadOnly;
        public bool ShowIndexLabels;
        public int NumberOfItemsPerPage;
    }

    // ------------------------------------------------------------------ members

    // A parameterless method as a button (methods whose parameters all have defaults are called with them).
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class ButtonAttribute : Attribute
    {
        public readonly string? name;
        public readonly float buttonHeight;
        public ButtonAttribute() { }
        public ButtonAttribute(string name) { this.name = name; }
        public ButtonAttribute(ButtonSizes size) { buttonHeight = (float)size; }
        public ButtonAttribute(string name, ButtonSizes size) { this.name = name; buttonHeight = (float)size; }
        public ButtonAttribute(float buttonHeight) { this.buttonHeight = buttonHeight; }
    }

    // Calls a method of the script after the field is edited in the Inspector.
    [AttributeUsage(AttributeTargets.Field, AllowMultiple = true)]
    public sealed class OnValueChangedAttribute : Attribute
    {
        public readonly string action;
        public OnValueChangedAttribute(string action) { this.action = action; }
    }

    // Shows a property or a non-serialized field (read-only; refreshed while the Inspector is open).
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class ShowInInspectorAttribute : Attribute { }
}
