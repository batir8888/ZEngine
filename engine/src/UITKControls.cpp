// Prism Engine — UI Toolkit controls.
#include <algorithm>
#include <cmath>

#include "prism/Assets.h"
#include "prism/Font.h"
#include "prism/UIToolkitControls.h"

namespace prism::uitk {

namespace {
std::string Utf8(uint32_t cp) {
    std::string s;
    if (cp < 0x80) s += (char)cp;
    else if (cp < 0x800) { s += (char)(0xC0 | (cp >> 6)); s += (char)(0x80 | (cp & 0x3F)); }
    else if (cp < 0x10000) { s += (char)(0xE0 | (cp >> 12)); s += (char)(0x80 | ((cp >> 6) & 0x3F)); s += (char)(0x80 | (cp & 0x3F)); }
    else { s += (char)(0xF0 | (cp >> 18)); s += (char)(0x80 | ((cp >> 12) & 0x3F)); s += (char)(0x80 | ((cp >> 6) & 0x3F)); s += (char)(0x80 | (cp & 0x3F)); }
    return s;
}
size_t PrevCp(const std::string& s, size_t i) {
    if (i == 0) return 0;
    --i;
    while (i > 0 && ((unsigned char)s[i] & 0xC0) == 0x80) --i;
    return i;
}
size_t NextCp(const std::string& s, size_t i) {
    if (i >= s.size()) return s.size();
    ++i;
    while (i < s.size() && ((unsigned char)s[i] & 0xC0) == 0x80) ++i;
    return i;
}
bool IsSpace(char c) { return c == ' ' || c == '\t' || c == '\n'; }
size_t PrevWord(const std::string& s, size_t i) {
    while (i > 0 && IsSpace(s[i - 1])) --i;
    while (i > 0 && !IsSpace(s[i - 1])) i = PrevCp(s, i);
    return i;
}
size_t NextWord(const std::string& s, size_t i) {
    while (i < s.size() && !IsSpace(s[i])) i = NextCp(s, i);
    while (i < s.size() && IsSpace(s[i])) ++i;
    return i;
}
bool IsIn(const VisualElement* root, const VisualElement* e) { return e && (e == root || root->IsAncestorOf(e)); }
float Scale(const VisualElement* e) { return e->GetPanel() ? e->GetPanel()->TextScale() : 1.0f; }
bool ParseBool(const std::string& v) { return v == "true" || v == "True" || v == "1"; }
std::vector<std::string> SplitList(const std::string& v) {
    std::vector<std::string> out;
    size_t i = 0;
    while (i <= v.size()) {
        size_t e = v.find(',', i);
        std::string s = v.substr(i, e == std::string::npos ? std::string::npos : e - i);
        size_t a = s.find_first_not_of(' '), b = s.find_last_not_of(' ');
        out.push_back(a == std::string::npos ? std::string() : s.substr(a, b - a + 1));
        if (e == std::string::npos) break;
        i = e + 1;
    }
    return out;
}
void Triangle(Painter& p, Vec2 a, Vec2 b, Vec2 c, Color col) { p.Triangles({a, b, c}, {0, 1, 2}, col); }
}  // namespace

// ------------------------------------------------------------------ Button
Button::Button() {
    AddClass("unity-button");
    focusable = true;
}

void Button::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    if (e.type == EventType::PointerDown && e.button == 0) {
        SetPseudo(kActive, true);
        if (GetPanel()) GetPanel()->CapturePointer(this);
    } else if (e.type == EventType::PointerUp && e.button == 0) {
        SetPseudo(kActive, false);
        if (GetPanel()) GetPanel()->ReleasePointer(this);
    } else if (e.type == EventType::Click) {
        if (clicked) clicked();
        e.StopPropagation();
    } else if (e.type == EventType::KeyDown && (e.key == Key::Enter || e.key == Key::Space) && HasFocus()) {
        if (clicked) clicked();
        e.PreventDefault();
    }
}

// ------------------------------------------------------------------ Image
const Texture* Image::Resolve() const {
    if (texture) return texture;
    if (!source.empty() && GetPanel() && GetPanel()->loadTexture) return GetPanel()->loadTexture(source);
    return nullptr;
}

Vec2 Image::Measure(float width, int widthMode, float height, int heightMode) {
    const Texture* t = Resolve();
    Vec2 s = t ? Vec2{(float)t->width * uv.w, (float)t->height * uv.h} : Vec2{0, 0};
    if (widthMode == 1) s.x = width;
    if (heightMode == 1) s.y = height;
    return s;
}

bool Image::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "source" || attr == "image" || attr == "src") { source = value; MarkDirtyLayout(); return true; }
    if (attr == "scale-mode") { scaleMode = value == "StretchToFill" ? 0 : value == "ScaleAndCrop" ? 1 : 2; return true; }
    return VisualElement::SetAttribute(attr, value);
}

void Image::PaintContent(Painter& p) {
    const Texture* t = Resolve();
    if (!t) return;
    Rect r = ContentRect(), dst = r, u = uv;
    float ar = ((float)t->width * uv.w) / std::max((float)t->height * uv.h, 1.0f), rr = r.w / std::max(r.h, 1e-3f);
    if (scaleMode == 2) {
        if (ar > rr) { float h = r.w / ar; dst = {r.x, r.y + (r.h - h) * 0.5f, r.w, h}; }
        else { float w = r.h * ar; dst = {r.x + (r.w - w) * 0.5f, r.y, w, r.h}; }
    } else if (scaleMode == 1) {
        if (ar > rr) { float k = rr / ar; u = {uv.x + uv.w * (1 - k) * 0.5f, uv.y, uv.w * k, uv.h}; }
        else { float k = ar / rr; u = {uv.x, uv.y + uv.h * (1 - k) * 0.5f, uv.w, uv.h * k}; }
    }
    p.Image(dst, t, u, tint);
}

// ------------------------------------------------------------------ GroupBox / HelpBox
GroupBox::GroupBox() {
    AddClass("unity-group-box");
    title = static_cast<Label*>(HierarchyAdd(std::make_unique<Label>()));
    title->AddClass("unity-group-box__label");
    title->SetStyle("display", "none");
}

void GroupBox::SetText(const std::string& t) {
    title->SetText(t);
    title->SetStyle("display", t.empty() ? "none" : "");
}

bool GroupBox::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "text" || attr == "label") { SetText(value); return true; }
    return VisualElement::SetAttribute(attr, value);
}

HelpBox::HelpBox() {
    AddClass("unity-help-box");
    icon = HierarchyAdd(std::make_unique<VisualElement>());
    icon->AddClass("unity-help-box__icon");
    label = static_cast<Label*>(HierarchyAdd(std::make_unique<Label>()));
    label->AddClass("unity-help-box__label");
    icon->generateVisualContent = [this](Painter& p, const Rect& r) {
        if (type == None) return;
        Color c = type == Error ? Color{0.9f, 0.3f, 0.28f, 1} : type == Warning ? Color{0.95f, 0.75f, 0.2f, 1} : Color{0.45f, 0.7f, 1.0f, 1};
        float rad[4];
        float s = std::min(r.w, r.h);
        for (float& x : rad) x = s * 0.5f;
        p.FillRect({(r.w - s) * 0.5f, (r.h - s) * 0.5f, s, s}, c, rad);
    };
}

void HelpBox::SetType(Type t) {
    type = t;
    icon->SetStyle("display", t == None ? "none" : "");
    RemoveClass("unity-help-box--info");
    RemoveClass("unity-help-box--warning");
    RemoveClass("unity-help-box--error");
    if (t == Info) AddClass("unity-help-box--info");
    if (t == Warning) AddClass("unity-help-box--warning");
    if (t == Error) AddClass("unity-help-box--error");
}

bool HelpBox::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "text") { SetText(value); return true; }
    if (attr == "message-type") { SetType(value == "Info" ? Info : value == "Warning" ? Warning : value == "Error" ? Error : None); return true; }
    return VisualElement::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ BaseField
BaseField::BaseField() {
    AddClass("unity-base-field");
    labelElement = static_cast<Label*>(HierarchyAdd(std::make_unique<Label>()));
    labelElement->AddClass("unity-base-field__label");
    labelElement->SetStyle("display", "none");
    inputElement = HierarchyAdd(std::make_unique<VisualElement>());
    inputElement->AddClass("unity-base-field__input");
}

void BaseField::SetLabel(const std::string& text) {
    labelElement->SetText(text);
    labelElement->SetStyle("display", text.empty() ? "none" : "");
    EnableClass("unity-base-field--no-label", text.empty());
}

bool BaseField::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "label") { SetLabel(value); return true; }
    if (attr == "value") {
        Json j = Json::parse(value, nullptr, false);
        SetValueJson(j.is_discarded() || j.is_object() ? Json(value) : j, false);
        return true;
    }
    return VisualElement::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ Toggle
Toggle::Toggle() {
    AddClass("unity-toggle");
    focusable = true;
    inputElement->AddClass("unity-toggle__input");
    checkmark = inputElement->HierarchyAdd(std::make_unique<VisualElement>());
    checkmark->AddClass("unity-toggle__checkmark");
    checkmark->generateVisualContent = [this](Painter& p, const Rect& r) {
        if (!value_) return;
        Color c = checkmark->Style().color;
        p.BeginPath();
        p.MoveTo({r.w * 0.2f, r.h * 0.52f});
        p.LineTo({r.w * 0.42f, r.h * 0.74f});
        p.LineTo({r.w * 0.8f, r.h * 0.28f});
        p.Stroke(c, std::max(1.5f, r.w * 0.14f));
    };
    textElement = static_cast<Label*>(inputElement->HierarchyAdd(std::make_unique<Label>()));
    textElement->AddClass("unity-toggle__text");
    textElement->SetStyle("display", "none");
}

void Toggle::SetText(const std::string& t) {
    textElement->SetText(t);
    textElement->SetStyle("display", t.empty() ? "none" : "");
}

void Toggle::SetValue(bool v, bool notify) {
    if (v == value_) return;
    bool prev = value_;
    value_ = v;
    SetPseudo(kChecked, v);
    inputElement->SetPseudo(kChecked, v);
    checkmark->SetPseudo(kChecked, v);
    MarkDirtyRepaint();
    if (notify) SendChange(prev, v);
}

bool Toggle::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "text") { SetText(value); return true; }
    if (attr == "value") { SetValue(ParseBool(value), false); return true; }
    return BaseField::SetAttribute(attr, value);
}

