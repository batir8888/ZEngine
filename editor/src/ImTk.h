// Prism Engine editor — immediate-mode GUI on UI Toolkit.
//
// Two front ends share one engine: the GuiOp backend of C# GUILayout/EditorGUILayout (EditorScripting.cpp) and the
// `ui::` functions below, which have the signatures of the ImGui calls used by the editor's inspectors. Inside a
// toolkit pass (ui::Pass, or an ImmediateGui container) the calls build UI Toolkit elements; outside one they are
// plain ImGui calls, so the same code serves the UI Toolkit editor and the IMGUI fallback.
//
// A pass walks the containers in call order and reuses the element at the same position when its kind and key
// (label, choices) match; the rest of a container is rebuilt. User edits are kept on the element and reported by
// the next pass (the call returns true and writes the value), as an IMGUI control does on the frame of the edit.
#pragma once

#include <imgui.h>

#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "UITKForm.h"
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
    bool lines = false;                  // ImGui layout: items go into rows ("lines"), SameLine keeps the row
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
// Runs `gui` (ui:: calls) as a toolkit pass building into `into`.
void Pass(uitk::VisualElement* into, const std::function<void()>& gui);
// An ImmediateGui element whose content is `gui` (ui:: calls), rebuilt every frame.
uitk::VisualElement* AddImmediate(uitk::VisualElement* parent, std::function<void()> gui);

