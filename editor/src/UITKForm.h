// Prism Engine editor — building blocks for editor windows made with UI Toolkit: a form builder whose fields are
// bound two-way to editor state (polled every frame, user edits written back), toolbars, sections, rows, blocks
// rebuilt when their data changes, and a window wrapper that owns the hosted panel.
#pragma once

#include <climits>
#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "prism/UIToolkitControls.h"

namespace prism {
class Renderer;
}

namespace prism::editor {

class UIToolkitHost;

class UITKForm {
public:
    explicit UITKForm(uitk::VisualElement* root);
    uitk::VisualElement* Root() const { return root_; }
    uitk::VisualElement* Current() const { return stack_.back(); }
    uitk::VisualElement* Last() const { return last_; }
    template <class T, class... A> T* Add(A&&... a) {
        T* e = Current()->AddNew<T>(std::forward<A>(a)...);
        last_ = e;
        return e;
    }

    // Structure: Begin* pushes a container that receives the following elements until End().
    uitk::Foldout* BeginSection(const std::string& title, bool open = true);
    uitk::VisualElement* BeginRow(const std::string& cls = "");
    uitk::VisualElement* BeginToolbar();
    uitk::VisualElement* BeginBox(const std::string& cls);
    uitk::ScrollView* BeginScroll(const std::string& cls = "");
    void End();
    void Push(uitk::VisualElement* e) { stack_.push_back(e); }

    // Text and decorations.
    uitk::Label* Text(const std::string& text, const std::string& cls = "");
    uitk::Label* Note(const std::string& text) { return Text(text, "ed-note"); }
    uitk::Label* Header(const std::string& text) { return Text(text, "ed-header"); }
    uitk::Label* Dyn(std::function<std::string()> text, const std::string& cls = "");   // text refreshed every frame
    uitk::Label* Info(const std::string& label, std::function<std::string()> value);    // read-only "label  value" row
    uitk::HelpBox* Help(const std::string& text, int type = 1);                          // 1 info, 2 warning, 3 error
    uitk::Button* Btn(const std::string& text, std::function<void()> click, const std::string& cls = "");
    uitk::Toggle* ToolToggle(const std::string& text, std::function<bool()> get, std::function<void(bool)> set);
    uitk::VisualElement* Space(float px = 6);
    uitk::VisualElement* Flex();     // flexible spacer inside rows and toolbars
    uitk::IMGUIContainer* Imgui(std::function<void()> gui);
    void Tip(const std::string& tooltip) { if (last_) last_->tooltip = tooltip; }

    // Bound fields: `get` is polled every frame (not while the control is being edited); `set` receives edits.
    uitk::Toggle* Bool(const std::string& label, std::function<bool()> get, std::function<void(bool)> set);
    uitk::Toggle* Bool(const std::string& label, bool& v, std::function<void()> changed = {});
    uitk::NumericField* Number(const std::string& label, bool integer, std::function<double()> get, std::function<void(double)> set);
    uitk::NumericField* Float(const std::string& label, float& v, std::function<void()> changed = {}, float lo = -1e30f, float hi = 1e30f);
    uitk::NumericField* Int(const std::string& label, int& v, std::function<void()> changed = {}, int lo = INT_MIN, int hi = INT_MAX);
    uitk::Slider* Range(const std::string& label, float lo, float hi, std::function<float()> get, std::function<void(float)> set, bool integer = false);
    uitk::Slider* Range(const std::string& label, float& v, float lo, float hi, std::function<void()> changed = {});
    uitk::Slider* RangeInt(const std::string& label, int& v, int lo, int hi, std::function<void()> changed = {});
    uitk::DropdownField* Choice(const std::string& label, std::function<std::vector<std::string>()> choices, std::function<int()> get,
                                std::function<void(int)> set);
    uitk::DropdownField* Choice(const std::string& label, std::vector<std::string> choices, int& v, std::function<void()> changed = {});
    uitk::TextField* TextIn(const std::string& label, std::function<std::string()> get, std::function<void(const std::string&)> set,
                            bool delayed = true);
    uitk::TextField* TextIn(const std::string& label, std::string& v, std::function<void()> changed = {}, bool delayed = true);
    uitk::VectorField* Vector(const std::string& label, int n, float* v, std::function<void()> changed = {});
    uitk::ColorField* ColorIn(const std::string& label, float* rgba, bool alpha, std::function<void()> changed = {});
    // The same bound to an accessor, for data that may be replaced (the open scene, settings objects).
    using Changed = std::function<void()>;
    uitk::Toggle* BoolAt(const std::string& label, std::function<bool&()> r, Changed changed = {});
    uitk::NumericField* FloatAt(const std::string& label, std::function<float&()> r, Changed changed = {}, float lo = -1e30f, float hi = 1e30f);
    uitk::NumericField* IntAt(const std::string& label, std::function<int&()> r, Changed changed = {}, int lo = INT_MIN, int hi = INT_MAX);
    uitk::Slider* RangeAt(const std::string& label, std::function<float&()> r, float lo, float hi, Changed changed = {});
    uitk::Slider* RangeIntAt(const std::string& label, std::function<int&()> r, int lo, int hi, Changed changed = {});
    uitk::DropdownField* ChoiceAt(const std::string& label, std::vector<std::string> choices, std::function<int&()> r, Changed changed = {});
    uitk::TextField* TextAt(const std::string& label, std::function<std::string&()> r, Changed changed = {}, bool delayed = true);
    uitk::VectorField* VectorAt(const std::string& label, int n, std::function<float*()> r, Changed changed = {});
    uitk::ColorField* ColorAt(const std::string& label, std::function<float*()> r, bool alpha, Changed changed = {});
    uitk::ProgressBar* Progress(std::function<float()> value01, std::function<std::string()> title);

