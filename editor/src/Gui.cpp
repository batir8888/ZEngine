// Prism Engine editor — the window layer under the editor's UI Toolkit panels (see Gui.h).
#include "Gui.h"

#include "EditorPlatform.h"
#ifdef _WIN32
#include <windowsx.h>
#else
#include <SDL3/SDL.h>
#endif

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <map>
#include <memory>

#include "prism/Renderer.h"
#include "prism/UI.h"

namespace prism::editor::gui {

struct Window {
    std::string id, name;
    int flags = 0;
    Vec2 pos{0, 0}, size{0, 0};
    int lastFrame = -10;
    Vec2 cursor{0, 0};
    float cursorMaxY = 0;
    // This frame's triangles (screen pixels) and batches.
    std::vector<UIVertex> vertices;
    std::vector<UIBatch> batches;
    std::vector<std::array<float, 4>> clipStack;
    Window* parent = nullptr;   // the window that was current when this one began (focus follows the root)
};

namespace {
struct Context {
    IO io;
    std::vector<std::unique_ptr<Window>> windows;   // display order, back to front
    std::map<std::string, Window*> byId;
    std::vector<Window*> stack;
    Window* hovered = nullptr;
    Window* focused = nullptr;
    Window* foreground = nullptr;
    int frame = 0;
    double time = 0;
    // Next-window requests.
    bool nextPos = false, nextSize = false, nextFocus = false;
    Vec2 nextPosV, nextSizeV;
    // Input state.
    bool keyDown[KeyCount] = {}, keyPrevDown[KeyCount] = {};
    float keyDownDuration[KeyCount] = {};
    bool mousePrevDown[3] = {};
    bool mouseClicked[3] = {}, mouseReleased[3] = {};
    Vec2 mouseClickedPos[3];
    double mouseClickedTime[3] = {-10, -10, -10};
    int mouseClickCount[3] = {};
    Vec2 prevMouse{-1e6f, -1e6f};
    Vec2 rawMouse{-1e6f, -1e6f};        // last mouse position in device pixels
    float uiScale = 1.0f;               // requested UI scale (SetUIScale)
    Vec2 pixelRatio{1.0f, 1.0f};        // device pixels per UI unit this frame
    // Event queue (applied at NewFrame, mouse buttons one change per frame so quick clicks are seen).
    struct Ev { int kind; float a, b; int key; bool down; uint32_t ch; };
    std::vector<Ev> queue;
    // Items.
    std::string activeId;
    bool activeSeen = false;
    // Drag & drop.
    Payload payload;
    bool dragging = false, dropped = false;
    int dropFrame = -1;
    Cursor cursor = Cursor::Arrow;
    bool appFocused = true;
};
Context& C() {
    static Context* c = new Context();   // leaked: used until the process ends
    return *c;
}

std::string IdOf(const std::string& name) {
    size_t p = name.find("###");
    return p == std::string::npos ? name : name.substr(p);
}

bool Inside(Vec2 p, Vec2 pos, Vec2 size) { return p.x >= pos.x && p.y >= pos.y && p.x < pos.x + size.x && p.y < pos.y + size.y; }

Window* Root(Window* w) {
    while (w && w->parent) w = w->parent;
    return w;
}

bool Visible(const Window* w) { return w->lastFrame == C().frame && !(w->flags & WindowHidden); }
}  // namespace

Color ToColor(Col32 c) {
    return {(float)(c & 0xFF) / 255.0f, (float)((c >> 8) & 0xFF) / 255.0f, (float)((c >> 16) & 0xFF) / 255.0f, (float)((c >> 24) & 0xFF) / 255.0f};
}
Col32 FromColor(const Color& c) {
    auto b = [](float v) { return (int)std::clamp(v * 255.0f + 0.5f, 0.0f, 255.0f); };
    return Rgba(b(c.r), b(c.g), b(c.b), b(c.a));
}

std::string KeyName(int key) {
    if (key >= KeyA && key <= KeyA + 25) return std::string(1, (char)('A' + key - KeyA));
    if (key >= Key0 && key <= Key0 + 9) return std::string(1, (char)('0' + key - Key0));
    if (key >= KeyF1 && key <= KeyF1 + 11) return "F" + std::to_string(key - KeyF1 + 1);
    switch (key) {
        case KeyBackspace: return "Backspace";
        case KeyTab: return "Tab";
        case KeyEnter: return "Enter";
        case KeyEscape: return "Escape";
        case KeySpace: return "Space";
        case KeyPageUp: return "PageUp";
        case KeyPageDown: return "PageDown";
        case KeyEnd: return "End";
        case KeyHome: return "Home";
        case KeyLeft: return "LeftArrow";
        case KeyUp: return "UpArrow";
        case KeyRight: return "RightArrow";
        case KeyDown: return "DownArrow";
        case KeyInsert: return "Insert";
        case KeyDelete: return "Delete";
        case KeyMinus: return "Minus";
        case KeyEqual: return "Equal";
        case KeyComma: return "Comma";
        case KeyPeriod: return "Period";
        case KeySlash: return "Slash";
        case KeySemicolon: return "Semicolon";
        case KeyApostrophe: return "Apostrophe";
        case KeyBackslash: return "Backslash";
        case KeyGrave: return "GraveAccent";
        case KeyLeftBracket: return "LeftBracket";
        case KeyRightBracket: return "RightBracket";
        default: return "";
    }
}

IO& GetIO() { return C().io; }

void AddMousePosEvent(float x, float y) { C().queue.push_back({0, x, y, 0, false, 0}); }
void AddMouseButtonEvent(int button, bool down) { C().queue.push_back({1, 0, 0, button, down, 0}); }
void AddMouseWheelEvent(float wheelH, float wheel) { C().queue.push_back({2, wheelH, wheel, 0, false, 0}); }
void AddKeyEvent(int key, bool down) { C().queue.push_back({3, 0, 0, key, down, 0}); }
void AddInputCharacter(uint32_t c) { C().queue.push_back({4, 0, 0, 0, false, c}); }
void AddFocusEvent(bool focused) { C().queue.push_back({5, 0, 0, 0, focused, 0}); }

// Keeping the mouse while a button is held, so drags continue outside the window.
#ifdef _WIN32
bool AnyMouseCapture() { return GetCapture() != nullptr; }
bool HasMouseCapture(void* h) { return GetCapture() == (HWND)h; }
void CaptureMouse(void* h) { SetCapture((HWND)h); }
void ReleaseMouseCapture() { ReleaseCapture(); }
#else
bool g_mouseCaptured = false;
bool AnyMouseCapture() { return g_mouseCaptured; }
bool HasMouseCapture(void*) { return g_mouseCaptured; }
void CaptureMouse(void*) { g_mouseCaptured = SDL_CaptureMouse(true); }
void ReleaseMouseCapture() { SDL_CaptureMouse(false); g_mouseCaptured = false; }
#endif

bool ProcessMessage(void* hwnd, unsigned msg, uintptr_t wp, intptr_t lp, intptr_t& result) {
    void* h = hwnd;
    auto button = [&](int b, bool down) {
        if (down && !AnyMouseCapture()) CaptureMouse(h);
        AddMouseButtonEvent(b, down);
        if (!down) {
            bool any = false;
            for (bool d : C().io.MouseDown) any |= d;
            if (!any && HasMouseCapture(h)) ReleaseMouseCapture();
        }
    };
    switch (msg) {
        case WM_MOUSEMOVE: AddMousePosEvent((float)GET_X_LPARAM(lp), (float)GET_Y_LPARAM(lp)); return false;
        case WM_MOUSELEAVE: AddMousePosEvent(-1e6f, -1e6f); return false;
        case WM_LBUTTONDOWN: case WM_LBUTTONDBLCLK: button(0, true); return false;
        case WM_RBUTTONDOWN: case WM_RBUTTONDBLCLK: button(1, true); return false;
        case WM_MBUTTONDOWN: case WM_MBUTTONDBLCLK: button(2, true); return false;
        case WM_LBUTTONUP: button(0, false); if (HasMouseCapture(h) && !C().io.MouseDown[1] && !C().io.MouseDown[2]) ReleaseMouseCapture(); return false;
        case WM_RBUTTONUP: button(1, false); return false;
        case WM_MBUTTONUP: button(2, false); return false;
        case WM_MOUSEWHEEL: AddMouseWheelEvent(0, (float)GET_WHEEL_DELTA_WPARAM(wp) / WHEEL_DELTA); return false;
        case WM_MOUSEHWHEEL: AddMouseWheelEvent((float)GET_WHEEL_DELTA_WPARAM(wp) / WHEEL_DELTA, 0); return false;
        case WM_KEYDOWN: case WM_SYSKEYDOWN:
            if (wp < KeyCount) AddKeyEvent((int)wp, true);
            return false;
        case WM_KEYUP: case WM_SYSKEYUP:
            if (wp < KeyCount) AddKeyEvent((int)wp, false);
            return false;
        case WM_CHAR:
            if (wp >= 32 && wp != 127) AddInputCharacter((uint32_t)wp);
            return false;
        case WM_SETFOCUS: AddFocusEvent(true); return false;
        case WM_KILLFOCUS: AddFocusEvent(false); return false;
#ifndef _WIN32
        case WM_SETCURSOR:
            if (LOWORD(lp) == HTCLIENT) {
                static SDL_Cursor* cursors[10] = {};
                SDL_SystemCursor kind = SDL_SYSTEM_CURSOR_DEFAULT;
                int slot = 0;
                switch (C().cursor) {
                    case Cursor::Text: kind = SDL_SYSTEM_CURSOR_TEXT; slot = 1; break;
                    case Cursor::ResizeEW: kind = SDL_SYSTEM_CURSOR_EW_RESIZE; slot = 2; break;
                    case Cursor::ResizeNS: kind = SDL_SYSTEM_CURSOR_NS_RESIZE; slot = 3; break;
                    case Cursor::ResizeNWSE: kind = SDL_SYSTEM_CURSOR_NWSE_RESIZE; slot = 4; break;
                    case Cursor::ResizeNESW: kind = SDL_SYSTEM_CURSOR_NESW_RESIZE; slot = 5; break;
                    case Cursor::ResizeAll: kind = SDL_SYSTEM_CURSOR_MOVE; slot = 6; break;
                    case Cursor::Hand: kind = SDL_SYSTEM_CURSOR_POINTER; slot = 7; break;
                    case Cursor::NotAllowed: kind = SDL_SYSTEM_CURSOR_NOT_ALLOWED; slot = 8; break;
                    default: break;
                }
                if (!cursors[slot]) cursors[slot] = SDL_CreateSystemCursor(kind);
                if (cursors[slot]) SDL_SetCursor(cursors[slot]);
                result = 1;
                return true;
            }
            return false;
#else
        case WM_SETCURSOR:
            if (LOWORD(lp) == HTCLIENT) {
                LPCTSTR id = IDC_ARROW;
                switch (C().cursor) {
                    case Cursor::Text: id = IDC_IBEAM; break;
                    case Cursor::ResizeEW: id = IDC_SIZEWE; break;
                    case Cursor::ResizeNS: id = IDC_SIZENS; break;
                    case Cursor::ResizeNWSE: id = IDC_SIZENWSE; break;
                    case Cursor::ResizeNESW: id = IDC_SIZENESW; break;
                    case Cursor::ResizeAll: id = IDC_SIZEALL; break;
                    case Cursor::Hand: id = IDC_HAND; break;
                    case Cursor::NotAllowed: id = IDC_NO; break;
                    default: break;
                }
                SetCursor(LoadCursor(nullptr, id));
                result = 1;
                return true;
            }
            return false;
#endif
        default: return false;
    }
}

void NewFrame(float deltaTime, Vec2 displaySize) {
    Context& c = C();
    IO& io = c.io;
    ++c.frame;
    io.DeltaTime = deltaTime > 0 ? deltaTime : 1.0f / 60.0f;
    // The UI is laid out in units that the renderer stretches over the back buffer: DisplaySize is the back buffer
    // divided by the UI scale (rounded to whole units, so the ratio per axis is not exactly the scale).
    float us = std::clamp(c.uiScale, 0.5f, 4.0f);
    Vec2 units{std::max(1.0f, std::round(displaySize.x / us)), std::max(1.0f, std::round(displaySize.y / us))};
    c.pixelRatio = {displaySize.x / units.x, displaySize.y / units.y};
    io.DisplaySize = units;
    c.time += io.DeltaTime;
    io.MouseWheel = io.MouseWheelH = 0;
    io.InputQueueCharacters.clear();
    io.WantTextInput = false;
    std::copy(std::begin(c.keyDown), std::end(c.keyDown), std::begin(c.keyPrevDown));
    // Events: a mouse button changes once per frame so a press and release in one frame are both seen.
    bool buttonChanged[3] = {false, false, false};
    size_t i = 0;
    for (; i < c.queue.size(); ++i) {
        const Context::Ev& e = c.queue[i];
        if (e.kind == 0) c.rawMouse = {e.a, e.b};
        else if (e.kind == 1 && e.key >= 0 && e.key < 3) {
            if (buttonChanged[e.key]) break;
            io.MouseDown[e.key] = e.down;
            buttonChanged[e.key] = true;
        } else if (e.kind == 2) { io.MouseWheelH += e.a; io.MouseWheel += e.b; }
        else if (e.kind == 3 && e.key > 0 && e.key < KeyCount) c.keyDown[e.key] = e.down;
        else if (e.kind == 4) io.InputQueueCharacters.push_back(e.ch);
        else if (e.kind == 5) {
            c.appFocused = e.down;
            if (!e.down) std::fill(std::begin(c.keyDown), std::end(c.keyDown), false);
        }
    }
    c.queue.erase(c.queue.begin(), c.queue.begin() + (std::ptrdiff_t)i);
    io.MousePos = c.rawMouse.x > -1e5f ? Vec2{c.rawMouse.x / c.pixelRatio.x, c.rawMouse.y / c.pixelRatio.y} : c.rawMouse;
    io.KeyCtrl = c.keyDown[VK_CONTROL] || c.keyDown[VK_LCONTROL] || c.keyDown[VK_RCONTROL];
    io.KeyShift = c.keyDown[VK_SHIFT] || c.keyDown[VK_LSHIFT] || c.keyDown[VK_RSHIFT];
    io.KeyAlt = c.keyDown[VK_MENU] || c.keyDown[VK_LMENU] || c.keyDown[VK_RMENU];
    // Mouse edges.
    bool validPrev = c.prevMouse.x > -1e5f && io.MousePos.x > -1e5f;
    io.MouseDelta = validPrev ? Vec2{io.MousePos.x - c.prevMouse.x, io.MousePos.y - c.prevMouse.y} : Vec2{0, 0};
    c.prevMouse = io.MousePos;
    for (int b = 0; b < 3; ++b) {
        c.mouseClicked[b] = io.MouseDown[b] && !c.mousePrevDown[b];
        c.mouseReleased[b] = !io.MouseDown[b] && c.mousePrevDown[b];
        io.MouseClickedCount[b] = 0;
        if (c.mouseClicked[b]) {
            float dx = io.MousePos.x - c.mouseClickedPos[b].x, dy = io.MousePos.y - c.mouseClickedPos[b].y;
            bool again = c.time - c.mouseClickedTime[b] < 0.30 && dx * dx + dy * dy < 36.0f;
            c.mouseClickCount[b] = again ? c.mouseClickCount[b] + 1 : 1;
            c.mouseClickedTime[b] = c.time;
            c.mouseClickedPos[b] = io.MousePos;
            io.MouseClickedCount[b] = c.mouseClickCount[b];
        }
        c.mousePrevDown[b] = io.MouseDown[b];
    }
    // Key durations (repeat).
    for (int k = 0; k < KeyCount; ++k) {
        float prev = c.keyDownDuration[k];
        c.keyDownDuration[k] = c.keyDown[k] ? (prev < 0 ? 0.0f : prev + io.DeltaTime) : -1.0f;
    }
    // Hovered window: the front-most window of the last frame under the mouse (modal windows block those below).
    c.hovered = nullptr;
    int modalAt = -1;
    for (int w = 0; w < (int)c.windows.size(); ++w)
        if (c.windows[(size_t)w]->lastFrame == c.frame - 1 && (c.windows[(size_t)w]->flags & WindowModal)) modalAt = w;
    std::vector<Window*> order;
    for (auto& w : c.windows) order.push_back(w.get());
    std::stable_partition(order.begin(), order.end(), [](Window* w) { return !(w->flags & WindowTopmost); });
    for (int w = (int)order.size() - 1; w >= 0; --w) {
        Window* win = order[(size_t)w];
        if (win->lastFrame != c.frame - 1 || (win->flags & (WindowNoInputs | WindowHidden))) continue;
        int idx = (int)(std::find_if(c.windows.begin(), c.windows.end(), [&](auto& p) { return p.get() == win; }) - c.windows.begin());
        // A modal window blocks every window below it and every non-topmost window.
        if (modalAt >= 0 && (idx < modalAt || !(win->flags & WindowTopmost))) break;
        if (Inside(io.MousePos, win->pos, win->size)) { c.hovered = win; break; }
    }
    // A click focuses (and raises) the window under the mouse.
    if (IsMouseClicked(0) || IsMouseClicked(1) || IsMouseClicked(2)) {
        if (c.hovered) FocusWindow(c.hovered);
        else if (modalAt < 0) c.focused = nullptr;
    }
    // The pressed item is released with the mouse; a press that is no longer drawn lets go.
    if (!c.activeId.empty() && !c.activeSeen) c.activeId.clear();
    c.activeSeen = false;
    // Drag & drop: dropped on release, gone the frame after.
    if (c.dropped && c.dropFrame < c.frame) { c.dropped = false; c.dragging = false; c.payload = Payload(); }
    if (c.dragging && !io.MouseDown[0]) { c.dropped = true; c.dropFrame = c.frame; }
    c.cursor = Cursor::Arrow;
    c.foreground = nullptr;
}

void SetUIScale(float s) { C().uiScale = std::clamp(s, 0.5f, 4.0f); }
float GetUIScale() { return C().pixelRatio.x; }
Vec2 GetPixelRatio() { return C().pixelRatio; }

double GetTime() { return C().time; }
int GetFrameCount() { return C().frame; }

bool IsMouseDown(int b) { return b >= 0 && b < 3 && C().io.MouseDown[b]; }
bool IsMouseClicked(int b) { return b >= 0 && b < 3 && C().mouseClicked[b]; }
bool IsMouseReleased(int b) { return b >= 0 && b < 3 && C().mouseReleased[b]; }
bool IsMouseDoubleClicked(int b) { return IsMouseClicked(b) && C().io.MouseClickedCount[b] == 2; }
bool IsMouseDragging(int b, float threshold) {
    if (!IsMouseDown(b)) return false;
    if (threshold < 0) threshold = 6.0f;
    Vec2 d{C().io.MousePos.x - C().mouseClickedPos[b].x, C().io.MousePos.y - C().mouseClickedPos[b].y};
    return d.x * d.x + d.y * d.y >= threshold * threshold;
}

bool IsKeyDown(int key) { return key > 0 && key < KeyCount && C().keyDown[key]; }
bool IsKeyPressed(int key, bool repeat) {
    if (key <= 0 || key >= KeyCount) return false;
    float t = C().keyDownDuration[key], dt = C().io.DeltaTime;
    if (t == 0.0f) return true;
    if (!repeat || t <= 0) return false;
    const float delay = 0.275f, rate = 0.05f;
    if (t < delay) return false;
    int a = (int)((t - dt - delay) / rate), b = (int)((t - delay) / rate);
    return t - dt < delay ? true : a != b;
}
bool IsKeyReleased(int key) { return key > 0 && key < KeyCount && C().keyPrevDown[key] && !C().keyDown[key]; }

void SetMouseCursor(Cursor cur) { C().cursor = cur; }

#ifndef _WIN32
void SetClipboardText(const std::string& text) { ::prism::SetClipboardText(text); }
std::string GetClipboardText() { return ::prism::GetClipboardText(); }
#else
void SetClipboardText(const std::string& text) {
    if (!OpenClipboard(nullptr)) return;
    EmptyClipboard();
    int n = MultiByteToWideChar(CP_UTF8, 0, text.c_str(), (int)text.size(), nullptr, 0);
    HGLOBAL mem = GlobalAlloc(GMEM_MOVEABLE, ((size_t)n + 1) * sizeof(wchar_t));
    if (mem) {
        auto* w = (wchar_t*)GlobalLock(mem);
        MultiByteToWideChar(CP_UTF8, 0, text.c_str(), (int)text.size(), w, n);
        w[n] = 0;
        GlobalUnlock(mem);
        SetClipboardData(CF_UNICODETEXT, mem);
    }
    CloseClipboard();
}

std::string GetClipboardText() {
    std::string out;
    if (!OpenClipboard(nullptr)) return out;
    if (HANDLE h = GetClipboardData(CF_UNICODETEXT)) {
        if (auto* w = (const wchar_t*)GlobalLock(h)) {
            int n = WideCharToMultiByte(CP_UTF8, 0, w, -1, nullptr, 0, nullptr, nullptr);
            if (n > 1) {
                out.resize((size_t)n - 1);
                WideCharToMultiByte(CP_UTF8, 0, w, -1, out.data(), n, nullptr, nullptr);
            }
            GlobalUnlock(h);
        }
    }
    CloseClipboard();
    return out;
}
#endif

// ------------------------------------------------------------------ windows
void SetNextWindowPos(Vec2 pos) { C().nextPos = true; C().nextPosV = pos; }
void SetNextWindowSize(Vec2 size) { C().nextSize = true; C().nextSizeV = size; }
void SetNextWindowFocus() { C().nextFocus = true; }
bool PeekNextWindowSize(Vec2& out) {
    if (!C().nextSize) return false;
    out = C().nextSizeV;
    return true;
}

bool Begin(const std::string& name, int flags) {
    Context& c = C();
    std::string id = IdOf(name);
    Window* w = nullptr;
    auto it = c.byId.find(id);
    if (it != c.byId.end()) w = it->second;
    else {
        auto nw = std::make_unique<Window>();
        nw->id = id;
        w = nw.get();
        c.byId[id] = w;
        c.windows.push_back(std::move(nw));
        if (!(flags & (WindowNoFocusOnAppearing | WindowNoInputs | WindowNoBringToFrontOnFocus))) c.focused = w;
    }
    bool appearing = w->lastFrame < c.frame - 1;
    w->name = name;
    w->flags = flags;
    if (c.nextPos) w->pos = c.nextPosV;
    if (c.nextSize) w->size = c.nextSizeV;
    if (c.nextFocus) FocusWindow(w);
    c.nextPos = c.nextSize = c.nextFocus = false;
    if (appearing && !(flags & (WindowNoFocusOnAppearing | WindowNoInputs)) && (flags & WindowModal)) FocusWindow(w);
    if (w->lastFrame != c.frame) {
        w->vertices.clear();
        w->batches.clear();
    }
    w->lastFrame = c.frame;
    w->parent = c.stack.empty() ? nullptr : c.stack.back();
    w->cursor = w->pos;
    w->cursorMaxY = w->pos.y;
    w->clipStack.clear();
    w->clipStack.push_back({w->pos.x, w->pos.y, w->pos.x + w->size.x, w->pos.y + w->size.y});
    c.stack.push_back(w);
    return !(flags & WindowHidden);
}

void End() {
    Context& c = C();
    if (!c.stack.empty()) c.stack.pop_back();
}

Window* GetCurrentWindow() { return C().stack.empty() ? nullptr : C().stack.back(); }
Window* FindWindowByName(const std::string& name) {
    auto it = C().byId.find(IdOf(name));
    return it == C().byId.end() ? nullptr : it->second;
}
Vec2 GetWindowPos() { Window* w = GetCurrentWindow(); return w ? w->pos : Vec2{0, 0}; }
Vec2 GetWindowSize() { Window* w = GetCurrentWindow(); return w ? w->size : Vec2{0, 0}; }
Vec2 WindowPos(Window* w) { return w ? w->pos : Vec2{0, 0}; }
Vec2 WindowSize(Window* w) { return w ? w->size : Vec2{0, 0}; }

bool IsWindowFocused(Window* w) {
    Context& c = C();
    if (!w || !c.focused || !c.appFocused) return false;
    for (Window* f = c.focused; f; f = f->parent)
        if (f == w) return true;
    return Root(c.focused) == Root(w) && false;
}
bool IsWindowFocused() { return IsWindowFocused(GetCurrentWindow()); }
bool IsWindowHovered() {
    Window* w = GetCurrentWindow();
    for (Window* h = C().hovered; h; h = h->parent)
        if (h == w) return true;
    return false;
}

void SetWindowFocus(const std::string& name) {
    if (Window* w = FindWindowByName(name)) FocusWindow(w);
}

void FocusWindow(Window* w) {
    Context& c = C();
    if (w && (w->flags & WindowNoInputs)) return;
    c.focused = w;
    if (w && !(w->flags & WindowNoBringToFrontOnFocus)) BringWindowToDisplayFront(w);
}

void BringWindowToDisplayFront(Window* w) {
    auto& v = C().windows;
    auto it = std::find_if(v.begin(), v.end(), [&](auto& p) { return p.get() == w; });
    if (it == v.end() || it == v.end() - 1) return;
    std::unique_ptr<Window> keep = std::move(*it);
    v.erase(it);
    v.push_back(std::move(keep));
}

void BringWindowToDisplayBack(Window* w) {
    auto& v = C().windows;
    auto it = std::find_if(v.begin(), v.end(), [&](auto& p) { return p.get() == w; });
    if (it == v.end() || it == v.begin()) return;
    std::unique_ptr<Window> keep = std::move(*it);
    v.erase(it);
    v.insert(v.begin(), std::move(keep));
}

void BringWindowToDisplayBehind(Window* w, Window* above) {
    if (!w || !above || w == above) return;
    auto& v = C().windows;
    auto it = std::find_if(v.begin(), v.end(), [&](auto& p) { return p.get() == w; });
    if (it == v.end()) return;
    std::unique_ptr<Window> keep = std::move(*it);
    v.erase(it);
    auto at = std::find_if(v.begin(), v.end(), [&](auto& p) { return p.get() == above; });
    v.insert(at, std::move(keep));
}

namespace {
float g_insetTop = 0, g_insetBottom = 0;
}
const Viewport* GetMainViewport() {
    static Viewport vp;
    vp.Pos = {0, 0};
    vp.Size = C().io.DisplaySize;
    vp.WorkPos = {0, g_insetTop};
    vp.WorkSize = {vp.Size.x, std::max(0.0f, vp.Size.y - g_insetTop - g_insetBottom)};
    return &vp;
}
void SetWorkInsets(float top, float bottom) { g_insetTop = top; g_insetBottom = bottom; }
Vec2 ViewportPos() { return {0, 0}; }
Vec2 ViewportSize() { return C().io.DisplaySize; }

// ------------------------------------------------------------------ layout
Vec2 GetCursorScreenPos() { Window* w = GetCurrentWindow(); return w ? w->cursor : Vec2{0, 0}; }
void SetCursorScreenPos(Vec2 p) {
    if (Window* w = GetCurrentWindow()) {
        w->cursor = p;
        w->cursorMaxY = std::max(w->cursorMaxY, p.y);
    }
}
Vec2 GetContentRegionAvail() {
    Window* w = GetCurrentWindow();
    if (!w) return {0, 0};
    return {std::max(0.0f, w->pos.x + w->size.x - w->cursor.x), std::max(0.0f, w->pos.y + w->size.y - w->cursor.y)};
}
void Dummy(Vec2 size) {
    Window* w = GetCurrentWindow();
    if (!w) return;
    w->cursor.y += size.y;
    w->cursor.x = w->pos.x;
    w->cursorMaxY = std::max(w->cursorMaxY, w->cursor.y);
}

// ------------------------------------------------------------------ items
ItemState Item(const std::string& id, Vec2 pos, Vec2 size) {
    Context& c = C();
    ItemState s;
    Window* w = GetCurrentWindow();
    std::string key = (w ? w->id : std::string()) + "/" + id;
    bool over = Inside(c.io.MousePos, pos, size);
    if (w) {
        // Clip to the window's clip rectangle.
        auto& cl = w->clipStack.back();
        over = over && c.io.MousePos.x >= cl[0] && c.io.MousePos.y >= cl[1] && c.io.MousePos.x < cl[2] && c.io.MousePos.y < cl[3];
    }
    bool windowHovered = false;
    for (Window* h = c.hovered; h; h = h->parent)
        if (h == w) { windowHovered = h == c.hovered; break; }
    s.hovered = over && windowHovered && (c.activeId.empty() || c.activeId == key);
    if (c.activeId == key) {
        c.activeSeen = true;
        if (!(IsMouseDown(0) || IsMouseDown(1) || IsMouseDown(2))) {
            c.activeId.clear();
            s.deactivated = true;
        } else {
            s.active = true;
        }
    } else if (s.hovered && (IsMouseClicked(0) || IsMouseClicked(1) || IsMouseClicked(2))) {
        c.activeId = key;
        c.activeSeen = true;
        s.active = s.activated = true;
    }
    if (w) {
        w->cursor = {pos.x, pos.y + size.y};
        w->cursorMaxY = std::max(w->cursorMaxY, pos.y + size.y);
    }
    return s;
}

bool IsAnyItemActive() { return !C().activeId.empty(); }

// ------------------------------------------------------------------ drawing
namespace {
Window* DrawTarget() {
    Context& c = C();
    if (c.foreground && c.stack.empty()) return c.foreground;
    return GetCurrentWindow();
}
}  // namespace

void AddTriangles(const Vertex* v, size_t count, const Texture* texture, void* view) {
    Window* w = DrawTarget();
    if (!w || count == 0) return;
    const auto& cl = w->clipStack.back();
    if (cl[2] <= cl[0] || cl[3] <= cl[1]) return;
    bool merge = !w->batches.empty() && w->batches.back().texture == texture && w->batches.back().view == view &&
                 std::equal(cl.begin(), cl.end(), w->batches.back().clip);
    if (!merge) {
        UIBatch b;
        b.texture = const_cast<Texture*>(texture);
        b.view = view;
        b.first = (uint32_t)w->vertices.size();
        b.count = 0;
        b.clipped = true;
        std::copy(cl.begin(), cl.end(), b.clip);
        w->batches.push_back(b);
    }
    for (size_t i = 0; i < count; ++i) {
        Color col = ToColor(v[i].col);
        w->vertices.push_back({v[i].x, v[i].y, v[i].u, v[i].v, col.r, col.g, col.b, col.a});
    }
    w->batches.back().count += (uint32_t)count;
}

void AddRectFilled(Vec2 a, Vec2 b, Col32 col) {
    Vertex q[6] = {{a.x, a.y, 0, 0, col}, {b.x, a.y, 0, 0, col}, {b.x, b.y, 0, 0, col},
                   {a.x, a.y, 0, 0, col}, {b.x, b.y, 0, 0, col}, {a.x, b.y, 0, 0, col}};
    AddTriangles(q, 6);
}

void AddRect(Vec2 a, Vec2 b, Col32 col, float t) {
    AddRectFilled(a, {b.x, a.y + t}, col);
    AddRectFilled({a.x, b.y - t}, b, col);
    AddRectFilled({a.x, a.y + t}, {a.x + t, b.y - t}, col);
    AddRectFilled({b.x - t, a.y + t}, {b.x, b.y - t}, col);
}

void AddLine(Vec2 a, Vec2 b, Col32 col, float t) {
    float dx = b.x - a.x, dy = b.y - a.y, l = std::sqrt(dx * dx + dy * dy);
    if (l < 1e-4f) return;
    float nx = -dy / l * t * 0.5f, ny = dx / l * t * 0.5f;
    Vertex q[6] = {{a.x + nx, a.y + ny, 0, 0, col}, {b.x + nx, b.y + ny, 0, 0, col}, {b.x - nx, b.y - ny, 0, 0, col},
                   {a.x + nx, a.y + ny, 0, 0, col}, {b.x - nx, b.y - ny, 0, 0, col}, {a.x - nx, a.y - ny, 0, 0, col}};
    AddTriangles(q, 6);
}

void PushClipRect(Vec2 a, Vec2 b) {
    Window* w = DrawTarget();
    if (!w) return;
    auto cl = w->clipStack.back();
    w->clipStack.push_back({std::max(cl[0], a.x), std::max(cl[1], a.y), std::min(cl[2], b.x), std::min(cl[3], b.y)});
}

void PopClipRect() {
    Window* w = DrawTarget();
    if (w && w->clipStack.size() > 1) w->clipStack.pop_back();
}

void BeginForeground() {
    Context& c = C();
    Begin("##foreground", WindowNoInputs | WindowTopmost);
    Window* w = GetCurrentWindow();
    w->pos = {0, 0};
    w->size = c.io.DisplaySize;
    w->clipStack.back() = {0, 0, c.io.DisplaySize.x, c.io.DisplaySize.y};
    BringWindowToDisplayFront(w);
}

void EndForeground() { End(); }

// ------------------------------------------------------------------ drag & drop
void SetDragPayload(const Payload& p) {
    Context& c = C();
    if (!IsMouseDown(0)) return;
    c.payload = p;
    c.dragging = true;
    c.dropped = false;
}
const Payload* GetDragPayload() { return C().dragging ? &C().payload : nullptr; }
bool IsDragDropped() { return C().dragging && C().dropped && C().dropFrame == C().frame; }

// ------------------------------------------------------------------ render
void Render(Renderer& renderer) {
    Context& c = C();
    UIDrawData data;
    data.width = (int)c.io.DisplaySize.x;
    data.height = (int)c.io.DisplaySize.y;
    std::vector<Window*> order;
    for (auto& w : c.windows)
        if (Visible(w.get())) order.push_back(w.get());
    std::stable_partition(order.begin(), order.end(), [](Window* w) { return !(w->flags & WindowTopmost); });
    for (Window* w : order) {
        uint32_t base = (uint32_t)data.vertices.size();
        data.vertices.insert(data.vertices.end(), w->vertices.begin(), w->vertices.end());
        for (UIBatch b : w->batches) {
            b.first += base;
            data.batches.push_back(b);
        }
    }
    renderer.DrawUIGamma(data);
}

}  // namespace prism::editor::gui