void Toggle::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    if (e.type == EventType::Click && IsIn(inputElement, e.target)) { SetValue(!value_); e.StopPropagation(); }
    else if (e.type == EventType::Click && IsIn(labelElement, e.target)) { SetValue(!value_); e.StopPropagation(); }
    else if (e.type == EventType::KeyDown && (e.key == Key::Space || e.key == Key::Enter) && HasFocus()) { SetValue(!value_); e.PreventDefault(); }
}

// ------------------------------------------------------------------ TextInput
TextInput::TextInput() {
    AddClass("unity-text-input");
    AddClass("unity-base-text-field__input");
    focusable = true;
}

void TextInput::OnAttach() {
    blinkTask_ = Schedule([this] { if (HasFocus()) MarkDirtyRepaint(); }, 250, 250);
}

void TextInput::SetText(const std::string& t) {
    if (t == text) return;
    text = t;
    caret = std::min(caret, text.size());
    anchor = std::min(anchor, text.size());
    MarkDirtyLayout();
    MarkDirtyRepaint();
}

std::string TextInput::SelectedText() const {
    size_t a = std::min(caret, anchor), b = std::max(caret, anchor);
    return text.substr(a, b - a);
}

std::string TextInput::Display() const {
    if (!password) return text;
    size_t n = 0;
    for (size_t i = 0; i < text.size(); i = NextCp(text, i)) ++n;
    return std::string(n, '*');
}

size_t TextInput::DisplayToText(size_t d) const {
    if (!password) return d;
    size_t i = 0;
    for (size_t k = 0; k < d && i < text.size(); ++k) i = NextCp(text, i);
    return i;
}

size_t TextInput::TextToDisplay(size_t t) const {
    if (!password) return t;
    size_t n = 0;
    for (size_t i = 0; i < t && i < text.size(); i = NextCp(text, i)) ++n;
    return n;
}

TextLayout TextInput::Layout() const {
    const ComputedStyle& s = Style();
    Rect cr = ContentRect();
    return LayoutText(Display(), s.font, s.fontSize, Scale(this), multiline ? cr.w : 0.0f, multiline, TextAnchor::UpperLeft, 0, s.letterSpacing);
}

Vec2 TextInput::Measure(float width, int widthMode, float height, int heightMode) {
    const ComputedStyle& s = Style();
    std::string d = Display();
    Vec2 m = MeasureText(d.empty() ? std::string(" ") : d, s.font, s.fontSize, Scale(this), multiline && widthMode != 0 ? width : 0.0f,
                         multiline && widthMode != 0);
    if (widthMode == 1) m.x = width;
    else if (widthMode == 2) m.x = std::min(m.x, width);
    if (heightMode == 1) m.y = height;
    return m;
}

size_t TextInput::CaretFromPoint(Vec2 local) const {
    TextLayout t = Layout();
    Rect cr = ContentRect();
    std::string d = Display();
    float x = local.x - cr.x + scrollX_;
    float top = cr.y + (multiline ? 0.0f : std::floor((cr.h - t.lineHeight) * 0.5f));
    int line = t.lineHeight > 0 ? (int)std::floor((local.y - top) / t.lineHeight) : 0;
    line = std::clamp(line, 0, (int)t.lines.size() - 1);
    if (t.lines.empty()) return 0;
    const auto& ln = t.lines[(size_t)line];
    size_t best = ln.begin;
    float bestD = 1e30f;
    for (size_t i = ln.begin; i <= ln.end; i = (i < d.size() ? NextCp(d, i) : i + 1)) {
        float dd = std::fabs(t.caretX[i] - x);
        if (dd < bestD) { bestD = dd; best = i; }
        if (i >= ln.end) break;
    }
    return DisplayToText(best);
}

void TextInput::Edited() {
    if (GetPanel()) lastEdit_ = GetPanel()->Time();
    MarkDirtyLayout();
    MarkDirtyRepaint();
    EnsureCaretVisible();
    if (onTextChanged) onTextChanged();
}

void TextInput::DeleteSelection() {
    if (!HasSelection()) return;
    size_t a = std::min(caret, anchor), b = std::max(caret, anchor);
    text.erase(a, b - a);
    caret = anchor = a;
}

void TextInput::Insert(const std::string& s) {
    if (readOnly) return;
    DeleteSelection();
    std::string add = s;
    if (!multiline) add.erase(std::remove(add.begin(), add.end(), '\n'), add.end());
    if (maxLength >= 0) {
        size_t n = 0;
        for (size_t i = 0; i < text.size(); i = NextCp(text, i)) ++n;
        size_t room = n >= (size_t)maxLength ? 0 : (size_t)maxLength - n, cut = 0, k = 0;
        while (cut < add.size() && k < room) { cut = NextCp(add, cut); ++k; }
        add.resize(cut);
    }
    text.insert(caret, add);
    caret += add.size();
    anchor = caret;
    Edited();
}

void TextInput::EnsureCaretVisible() {
    if (multiline) { scrollX_ = 0; return; }
    TextLayout t = Layout();
    Rect cr = ContentRect();
    size_t d = std::min(TextToDisplay(caret), t.caretX.size() - 1);
    float x = t.caretX[d];
    if (x - scrollX_ > cr.w - 2) scrollX_ = x - cr.w + 2;
    if (x - scrollX_ < 0) scrollX_ = x;
    scrollX_ = std::max(0.0f, std::min(scrollX_, std::max(0.0f, t.width - cr.w + 2)));
}

void TextInput::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    Panel* panel = GetPanel();
    bool shift = (e.modifiers & kShift) != 0, ctrl = (e.modifiers & kCtrl) != 0;
    switch (e.type) {
        case EventType::PointerDown:
            if (e.button != 0) return;
            Focus();
            caret = CaretFromPoint(e.localPosition);
            if (!shift) anchor = caret;
            if (e.clickCount == 2) { anchor = PrevWord(text, caret); caret = NextWord(text, caret); while (caret > anchor && IsSpace(text[caret - 1])) --caret; }
            if (e.clickCount >= 3) SelectAll();
            dragging_ = e.clickCount < 2;
            if (panel) { panel->CapturePointer(this); lastEdit_ = panel->Time(); }
            MarkDirtyRepaint();
            break;
        case EventType::PointerMove:
            if (!dragging_) return;
            caret = CaretFromPoint(e.localPosition);
            EnsureCaretVisible();
            MarkDirtyRepaint();
            break;
        case EventType::PointerUp:
            dragging_ = false;
            if (panel) panel->ReleasePointer(this);
            break;
        case EventType::TextInput:
            if (e.character >= 32 && e.character != 127 && !ctrl) Insert(Utf8(e.character));
            e.StopPropagation();
            break;
        case EventType::FocusOut:
            anchor = caret;
            scrollX_ = 0;
            dragging_ = false;
            if (onCommit) onCommit();
            MarkDirtyRepaint();
            break;
        case EventType::KeyDown: {
            bool handled = true;
            size_t prevCaret = caret;
            auto move = [&](size_t to) { caret = to; if (!shift) anchor = caret; };
            switch (e.key) {
                case Key::Left:
                    if (HasSelection() && !shift) move(std::min(caret, anchor));
                    else move(ctrl ? PrevWord(text, caret) : PrevCp(text, caret));
                    break;
                case Key::Right:
                    if (HasSelection() && !shift) move(std::max(caret, anchor));
                    else move(ctrl ? NextWord(text, caret) : NextCp(text, caret));
                    break;
                case Key::Home: move(multiline ? text.rfind('\n', caret ? caret - 1 : 0) == std::string::npos ? 0 : text.rfind('\n', caret ? caret - 1 : 0) + 1 : 0); if (ctrl) move(0); break;
                case Key::End: { size_t nl = text.find('\n', caret); move(ctrl || !multiline || nl == std::string::npos ? text.size() : nl); break; }
                case Key::Up:
                case Key::Down: {
                    if (!multiline) { handled = false; break; }
                    TextLayout t = Layout();
                    size_t d = TextToDisplay(caret);
                    int line = 0;
                    for (size_t li = 0; li < t.lines.size(); ++li) if (d >= t.lines[li].begin && d <= t.lines[li].end) line = (int)li;
                    int target = line + (e.key == Key::Up ? -1 : 1);
                    if (target < 0) { move(0); break; }
                    if (target >= (int)t.lines.size()) { move(text.size()); break; }
                    Rect cr = ContentRect();
                    move(CaretFromPoint({cr.x + t.caretX[d], cr.y + (target + 0.5f) * t.lineHeight}));
                    break;
                }
                case Key::Backspace:
                    if (readOnly) break;
                    if (!HasSelection()) anchor = ctrl ? PrevWord(text, caret) : PrevCp(text, caret);
                    DeleteSelection();
                    Edited();
                    break;
                case Key::Delete:
                    if (readOnly) break;
                    if (!HasSelection()) anchor = ctrl ? NextWord(text, caret) : NextCp(text, caret);
                    DeleteSelection();
                    Edited();
                    break;
                case Key::Enter:
                    if (multiline && !ctrl) Insert("\n");
                    else if (onCommit) onCommit();
                    break;
                case Key::Escape: Blur(); break;
                case Key::A: if (ctrl) SelectAll(); else handled = false; break;
                case Key::C: if (ctrl && panel && panel->setClipboard && HasSelection() && !password) panel->setClipboard(SelectedText()); else handled = ctrl; break;
                case Key::X:
                    if (ctrl && !readOnly && HasSelection()) {
                        if (panel && panel->setClipboard && !password) panel->setClipboard(SelectedText());
                        DeleteSelection();
                        Edited();
                    } else handled = ctrl;
                    break;
                case Key::V: if (ctrl && panel && panel->getClipboard) Insert(panel->getClipboard()); else handled = ctrl; break;
                case Key::Tab: handled = false; break;
                default: handled = false; break;
            }
            if (handled) {
                e.PreventDefault();
                e.StopPropagation();
                if (prevCaret != caret && panel) lastEdit_ = panel->Time();
                EnsureCaretVisible();
                MarkDirtyRepaint();
            }
            break;
        }
        default: break;
    }
}

