#include "prism/Platform.h"

#include <windows.h>
#include <windowsx.h>

namespace prism {

namespace {
const wchar_t* kClassName = L"PrismEngineWindow";
bool g_classRegistered = false;
}  // namespace

bool Window::Create(const std::string& title, int width, int height, bool visible) {
    HINSTANCE inst = GetModuleHandleW(nullptr);
    if (!g_classRegistered) {
        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.style = CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS;
        wc.lpfnWndProc = reinterpret_cast<WNDPROC>(&Window::WndProc);
        wc.hInstance = inst;
        wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        wc.lpszClassName = kClassName;
        if (!RegisterClassExW(&wc)) return false;
        g_classRegistered = true;
    }
    RECT r{0, 0, width, height};
    AdjustWindowRect(&r, WS_OVERLAPPEDWINDOW, FALSE);
    std::wstring wt = Widen(title);
    hwnd_ = CreateWindowExW(0, kClassName, wt.c_str(), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT,
                            r.right - r.left, r.bottom - r.top, nullptr, nullptr, inst, this);
    if (!hwnd_) return false;
    RECT cr;
    GetClientRect(hwnd_, &cr);
    width_ = cr.right - cr.left;
    height_ = cr.bottom - cr.top;
    if (visible) { ShowWindow(hwnd_, SW_SHOW); UpdateWindow(hwnd_); }
    return true;
}

void Window::Destroy() {
    if (hwnd_) { DestroyWindow(hwnd_); hwnd_ = nullptr; }
}

bool Window::PumpMessages() {
    MSG msg;
    while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        if (msg.message == WM_QUIT) closed_ = true;
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    return !closed_;
}

void Window::SetTitle(const std::string& title) {
    if (hwnd_) SetWindowTextW(hwnd_, Widen(title).c_str());
}

intptr_t __stdcall Window::WndProc(HWND hwnd, unsigned msg, uintptr_t wp, intptr_t lp) {
    Window* self = nullptr;
    if (msg == WM_NCCREATE) {
        auto* cs = reinterpret_cast<CREATESTRUCTW*>(lp);
        self = static_cast<Window*>(cs->lpCreateParams);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
        if (self) self->hwnd_ = hwnd;
    } else {
        self = reinterpret_cast<Window*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    }
    if (self) return self->Handle(hwnd, msg, wp, lp);
    return DefWindowProcW(hwnd, msg, wp, lp);
}

intptr_t Window::Handle(HWND hwnd, unsigned msg, uintptr_t wp, intptr_t lp) {
    Input::OnMessage(msg, wp, lp);
    if (hook_) {
        intptr_t result = 0;
        if (hook_(hwnd, msg, wp, lp, result)) return result;
    }
    switch (msg) {
        case WM_SIZE:
            if (wp == SIZE_MINIMIZED) {
                minimized_ = true;
            } else {
                minimized_ = false;
                int w = LOWORD(lp), h = HIWORD(lp);
                if (w != width_ || h != height_) { width_ = w; height_ = h; resized_ = true; }
            }
            return 0;
        case WM_KILLFOCUS:
            Input::ResetAll();
            return 0;
        case WM_CLOSE:
            closed_ = true;
            return 0;
        case WM_DESTROY:
            return 0;
        case WM_ERASEBKGND:
            return 1;
    }
    return DefWindowProcW(hwnd, msg, wp, lp);
}

void Window::SetFullscreen(bool on) {
    if (!hwnd_ || on == fullscreen_) return;
    if (on) {
        RECT r;
        GetWindowRect(hwnd_, &r);
        savedRect_[0] = r.left; savedRect_[1] = r.top; savedRect_[2] = r.right; savedRect_[3] = r.bottom;
        savedStyle_ = GetWindowLongW(hwnd_, GWL_STYLE);
        MONITORINFO mi{sizeof(mi)};
        GetMonitorInfoW(MonitorFromWindow(hwnd_, MONITOR_DEFAULTTONEAREST), &mi);
        SetWindowLongW(hwnd_, GWL_STYLE, WS_POPUP | WS_VISIBLE);
        SetWindowPos(hwnd_, HWND_TOP, mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right - mi.rcMonitor.left,
                     mi.rcMonitor.bottom - mi.rcMonitor.top, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
    } else {
        SetWindowLongW(hwnd_, GWL_STYLE, savedStyle_ ? savedStyle_ : (WS_OVERLAPPEDWINDOW | WS_VISIBLE));
        SetWindowPos(hwnd_, HWND_NOTOPMOST, savedRect_[0], savedRect_[1], savedRect_[2] - savedRect_[0], savedRect_[3] - savedRect_[1],
                     SWP_FRAMECHANGED | SWP_SHOWWINDOW);
    }
    fullscreen_ = on;
}

void Window::SetClientSize(int width, int height) {
    if (!hwnd_ || fullscreen_ || width <= 0 || height <= 0) return;
    RECT r{0, 0, width, height};
    AdjustWindowRect(&r, (DWORD)GetWindowLongW(hwnd_, GWL_STYLE), FALSE);
    SetWindowPos(hwnd_, nullptr, 0, 0, r.right - r.left, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER);
}

// ------------------------------- Input ------------------------------------
namespace {
struct InputState {
    bool pad[16] = {};
    bool padPressed[16] = {};
    float padAxes[6] = {};
    bool padConnected = false;
    bool cursorVisible = true;
    int lockMode = 0;
    HWND lockWindow = nullptr;
    bool keys[256] = {};
    bool keysPressed[256] = {};
    bool keysReleased[256] = {};
    bool mouse[5] = {};
    bool mousePressed[5] = {};
    bool mouseReleased[5] = {};
    Vec2 mousePos, mouseDelta, lastMousePos;
    bool haveLastMouse = false;
    float wheel = 0;
};
InputState g;
}  // namespace

namespace {
using XInputGetStateFn = DWORD(WINAPI*)(DWORD, void*);
XInputGetStateFn LoadXInput() {
    static XInputGetStateFn fn = [] {
        for (const wchar_t* dll : {L"xinput1_4.dll", L"xinput1_3.dll", L"xinput9_1_0.dll"}) {
            if (HMODULE m = LoadLibraryW(dll))
                if (auto f = (XInputGetStateFn)GetProcAddress(m, "XInputGetState")) return f;
        }
        return (XInputGetStateFn) nullptr;
    }();
    return fn;
}

struct XInputGamepad {
    WORD wButtons;
    BYTE bLeftTrigger, bRightTrigger;
    SHORT sThumbLX, sThumbLY, sThumbRX, sThumbRY;
};
struct XInputState {
    DWORD dwPacketNumber;
    XInputGamepad Gamepad;
};

float StickValue(SHORT v, SHORT deadzone) {
    float f = (float)v / 32767.0f;
    float dz = (float)deadzone / 32767.0f;
    if (std::fabs(f) < dz) return 0.0f;
    float s = (std::fabs(f) - dz) / (1.0f - dz);
    return std::copysign(std::min(s, 1.0f), f);
}

void PollGamepad() {
    static int counter = 0;
    g.padConnected = false;
    XInputGetStateFn fn = LoadXInput();
    if (!fn) return;
    // A missing controller makes XInputGetState slow on some systems: re-check only now and then.
    static bool lastConnected = false;
    if (!lastConnected && (counter++ % 120) != 0) return;
    XInputState st{};
    if (fn(0, &st) != 0) { lastConnected = false; for (bool& b : g.pad) b = false; for (float& a : g.padAxes) a = 0; return; }
    lastConnected = true;
    g.padConnected = true;
    const WORD b = st.Gamepad.wButtons;
    const WORD masks[14] = {0x1000, 0x2000, 0x4000, 0x8000, 0x0100, 0x0200, 0x0020, 0x0010, 0x0040, 0x0080, 0x0001, 0x0002, 0x0004, 0x0008};
    for (int i = 0; i < 14; ++i) {
        bool down = (b & masks[i]) != 0;
        if (down && !g.pad[i]) g.padPressed[i] = true;
        g.pad[i] = down;
    }
    g.padAxes[0] = StickValue(st.Gamepad.sThumbLX, 7849);
    g.padAxes[1] = StickValue(st.Gamepad.sThumbLY, 7849);
    g.padAxes[2] = StickValue(st.Gamepad.sThumbRX, 8689);
    g.padAxes[3] = StickValue(st.Gamepad.sThumbRY, 8689);
    g.padAxes[4] = st.Gamepad.bLeftTrigger / 255.0f;
    g.padAxes[5] = st.Gamepad.bRightTrigger / 255.0f;
}
}  // namespace

bool Input::GamepadConnected() { return g.padConnected; }
bool Input::GamepadButtonDown(int i) { return i >= 0 && i < 16 && g.pad[i]; }
bool Input::GamepadButtonPressed(int i) { return i >= 0 && i < 16 && g.padPressed[i]; }
float Input::GamepadAxis(int a) { return a >= 0 && a < 6 ? g.padAxes[a] : 0.0f; }

void Input::SetCursorState(void* hwnd, bool visible, int lockMode) {
    HWND w = (HWND)hwnd;
    if (g.cursorVisible != visible) {
        // ShowCursor keeps a display counter: normalise it.
        if (visible) while (ShowCursor(TRUE) < 0) {}
        else while (ShowCursor(FALSE) >= 0) {}
        g.cursorVisible = visible;
    }
    g.lockMode = lockMode;
    g.lockWindow = w;
    if (lockMode == 0 || !w) {
        ClipCursor(nullptr);
    } else {
        RECT rc;
        GetClientRect(w, &rc);
        POINT tl{rc.left, rc.top}, br{rc.right, rc.bottom};
        ClientToScreen(w, &tl);
        ClientToScreen(w, &br);
        RECT clip{tl.x, tl.y, br.x, br.y};
        ClipCursor(&clip);
        if (lockMode == 1) {
            SetCursorPos((clip.left + clip.right) / 2, (clip.top + clip.bottom) / 2);
            g.haveLastMouse = false;
        }
    }
}

void Input::NewFrame() {
    PollGamepad();
    std::fill(std::begin(g.keysPressed), std::end(g.keysPressed), false);
    std::fill(std::begin(g.keysReleased), std::end(g.keysReleased), false);
    std::fill(std::begin(g.mousePressed), std::end(g.mousePressed), false);
    std::fill(std::begin(g.mouseReleased), std::end(g.mouseReleased), false);
    std::fill(std::begin(g.padPressed), std::end(g.padPressed), false);
    g.mouseDelta = {0, 0};
    g.wheel = 0;
    // Locked cursor: bring it back to the centre so relative motion never runs out of room.
    if (g.lockMode == 1 && g.lockWindow && GetForegroundWindow() == g.lockWindow) {
        RECT rc;
        GetClientRect(g.lockWindow, &rc);
        POINT c{(rc.right - rc.left) / 2, (rc.bottom - rc.top) / 2};
        POINT sc = c;
        ClientToScreen(g.lockWindow, &sc);
        SetCursorPos(sc.x, sc.y);
        g.mousePos = {(float)c.x, (float)c.y};
        g.haveLastMouse = true;
    }
}

void Input::ResetAll() {
    std::fill(std::begin(g.keys), std::end(g.keys), false);
    std::fill(std::begin(g.mouse), std::end(g.mouse), false);
}

void Input::OnMessage(unsigned msg, uintptr_t wp, intptr_t lp) {
    auto setMouse = [](int b, bool down) {
        if (b < 0 || b > 4) return;
        if (down && !g.mouse[b]) g.mousePressed[b] = true;
        if (!down && g.mouse[b]) g.mouseReleased[b] = true;
        g.mouse[b] = down;
    };
    switch (msg) {
        case WM_KEYDOWN:
        case WM_SYSKEYDOWN: {
            int vk = (int)wp & 0xFF;
            if (!g.keys[vk]) g.keysPressed[vk] = true;
            g.keys[vk] = true;
            break;
        }
        case WM_KEYUP:
        case WM_SYSKEYUP: {
            int vk = (int)wp & 0xFF;
            if (g.keys[vk]) g.keysReleased[vk] = true;
            g.keys[vk] = false;
            break;
        }
        case WM_LBUTTONDOWN: case WM_LBUTTONDBLCLK: setMouse(0, true); break;
        case WM_LBUTTONUP: setMouse(0, false); break;
        case WM_RBUTTONDOWN: case WM_RBUTTONDBLCLK: setMouse(1, true); break;
        case WM_RBUTTONUP: setMouse(1, false); break;
        case WM_MBUTTONDOWN: case WM_MBUTTONDBLCLK: setMouse(2, true); break;
        case WM_MBUTTONUP: setMouse(2, false); break;
        case WM_MOUSEMOVE: {
            Vec2 p{(float)GET_X_LPARAM(lp), (float)GET_Y_LPARAM(lp)};
            if (g.haveLastMouse) g.mouseDelta = g.mouseDelta + (p - g.mousePos);
            g.mousePos = p;
            g.haveLastMouse = true;
            break;
        }
        case WM_MOUSEWHEEL:
            g.wheel += (float)GET_WHEEL_DELTA_WPARAM(wp) / (float)WHEEL_DELTA;
            break;
        default: break;
    }
}

// Key ids 330..345 address gamepad buttons (the same numbers as the joystick button key codes).
bool Input::KeyDown(int vk) {
    if (vk >= 330 && vk < 346) return GamepadButtonDown(vk - 330);
    return vk >= 0 && vk < 256 && g.keys[vk];
}
bool Input::KeyPressed(int vk) {
    if (vk >= 330 && vk < 346) return GamepadButtonPressed(vk - 330);
    return vk >= 0 && vk < 256 && g.keysPressed[vk];
}
bool Input::KeyReleased(int vk) { return vk >= 0 && vk < 256 && g.keysReleased[vk]; }
bool Input::MouseDown(int b) { return b >= 0 && b < 5 && g.mouse[b]; }
bool Input::MousePressed(int b) { return b >= 0 && b < 5 && g.mousePressed[b]; }
bool Input::MouseReleased(int b) { return b >= 0 && b < 5 && g.mouseReleased[b]; }
Vec2 Input::MousePosition() { return g.mousePos; }
Vec2 Input::MouseDelta() { return g.mouseDelta; }
float Input::Wheel() { return g.wheel; }

}  // namespace prism
