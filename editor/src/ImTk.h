// Prism Engine editor — immediate-mode GUI on UI Toolkit.
//
// Two front ends share one engine: the GuiOp backend of C# GUILayout/EditorGUILayout (EditorScripting.cpp) and the
// `ui::` functions below, which have the signatures of the immediate-mode calls used by the editor's inspectors.
// Inside a toolkit pass (ui::Pass, or an ImmediateGui container) the calls build UI Toolkit elements; outside one
// they do nothing.
//
// A pass walks the containers in call order and reuses the element at the same position when its kind and key
// (label, choices) match; the rest of a container is rebuilt. User edits are kept on the element and reported by
// the next pass (the call returns true and writes the value), as an IMGUI control does on the frame of the edit.
#pragma once


#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "UITKForm.h"
#include "Gui.h"
#include "prism/UIToolkitControls.h"

namespace prism::editor {

// Op codes mirror PrismEngine.GuiOp (managed/PrismEngine/EditorApi/Gui.cs).
enum GuiOp {
    OpLabel = 0, OpButton = 1, OpToggle = 2, OpFloatField = 3, OpIntField = 4, OpSlider = 5, OpIntSlider = 6,
    OpTextField = 7, OpTextArea = 8, OpVector = 9, OpColor = 10, OpFoldout = 11, OpHelpBox = 12, OpPopup = 13,
    OpSpace = 14, OpSeparator = 15, OpBeginHorizontal = 16, OpEndHorizontal = 17, OpBeginScroll = 18, OpEndScroll = 19,
    OpBeginDisabled = 20, OpEndDisabled = 21, OpIndent = 22, OpLabelField = 23, OpWindowInfo = 25, OpProgressBar = 26,
    OpObjectField = 27, OpNextWidth = 28, OpBeginVertical = 29, OpEndVertical = 30, OpToolbar = 31, OpBoldLabel = 32,
    OpLastText = 99,
};

namespace imtk {

struct Frame {
    uitk::VisualElement* parent;
    int next;
    bool horizontal;
    bool lines = false;                  // line layout: items go into rows ("lines"), SameLine keeps the row
    uitk::VisualElement* line = nullptr;
    int lineNext = 0;
};
struct Gui {
    uitk::VisualElement* root = nullptr;
    std::vector<Frame> stack;
    int disabled = 0;
    float indent = 0, nextWidth = -2;    // nextWidth: -2 none, -1 stretch, else pixels
    bool focused = false, hovered = false;
    bool imgui = false;                  // a ui:: pass (lines layout)
    bool sameLine = false;
    uitk::VisualElement* last = nullptr; // the last item (IsItemHovered, SetTooltip, drag & drop targets)
    std::string fieldLabel;              // BeginField: label of the next field
};

extern Gui* g_tk;                        // set: calls build toolkit elements
extern uitk::VisualElement* g_into;      // set: GUI passes started now build into this container (script GUI)

void Begin(Gui& t, uitk::VisualElement* root, bool imguiLayout);
void End(Gui& t);
// Pushes a container element as the target of the next items (popped with Pop()).
void Push(uitk::VisualElement* container, bool lines, bool horizontal = false);
void Pop();
// The element at the current position of the open container (reused when kind and key match, else made).
uitk::VisualElement* Take(int op, const std::string& key, const std::function<std::unique_ptr<uitk::VisualElement>()>& make);
template <class T>
T* Take(int op, const std::string& key, const std::function<std::unique_ptr<T>()>& make) {
    return static_cast<T*>(Take(op, key, std::function<std::unique_ptr<uitk::VisualElement>()>([&make] { return std::unique_ptr<uitk::VisualElement>(make().release()); })));
}
bool Changed(uitk::VisualElement* e);    // a user edit since the last pass (cleared when reported)
void Watch(uitk::VisualElement* e);      // records Change events of the element
// One GuiOp of the GUILayout backend.
int Call(int op, const std::string& label, bool labelRight, const char* text, const float* in, int count, float* out);
std::string& LastText();
std::shared_ptr<uitk::StyleSheet> Sheet();
std::vector<std::string> SplitLines(const char* s);

}  // namespace imtk

// A container filled by immediate-mode code every frame, before its panel is laid out (see UIToolkitHost).
class ImmediateGui;

namespace ui {

bool Active();   // inside a toolkit pass

// Flags of the calls below.
enum : int { kDefaultOpen = 1, kNoTreePush = 2 };
// A dropped payload (AcceptDragDropPayload).
struct Payload {
    const void* Data = nullptr;
    int DataSize = 0;
    char DataType[33] = {};
    bool Delivery = false;
};
// Runs `gui` (ui:: calls) as a toolkit pass building into `into`.
void Pass(uitk::VisualElement* into, const std::function<void()>& gui);
// An ImmediateGui element whose content is `gui` (ui:: calls), rebuilt every frame.
uitk::VisualElement* AddImmediate(uitk::VisualElement* parent, std::function<void()> gui);

// ---- the immediate-mode calls (Dear ImGui-style signatures)
void Text(const char* fmt, ...);
void TextDisabled(const char* fmt, ...);
void TextColored(const Vec4& col, const char* fmt, ...);
void TextWrapped(const char* fmt, ...);
void TextUnformatted(const char* text, const char* end = nullptr);
void BulletText(const char* fmt, ...);
void SeparatorText(const char* label);
void Separator();
void Spacing();
void NewLine();
void SameLine(float offsetFromStartX = 0.0f, float spacing = -1.0f);
void Indent(float w = 0.0f);
void Unindent(float w = 0.0f);
void AlignTextToFramePadding();
void Dummy(const Vec2& size);
bool Button(const char* label, const Vec2& size = Vec2(0, 0));
bool SmallButton(const char* label);
bool Checkbox(const char* label, bool* v);
// A checkbox with its text on the right.
bool CheckboxRight(const char* label, bool* v);
bool Combo(const char* label, int* current, const char* const items[], int count, int popupMaxHeight = -1);
bool BeginCombo(const char* label, const char* preview, int flags = 0);
void EndCombo();
bool Selectable(const char* label, bool selected = false, int flags = 0, const Vec2& size = Vec2(0, 0));
void CloseCurrentPopup();
bool DragFloat(const char* label, float* v, float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", int flags = 0);
bool DragFloat2(const char* label, float v[2], float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", int flags = 0);
bool DragFloat3(const char* label, float v[3], float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", int flags = 0);
bool DragFloat4(const char* label, float v[4], float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", int flags = 0);
bool DragInt(const char* label, int* v, float speed = 1.0f, int min = 0, int max = 0, const char* format = "%d", int flags = 0);
bool SliderFloat(const char* label, float* v, float min, float max, const char* format = "%.3f", int flags = 0);
bool SliderInt(const char* label, int* v, int min, int max, const char* format = "%d", int flags = 0);
bool InputInt(const char* label, int* v, int step = 1, int stepFast = 100, int flags = 0);
bool InputInt2(const char* label, int v[2], int flags = 0);
bool InputFloat(const char* label, float* v, float step = 0, float stepFast = 0, const char* format = "%.3f", int flags = 0);
bool InputText(const char* label, char* buf, size_t size, int flags = 0);
bool InputTextWithHint(const char* label, const char* hint, char* buf, size_t size, int flags = 0);
bool InputString(const char* label, std::string& s, int lines = 0);   // EditorUtil's InputString
void BeginField(const char* label, float labelWidth = 150.0f);         // EditorUtil's BeginField
bool ColorEdit3(const char* label, float col[3], int flags = 0);
bool ColorEdit4(const char* label, float col[4], int flags = 0);
bool ColorButton(const char* id, const Vec4& col, int flags = 0, const Vec2& size = Vec2(0, 0));
bool CollapsingHeader(const char* label, int flags = 0);
bool TreeNodeEx(const char* label, int flags = 0);
bool TreeNodeEx(const char* id, int flags, const char* fmt, ...);
bool TreeNode(const char* label);
void TreePop();
bool BeginTabBar(const char* id, int flags = 0);
void EndTabBar();
bool BeginTabItem(const char* label, bool* open = nullptr, int flags = 0);
void EndTabItem();
bool BeginTable(const char* id, int columns, int flags = 0, const Vec2& outerSize = Vec2(0, 0), float innerWidth = 0.0f);
void TableSetupColumn(const char* label, int flags = 0, float initWidth = 0.0f, unsigned userId = 0);
void TableHeadersRow();
void TableNextRow(int flags = 0, float minHeight = 0.0f);
bool TableNextColumn();
void EndTable();
void BeginGroup();
void EndGroup();
void BeginDisabled(bool disabled = true);
void EndDisabled();
void SetNextItemWidth(float w);
bool IsItemHovered(int flags = 0);
bool IsItemClicked(int button = 0);
void SetTooltip(const char* fmt, ...);
Vec2 GetContentRegionAvail();
bool BeginDragDropTarget();
const Payload* AcceptDragDropPayload(const char* type, int flags = 0);
void EndDragDropTarget();
void Image(void* tex, const Vec2& size, const Vec2& uv0 = Vec2(0, 0), const Vec2& uv1 = Vec2(1, 1));
// An image that can be dragged (orbiting previews): returns the drag movement of this frame.
Vec2 DragImage(const char* id, void* tex, const Vec2& size);
// Custom drawing: `draw` paints into the item's rectangle (local coordinates) with the toolkit Painter, or into
// nothing outside a toolkit pass.
struct Drawing {
    virtual ~Drawing() = default;
    Vec2 origin{0, 0};
    virtual void Rect(Vec2 a, Vec2 b, gui::Col32 col, float rounding = 0, bool filled = true, float thickness = 1) = 0;
    virtual void Line(Vec2 a, Vec2 b, gui::Col32 col, float thickness = 1) = 0;
    virtual void Text(Vec2 p, gui::Col32 col, const std::string& text) = 0;
    virtual void Image(void* tex, Vec2 a, Vec2 b, Vec2 uv0, Vec2 uv1, gui::Col32 tint) = 0;
};
void Draw(const char* id, const Vec2& size, const std::function<void(Drawing&)>& draw, bool* clicked = nullptr);
// A layer / flags mask chooser: a button opening a menu of checkable names (bit i: names[i], empty names skipped).
bool MaskField(const char* label, int& mask, const std::vector<std::string>& names, const std::string& preview);
// An object picker (ObjectField in a toolkit pass): `choices` lists (label, value); returns true when `value` changed.
bool ObjectPicker(const char* label, Json& value, const std::function<std::vector<std::pair<std::string, Json>>()>& choices,
                  const std::function<std::string(const Json&)>& describe, const std::function<Json(const Json&)>& acceptDrop);

}  // namespace ui
}  // namespace prism::editor