void TextInput::PaintContent(Painter& p) {
    const ComputedStyle& s = Style();
    Rect cr = ContentRect();
    TextLayout t = Layout();
    float top = cr.y + (multiline ? 0.0f : std::floor((cr.h - t.lineHeight) * 0.5f));
    Rect savedClip = p.clip;
    Vec2 a = p.transform.Apply({cr.x, cr.y}), b = p.transform.Apply({cr.Right(), cr.Bottom()});
    p.clip = p.clip.Intersect({std::min(a.x, b.x), std::min(a.y, b.y), std::fabs(b.x - a.x), std::fabs(b.y - a.y)});
    bool focused = HasFocus();
    if (text.empty() && !placeholder.empty() && !focused) {
        TextLayout ph = LayoutText(placeholder, s.font, s.fontSize, Scale(this), 0, false, TextAnchor::UpperLeft, 0);
        Color c = s.color;
        c.a *= 0.45f;
        p.Text(ph, {cr.x, top}, c);
    }
    if (focused && HasSelection()) {
        size_t sa = TextToDisplay(std::min(caret, anchor)), sb = TextToDisplay(std::max(caret, anchor));
        for (size_t li = 0; li < t.lines.size(); ++li) {
            const auto& ln = t.lines[li];
            size_t x0 = std::max(sa, ln.begin), x1 = std::min(sb, ln.end);
            if (x0 > x1 || (x0 == x1 && !(sb > ln.end && sa <= ln.end))) continue;
            float px0 = t.caretX[x0] - scrollX_, px1 = t.caretX[x1] - scrollX_ + (sb > ln.end ? 4.0f : 0.0f);
            p.FillRect({cr.x + px0, top + li * t.lineHeight, std::max(1.0f, px1 - px0), t.lineHeight}, {0.25f, 0.5f, 0.95f, 0.45f});
        }
    }
    p.Text(t, {cr.x - scrollX_, top}, s.color);
    if (focused && GetPanel() && std::fmod(GetPanel()->Time() - lastEdit_, 1.0) < 0.55 && !readOnly) {
        size_t d = std::min(TextToDisplay(caret), t.caretX.size() - 1);
        int line = 0;
        for (size_t li = 0; li < t.lines.size(); ++li) if (d >= t.lines[li].begin && d <= t.lines[li].end) { line = (int)li; if (d < t.lines[li].end) break; }
        p.FillRect({cr.x + t.caretX[d] - scrollX_, top + line * t.lineHeight, 1.0f, t.lineHeight}, s.color);
    }
    p.clip = savedClip;
}

// ------------------------------------------------------------------ TextField
TextField::TextField() {
    AddClass("unity-text-field");
    AddClass("unity-base-text-field");
    AddClass("unity-text-field-base");
    delegatesFocus = true;
    inputElement->RemoveFromHierarchy();
    input = static_cast<TextInput*>(HierarchyAdd(std::make_unique<TextInput>()));
    input->AddClass("unity-base-field__input");
    inputElement = input;
    input->onTextChanged = [this] {
        if (isDelayed) return;
        std::string prev = committed_;
        committed_ = input->text;
        if (prev != committed_) SendChange(prev, committed_);
    };
    input->onCommit = [this] {
        if (input->text == committed_) return;
        std::string prev = committed_;
        committed_ = input->text;
        SendChange(prev, committed_);
    };
}

void TextField::SetValue(const std::string& v, bool notify) {
    std::string prev = committed_;
    input->SetText(v);
    committed_ = v;
    if (notify && prev != v) SendChange(prev, v);
}

bool TextField::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "value" || attr == "text") { SetValue(value, false); return true; }
    if (attr == "multiline") { input->multiline = ParseBool(value); EnableClass("unity-text-field--multiline", input->multiline); return true; }
    if (attr == "password") { input->password = ParseBool(value); return true; }
    if (attr == "readonly" || attr == "is-read-only") { input->readOnly = ParseBool(value); return true; }
    if (attr == "max-length") { input->maxLength = std::atoi(value.c_str()); return true; }
    if (attr == "placeholder-text") { input->placeholder = value; return true; }
    if (attr == "is-delayed") { isDelayed = ParseBool(value); return true; }
    return BaseField::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ numeric fields
NumericField::NumericField(bool integer) : isInteger(integer) {
    AddClass(integer ? "unity-integer-field" : "unity-float-field");
    AddClass("unity-base-text-field");
    AddClass("unity-text-field-base");
    delegatesFocus = true;
    labelElement->AddClass("unity-base-field__label--draggable");
    inputElement->RemoveFromHierarchy();
    input = static_cast<TextInput*>(HierarchyAdd(std::make_unique<TextInput>()));
    input->AddClass("unity-base-field__input");
    inputElement = input;
    Sync();
    input->onTextChanged = [this] {
        const std::string& t = input->text;
        if (t.empty() || t == "-" || t == ".") return;
        char* end = nullptr;
        double v = std::strtod(t.c_str(), &end);
        if (end && *end == '\0' && std::isfinite(v)) {
            double prev = value_;
            value_ = isInteger ? std::round(v) : v;
            if (prev != value_) SendChange(isInteger ? Json((long long)prev) : Json(prev), GetValueJson());
        }
    };
    input->onCommit = [this] { Sync(); };
    RegisterCallback(EventType::PointerDown, [this](Event& e) {
        if (e.button != 0 || !IsIn(labelElement, e.target)) return;
        dragging_ = true;
        dragStart_ = value_;
        dragX_ = e.position.x;
        if (GetPanel()) GetPanel()->CapturePointer(this);
        e.StopPropagation();
    });
    RegisterCallback(EventType::PointerMove, [this](Event& e) {
        if (!dragging_) return;
        double speed = isInteger ? 0.25 : std::max(0.01, std::fabs(dragStart_) * 0.01);
        if (e.modifiers & kShift) speed *= 4;
        if (e.modifiers & kAlt) speed *= 0.25;
        SetValue(dragStart_ + (e.position.x - dragX_) * speed);
    });
    RegisterCallback(EventType::PointerUp, [this](Event&) {
        if (!dragging_) return;
        dragging_ = false;
        if (GetPanel()) GetPanel()->ReleasePointer(this);
    });
}

void NumericField::Sync() {
    char b[64];
    if (isInteger) std::snprintf(b, sizeof(b), "%lld", (long long)value_);
    else std::snprintf(b, sizeof(b), format.c_str(), value_);
    input->SetText(b);
}

void NumericField::SetValue(double v, bool notify) {
    if (isInteger) v = std::round(v);
    if (!std::isfinite(v)) return;
    double prev = value_;
    value_ = v;
    if (!input->HasFocus() || dragging_) Sync();
    if (notify && prev != v) SendChange(isInteger ? Json((long long)prev) : Json(prev), GetValueJson());
}

bool NumericField::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "value") { SetValue(std::atof(value.c_str()), false); return true; }
    if (attr == "is-delayed") return true;
    return BaseField::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ Slider
Slider::Slider(bool integer) : wholeNumbers(integer) {
    AddClass(integer ? "unity-slider-int" : "unity-slider");
    AddClass("unity-base-slider");
    AddClass("unity-base-slider--horizontal");
    focusable = true;
    inputElement->AddClass("unity-base-slider__input");
    tracker = inputElement->HierarchyAdd(std::make_unique<VisualElement>());
    tracker->AddClass("unity-base-slider__tracker");
    fill = inputElement->HierarchyAdd(std::make_unique<VisualElement>());
    fill->AddClass("unity-base-slider__fill");
    dragger = inputElement->HierarchyAdd(std::make_unique<VisualElement>());
    dragger->AddClass("unity-base-slider__dragger");
    inputElement->RegisterCallback(EventType::GeometryChanged, [this](Event&) { UpdateDragger(); });
}

void Slider::ShowInputField(bool on) {
    if (on && !inputField) {
        inputField = static_cast<FloatField*>(HierarchyAdd(std::make_unique<FloatField>()));
        inputField->AddClass("unity-base-slider__text-field");
        if (wholeNumbers) inputField->isInteger = true;
        inputField->SetValue(value_, false);
        inputField->RegisterCallback(EventType::Change, [this](Event& e) {
            if (e.target != inputField) return;
            e.StopPropagation();
            SetValue((float)inputField->Value());
        });
    } else if (!on && inputField) {
        inputField->RemoveFromHierarchy();
        inputField = nullptr;
    }
}

void Slider::SetValue(float v, bool notify) {
    float lo = std::min(lowValue, highValue), hi = std::max(lowValue, highValue);
    v = std::clamp(v, lo, hi);
    if (wholeNumbers) v = std::round(v);
    if (v == value_) { UpdateDragger(); return; }
    float prev = value_;
    value_ = v;
    UpdateDragger();
    if (inputField) inputField->SetValue(v, false);
    if (notify) SendChange(wholeNumbers ? Json((int)std::lround(prev)) : Json(prev), GetValueJson());
}

void Slider::UpdateDragger() {
    Rect in = inputElement->Layout();
    float dw = dragger->Layout().w;
    float range = highValue - lowValue;
    float t = range != 0 ? (value_ - lowValue) / range : 0.0f;
    float x = std::clamp(t, 0.0f, 1.0f) * std::max(0.0f, in.w - dw);
    if (dragger->extraTranslate.x != x) {
        dragger->extraTranslate.x = x;
        dragger->MarkDirtyLayout();
    }
    char b[32];
    std::snprintf(b, sizeof(b), "%gpx", x + dw * 0.5f);
    fill->SetStyle("width", b);
    MarkDirtyRepaint();
}

void Slider::SetFromPointer(Vec2 pos) {
    Vec2 l = inputElement->WorldToLocal(pos);
    float w = inputElement->Layout().w, dw = dragger->Layout().w;
    float t = w - dw > 0 ? (l.x - dw * 0.5f) / (w - dw) : 0.0f;
    SetValue(lowValue + std::clamp(t, 0.0f, 1.0f) * (highValue - lowValue));
}

void Slider::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    if (e.type == EventType::PointerDown && e.button == 0 && IsIn(inputElement, e.target)) {
        dragging_ = true;
        if (GetPanel()) GetPanel()->CapturePointer(this);
        SetFromPointer(e.position);
        dragger->SetPseudo(kActive, true);
    } else if (e.type == EventType::PointerMove && dragging_) {
        SetFromPointer(e.position);
    } else if (e.type == EventType::PointerUp && dragging_) {
        dragging_ = false;
        dragger->SetPseudo(kActive, false);
        if (GetPanel()) GetPanel()->ReleasePointer(this);
    } else if (e.type == EventType::KeyDown && HasFocus() && (e.key == Key::Left || e.key == Key::Right)) {
        float step = wholeNumbers ? 1.0f : (highValue - lowValue) / 100.0f;
        SetValue(value_ + (e.key == Key::Right ? step : -step));
        e.PreventDefault();
    }
}

