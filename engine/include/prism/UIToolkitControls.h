// Prism Engine — UI Toolkit controls: labels, buttons, fields, sliders, scroll and list views, dropdowns, tabs.
// Class names follow Unity's ("unity-button", "unity-base-field__label", ...) so USS written for Unity mostly applies.
#pragma once

#include "prism/UIToolkit.h"

namespace prism::uitk {

class Label : public TextElement {
public:
    const char* TypeName() const override { return "Label"; }
    Label() { AddClass("unity-label"); }
    explicit Label(const std::string& t) : Label() { SetText(t); }
};

class Button : public TextElement {
public:
    const char* TypeName() const override { return "Button"; }
    Button();
    explicit Button(const std::string& t, std::function<void()> onClick = nullptr) : Button() { SetText(t); clicked = std::move(onClick); }
    std::function<void()> clicked;

protected:
    void HandleEvent(Event& e) override;
};

class Image : public VisualElement {
public:
    const char* TypeName() const override { return "Image"; }
    Image() { AddClass("unity-image"); }
    std::string source;              // project path or "builtin:..." (loaded through the panel)
    const Texture* texture = nullptr;   // takes precedence over source
    Rect uv{0, 0, 1, 1};
    uint8_t scaleMode = 2;           // 0 stretch, 1 scale-and-crop, 2 scale-to-fit
    Color tint{1, 1, 1, 1};
    bool HasMeasure() const override { return ChildCount() == 0; }
    Vec2 Measure(float width, int widthMode, float height, int heightMode) override;
    bool SetAttribute(const std::string& attr, const std::string& value) override;

protected:
    void PaintContent(Painter& p) override;
    const Texture* Resolve() const;
};

class Box : public VisualElement {
public:
    const char* TypeName() const override { return "Box"; }
    Box() { AddClass("unity-box"); }
};

class TemplateContainer : public VisualElement {
public:
    const char* TypeName() const override { return "TemplateContainer"; }
    std::string templateId;
};

class GroupBox : public VisualElement {
public:
    const char* TypeName() const override { return "GroupBox"; }
    GroupBox();
    void SetText(const std::string& t);
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    Label* title = nullptr;
};

class HelpBox : public VisualElement {
public:
    enum Type { None, Info, Warning, Error };
    const char* TypeName() const override { return "HelpBox"; }
    HelpBox();
    HelpBox(const std::string& text, Type t) : HelpBox() { SetText(text); SetType(t); }
    void SetText(const std::string& t) { label->SetText(t); }
    void SetType(Type t);
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    Label* label = nullptr;
    VisualElement* icon = nullptr;
    Type type = None;
};

// ------------------------------------------------------------------ fields
// A labelled input: [label][input]. Values travel as JSON for binding and change events.
class BaseField : public VisualElement {
public:
    const char* TypeName() const override { return "BaseField"; }
    BaseField();
    void SetLabel(const std::string& text);
    std::string GetLabel() const { return labelElement->Text(); }
    bool IsBindable() const override { return true; }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    Label* labelElement = nullptr;
    VisualElement* inputElement = nullptr;
};

class Toggle : public BaseField {
public:
    const char* TypeName() const override { return "Toggle"; }
    Toggle();
    explicit Toggle(const std::string& label) : Toggle() { SetLabel(label); }
    bool Value() const { return value_; }
    void SetValue(bool v, bool notify = true);
    void SetText(const std::string& t);   // text to the right of the checkmark
    Json GetValueJson() const override { return value_; }
    void SetValueJson(const Json& v, bool notify) override { SetValue(v.is_boolean() ? v.get<bool>() : v.is_number() && v.get<double>() != 0, notify); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    VisualElement* checkmark = nullptr;
    Label* textElement = nullptr;

protected:
    void HandleEvent(Event& e) override;
    bool value_ = false;
};

// The editable text area used by TextField and the numeric fields.
class TextInput : public VisualElement {
public:
    const char* TypeName() const override { return "TextInput"; }
    TextInput();
    std::string text;
    size_t caret = 0, anchor = 0;
    bool multiline = false, password = false, readOnly = false;
    int maxLength = -1;
    std::string placeholder;
    std::function<void()> onTextChanged;  // after each edit
    std::function<void()> onCommit;       // Enter (single line) or focus lost
    void SetText(const std::string& t);
    void SelectAll() { anchor = 0; caret = text.size(); MarkDirtyRepaint(); }
    bool HasSelection() const { return caret != anchor; }
    std::string SelectedText() const;
    bool HasMeasure() const override { return true; }
    Vec2 Measure(float width, int widthMode, float height, int heightMode) override;

protected:
    void HandleEvent(Event& e) override;
    void PaintContent(Painter& p) override;
    void OnAttach() override;

private:
    std::string Display() const;
    size_t DisplayToText(size_t d) const;
    size_t TextToDisplay(size_t t) const;
    TextLayout Layout() const;
    size_t CaretFromPoint(Vec2 local) const;
    void Insert(const std::string& s);
    void DeleteSelection();
    void Edited();
    void EnsureCaretVisible();
    float scrollX_ = 0;
    double lastEdit_ = 0;
    int blinkTask_ = 0;
    bool dragging_ = false;
};

class TextField : public BaseField {
public:
    const char* TypeName() const override { return "TextField"; }
    TextField();
    explicit TextField(const std::string& label) : TextField() { SetLabel(label); }
    const std::string& Value() const { return input->text; }
    void SetValue(const std::string& v, bool notify = true);
    bool isDelayed = false;          // change events only on Enter / focus lost
    Json GetValueJson() const override { return input->text; }
    void SetValueJson(const Json& v, bool notify) override { SetValue(v.is_string() ? v.get<std::string>() : v.dump(), notify); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    TextInput* input = nullptr;

private:
    std::string committed_;
};

// IntegerField / FloatField / LongField / DoubleField: text input plus dragging the label to change the value.
class NumericField : public BaseField {
public:
    const char* TypeName() const override { return isInteger ? "IntegerField" : "FloatField"; }
    explicit NumericField(bool integer = false);
    double Value() const { return value_; }
    void SetValue(double v, bool notify = true);
    bool isInteger = false;
    Json GetValueJson() const override { return isInteger ? Json((long long)value_) : Json(value_); }
    void SetValueJson(const Json& v, bool notify) override { if (v.is_number()) SetValue(v.get<double>(), notify); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    TextInput* input = nullptr;
    std::string format = "%g";

private:
    void Sync();
    double value_ = 0;
    bool dragging_ = false;
    double dragStart_ = 0;
    float dragX_ = 0;
};
class IntegerField : public NumericField {
public:
    IntegerField() : NumericField(true) {}
    explicit IntegerField(const std::string& label) : NumericField(true) { SetLabel(label); }
};
class FloatField : public NumericField {
public:
    FloatField() : NumericField(false) {}
    explicit FloatField(const std::string& label) : NumericField(false) { SetLabel(label); }
};

class Slider : public BaseField {
public:
    const char* TypeName() const override { return wholeNumbers ? "SliderInt" : "Slider"; }
    explicit Slider(bool integer = false);
    Slider(const std::string& label, float lo, float hi) : Slider() { SetLabel(label); lowValue = lo; highValue = hi; }
    float lowValue = 0, highValue = 10, pageSize = 0;
    bool wholeNumbers = false;
    bool vertical = false;
    float Value() const { return value_; }
    void SetValue(float v, bool notify = true);
    void ShowInputField(bool on);
    Json GetValueJson() const override { return wholeNumbers ? Json((int)std::lround(value_)) : Json(value_); }
    void SetValueJson(const Json& v, bool notify) override { if (v.is_number()) SetValue(v.get<float>(), notify); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    VisualElement *tracker = nullptr, *dragger = nullptr, *fill = nullptr;
    FloatField* inputField = nullptr;

protected:
    void HandleEvent(Event& e) override;

private:
    void UpdateDragger();
    void SetFromPointer(Vec2 local);
    float value_ = 0;
    bool dragging_ = false;
};
class SliderInt : public Slider {
public:
    SliderInt() : Slider(true) {}
};

class ProgressBar : public VisualElement {
public:
    const char* TypeName() const override { return "ProgressBar"; }
    ProgressBar();
    float lowValue = 0, highValue = 100;
    void SetValue(float v);
    float Value() const { return value_; }
    void SetTitle(const std::string& t) { title->SetText(t); }
    bool IsBindable() const override { return true; }
    Json GetValueJson() const override { return value_; }
    void SetValueJson(const Json& v, bool) override { if (v.is_number()) SetValue(v.get<float>()); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    VisualElement* progress = nullptr;
    Label* title = nullptr;

private:
    float value_ = 0;
};

class Foldout : public VisualElement {
public:
    const char* TypeName() const override { return "Foldout"; }
    Foldout();
    explicit Foldout(const std::string& text) : Foldout() { SetText(text); }
    VisualElement* ContentContainer() override { return content; }
    void SetText(const std::string& t);
    bool Value() const { return value_; }
    void SetValue(bool open, bool notify = true);
    bool IsBindable() const override { return true; }
    Json GetValueJson() const override { return value_; }
    void SetValueJson(const Json& v, bool notify) override { if (v.is_boolean()) SetValue(v.get<bool>(), notify); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    Toggle* toggle = nullptr;
    VisualElement* content = nullptr;

private:
    bool value_ = true;
};

class Scroller : public VisualElement {
public:
    const char* TypeName() const override { return "Scroller"; }
    explicit Scroller(bool vertical);
    bool vertical = true;
    float value = 0, highValue = 0, viewSize = 1;   // offset, maximum offset, visible fraction (0..1]
    std::function<void(float)> valueChanged;
    void Sync();
    VisualElement* dragger = nullptr;

protected:
    void HandleEvent(Event& e) override;

private:
    bool dragging_ = false;
    float grab_ = 0;
};

class ScrollView : public VisualElement {
public:
    enum Mode { Vertical, Horizontal, VerticalAndHorizontal };
    enum Visibility { Auto, AlwaysVisible, Hidden };
    const char* TypeName() const override { return "ScrollView"; }
    explicit ScrollView(Mode m = Vertical);
    VisualElement* ContentContainer() override { return content; }
    void SetMode(Mode m);
    Vec2 ScrollOffset() const { return offset_; }
    void SetScrollOffset(Vec2 o);
    void ScrollTo(VisualElement* child);
    Vec2 MaxOffset() const;
    std::function<void(Vec2)> onScroll;
    Visibility verticalVisibility = Auto, horizontalVisibility = Auto;
    float wheelStep = 18;
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    VisualElement *viewport = nullptr, *content = nullptr;
    Scroller *verticalScroller = nullptr, *horizontalScroller = nullptr;
    Mode mode = Vertical;

protected:
    void HandleEvent(Event& e) override;

private:
    void UpdateScrollers();
    Vec2 offset_{0, 0};
};

// Virtualised list: only the visible rows exist; rows are recycled through makeItem / bindItem.
class ListView : public VisualElement {
public:
    enum Selection { None, Single, Multiple };
    const char* TypeName() const override { return "ListView"; }
    ListView();
    int itemCount = 0;
    float fixedItemHeight = 22;
    Selection selectionType = Single;
    bool showAlternatingRowBackgrounds = false;
    std::function<std::unique_ptr<VisualElement>()> makeItem;
    std::function<void(VisualElement*, int)> bindItem;
    std::function<void(VisualElement*, int)> unbindItem;
    std::function<void(const std::vector<int>&)> onSelectionChanged;
    std::function<void(const std::vector<int>&)> onItemsChosen;   // double click / Enter
    void SetItemCount(int n);
    void RefreshItems();             // rebinds visible rows
    void Rebuild();                  // recreates rows
    void ScrollToItem(int index);
    const std::vector<int>& SelectedIndices() const { return selection_; }
    int SelectedIndex() const { return selection_.empty() ? -1 : selection_.front(); }
    void SetSelection(const std::vector<int>& indices, bool notify = true);
    void ClearSelection() { SetSelection({}); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    ScrollView* scrollView = nullptr;

protected:
    void HandleEvent(Event& e) override;

private:
    void UpdateRows();
    struct Row { VisualElement* wrapper; int index; };
    std::vector<Row> rows_;
    std::vector<int> selection_;
    int anchor_ = -1;
};

// Virtualised tree: items are ids (uint64, 0 is the invisible root) produced by `children`; rows are recycled
// like ListView rows. Arrows / Left / Right expand and collapse; selection is by id.
class TreeView : public VisualElement {
public:
    const char* TypeName() const override { return "TreeView"; }
    TreeView();
    struct Row { uint64_t id; int depth; bool hasChildren; };
    std::function<std::vector<uint64_t>(uint64_t parent)> children;
    std::function<uint64_t(uint64_t id)> parentOf;          // optional: ExpandTo / Left key to parent
    std::function<std::unique_ptr<VisualElement>()> makeItem;
    std::function<void(VisualElement* content, uint64_t id, int depth)> bindItem;
    std::function<void(const std::vector<uint64_t>&)> onSelectionChanged;
    std::function<void(const std::vector<uint64_t>&)> onItemsChosen;   // double click / Enter
    bool expandedByDefault = true;
    float indent = 14;
    void SetItemHeight(float h);
    void SetSelectionType(ListView::Selection s) { list->selectionType = s; }
    void Rebuild();                  // re-reads the tree
    void RefreshItems() { list->RefreshItems(); }
    bool IsExpanded(uint64_t id) const;
    void SetExpanded(uint64_t id, bool open);
    void ExpandTo(uint64_t id);      // expands the ancestors (needs parentOf)
    std::vector<uint64_t> SelectedIds() const;
    void SetSelectedIds(const std::vector<uint64_t>& ids, bool notify = false);
    void ScrollToId(uint64_t id);
    const std::vector<Row>& Rows() const { return rows_; }
    ListView* list = nullptr;

private:
    void Flatten(uint64_t parent, int depth);
    std::vector<Row> rows_;
    std::vector<uint64_t> toggled_;  // ids whose open state differs from expandedByDefault
    bool syncing_ = false;
};

// A popup list in the panel overlay (dropdowns, context menus).
// Items with children open a submenu on hover (or Right / Enter); `shortcut` is shown right-aligned. Keyboard:
// Up / Down move, Right / Enter open or choose, Left closes a submenu, Escape closes the menu.
struct MenuItem {
    std::string text;
    std::function<void()> action;
    bool enabled = true, checked = false, separator = false;
    std::string shortcut;
    std::vector<MenuItem> children;
};
VisualElement* ShowMenu(Panel& panel, Vec2 position, const std::vector<MenuItem>& items, float minWidth = 0);
// Called when the menu shown by ShowMenu closes (chosen, Escape or a click outside).
void OnMenuClosed(VisualElement* menu, std::function<void()> fn);
void CloseMenus(Panel& panel);

class DropdownField : public BaseField {
public:
    const char* TypeName() const override { return "DropdownField"; }
    DropdownField();
    DropdownField(const std::string& label, std::vector<std::string> choices, int index = 0);
    std::vector<std::string> choices;
    int Index() const { return index_; }
    void SetIndex(int i, bool notify = true);
    std::string Value() const { return index_ >= 0 && index_ < (int)choices.size() ? choices[(size_t)index_] : std::string(); }
    Json GetValueJson() const override { return Value(); }
    void SetValueJson(const Json& v, bool notify) override;
    bool SetAttribute(const std::string& attr, const std::string& value) override;
    Label* textElement = nullptr;

protected:
    void HandleEvent(Event& e) override;

private:
    int index_ = -1;
};

class RadioButtonGroup : public BaseField {
public:
    const char* TypeName() const override { return "RadioButtonGroup"; }
    RadioButtonGroup();
    void SetChoices(const std::vector<std::string>& c);
    int Value() const { return value_; }
    void SetValue(int v, bool notify = true);
    Json GetValueJson() const override { return value_; }
    void SetValueJson(const Json& v, bool notify) override { if (v.is_number()) SetValue(v.get<int>(), notify); }
    bool SetAttribute(const std::string& attr, const std::string& value) override;

private:
    std::vector<VisualElement*> buttons_;
    int value_ = -1;
};

// Vector2Field / Vector3Field / Vector4Field: a row of FloatFields; the value is a JSON array.
class VectorField : public BaseField {
public:
    const char* TypeName() const override { return count == 2 ? "Vector2Field" : count == 3 ? "Vector3Field" : "Vector4Field"; }
    explicit VectorField(int components = 3);
    int count = 3;
    Json GetValueJson() const override;
    void SetValueJson(const Json& v, bool notify) override;
    std::vector<FloatField*> fields;
};

class ColorField : public BaseField {
public:
    const char* TypeName() const override { return "ColorField"; }
    ColorField();
    Color Value() const { return value_; }
    void SetValue(Color c, bool notify = true);
    bool showAlpha = true;
    Json GetValueJson() const override { return Json::array({value_.r, value_.g, value_.b, value_.a}); }
    void SetValueJson(const Json& v, bool notify) override;
    VisualElement* swatch = nullptr;

protected:
    void HandleEvent(Event& e) override;

private:
    Color value_{1, 1, 1, 1};
};

class Tab : public VisualElement {
public:
    const char* TypeName() const override { return "Tab"; }
    Tab();
    explicit Tab(const std::string& label) : Tab() { this->label = label; }
    std::string label;
    bool SetAttribute(const std::string& attr, const std::string& value) override;
};

class TabView : public VisualElement {
public:
    const char* TypeName() const override { return "TabView"; }
    TabView();
    VisualElement* ContentContainer() override { return content; }
    Tab* AddTab(const std::string& label);
    int SelectedIndex() const { return selected_; }
    void Select(int index);
    void RefreshHeaders();
    std::function<void(int)> onTabChanged;
    VisualElement *header = nullptr, *content = nullptr;

protected:
    void OnAttach() override { RefreshHeaders(); }

private:
    int selected_ = 0;
};

// A region drawn by immediate-mode code of the host (the editor's ImGui), like Unity's IMGUIContainer. The host runs
// onGUI inside the element's rectangle after painting the panel and reports the content height back.
class IMGUIContainer : public VisualElement {
public:
    const char* TypeName() const override { return "IMGUIContainer"; }
    IMGUIContainer() { AddClass("unity-imgui-container"); }
    explicit IMGUIContainer(std::function<void()> gui) : IMGUIContainer() { onGUI = std::move(gui); }
    std::function<void()> onGUI;
    bool autoHeight = true;          // the element's height follows the drawn content
    float contentHeight = 0;
};

void RegisterBuiltinElements();

}  // namespace prism::uitk
