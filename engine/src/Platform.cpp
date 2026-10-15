#include "prism/Platform.h"

#include "PlatformInternal.h"
#include "prism/WinCompat.h"

#ifdef _WIN32
#include <windowsx.h>
#include <shellapi.h>
#pragma comment(lib, "shell32.lib")
#endif

namespace prism {

// The Win32 window, frame limiter and XInput live in this file; PlatformSDL.cpp is their counterpart elsewhere.
// Everything below the "Input" divider (touch and pen bookkeeping, key and mouse state, message decoding) is shared.
#ifdef _WIN32

FrameLimiter::~FrameLimiter() {
    if (timer_) CloseHandle(timer_);
}

void FrameLimiter::Wait(double fps) {
    using clock = std::chrono::steady_clock;
    if (fps <= 0) { deadline_ = {}; return; }
    auto period = std::chrono::duration_cast<clock::duration>(std::chrono::duration<double>(1.0 / fps));
    auto now0 = clock::now();
    if (deadline_ == clock::time_point{} || now0 - deadline_ > period * 2) deadline_ = now0;
    deadline_ += period;
    if (!timer_) timer_ = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
    for (;;) {
        auto left = deadline_ - clock::now();
        if (left <= clock::duration::zero()) break;
        auto us = std::chrono::duration_cast<std::chrono::microseconds>(left).count();
        if (us > 800) {
            if (timer_) {
                LARGE_INTEGER due;
                due.QuadPart = -(LONGLONG)(us - 500) * 10;   // 100 ns units, relative
                SetWaitableTimer(timer_, &due, 0, nullptr, nullptr, FALSE);
                WaitForSingleObject(timer_, 100);
            } else {
                Sleep((DWORD)std::max<long long>((us - 1000) / 1000, 0));
            }
        } else {
            YieldProcessor();
        }
    }
}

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
    DragAcceptFiles(hwnd_, TRUE);   // files from Explorer arrive as WM_DROPFILES (see TakeDroppedFiles)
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

void Window::WaitForMessages(double ms) {
    if (ms <= 0) return;
    MsgWaitForMultipleObjectsEx(0, nullptr, (DWORD)ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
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

namespace {
// Touch and pen pointer messages -> Input::OnPointer. The message still reaches DefWindowProc, which turns
// touches and pen taps into mouse messages for code that only knows the mouse.
void ForwardPointer(HWND hwnd, unsigned msg, uintptr_t wp) {
    UINT32 id = GET_POINTERID_WPARAM(wp);
    POINTER_INPUT_TYPE type = PT_POINTER;
    if (!GetPointerType(id, &type)) return;
    PointerSample s;
    s.id = (int)id;
    POINTER_INFO info{};
    if (type == PT_TOUCH) {
        POINTER_TOUCH_INFO t{};
        if (!GetPointerTouchInfo(id, &t)) return;
        info = t.pointerInfo;
        s.type = 0;
        if (t.touchMask & TOUCH_MASK_PRESSURE) s.pressure = std::clamp(t.pressure / 1024.0f, 0.0f, 1.0f);
        if (t.touchMask & TOUCH_MASK_CONTACTAREA)
            s.radius = 0.25f * (float)((t.rcContact.right - t.rcContact.left) + (t.rcContact.bottom - t.rcContact.top));
    } else if (type == PT_PEN) {
        POINTER_PEN_INFO p{};
        if (!GetPointerPenInfo(id, &p)) return;
        info = p.pointerInfo;
        s.type = 1;
        s.pressure = (p.penMask & PEN_MASK_PRESSURE) ? std::clamp(p.pressure / 1024.0f, 0.0f, 1.0f) : 1.0f;
        if (p.penMask & PEN_MASK_TILT_X) s.tiltX = (float)p.tiltX;
        if (p.penMask & PEN_MASK_TILT_Y) s.tiltY = (float)p.tiltY;
        if (p.penMask & PEN_MASK_ROTATION) s.twist = (float)p.rotation;
        s.barrel = (p.penFlags & PEN_FLAG_BARREL) != 0;
        s.inverted = (p.penFlags & PEN_FLAG_INVERTED) != 0;
        s.eraser = (p.penFlags & PEN_FLAG_ERASER) != 0;
    } else {
        return;   // mouse and touchpad keep using mouse messages
    }
    POINT pt = info.ptPixelLocation;
    ScreenToClient(hwnd, &pt);
    s.position = {(float)pt.x, (float)pt.y};
    s.contact = (info.pointerFlags & POINTER_FLAG_INCONTACT) != 0 && msg != WM_POINTERUP;
    s.inRange = (info.pointerFlags & POINTER_FLAG_INRANGE) != 0 && msg != WM_POINTERLEAVE;
    s.canceled = (info.pointerFlags & POINTER_FLAG_CANCELED) != 0 || msg == WM_POINTERCAPTURECHANGED;
    if (s.canceled) s.contact = false;
    Input::OnPointer(s);
}
}  // namespace

intptr_t Window::Handle(HWND hwnd, unsigned msg, uintptr_t wp, intptr_t lp) {
    if ((msg >= WM_KEYFIRST && msg <= WM_KEYLAST) || (msg >= WM_MOUSEFIRST && msg <= WM_MOUSELAST) || (msg >= WM_POINTERUPDATE && msg <= 0x0257 /* last WM_POINTER* */) ||
        msg == WM_INPUT || msg == WM_MOUSELEAVE || msg == WM_NCMOUSEMOVE || msg == WM_SIZE || msg == WM_ACTIVATE || msg == WM_SETFOCUS ||
        msg == WM_KILLFOCUS || msg == WM_DROPFILES || msg == WM_CAPTURECHANGED || msg == WM_DPICHANGED)
        ++inputCount_;
    Input::OnMessage(msg, wp, lp);
    if (msg == WM_POINTERDOWN || msg == WM_POINTERUPDATE || msg == WM_POINTERUP || msg == WM_POINTERLEAVE || msg == WM_POINTERCAPTURECHANGED)
        ForwardPointer(hwnd, msg, wp);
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
        case WM_DROPFILES: {
            HDROP drop = (HDROP)wp;
            UINT n = DragQueryFileW(drop, 0xFFFFFFFF, nullptr, 0);
            for (UINT i = 0; i < n; ++i) {
                UINT len = DragQueryFileW(drop, i, nullptr, 0);
                std::wstring p(len, L'\0');
                DragQueryFileW(drop, i, p.data(), len + 1);
                droppedFiles_.push_back(std::move(p));
            }
            POINT pt{};
            DragQueryPoint(drop, &pt);
            dropPoint_ = {(float)pt.x, (float)pt.y};
            DragFinish(drop);
            return 0;
        }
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

#endif  // _WIN32

// ------------------------------- Input ------------------------------------
namespace detail {
InputState g;
}  // namespace detail
namespace {
detail::InputState& g = detail::g;
}  // namespace

#ifdef _WIN32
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

namespace detail {
void PollGamepadPlatform() { PollGamepad(); }

// Locked cursor: bring it back to the centre so relative motion never runs out of room.
void RecenterLockedCursor() {
    HWND lw = (HWND)g.lockWindow;
    if (g.lockMode == 1 && lw && GetForegroundWindow() == lw) {
        RECT rc;
        GetClientRect(lw, &rc);
        POINT c{(rc.right - rc.left) / 2, (rc.bottom - rc.top) / 2};
        POINT sc = c;
        ClientToScreen(lw, &sc);
        SetCursorPos(sc.x, sc.y);
        g.mousePos = {(float)c.x, (float)c.y};
        g.haveLastMouse = true;
    }
}
}  // namespace detail
#endif  // _WIN32

// ---- touch and pen ---------------------------------------------------------------------------
namespace {
struct TouchStore {
    std::vector<TouchPoint> touches;
    std::unordered_map<int, Vec2> framePos;   // pointer id -> position at the start of the frame
    PenState pen;
    Vec2 penFramePos;
    Vec2 lastTapPos;
    double lastTapTime = -10;
    int lastTapCount = 0;
} t;

double NowSeconds() {
    return std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

void TouchNewFrame() {
    // Ended/canceled touches were reported for one frame; the rest start the frame stationary.
    t.touches.erase(std::remove_if(t.touches.begin(), t.touches.end(),
                                   [](const TouchPoint& p) { return p.phase == TouchPhase::Ended || p.phase == TouchPhase::Canceled; }),
                    t.touches.end());
    for (TouchPoint& p : t.touches) {
        p.phase = TouchPhase::Stationary;
        p.delta = {0, 0};
        t.framePos[p.pointerId] = p.position;
    }
    t.pen.tipPressed = t.pen.tipReleased = t.pen.barrelPressed = false;
    t.pen.delta = {0, 0};
    t.penFramePos = t.pen.position;
}
}  // namespace

void Input::OnPointer(const PointerSample& s) {
    if (s.type == 1) {
        PenState& p = t.pen;
        bool wasContact = p.contact, wasBarrel = p.barrel, wasInRange = p.inRange;
        p.inRange = s.inRange || s.contact;
        p.contact = s.contact;
        if (!wasInRange) t.penFramePos = s.position;
        p.position = s.position;
        p.delta = p.position - t.penFramePos;
        p.pressure = s.contact ? s.pressure : 0.0f;
        p.tiltX = s.tiltX;
        p.tiltY = s.tiltY;
        p.twist = s.twist;
        p.eraser = s.eraser || s.inverted;
        p.inverted = s.inverted;
        p.barrel = s.barrel;
        if (p.contact && !wasContact) p.tipPressed = true;
        if (!p.contact && wasContact) p.tipReleased = true;
        if (p.barrel && !wasBarrel) p.barrelPressed = true;
        return;
    }
    auto it = std::find_if(t.touches.begin(), t.touches.end(), [&](const TouchPoint& p) {
        return p.pointerId == s.id && p.phase != TouchPhase::Ended && p.phase != TouchPhase::Canceled;
    });
    if (it == t.touches.end()) {
        if (!s.contact) return;   // hover or a late update of a finished touch
        TouchPoint p;
        p.pointerId = s.id;
        // The smallest finger id not in use.
        for (int f = 0;; ++f)
            if (std::none_of(t.touches.begin(), t.touches.end(), [&](const TouchPoint& o) { return o.fingerId == f; })) { p.fingerId = f; break; }
        p.position = s.position;
        p.pressure = s.pressure;
        p.radius = s.radius;
        p.phase = TouchPhase::Began;
        p.startTime = NowSeconds();
        // Taps close in time and place count up (double tap = 2).
        Vec2 d = s.position - t.lastTapPos;
        p.tapCount = (p.startTime - t.lastTapTime < 0.35 && d.x * d.x + d.y * d.y < 30.0f * 30.0f) ? t.lastTapCount + 1 : 1;
        t.framePos[s.id] = s.position;
        t.touches.push_back(p);
        return;
    }
    TouchPoint& p = *it;
    p.pressure = s.contact ? s.pressure : p.pressure;
    p.radius = s.radius;
    Vec2 moved = s.position - p.position;
    p.position = s.position;
    auto fp = t.framePos.find(s.id);
    p.delta = p.position - (fp != t.framePos.end() ? fp->second : p.position);
    if (s.canceled) p.phase = TouchPhase::Canceled;
    else if (!s.contact) {
        p.phase = TouchPhase::Ended;
        // A short touch that hardly moved is a tap.
        if (NowSeconds() - p.startTime < 0.5) {
            t.lastTapPos = p.position;
            t.lastTapTime = NowSeconds();
            t.lastTapCount = p.tapCount;
        }
    } else if (p.phase != TouchPhase::Began && (moved.x != 0 || moved.y != 0)) p.phase = TouchPhase::Moved;
}

const std::vector<TouchPoint>& Input::Touches() { return t.touches; }
const PenState& Input::Pen() { return t.pen; }
#ifdef _WIN32
bool Input::TouchSupported() { return (GetSystemMetrics(SM_DIGITIZER) & NID_MULTI_INPUT) != 0 || (GetSystemMetrics(SM_DIGITIZER) & NID_INTEGRATED_TOUCH) != 0; }
bool Input::PenSupported() { return (GetSystemMetrics(SM_DIGITIZER) & (NID_INTEGRATED_PEN | NID_EXTERNAL_PEN)) != 0; }
#endif

bool Input::GamepadConnected() { return g.padConnected; }
bool Input::GamepadButtonDown(int i) { return i >= 0 && i < 16 && g.pad[i]; }
bool Input::GamepadButtonPressed(int i) { return i >= 0 && i < 16 && g.padPressed[i]; }
float Input::GamepadAxis(int a) { return a >= 0 && a < 6 ? g.padAxes[a] : 0.0f; }

#ifdef _WIN32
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

std::string GetClipboardText() {
    std::string out;
    if (!OpenClipboard(nullptr)) return out;
    if (HANDLE h = GetClipboardData(CF_UNICODETEXT)) {
        if (auto* w = (const wchar_t*)GlobalLock(h)) { out = Narrow(w); GlobalUnlock(h); }
    }
    CloseClipboard();
    return out;
}

void SetClipboardText(const std::string& text) {
    if (!OpenClipboard(nullptr)) return;
    EmptyClipboard();
    std::wstring w = Widen(text);
    if (HGLOBAL h = GlobalAlloc(GMEM_MOVEABLE, (w.size() + 1) * sizeof(wchar_t))) {
        std::memcpy(GlobalLock(h), w.c_str(), (w.size() + 1) * sizeof(wchar_t));
        GlobalUnlock(h);
        SetClipboardData(CF_UNICODETEXT, h);
    }
    CloseClipboard();
}
#endif  // _WIN32

const std::u32string& Input::Chars() { return g.chars; }

void Input::NewFrame() {
    detail::PollGamepadPlatform();
    TouchNewFrame();
    std::fill(std::begin(g.keysPressed), std::end(g.keysPressed), false);
    std::fill(std::begin(g.keysReleased), std::end(g.keysReleased), false);
    std::fill(std::begin(g.mousePressed), std::end(g.mousePressed), false);
    std::fill(std::begin(g.mouseReleased), std::end(g.mouseReleased), false);
    std::fill(std::begin(g.padPressed), std::end(g.padPressed), false);
    g.mouseDelta = {0, 0};
    g.wheel = 0;
    g.chars.clear();
    detail::RecenterLockedCursor();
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
        case WM_CHAR: {
            char16_t c = (char16_t)wp;
            if (c >= 0xD800 && c < 0xDC00) { g.highSurrogate = c; break; }
            if (c >= 0xDC00 && c < 0xE000 && g.highSurrogate) {
                g.chars.push_back(0x10000 + (((char32_t)g.highSurrogate - 0xD800) << 10) + ((char32_t)c - 0xDC00));
                g.highSurrogate = 0;
                break;
            }
            if (c >= 32 && c != 127) g.chars.push_back(c);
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