bool Slider::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "low-value") { lowValue = std::strtof(value.c_str(), nullptr); SetValue(value_, false); return true; }
    if (attr == "high-value") { highValue = std::strtof(value.c_str(), nullptr); SetValue(value_, false); return true; }
    if (attr == "page-size") { pageSize = std::strtof(value.c_str(), nullptr); return true; }
    if (attr == "value") { SetValue(std::strtof(value.c_str(), nullptr), false); return true; }
    if (attr == "show-input-field") { ShowInputField(ParseBool(value)); return true; }
    if (attr == "direction") { vertical = value == "Vertical"; return true; }
    return BaseField::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ ProgressBar
ProgressBar::ProgressBar() {
    AddClass("unity-progress-bar");
    VisualElement* container = HierarchyAdd(std::make_unique<VisualElement>());
    container->AddClass("unity-progress-bar__container");
    VisualElement* bg = container->HierarchyAdd(std::make_unique<VisualElement>());
    bg->AddClass("unity-progress-bar__background");
    progress = bg->HierarchyAdd(std::make_unique<VisualElement>());
    progress->AddClass("unity-progress-bar__progress");
    VisualElement* tc = bg->HierarchyAdd(std::make_unique<VisualElement>());
    tc->AddClass("unity-progress-bar__title-container");
    title = static_cast<Label*>(tc->HierarchyAdd(std::make_unique<Label>()));
    title->AddClass("unity-progress-bar__title");
    SetValue(0);
}

void ProgressBar::SetValue(float v) {
    value_ = v;
    float range = highValue - lowValue;
    float t = range != 0 ? std::clamp((v - lowValue) / range, 0.0f, 1.0f) : 0.0f;
    char b[32];
    std::snprintf(b, sizeof(b), "%g%%", t * 100.0f);
    progress->SetStyle("width", b);
}

bool ProgressBar::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "low-value") { lowValue = std::strtof(value.c_str(), nullptr); SetValue(value_); return true; }
    if (attr == "high-value") { highValue = std::strtof(value.c_str(), nullptr); SetValue(value_); return true; }
    if (attr == "value") { SetValue(std::strtof(value.c_str(), nullptr)); return true; }
    if (attr == "title") { SetTitle(value); return true; }
    return VisualElement::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ Foldout
Foldout::Foldout() {
    AddClass("unity-foldout");
    toggle = static_cast<Toggle*>(HierarchyAdd(std::make_unique<Toggle>()));
    toggle->AddClass("unity-foldout__toggle");
    toggle->checkmark->generateVisualContent = [this](Painter& p, const Rect& r) {
        Color c = toggle->checkmark->Style().color;
        float cx = r.w * 0.5f, cy = r.h * 0.5f, s = std::min(r.w, r.h) * 0.3f;
        if (value_) Triangle(p, {cx - s, cy - s * 0.6f}, {cx + s, cy - s * 0.6f}, {cx, cy + s * 0.7f}, c);
        else Triangle(p, {cx - s * 0.6f, cy - s}, {cx + s * 0.7f, cy}, {cx - s * 0.6f, cy + s}, c);
    };
    content = HierarchyAdd(std::make_unique<VisualElement>());
    content->AddClass("unity-foldout__content");
    toggle->SetValue(true, false);
    toggle->RegisterCallback(EventType::Change, [this](Event& e) {
        if (e.target != toggle) return;
        e.StopPropagation();
        SetValue(toggle->Value());
    });
}

void Foldout::SetText(const std::string& t) { toggle->SetText(t); }

void Foldout::SetValue(bool open, bool notify) {
    toggle->SetValue(open, false);
    if (open == value_) return;
    value_ = open;
    content->SetStyle("display", open ? "" : "none");
    SetPseudo(kChecked, open);
    if (notify) SendChange(!open, open);
}

bool Foldout::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "text") { SetText(value); return true; }
    if (attr == "value") { SetValue(ParseBool(value), false); return true; }
    return VisualElement::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ Scroller / ScrollView
Scroller::Scroller(bool v) : vertical(v) {
    AddClass("unity-scroller");
    AddClass(v ? "unity-scroller--vertical" : "unity-scroller--horizontal");
    dragger = HierarchyAdd(std::make_unique<VisualElement>());
    dragger->AddClass("unity-scroller__dragger");
    RegisterCallback(EventType::GeometryChanged, [this](Event&) { Sync(); });
}

void Scroller::Sync() {
    Rect r = Layout();
    float len = vertical ? r.h : r.w;
    float dl = std::max(16.0f, len * std::clamp(viewSize, 0.0f, 1.0f));
    float pos = highValue > 0 ? std::clamp(value / highValue, 0.0f, 1.0f) * std::max(0.0f, len - dl) : 0.0f;
    char b[32];
    std::snprintf(b, sizeof(b), "%gpx", dl);
    dragger->SetStyle(vertical ? "height" : "width", b);
    Vec2 t = vertical ? Vec2{0, pos} : Vec2{pos, 0};
    if (dragger->extraTranslate.x != t.x || dragger->extraTranslate.y != t.y) {
        dragger->extraTranslate = t;
        dragger->MarkDirtyLayout();
    }
}

void Scroller::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    Rect r = Layout();
    float len = vertical ? r.h : r.w;
    float dl = std::max(16.0f, len * std::clamp(viewSize, 0.0f, 1.0f));
    Vec2 l = WorldToLocal(e.position);
    float at = vertical ? l.y : l.x;
    float pos = highValue > 0 ? value / highValue * (len - dl) : 0.0f;
    auto setFrom = [&](float draggerPos) {
        float v = len - dl > 0 ? std::clamp(draggerPos / (len - dl), 0.0f, 1.0f) * highValue : 0.0f;
        if (valueChanged) valueChanged(v);
    };
    if (e.type == EventType::PointerDown && e.button == 0) {
        dragging_ = true;
        grab_ = (at >= pos && at <= pos + dl) ? at - pos : dl * 0.5f;
        if (!(at >= pos && at <= pos + dl)) setFrom(at - grab_);
        if (GetPanel()) GetPanel()->CapturePointer(this);
        dragger->SetPseudo(kActive, true);
        e.StopPropagation();
    } else if (e.type == EventType::PointerMove && dragging_) {
        setFrom(at - grab_);
    } else if (e.type == EventType::PointerUp && dragging_) {
        dragging_ = false;
        dragger->SetPseudo(kActive, false);
        if (GetPanel()) GetPanel()->ReleasePointer(this);
    }
}

ScrollView::ScrollView(Mode m) {
    AddClass("unity-scroll-view");
    VisualElement* row = HierarchyAdd(std::make_unique<VisualElement>());
    row->AddClass("unity-scroll-view__content-and-vertical-scroll-container");
    viewport = row->HierarchyAdd(std::make_unique<VisualElement>());
    viewport->AddClass("unity-scroll-view__content-viewport");
    content = viewport->HierarchyAdd(std::make_unique<VisualElement>());
    content->AddClass("unity-scroll-view__content-container");
    verticalScroller = static_cast<Scroller*>(row->HierarchyAdd(std::make_unique<Scroller>(true)));
    horizontalScroller = static_cast<Scroller*>(HierarchyAdd(std::make_unique<Scroller>(false)));
    verticalScroller->valueChanged = [this](float v) { SetScrollOffset({offset_.x, v}); };
    horizontalScroller->valueChanged = [this](float v) { SetScrollOffset({v, offset_.y}); };
    viewport->RegisterCallback(EventType::GeometryChanged, [this](Event&) { UpdateScrollers(); });
    content->RegisterCallback(EventType::GeometryChanged, [this](Event&) { UpdateScrollers(); });
    SetMode(m);
}

void ScrollView::SetMode(Mode m) {
    mode = m;
    content->EnableClass("unity-scroll-view__content-container--vertical", m == Vertical);
    content->EnableClass("unity-scroll-view__content-container--horizontal", m == Horizontal);
    content->EnableClass("unity-scroll-view__content-container--vertical-horizontal", m == VerticalAndHorizontal);
    EnableClass("unity-scroll-view--vertical", m == Vertical);
    EnableClass("unity-scroll-view--horizontal", m == Horizontal);
    EnableClass("unity-scroll-view--vertical-horizontal", m == VerticalAndHorizontal);
    UpdateScrollers();
}

Vec2 ScrollView::MaxOffset() const {
    Rect v = viewport->Layout(), c = content->Layout();
    return {std::max(0.0f, c.w - v.w), std::max(0.0f, c.h - v.h)};
}

void ScrollView::SetScrollOffset(Vec2 o) {
    Vec2 mx = MaxOffset();
    o.x = mode == Vertical ? 0.0f : std::clamp(o.x, 0.0f, mx.x);
    o.y = mode == Horizontal ? 0.0f : std::clamp(o.y, 0.0f, mx.y);
    bool changed = o.x != offset_.x || o.y != offset_.y;
    offset_ = o;
    content->extraTranslate = {-std::round(o.x), -std::round(o.y)};
    content->MarkDirtyLayout();
    verticalScroller->value = o.y;
    horizontalScroller->value = o.x;
    verticalScroller->Sync();
    horizontalScroller->Sync();
    if (changed && onScroll) onScroll(o);
}

void ScrollView::UpdateScrollers() {
    Vec2 mx = MaxOffset();
    Rect v = viewport->Layout(), c = content->Layout();
    bool showV = mode != Horizontal && (verticalVisibility == AlwaysVisible || (verticalVisibility == Auto && mx.y > 0.5f));
    bool showH = mode != Vertical && (horizontalVisibility == AlwaysVisible || (horizontalVisibility == Auto && mx.x > 0.5f));
    if (verticalScroller->Style().displayNone == showV) verticalScroller->SetStyle("display", showV ? "" : "none");
    if (horizontalScroller->Style().displayNone == showH) horizontalScroller->SetStyle("display", showH ? "" : "none");
    verticalScroller->highValue = mx.y;
    verticalScroller->viewSize = c.h > 0 ? v.h / c.h : 1.0f;
    horizontalScroller->highValue = mx.x;
    horizontalScroller->viewSize = c.w > 0 ? v.w / c.w : 1.0f;
    SetScrollOffset(offset_);
}