    // Virtualised list of count() rows: makeRow builds a recycled row, bindRow fills it for item i (visible rows are
    // rebound every frame, so they follow the data). Handlers inside a row get its item with RowIndex(element).
    uitk::ListView* List(std::function<int()> count, std::function<std::unique_ptr<uitk::VisualElement>()> makeRow,
                         std::function<void(uitk::VisualElement*, int)> bindRow, const std::string& cls = "ed-list");
    static int RowIndex(uitk::VisualElement* e);

    // Conditions evaluated every frame.
    void ShowIf(uitk::VisualElement* e, std::function<bool()> pred);
    void EnableIf(uitk::VisualElement* e, std::function<bool()> pred);
    // A block rebuilt whenever key() changes (variable-length lists, data-dependent layouts). Capture by value.
    uitk::VisualElement* Rebuilding(std::function<std::string()> key, std::function<void(UITKForm&)> build, const std::string& cls = "");
    void OnSync(std::function<void()> fn) { syncers_.push_back(std::move(fn)); }

    // Pulls values into controls, applies conditions and rebuilds blocks. Call once per frame before drawing.
    void Sync();
    // True while `e` (or something inside it) has keyboard focus or the pointer capture.
    static bool Editing(uitk::VisualElement* e);

private:
    uitk::VisualElement* root_;
    std::vector<uitk::VisualElement*> stack_;
    uitk::VisualElement* last_ = nullptr;
    std::vector<std::function<void()>> syncers_;
    struct Block {
        uitk::VisualElement* container;
        std::function<std::string()> key;
        std::function<void(UITKForm&)> build;
        std::string last;
        bool built = false;
        std::unique_ptr<UITKForm> form;
    };
    std::vector<std::unique_ptr<Block>> blocks_;
};

// Object reference field: shows the referenced asset / object, opens a searchable picker, accepts drag & drop.
class ObjectField : public uitk::BaseField {
public:
    const char* TypeName() const override { return "ObjectField"; }
    ObjectField() {
        AddClass("prism-object-field");
        inputElement->AddClass("prism-object-field__input");
        valueLabel = static_cast<uitk::Label*>(inputElement->HierarchyAdd(std::make_unique<uitk::Label>()));
        valueLabel->AddClass("prism-object-field__value");
        picker = inputElement->HierarchyAdd(std::make_unique<uitk::VisualElement>());
        picker->AddClass("prism-object-field__picker");
        picker->tooltip = "Select";
        picker->generateVisualContent = [](uitk::Painter& p, const uitk::Rect& r) {
            float c = std::min(r.w, r.h) * 0.22f, rad[4] = {c, c, c, c};
            p.FillRect({r.w * 0.5f - c, r.h * 0.5f - c, c * 2, c * 2}, {0.75f, 0.75f, 0.8f, 1}, rad);
        };
        Refresh();
    }
    std::function<std::vector<std::pair<std::string, Json>>()> choices;   // (label, value)
    std::function<std::string(const Json&)> describe;
    std::function<Json(const Json&)> acceptDrop;   // payload -> value, null when the payload does not fit
    std::function<void(const Json&)> ping;
    Json GetValueJson() const override { return value_; }
    void SetValueJson(const Json& v, bool notify) override {
        if (v == value_) return;
        Json prev = value_;
        value_ = v;
        Refresh();
        if (notify) SendChange(prev, v);
    }
    void Refresh() {
        std::string d = describe ? describe(value_) : value_.dump();
        bool none = d.empty();
        valueLabel->SetText(none ? "None" : d);
        valueLabel->EnableClass("prism-object-field__value--none", none);
    }
    uitk::Label* valueLabel = nullptr;
    uitk::VisualElement* picker = nullptr;

protected:
    void HandleEvent(uitk::Event& e) override;

private:
    Json value_;
};

// Searchable list popup in the panel overlay (the object picker).
void ShowSearchPopup(uitk::Panel& panel, Vec2 pos, float width, std::vector<std::pair<std::string, Json>> items,
                     std::function<void(const Json&)> pick);

// Style sheet shared by form-based editor windows (ed-* classes).
std::shared_ptr<uitk::StyleSheet> FormSheet();

// An editor window drawn with a toolkit panel: built on first use, then synced and drawn every frame inside the
// current ImGui window.
class UITKWindow {
public:
    // height > 0: a strip of that height (toolbars) instead of all the available space.
    void Draw(Renderer& renderer, const char* name, const std::function<void(UITKForm&)>& build, const char* uss = nullptr, float height = 0, float width = 0);
    UIToolkitHost* Host() { return host_.get(); }
    UITKForm* Form() { return form_.get(); }
    void Reset();

private:
    std::unique_ptr<UIToolkitHost> host_;
    std::unique_ptr<UITKForm> form_;
};

}  // namespace prism::editor