// ---- the ImGui calls (same signatures as ImGui's)
void Text(const char* fmt, ...);
void TextDisabled(const char* fmt, ...);
void TextColored(const ImVec4& col, const char* fmt, ...);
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
void Dummy(const ImVec2& size);
bool Button(const char* label, const ImVec2& size = ImVec2(0, 0));
bool SmallButton(const char* label);
bool Checkbox(const char* label, bool* v);
// A checkbox with its text on the right (ImGui's layout) also in a toolkit pass.
bool CheckboxRight(const char* label, bool* v);
bool Combo(const char* label, int* current, const char* const items[], int count, int popupMaxHeight = -1);
bool BeginCombo(const char* label, const char* preview, ImGuiComboFlags flags = 0);
void EndCombo();
bool Selectable(const char* label, bool selected = false, ImGuiSelectableFlags flags = 0, const ImVec2& size = ImVec2(0, 0));
void CloseCurrentPopup();
bool DragFloat(const char* label, float* v, float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", ImGuiSliderFlags flags = 0);
bool DragFloat2(const char* label, float v[2], float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", ImGuiSliderFlags flags = 0);
bool DragFloat3(const char* label, float v[3], float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", ImGuiSliderFlags flags = 0);
bool DragFloat4(const char* label, float v[4], float speed = 1.0f, float min = 0.0f, float max = 0.0f, const char* format = "%.3f", ImGuiSliderFlags flags = 0);
bool DragInt(const char* label, int* v, float speed = 1.0f, int min = 0, int max = 0, const char* format = "%d", ImGuiSliderFlags flags = 0);
bool SliderFloat(const char* label, float* v, float min, float max, const char* format = "%.3f", ImGuiSliderFlags flags = 0);
bool SliderInt(const char* label, int* v, int min, int max, const char* format = "%d", ImGuiSliderFlags flags = 0);
bool InputInt(const char* label, int* v, int step = 1, int stepFast = 100, ImGuiInputTextFlags flags = 0);
bool InputInt2(const char* label, int v[2], ImGuiInputTextFlags flags = 0);
bool InputFloat(const char* label, float* v, float step = 0, float stepFast = 0, const char* format = "%.3f", ImGuiInputTextFlags flags = 0);
bool InputText(const char* label, char* buf, size_t size, ImGuiInputTextFlags flags = 0);
bool InputTextWithHint(const char* label, const char* hint, char* buf, size_t size, ImGuiInputTextFlags flags = 0);
bool InputString(const char* label, std::string& s, int lines = 0);   // EditorUtil's InputString
void BeginField(const char* label, float labelWidth = 150.0f);         // EditorUtil's BeginField
bool ColorEdit3(const char* label, float col[3], ImGuiColorEditFlags flags = 0);
bool ColorEdit4(const char* label, float col[4], ImGuiColorEditFlags flags = 0);
bool ColorButton(const char* id, const ImVec4& col, ImGuiColorEditFlags flags = 0, const ImVec2& size = ImVec2(0, 0));
bool CollapsingHeader(const char* label, ImGuiTreeNodeFlags flags = 0);
bool TreeNodeEx(const char* label, ImGuiTreeNodeFlags flags = 0);
bool TreeNodeEx(const char* id, ImGuiTreeNodeFlags flags, const char* fmt, ...);
bool TreeNode(const char* label);
void TreePop();
bool BeginTabBar(const char* id, ImGuiTabBarFlags flags = 0);
void EndTabBar();
bool BeginTabItem(const char* label, bool* open = nullptr, ImGuiTabItemFlags flags = 0);
void EndTabItem();
bool BeginTable(const char* id, int columns, ImGuiTableFlags flags = 0, const ImVec2& outerSize = ImVec2(0, 0), float innerWidth = 0.0f);
void TableSetupColumn(const char* label, ImGuiTableColumnFlags flags = 0, float initWidth = 0.0f, ImGuiID userId = 0);
void TableHeadersRow();
void TableNextRow(ImGuiTableRowFlags flags = 0, float minHeight = 0.0f);
bool TableNextColumn();
void EndTable();
void BeginGroup();
void EndGroup();
void BeginDisabled(bool disabled = true);
void EndDisabled();
void SetNextItemWidth(float w);
bool IsItemHovered(ImGuiHoveredFlags flags = 0);
bool IsItemClicked(ImGuiMouseButton button = 0);
void SetTooltip(const char* fmt, ...);
ImVec2 GetContentRegionAvail();
bool BeginDragDropTarget();
const ImGuiPayload* AcceptDragDropPayload(const char* type, ImGuiDragDropFlags flags = 0);
void EndDragDropTarget();
void Image(ImTextureID tex, const ImVec2& size, const ImVec2& uv0 = ImVec2(0, 0), const ImVec2& uv1 = ImVec2(1, 1));
// An image that can be dragged (orbiting previews): returns the drag movement of this frame.
ImVec2 DragImage(const char* id, ImTextureID tex, const ImVec2& size);
// Custom drawing: `draw` paints into the item's rectangle (local coordinates) with the toolkit Painter, or into
// the ImGui window draw list outside a toolkit pass (screen coordinates of the item's top-left are `origin`).
struct Drawing {
    virtual ~Drawing() = default;
    ImVec2 origin{0, 0};
    virtual void Rect(ImVec2 a, ImVec2 b, ImU32 col, float rounding = 0, bool filled = true, float thickness = 1) = 0;
    virtual void Line(ImVec2 a, ImVec2 b, ImU32 col, float thickness = 1) = 0;
    virtual void Text(ImVec2 p, ImU32 col, const std::string& text) = 0;
    virtual void Image(ImTextureID tex, ImVec2 a, ImVec2 b, ImVec2 uv0, ImVec2 uv1, ImU32 tint) = 0;
};
void Draw(const char* id, const ImVec2& size, const std::function<void(Drawing&)>& draw, bool* clicked = nullptr);
// A layer / flags mask chooser: a button opening a menu of checkable names (bit i: names[i], empty names skipped).
bool MaskField(const char* label, int& mask, const std::vector<std::string>& names, const std::string& preview);
// An object picker (ObjectField in a toolkit pass): `choices` lists (label, value); returns true when `value` changed.
bool ObjectPicker(const char* label, Json& value, const std::function<std::vector<std::pair<std::string, Json>>()>& choices,
                  const std::function<std::string(const Json&)>& describe, const std::function<Json(const Json&)>& acceptDrop);

}  // namespace ui
}  // namespace prism::editor