void ScrollView::ScrollTo(VisualElement* child) {
    if (!child || !content->IsAncestorOf(child)) return;
    Rect vb = viewport->WorldBound(), cb = child->WorldBound();
    Vec2 o = offset_;
    if (cb.y < vb.y) o.y -= vb.y - cb.y;
    else if (cb.Bottom() > vb.Bottom()) o.y += std::min(cb.Bottom() - vb.Bottom(), cb.y - vb.y);
    if (cb.x < vb.x) o.x -= vb.x - cb.x;
    else if (cb.Right() > vb.Right()) o.x += std::min(cb.Right() - vb.Right(), cb.x - vb.x);
    SetScrollOffset(o);
}

void ScrollView::HandleEvent(Event& e) {
    if (e.currentTarget != this || e.type != EventType::Wheel) return;
    Vec2 d = e.delta;
    if ((e.modifiers & kShift) && d.x == 0) std::swap(d.x, d.y);
    Vec2 before = offset_;
    SetScrollOffset({offset_.x + d.x * wheelStep, offset_.y + d.y * wheelStep});
    if (before.x != offset_.x || before.y != offset_.y) e.StopPropagation();
}

bool ScrollView::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "mode") { SetMode(value == "Horizontal" ? Horizontal : value == "VerticalAndHorizontal" ? VerticalAndHorizontal : Vertical); return true; }
    auto vis = [](const std::string& v) { return v == "AlwaysVisible" ? AlwaysVisible : v == "Hidden" ? Hidden : Auto; };
    if (attr == "vertical-scroller-visibility") { verticalVisibility = vis(value); UpdateScrollers(); return true; }
    if (attr == "horizontal-scroller-visibility") { horizontalVisibility = vis(value); UpdateScrollers(); return true; }
    return VisualElement::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ ListView
ListView::ListView() {
    AddClass("unity-list-view");
    AddClass("unity-collection-view");
    focusable = true;
    scrollView = static_cast<ScrollView*>(HierarchyAdd(std::make_unique<ScrollView>()));
    scrollView->AddClass("unity-list-view__scroll-view");
    scrollView->AddClass("unity-collection-view__scroll-view");
    scrollView->onScroll = [this](Vec2) { UpdateRows(); };
    scrollView->viewport->RegisterCallback(EventType::GeometryChanged, [this](Event&) { UpdateRows(); });
    makeItem = [] { return std::make_unique<Label>(); };
}

void ListView::SetItemCount(int n) {
    itemCount = std::max(0, n);
    selection_.erase(std::remove_if(selection_.begin(), selection_.end(), [&](int i) { return i >= itemCount; }), selection_.end());
    RefreshItems();
}

void ListView::RefreshItems() {
    for (auto& r : rows_) r.index = -1;
    UpdateRows();
}

void ListView::Rebuild() {
    for (auto& r : rows_) {
        if (unbindItem && r.index >= 0 && r.wrapper->ChildCount()) unbindItem(r.wrapper->ChildAt(0), r.index);
        r.wrapper->RemoveFromHierarchy();
    }
    rows_.clear();
    UpdateRows();
}

void ListView::UpdateRows() {
    char b[48];
    std::snprintf(b, sizeof(b), "%gpx", itemCount * fixedItemHeight);
    scrollView->content->SetStyle("height", b);
    float vh = scrollView->viewport->Layout().h;
    float off = scrollView->ScrollOffset().y;
    int first = std::max(0, (int)std::floor(off / fixedItemHeight));
    int visible = std::max(1, (int)std::ceil(vh / fixedItemHeight) + 1);
    int n = std::max(0, std::min(itemCount - first, visible));
    while ((int)rows_.size() < n) {
        auto w = std::make_unique<VisualElement>();
        w->AddClass("unity-list-view__item");
        w->AddClass("unity-collection-view__item");
        std::snprintf(b, sizeof(b), "position: absolute; left: 0; right: 0; top: 0; height: %gpx", fixedItemHeight);
        w->SetInlineStyle(b);
        if (makeItem) w->HierarchyAdd(makeItem());
        VisualElement* raw = scrollView->content->HierarchyAdd(std::move(w));
        rows_.push_back({raw, -1});
    }
    for (size_t k = 0; k < rows_.size(); ++k) {
        Row& r = rows_[k];
        bool used = (int)k < n;
        r.wrapper->SetStyle("display", used ? "" : "none");
        if (!used) {
            if (r.index >= 0 && unbindItem && r.wrapper->ChildCount()) unbindItem(r.wrapper->ChildAt(0), r.index);
            r.index = -1;
            continue;
        }
        int index = first + (int)k;
        if (r.index != index) {
            if (r.index >= 0 && unbindItem && r.wrapper->ChildCount()) unbindItem(r.wrapper->ChildAt(0), r.index);
            r.index = index;
            if (bindItem && r.wrapper->ChildCount()) bindItem(r.wrapper->ChildAt(0), index);
        }
        float y = index * fixedItemHeight;
        if (r.wrapper->extraTranslate.y != y) { r.wrapper->extraTranslate.y = y; r.wrapper->MarkDirtyLayout(); }
        bool sel = std::find(selection_.begin(), selection_.end(), index) != selection_.end();
        r.wrapper->SetPseudo(kSelected, sel);
        r.wrapper->EnableClass("unity-collection-view__item--selected", sel);
        r.wrapper->EnableClass("unity-collection-view__item--alternative-background", showAlternatingRowBackgrounds && (index % 2) == 1);
    }
}

void ListView::SetSelection(const std::vector<int>& indices, bool notify) {
    std::vector<int> s;
    for (int i : indices) if (i >= 0 && i < itemCount) s.push_back(i);
    std::sort(s.begin(), s.end());
    s.erase(std::unique(s.begin(), s.end()), s.end());
    if (selectionType == None) s.clear();
    if (selectionType == Single && s.size() > 1) s.resize(1);
    if (s == selection_) return;
    selection_ = s;
    UpdateRows();
    if (notify && onSelectionChanged) onSelectionChanged(selection_);
}

void ListView::ScrollToItem(int index) {
    if (index < 0 || index >= itemCount) return;
    float vh = scrollView->viewport->Layout().h, y = index * fixedItemHeight, off = scrollView->ScrollOffset().y;
    if (y < off) off = y;
    else if (y + fixedItemHeight > off + vh) off = y + fixedItemHeight - vh;
    scrollView->SetScrollOffset({0, off});
}

void ListView::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    if (e.type == EventType::PointerDown && (e.button == 0 || e.button == 1)) {
        int index = -1;
        for (auto& r : rows_) if (r.index >= 0 && IsIn(r.wrapper, e.target)) index = r.index;
        if (index < 0) return;
        Focus();
        if (selectionType == Multiple && (e.modifiers & kCtrl)) {
            std::vector<int> s = selection_;
            auto it = std::find(s.begin(), s.end(), index);
            if (it != s.end()) s.erase(it); else s.push_back(index);
            SetSelection(s);
            anchor_ = index;
        } else if (selectionType == Multiple && (e.modifiers & kShift) && anchor_ >= 0) {
            std::vector<int> s;
            for (int i = std::min(anchor_, index); i <= std::max(anchor_, index); ++i) s.push_back(i);
            SetSelection(s);
        } else if (e.button == 0 || std::find(selection_.begin(), selection_.end(), index) == selection_.end()) {
            SetSelection({index});
            anchor_ = index;
        }
        if (e.clickCount == 2 && e.button == 0 && onItemsChosen) onItemsChosen(selection_);
    } else if (e.type == EventType::KeyDown && HasFocus()) {
        int cur = SelectedIndex();
        if (e.key == Key::Up || e.key == Key::Down) {
            int next = std::clamp(cur + (e.key == Key::Up ? -1 : 1), 0, itemCount - 1);
            if (cur < 0) next = 0;
            SetSelection({next});
            anchor_ = next;
            ScrollToItem(next);
            e.PreventDefault();
        } else if (e.key == Key::Home || e.key == Key::End) {
            int next = e.key == Key::Home ? 0 : itemCount - 1;
            SetSelection({next});
            ScrollToItem(next);
            e.PreventDefault();
        } else if (e.key == Key::Enter && onItemsChosen && !selection_.empty()) {
            onItemsChosen(selection_);
            e.PreventDefault();
        }
    }
}

bool ListView::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "fixed-item-height" || attr == "item-height") { fixedItemHeight = std::max(1.0f, std::strtof(value.c_str(), nullptr)); Rebuild(); return true; }
    if (attr == "selection-type") { selectionType = value == "None" ? None : value == "Multiple" ? Multiple : Single; return true; }
    if (attr == "show-alternating-row-backgrounds") { showAlternatingRowBackgrounds = value != "None" && value != "false"; RefreshItems(); return true; }
    return VisualElement::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ TreeView
TreeView::TreeView() {
    AddClass("unity-tree-view");
    focusable = false;
    list = static_cast<ListView*>(HierarchyAdd(std::make_unique<ListView>()));
    list->AddClass("unity-tree-view__list");
    list->makeItem = [this] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("unity-tree-view__item");
        auto* arrow = row->AddNew<VisualElement>();
        arrow->AddClass("unity-tree-view__item-toggle");
        arrow->generateVisualContent = [arrow](Painter& p, const Rect& r) {
            if (!(arrow->PseudoStates() & kHover) && arrow->userJson.value("leaf", true)) return;
            if (arrow->userJson.value("leaf", true)) return;
            Color c = arrow->Style().color;
            float cx = r.w * 0.5f, cy = r.h * 0.5f, s = std::min(r.w, r.h) * 0.27f;
            if (arrow->userJson.value("open", false)) p.Triangles({{cx - s, cy - s * 0.55f}, {cx + s, cy - s * 0.55f}, {cx, cy + s * 0.65f}}, {0, 1, 2}, c);
            else p.Triangles({{cx - s * 0.55f, cy - s}, {cx + s * 0.65f, cy}, {cx - s * 0.55f, cy + s}}, {0, 1, 2}, c);
        };
        arrow->RegisterCallback(EventType::PointerDown, [this, arrow](Event& e) {
            if (e.button != 0 || arrow->userJson.value("leaf", true)) return;
            uint64_t id = arrow->Parent()->userJson.value("id", (uint64_t)0);
            SetExpanded(id, !IsExpanded(id));
            e.StopPropagation();   // toggling does not select
        });
        auto content = makeItem ? makeItem() : std::make_unique<Label>();
        content->AddClass("unity-tree-view__item-content");
        row->HierarchyAdd(std::move(content));
        return row;
    };
    list->bindItem = [this](VisualElement* row, int i) {
        if (i >= (int)rows_.size()) return;
        const Row& r = rows_[(size_t)i];
        row->userJson["id"] = r.id;
        char b[32];
        std::snprintf(b, sizeof(b), "%gpx", 2 + r.depth * indent);
        row->SetStyle("padding-left", b);
        VisualElement* arrow = row->ChildAt(0);
        arrow->userJson["leaf"] = !r.hasChildren;
        arrow->userJson["open"] = IsExpanded(r.id);
        arrow->MarkDirtyRepaint();
        if (bindItem) bindItem(row->ChildAt(1), r.id, r.depth);
    };
    list->onSelectionChanged = [this](const std::vector<int>&) {
        if (!syncing_ && onSelectionChanged) onSelectionChanged(SelectedIds());
    };
    list->onItemsChosen = [this](const std::vector<int>& sel) {
        std::vector<uint64_t> ids;
        for (int i : sel) if (i < (int)rows_.size()) ids.push_back(rows_[(size_t)i].id);
        if (onItemsChosen) onItemsChosen(ids);
    };
    list->RegisterCallback(EventType::KeyDown, [this](Event& e) {
        int cur = list->SelectedIndex();
        if (cur < 0 || cur >= (int)rows_.size()) return;
        const Row& r = rows_[(size_t)cur];
        if (e.key == Key::Right && r.hasChildren && !IsExpanded(r.id)) { SetExpanded(r.id, true); e.StopPropagation(); }
        else if (e.key == Key::Left) {
            if (r.hasChildren && IsExpanded(r.id)) SetExpanded(r.id, false);
            else if (parentOf) {
                uint64_t p = parentOf(r.id);
                if (p) { SetSelectedIds({p}, true); ScrollToId(p); }
            }
            e.StopPropagation();
        }
    }, true);
}

void TreeView::SetItemHeight(float h) {
    list->fixedItemHeight = h;
    list->Rebuild();
}

bool TreeView::IsExpanded(uint64_t id) const {
    bool toggled = std::find(toggled_.begin(), toggled_.end(), id) != toggled_.end();
    return expandedByDefault != toggled;
}

void TreeView::SetExpanded(uint64_t id, bool open) {
    if (IsExpanded(id) == open) return;
    auto it = std::find(toggled_.begin(), toggled_.end(), id);
    if (it != toggled_.end()) toggled_.erase(it);
    else toggled_.push_back(id);
    Rebuild();
}

void TreeView::ExpandTo(uint64_t id) {
    if (!parentOf) return;
    bool changed = false;
    for (uint64_t p = parentOf(id); p; p = parentOf(p))
        if (!IsExpanded(p)) {
            auto it = std::find(toggled_.begin(), toggled_.end(), p);
            if (it != toggled_.end()) toggled_.erase(it); else toggled_.push_back(p);
            changed = true;
        }
    if (changed) Rebuild();
}

void TreeView::Flatten(uint64_t parent, int depth) {
    if (!children || depth > 256) return;
    for (uint64_t id : children(parent)) {
        bool kids = !children(id).empty();
        rows_.push_back({id, depth, kids});
        if (kids && IsExpanded(id)) Flatten(id, depth + 1);
    }
}

void TreeView::Rebuild() {
    std::vector<uint64_t> sel = SelectedIds();
    rows_.clear();
    Flatten(0, 0);
    syncing_ = true;
    list->SetItemCount((int)rows_.size());
    list->RefreshItems();
    SetSelectedIds(sel, false);
    syncing_ = false;
}

std::vector<uint64_t> TreeView::SelectedIds() const {
    std::vector<uint64_t> out;
    for (int i : list->SelectedIndices()) if (i < (int)rows_.size()) out.push_back(rows_[(size_t)i].id);
    return out;
}

void TreeView::SetSelectedIds(const std::vector<uint64_t>& ids, bool notify) {
    std::vector<int> idx;
    for (size_t i = 0; i < rows_.size(); ++i)
        if (std::find(ids.begin(), ids.end(), rows_[i].id) != ids.end()) idx.push_back((int)i);
    bool wasSyncing = syncing_;
    syncing_ = !notify;
    list->SetSelection(idx, true);
    syncing_ = wasSyncing;
}

void TreeView::ScrollToId(uint64_t id) {
    for (size_t i = 0; i < rows_.size(); ++i)
        if (rows_[i].id == id) { list->ScrollToItem((int)i); return; }
}

// ------------------------------------------------------------------ menus
void CloseMenus(Panel& panel) {
    // Deferred: menus usually close from inside their own event handlers. Only the menus open now close (a menu
    // opened right after this call stays).
    std::vector<uint32_t> open;
    VisualElement* o = panel.Overlay();
    for (int i = 0; i < o->ChildCount(); ++i)
        if (o->ChildAt(i)->HasClass("unity-menu-layer")) open.push_back(o->ChildAt(i)->Handle());
    if (open.empty()) return;
    panel.AddScheduled(nullptr, [open] {
        for (uint32_t h : open)
            if (VisualElement* e = VisualElement::FromHandle(h); e && e->Parent()) e->RemoveFromHierarchy();
    }, 0, 0);
}

namespace {
// One open menu level inside a menu layer: its element, its items, the hot row and the submenu it opened.
struct MenuLevel {
    VisualElement* box = nullptr;
    std::vector<MenuItem> items;
    std::vector<VisualElement*> rows;   // per item (nullptr for separators)
    int hot = -1;
    int openChild = -1;
};
struct MenuState {
    Panel* panel = nullptr;
    VisualElement* layer = nullptr;
    std::vector<std::unique_ptr<MenuLevel>> levels;
    std::function<void()> onClosed;
};

void SetHot(MenuState& st, size_t level, int i);
void OpenLevel(MenuState& st, std::vector<MenuItem> items, Vec2 position, float minWidth, size_t level, float anchorLeft);

void CloseFrom(MenuState& st, size_t level) {
    while (st.levels.size() > level) {
        if (st.levels.back()->box) st.levels.back()->box->RemoveFromHierarchy();
        st.levels.pop_back();
    }
    if (level > 0 && level <= st.levels.size()) st.levels[level - 1]->openChild = -1;
}

void OpenChild(MenuState& st, size_t level, int i) {
    MenuLevel& L = *st.levels[level];
    if (L.openChild == i && st.levels.size() > level + 1) return;
    CloseFrom(st, level + 1);
    if (i < 0 || i >= (int)L.items.size() || L.items[(size_t)i].children.empty() || !L.items[(size_t)i].enabled) return;
    Rect r = L.rows[(size_t)i]->WorldBound();
    L.openChild = i;
    OpenLevel(st, L.items[(size_t)i].children, {r.Right() + 2, r.y - 3}, 0, level + 1, L.box->WorldBound().x);
}

void Choose(MenuState& st, size_t level, int i) {
    MenuLevel& L = *st.levels[level];
    if (i < 0 || i >= (int)L.items.size()) return;
    const MenuItem& it = L.items[(size_t)i];
    if (!it.enabled || it.separator) return;
    if (!it.children.empty()) {
        OpenChild(st, level, i);
        if (st.levels.size() > level + 1) SetHot(st, level + 1, 0);
        return;
    }
    auto action = it.action;
    CloseMenus(*st.panel);
    if (action) action();
}

void SetHot(MenuState& st, size_t level, int i) {
    if (level >= st.levels.size()) return;
    MenuLevel& L = *st.levels[level];
    // Skip separators and disabled rows when moving with the keyboard.
    int n = (int)L.items.size();
    if (n == 0) return;
    i = std::clamp(i, 0, n - 1);
    for (int k = 0; k < (int)L.rows.size(); ++k)
        if (L.rows[(size_t)k]) L.rows[(size_t)k]->EnableClass("unity-base-dropdown__item--hot", k == i);
    L.hot = i;
}

int NextSelectable(const MenuLevel& L, int from, int dir) {
    int n = (int)L.items.size();
    for (int k = 1; k <= n; ++k) {
        int i = ((from + dir * k) % n + n) % n;
        if (!L.items[(size_t)i].separator && L.items[(size_t)i].enabled) return i;
    }
    return from;
}

void OpenLevel(MenuState& st, std::vector<MenuItem> items, Vec2 position, float minWidth, size_t level, float anchorLeft) {
    auto lvl = std::make_unique<MenuLevel>();
    lvl->items = std::move(items);
    auto menu = std::make_unique<VisualElement>();
    menu->AddClass("unity-base-dropdown");
    menu->AddClass("unity-base-dropdown__container-outer");
    float itemH = 20, h = 6, w = std::max(minWidth, 120.0f);
    bool anyShortcut = false, anySub = false;
    for (auto& it : lvl->items) {
        h += it.separator ? 7 : itemH;
        anyShortcut |= !it.shortcut.empty();
        anySub |= !it.children.empty();
        // Rough width estimate for placement (the menu sizes itself).
        float tw = (float)it.text.size() * 7.5f + (it.shortcut.empty() ? 0.0f : (float)it.shortcut.size() * 7.0f + 30) + 50;
        w = std::max(w, tw);
    }
    Rect area = st.panel->PopupArea();
    float x = position.x, y = position.y;
    if (x + w > area.Right()) x = level > 0 ? std::max(area.x, anchorLeft - w - 2) : std::max(area.x, area.Right() - w);
    if (y + h > area.Bottom()) y = level > 0 ? std::max(area.y, area.Bottom() - h) : std::max(area.y, position.y - h);
    char b[160];
    std::snprintf(b, sizeof(b), "position: absolute; left: %gpx; top: %gpx; min-width: %gpx", x, y, minWidth);
    menu->SetInlineStyle(b);
    MenuState* sp = &st;
    for (size_t idx = 0; idx < lvl->items.size(); ++idx) {
        const MenuItem& it = lvl->items[idx];
        if (it.separator) {
            auto sep = std::make_unique<VisualElement>();
            sep->AddClass("unity-base-dropdown__separator");
            menu->HierarchyAdd(std::move(sep));
            lvl->rows.push_back(nullptr);
            continue;
        }
        auto row = std::make_unique<VisualElement>();
        row->AddClass("unity-base-dropdown__item");
        auto check = std::make_unique<VisualElement>();
        check->AddClass("unity-base-dropdown__checkmark");
        bool checked = it.checked;
        check->generateVisualContent = [checked](Painter& p, const Rect& r) {
            if (!checked) return;
            p.BeginPath();
            p.MoveTo({r.w * 0.2f, r.h * 0.5f});
            p.LineTo({r.w * 0.42f, r.h * 0.72f});
            p.LineTo({r.w * 0.82f, r.h * 0.26f});
            p.Stroke({0.85f, 0.85f, 0.85f, 1}, 1.6f);
        };
        row->HierarchyAdd(std::move(check));
        auto label = std::make_unique<Label>(it.text);
        label->AddClass("unity-base-dropdown__label");
        row->HierarchyAdd(std::move(label));
        if (anyShortcut || anySub) {
            auto sc = std::make_unique<Label>(it.shortcut);
            sc->AddClass("unity-base-dropdown__shortcut");
            row->HierarchyAdd(std::move(sc));
        }
        if (anySub) {
            auto arrow = std::make_unique<VisualElement>();
            arrow->AddClass("unity-base-dropdown__arrow");
            bool sub = !it.children.empty();
            VisualElement* ap = arrow.get();
            arrow->generateVisualContent = [sub, ap](Painter& p, const Rect& r) {
                if (!sub) return;
                Color c = ap->Style().color;
                float cx = r.w * 0.5f, cy = r.h * 0.5f, s = std::min(r.w, r.h) * 0.25f;
                p.Triangles({{cx - s * 0.6f, cy - s}, {cx + s * 0.7f, cy}, {cx - s * 0.6f, cy + s}}, {0, 1, 2}, c);
            };
            row->HierarchyAdd(std::move(arrow));
        }
        row->SetEnabled(it.enabled);
        int i = (int)idx;
        row->RegisterCallback(EventType::PointerEnter, [sp, level, i](Event&) {
            if (level >= sp->levels.size()) return;
            SetHot(*sp, level, i);
            // Hovering a row opens its submenu (and closes deeper ones).
            OpenChild(*sp, level, i);
        });
        row->RegisterCallback(EventType::Click, [sp, level, i](Event& e) {
            e.StopPropagation();
            if (level < sp->levels.size()) Choose(*sp, level, i);
        });
        lvl->rows.push_back(menu->HierarchyAdd(std::move(row)));
    }
    lvl->box = st.layer->HierarchyAdd(std::move(menu));
    // Once laid out, keep the menu inside the popup area with its real size (submenus flip to the left side).
    VisualElement* box = lvl->box;
    Panel* pn = st.panel;
    box->RegisterCallback(EventType::GeometryChanged, [box, pn, level, anchorLeft, position](Event&) {
        Rect r = box->Layout();
        Rect area = pn->PopupArea();
        float nx = r.x, ny = r.y;
        if (r.Right() > area.Right()) nx = level > 0 ? anchorLeft - r.w - 2 : area.Right() - r.w;
        else if (level == 0 && position.x + r.w <= area.Right()) nx = position.x;   // the estimate was too wide
        if (r.Bottom() > area.Bottom()) ny = area.Bottom() - r.h;
        nx = std::max(area.x, nx);
        ny = std::max(area.y, ny);
        if (nx != r.x || ny != r.y) {
            char b[32];
            std::snprintf(b, sizeof(b), "%gpx", nx);
            box->SetStyle("left", b);
            std::snprintf(b, sizeof(b), "%gpx", ny);
            box->SetStyle("top", b);
        }
    });
    st.levels.push_back(std::move(lvl));
}
}  // namespace

VisualElement* ShowMenu(Panel& panel, Vec2 position, const std::vector<MenuItem>& items, float minWidth) {
    auto layer = std::make_unique<VisualElement>();
    layer->AddClass("unity-menu-layer");
    layer->SetInlineStyle("position: absolute; left: 0; top: 0; right: 0; bottom: 0");
    layer->focusable = true;
    auto st = std::make_shared<MenuState>();
    st->panel = &panel;
    st->layer = layer.get();
    Panel* pp = &panel;
    layer->RegisterCallback(EventType::PointerDown, [pp](Event& e) {
        if (e.target == e.currentTarget) { CloseMenus(*pp); e.StopPropagation(); }
    });
    // Keyboard navigation in the deepest open level.
    layer->RegisterCallback(EventType::KeyDown, [st](Event& e) {
        if (st->levels.empty()) return;
        size_t level = st->levels.size() - 1;
        MenuLevel& L = *st->levels[level];
        switch (e.key) {
            case Key::Down: SetHot(*st, level, NextSelectable(L, L.hot < 0 ? -1 : L.hot, 1)); break;
            case Key::Up: SetHot(*st, level, NextSelectable(L, L.hot < 0 ? 0 : L.hot, -1)); break;
            case Key::Right:
                if (L.hot >= 0 && !L.items[(size_t)L.hot].children.empty()) Choose(*st, level, L.hot);
                break;
            case Key::Left:
                if (level > 0) CloseFrom(*st, level);
                break;
            case Key::Enter: Choose(*st, level, L.hot); break;
            case Key::Escape: CloseMenus(*st->panel); break;
            default: return;
        }
        e.StopPropagation();
        e.PreventDefault();
    });
    layer->RegisterCallback(EventType::DetachFromPanel, [st](Event& e) {
        if (e.target != e.currentTarget) return;
        auto fn = std::move(st->onClosed);
        st->onClosed = nullptr;
        st->levels.clear();
        if (fn) fn();
    });
    VisualElement* lp = panel.Overlay()->HierarchyAdd(std::move(layer));
    OpenLevel(*st, items, position, minWidth, 0, position.x);
    lp->userData = st.get();
    lp->userJson["menuState"] = true;
    // The state lives as long as the layer: its callbacks hold it.
    lp->Focus();
    return st->levels.front()->box;
}

void OnMenuClosed(VisualElement* menu, std::function<void()> fn) {
    for (VisualElement* e = menu; e; e = e->Parent())
        if (e->userJson.is_object() && e->userJson.contains("menuState") && e->userData) {
            static_cast<MenuState*>(e->userData)->onClosed = std::move(fn);
            return;
        }
}

// ------------------------------------------------------------------ DropdownField
DropdownField::DropdownField() {
    AddClass("unity-base-popup-field");
    AddClass("unity-popup-field");
    AddClass("unity-dropdown-field");
    focusable = true;
    inputElement->AddClass("unity-base-popup-field__input");
    inputElement->AddClass("unity-popup-field__input");
    textElement = static_cast<Label*>(inputElement->HierarchyAdd(std::make_unique<Label>()));
    textElement->AddClass("unity-base-popup-field__text");
    VisualElement* arrow = inputElement->HierarchyAdd(std::make_unique<VisualElement>());
    arrow->AddClass("unity-base-popup-field__arrow");
    arrow->generateVisualContent = [arrow](Painter& p, const Rect& r) {
        Color c = arrow->Style().color;
        float cx = r.w * 0.5f, cy = r.h * 0.5f, s = std::min(r.w, r.h) * 0.3f;
        Triangle(p, {cx - s, cy - s * 0.5f}, {cx + s, cy - s * 0.5f}, {cx, cy + s * 0.6f}, c);
    };
}

DropdownField::DropdownField(const std::string& label, std::vector<std::string> c, int index) : DropdownField() {
    SetLabel(label);
    choices = std::move(c);
    SetIndex(index, false);
}

void DropdownField::SetIndex(int i, bool notify) {
    if (i < -1 || i >= (int)choices.size()) i = -1;
    std::string prev = Value();
    index_ = i;
    textElement->SetText(Value());
    if (notify && prev != Value()) SendChange(prev, Value());
}

void DropdownField::SetValueJson(const Json& v, bool notify) {
    if (v.is_number()) { SetIndex(v.get<int>(), notify); return; }
    if (!v.is_string()) return;
    auto it = std::find(choices.begin(), choices.end(), v.get<std::string>());
    if (it != choices.end()) SetIndex((int)(it - choices.begin()), notify);
    else { index_ = -1; textElement->SetText(v.get<std::string>()); }
}

void DropdownField::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    bool open = (e.type == EventType::PointerDown && e.button == 0 && IsIn(inputElement, e.target)) ||
                (e.type == EventType::KeyDown && HasFocus() && (e.key == Key::Enter || e.key == Key::Space));
    if (!open || !GetPanel()) return;
    std::vector<MenuItem> items;
    for (size_t i = 0; i < choices.size(); ++i) {
        MenuItem m;
        m.text = choices[i];
        m.checked = (int)i == index_;
        int idx = (int)i;
        m.action = [this, idx] { SetIndex(idx); };
        items.push_back(m);
    }
    Rect wb = inputElement->WorldBound();
    ShowMenu(*GetPanel(), {wb.x, wb.Bottom() + 1}, items, wb.w);
    e.StopPropagation();
    e.PreventDefault();
}

bool DropdownField::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "choices") { choices = SplitList(value); SetIndex(index_, false); return true; }
    if (attr == "index") { SetIndex(std::atoi(value.c_str()), false); return true; }
    if (attr == "value") { SetValueJson(Json(value), false); return true; }
    return BaseField::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ RadioButtonGroup
RadioButtonGroup::RadioButtonGroup() {
    AddClass("unity-radio-button-group");
    inputElement->AddClass("unity-radio-button-group__container");
}

void RadioButtonGroup::SetChoices(const std::vector<std::string>& c) {
    inputElement->Clear();
    buttons_.clear();
    for (size_t i = 0; i < c.size(); ++i) {
        auto b = std::make_unique<VisualElement>();
        b->AddClass("unity-radio-button");
        auto dot = std::make_unique<VisualElement>();
        dot->AddClass("unity-radio-button__checkmark-background");
        VisualElement* rawB = b.get();
        dot->generateVisualContent = [rawB](Painter& p, const Rect& r) {
            if (!(rawB->PseudoStates() & kChecked)) return;
            float s = std::min(r.w, r.h) * 0.25f, rad[4] = {s, s, s, s};
            p.FillRect({r.w * 0.5f - s, r.h * 0.5f - s, s * 2, s * 2}, rawB->Style().color, rad);
        };
        b->HierarchyAdd(std::move(dot));
        b->HierarchyAdd(std::make_unique<Label>(c[i]))->AddClass("unity-radio-button__label");
        int idx = (int)i;
        b->RegisterCallback(EventType::Click, [this, idx](Event& e) { e.StopPropagation(); SetValue(idx); });
        buttons_.push_back(inputElement->HierarchyAdd(std::move(b)));
    }
    int v = value_;
    value_ = -2;
    SetValue(v, false);
}

void RadioButtonGroup::SetValue(int v, bool notify) {
    if (v == value_) return;
    int prev = value_;
    value_ = v;
    for (size_t i = 0; i < buttons_.size(); ++i) buttons_[i]->SetPseudo(kChecked, (int)i == v);
    MarkDirtyRepaint();
    if (notify && prev >= -1) SendChange(prev, v);
}

bool RadioButtonGroup::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "choices") { SetChoices(SplitList(value)); return true; }
    if (attr == "value") { SetValue(std::atoi(value.c_str()), false); return true; }
    return BaseField::SetAttribute(attr, value);
}

// ------------------------------------------------------------------ VectorField
VectorField::VectorField(int components) : count(std::clamp(components, 2, 4)) {
    AddClass("unity-composite-field");
    AddClass(count == 2 ? "unity-vector2-field" : count == 3 ? "unity-vector3-field" : "unity-vector4-field");
    inputElement->AddClass("unity-composite-field__input");
    static const char* kNames[] = {"X", "Y", "Z", "W"};
    for (int i = 0; i < count; ++i) {
        auto* f = static_cast<FloatField*>(inputElement->HierarchyAdd(std::make_unique<FloatField>(kNames[i])));
        f->AddClass("unity-composite-field__field");
        if (i == 0) f->AddClass("unity-composite-field__field--first");
        f->RegisterCallback(EventType::Change, [this, f](Event& e) {
            if (e.target != f) return;
            e.StopPropagation();
            Json now = GetValueJson();
            Json prev = now;
            size_t k = (size_t)(std::find(fields.begin(), fields.end(), f) - fields.begin());
            if (k < (size_t)count) prev[k] = e.previousValue;
            SendChange(prev, now);
        });
        fields.push_back(f);
    }
}

Json VectorField::GetValueJson() const {
    Json a = Json::array();
    for (auto* f : fields) a.push_back((float)f->Value());
    return a;
}

void VectorField::SetValueJson(const Json& v, bool notify) {
    if (!v.is_array()) return;
    Json prev = GetValueJson();
    for (size_t i = 0; i < fields.size() && i < v.size(); ++i)
        if (v[i].is_number()) fields[i]->SetValue(v[i].get<double>(), false);
    if (notify && prev != GetValueJson()) SendChange(prev, GetValueJson());
}

// ------------------------------------------------------------------ ColorField
ColorField::ColorField() {
    AddClass("unity-color-field");
    focusable = true;
    inputElement->AddClass("unity-color-field__input");
    swatch = inputElement->HierarchyAdd(std::make_unique<VisualElement>());
    swatch->AddClass("unity-color-field__color");
    swatch->generateVisualContent = [this](Painter& p, const Rect& r) {
        // Checkerboard under translucent colours, opaque colour on top, alpha bar along the bottom.
        if (value_.a < 1) {
            float s = 4;
            for (float y = 0; y < r.h; y += s)
                for (float x = 0; x < r.w; x += s)
                    if (((int)(x / s) + (int)(y / s)) % 2) p.FillRect({x, y, std::min(s, r.w - x), std::min(s, r.h - y)}, {0.6f, 0.6f, 0.6f, 1});
        }
        p.FillRect({0, 0, r.w, r.h}, value_);
        if (showAlpha) {
            p.FillRect({0, r.h - 2, r.w, 2}, {0, 0, 0, 1});
            p.FillRect({0, r.h - 2, r.w * value_.a, 2}, {1, 1, 1, 1});
        }
    };
}

void ColorField::SetValue(Color c, bool notify) {
    Json prev = GetValueJson();
    value_ = c;
    MarkDirtyRepaint();
    if (notify && prev != GetValueJson()) SendChange(prev, GetValueJson());
}

void ColorField::SetValueJson(const Json& v, bool notify) {
    if (!v.is_array() || v.size() < 3) return;
    SetValue({v[0].get<float>(), v[1].get<float>(), v[2].get<float>(), v.size() > 3 ? v[3].get<float>() : 1.0f}, notify);
}

void ColorField::HandleEvent(Event& e) {
    if (e.currentTarget != this || e.type != EventType::PointerDown || e.button != 0 || !IsIn(inputElement, e.target) || !GetPanel()) return;
    // Popup with RGBA sliders.
    Panel& panel = *GetPanel();
    Rect wb = inputElement->WorldBound();
    VisualElement* menu = ShowMenu(panel, {wb.x, wb.Bottom() + 1}, {}, std::max(wb.w, 220.0f));
    menu->AddClass("unity-color-picker");
    static const char* kNames[] = {"R", "G", "B", "A"};
    for (int i = 0; i < (showAlpha ? 4 : 3); ++i) {
        auto s = std::make_unique<Slider>(kNames[i], 0.0f, 1.0f);
        s->ShowInputField(true);
        float* comp = i == 0 ? &value_.r : i == 1 ? &value_.g : i == 2 ? &value_.b : &value_.a;
        s->SetValue(*comp, false);
        Slider* raw = s.get();
        s->RegisterCallback(EventType::Change, [this, raw, i](Event& ev) {
            if (ev.target != raw) return;
            ev.StopPropagation();
            Color c = value_;
            (i == 0 ? c.r : i == 1 ? c.g : i == 2 ? c.b : c.a) = raw->Value();
            SetValue(c);
        });
        menu->HierarchyAdd(std::move(s));
    }
    e.StopPropagation();
}

// ------------------------------------------------------------------ tabs
Tab::Tab() { AddClass("unity-tab"); AddClass("unity-tab__content-container"); }

bool Tab::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "label") { label = value; if (Parent() && Parent()->Parent()) if (auto* tv = dynamic_cast<TabView*>(Parent()->Parent())) tv->RefreshHeaders(); return true; }
    return VisualElement::SetAttribute(attr, value);
}

TabView::TabView() {
    AddClass("unity-tab-view");
    header = HierarchyAdd(std::make_unique<VisualElement>());
    header->AddClass("unity-tab-view__header-container");
    content = HierarchyAdd(std::make_unique<VisualElement>());
    content->AddClass("unity-tab-view__content-container");
}

Tab* TabView::AddTab(const std::string& label) {
    Tab* t = static_cast<Tab*>(content->HierarchyAdd(std::make_unique<Tab>(label)));
    RefreshHeaders();
    return t;
}

void TabView::RefreshHeaders() {
    header->Clear();
    int n = content->ChildCount();
    for (int i = 0; i < n; ++i) {
        auto* tab = dynamic_cast<Tab*>(content->ChildAt(i));
        auto b = std::make_unique<Label>(tab ? tab->label : "Tab");
        b->AddClass("unity-tab__header");
        b->RegisterCallback(EventType::PointerDown, [this, i](Event& e) { if (e.button == 0) { Select(i); e.StopPropagation(); } });
        header->HierarchyAdd(std::move(b));
    }
    Select(std::clamp(selected_, 0, std::max(0, n - 1)));
}

void TabView::Select(int index) {
    int n = content->ChildCount();
    if (n == 0) return;
    index = std::clamp(index, 0, n - 1);
    bool changed = index != selected_;
    selected_ = index;
    for (int i = 0; i < n; ++i) {
        content->ChildAt(i)->SetStyle("display", i == index ? "" : "none");
        if (i < header->ChildCount()) {
            header->ChildAt(i)->SetPseudo(kChecked, i == index);
            header->ChildAt(i)->EnableClass("unity-tab__header--selected", i == index);
        }
    }
    if (changed && onTabChanged) onTabChanged(index);
}

// ------------------------------------------------------------------ factory
void RegisterBuiltinElements() {
    static bool done = false;
    if (done) return;
    done = true;
    RegisterElement("VisualElement", [] { return std::make_unique<VisualElement>(); });
    RegisterElement("TextElement", [] { return std::make_unique<TextElement>(); });
    RegisterElement("Label", [] { return std::make_unique<Label>(); });
    RegisterElement("Button", [] { return std::make_unique<Button>(); });
    RegisterElement("Image", [] { return std::make_unique<Image>(); });
    RegisterElement("Box", [] { return std::make_unique<Box>(); });
    RegisterElement("TemplateContainer", [] { return std::make_unique<TemplateContainer>(); });
    RegisterElement("GroupBox", [] { return std::make_unique<GroupBox>(); });
    RegisterElement("HelpBox", [] { return std::make_unique<HelpBox>(); });
    RegisterElement("Toggle", [] { return std::make_unique<Toggle>(); });
    RegisterElement("TextField", [] { return std::make_unique<TextField>(); });
    RegisterElement("IntegerField", [] { return std::make_unique<IntegerField>(); });
    RegisterElement("LongField", [] { return std::make_unique<IntegerField>(); });
    RegisterElement("FloatField", [] { return std::make_unique<FloatField>(); });
    RegisterElement("DoubleField", [] { return std::make_unique<FloatField>(); });
    RegisterElement("Slider", [] { return std::make_unique<Slider>(); });
    RegisterElement("SliderInt", [] { return std::make_unique<SliderInt>(); });
    RegisterElement("ProgressBar", [] { return std::make_unique<ProgressBar>(); });
    RegisterElement("Foldout", [] { return std::make_unique<Foldout>(); });
    RegisterElement("ScrollView", [] { return std::make_unique<ScrollView>(); });
    RegisterElement("ListView", [] { return std::make_unique<ListView>(); });
    RegisterElement("DropdownField", [] { return std::make_unique<DropdownField>(); });
    RegisterElement("EnumField", [] { return std::make_unique<DropdownField>(); });
    RegisterElement("RadioButtonGroup", [] { return std::make_unique<RadioButtonGroup>(); });
    RegisterElement("Vector2Field", [] { return std::make_unique<VectorField>(2); });
    RegisterElement("Vector3Field", [] { return std::make_unique<VectorField>(3); });
    RegisterElement("Vector4Field", [] { return std::make_unique<VectorField>(4); });
    RegisterElement("ColorField", [] { return std::make_unique<ColorField>(); });
    RegisterElement("Tab", [] { return std::make_unique<Tab>(); });
    RegisterElement("TabView", [] { return std::make_unique<TabView>(); });
    RegisterElement("IMGUIContainer", [] { return std::make_unique<IMGUIContainer>(); });
    RegisterElement("TreeView", [] { return std::make_unique<TreeView>(); });
}

}  // namespace prism::uitk
