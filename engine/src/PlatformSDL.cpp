// Prism Engine — platform layer on SDL3 (Linux): window, input events, gamepad, cursor, clipboard.
//
// SDL events are translated into the same Win32-style messages the Windows window procedure receives
// (prism/WinCompat.h), then run through Input::OnMessage, the message hook and the default handling in
// Window::Handle, so everything above this file is shared with the Windows build.
#ifndef _WIN32

#include <SDL3/SDL.h>

#include <thread>

#include "PlatformInternal.h"
#include "prism/WinCompat.h"

namespace prism {

namespace {

constexpr unsigned kSizeMinimized = 1;   // WM_SIZE wparam, as SIZE_MINIMIZED

std::vector<Window*>& Windows() {
    static std::vector<Window*> w;
    return w;
}

Window* WindowFor(SDL_WindowID id) {
    SDL_Window* sw = SDL_GetWindowFromID(id);
    if (!sw) return nullptr;
    for (Window* w : Windows())
        if ((SDL_Window*)w->Handle() == sw) return w;
    return nullptr;
}

bool g_sdlReady = false;
bool g_penSeen = false;
bool g_touchSeen = false;

bool EnsureSdl() {
    if (g_sdlReady) return true;
    // The window title is the only icon source of a plain window; SDL's own signal handlers would take Ctrl+C away.
    SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, "1");
    SDL_SetHint(SDL_HINT_MOUSE_FOCUS_CLICKTHROUGH, "1");
    if (!SDL_Init(SDL_INIT_VIDEO | SDL_INIT_EVENTS | SDL_INIT_GAMEPAD)) {
        // A machine without a gamepad subsystem still gets a window.
        if (!SDL_Init(SDL_INIT_VIDEO | SDL_INIT_EVENTS)) {
            Log::Error("SDL_Init failed: {}", SDL_GetError());
            return false;
        }
    }
    g_sdlReady = true;
    return true;
}

// SDL scancode -> Win32 virtual-key code (the engine's key codes). 0: no equivalent.
int VkFromScancode(SDL_Scancode sc) {
    if (sc >= SDL_SCANCODE_A && sc <= SDL_SCANCODE_Z) return 'A' + (sc - SDL_SCANCODE_A);
    if (sc >= SDL_SCANCODE_1 && sc <= SDL_SCANCODE_9) return '1' + (sc - SDL_SCANCODE_1);
    if (sc >= SDL_SCANCODE_F1 && sc <= SDL_SCANCODE_F12) return VK_F1 + (sc - SDL_SCANCODE_F1);
    if (sc >= SDL_SCANCODE_F13 && sc <= SDL_SCANCODE_F24) return 0x7C + (sc - SDL_SCANCODE_F13);
    if (sc >= SDL_SCANCODE_KP_1 && sc <= SDL_SCANCODE_KP_9) return VK_NUMPAD1 + (sc - SDL_SCANCODE_KP_1);
    switch (sc) {
        case SDL_SCANCODE_0: return '0';
        case SDL_SCANCODE_KP_0: return VK_NUMPAD0;
        case SDL_SCANCODE_RETURN: case SDL_SCANCODE_KP_ENTER: return VK_RETURN;
        case SDL_SCANCODE_ESCAPE: return VK_ESCAPE;
        case SDL_SCANCODE_BACKSPACE: return VK_BACK;
        case SDL_SCANCODE_TAB: return VK_TAB;
        case SDL_SCANCODE_SPACE: return VK_SPACE;
        case SDL_SCANCODE_MINUS: return VK_OEM_MINUS;
        case SDL_SCANCODE_EQUALS: return VK_OEM_PLUS;
        case SDL_SCANCODE_LEFTBRACKET: return VK_OEM_4;
        case SDL_SCANCODE_RIGHTBRACKET: return VK_OEM_6;
        case SDL_SCANCODE_BACKSLASH: case SDL_SCANCODE_NONUSBACKSLASH: return VK_OEM_5;
        case SDL_SCANCODE_SEMICOLON: return VK_OEM_1;
        case SDL_SCANCODE_APOSTROPHE: return VK_OEM_7;
        case SDL_SCANCODE_GRAVE: return VK_OEM_3;
        case SDL_SCANCODE_COMMA: return VK_OEM_COMMA;
        case SDL_SCANCODE_PERIOD: return VK_OEM_PERIOD;
        case SDL_SCANCODE_SLASH: return VK_OEM_2;
        case SDL_SCANCODE_CAPSLOCK: return VK_CAPITAL;
        case SDL_SCANCODE_PRINTSCREEN: return VK_SNAPSHOT;
        case SDL_SCANCODE_SCROLLLOCK: return VK_SCROLL;
        case SDL_SCANCODE_PAUSE: return VK_PAUSE;
        case SDL_SCANCODE_INSERT: return VK_INSERT;
        case SDL_SCANCODE_HOME: return VK_HOME;
        case SDL_SCANCODE_PAGEUP: return VK_PRIOR;
        case SDL_SCANCODE_DELETE: return VK_DELETE;
        case SDL_SCANCODE_END: return VK_END;
        case SDL_SCANCODE_PAGEDOWN: return VK_NEXT;
        case SDL_SCANCODE_RIGHT: return VK_RIGHT;
        case SDL_SCANCODE_LEFT: return VK_LEFT;
        case SDL_SCANCODE_DOWN: return VK_DOWN;
        case SDL_SCANCODE_UP: return VK_UP;
        case SDL_SCANCODE_NUMLOCKCLEAR: return VK_NUMLOCK;
        case SDL_SCANCODE_KP_DIVIDE: return VK_DIVIDE;
        case SDL_SCANCODE_KP_MULTIPLY: return VK_MULTIPLY;
        case SDL_SCANCODE_KP_MINUS: return VK_SUBTRACT;
        case SDL_SCANCODE_KP_PLUS: return VK_ADD;
        case SDL_SCANCODE_KP_PERIOD: return VK_DECIMAL;
        case SDL_SCANCODE_APPLICATION: return VK_APPS;
        case SDL_SCANCODE_LSHIFT: return VK_LSHIFT;
        case SDL_SCANCODE_RSHIFT: return VK_RSHIFT;
        case SDL_SCANCODE_LCTRL: return VK_LCONTROL;
        case SDL_SCANCODE_RCTRL: return VK_RCONTROL;
        case SDL_SCANCODE_LALT: return VK_LMENU;
        case SDL_SCANCODE_RALT: return VK_RMENU;
        case SDL_SCANCODE_LGUI: return VK_LWIN;
        case SDL_SCANCODE_RGUI: return VK_RWIN;
        default: return 0;
    }
}

// The generic modifier key code (what WM_KEYDOWN carries on Windows) of a left/right modifier, or 0.
int GenericModifier(int vk) {
    switch (vk) {
        case VK_LSHIFT: case VK_RSHIFT: return VK_SHIFT;
        case VK_LCONTROL: case VK_RCONTROL: return VK_CONTROL;
        case VK_LMENU: case VK_RMENU: return VK_MENU;
        default: return 0;
    }
}

void AppendUtf16(std::vector<char16_t>& out, char32_t cp) {
    if (cp >= 0x10000) {
        cp -= 0x10000;
        out.push_back((char16_t)(0xD800 + (cp >> 10)));
        out.push_back((char16_t)(0xDC00 + (cp & 0x3FF)));
    } else {
        out.push_back((char16_t)cp);
    }
}

std::vector<char16_t> Utf8ToUtf16(const char* s) {
    std::vector<char16_t> out;
    while (*s) {
        unsigned char c = (unsigned char)*s;
        char32_t cp = 0;
        int extra = 0;
        if (c < 0x80) { cp = c; }
        else if ((c >> 5) == 6) { cp = c & 0x1F; extra = 1; }
        else if ((c >> 4) == 14) { cp = c & 0x0F; extra = 2; }
        else if ((c >> 3) == 30) { cp = c & 0x07; extra = 3; }
        ++s;
        for (int i = 0; i < extra && ((unsigned char)*s >> 6) == 2; ++i, ++s) cp = (cp << 6) | ((unsigned char)*s & 0x3F);
        AppendUtf16(out, cp);
    }
    return out;
}

// Pen state SDL reports through separate events (axes arrive on their own).
struct PenAccum {
    PointerSample s;
    bool valid = false;
} g_pen;

}  // namespace

// ------------------------------- FrameLimiter ------------------------------

FrameLimiter::~FrameLimiter() = default;

void FrameLimiter::Wait(double fps) {
    using clock = std::chrono::steady_clock;
    if (fps <= 0) { deadline_ = {}; return; }
    auto period = std::chrono::duration_cast<clock::duration>(std::chrono::duration<double>(1.0 / fps));
    auto now0 = clock::now();
    if (deadline_ == clock::time_point{} || now0 - deadline_ > period * 2) deadline_ = now0;
    deadline_ += period;
    for (;;) {
        auto left = deadline_ - clock::now();
        if (left <= clock::duration::zero()) break;
        auto us = std::chrono::duration_cast<std::chrono::microseconds>(left).count();
        if (us > 1500) std::this_thread::sleep_for(std::chrono::microseconds(us - 1000));
        else std::this_thread::yield();
    }
}

// ------------------------------- Window ------------------------------------

bool Window::Create(const std::string& title, int width, int height, bool visible) {
    if (!EnsureSdl()) return false;
    SDL_WindowFlags flags = SDL_WINDOW_RESIZABLE | SDL_WINDOW_VULKAN;
    if (!visible) flags |= SDL_WINDOW_HIDDEN;
    SDL_Window* w = SDL_CreateWindow(title.c_str(), width, height, flags);
    if (!w) {
        Log::Error("SDL_CreateWindow failed: {}", SDL_GetError());
        return false;
    }
    hwnd_ = reinterpret_cast<HWND>(w);
    int pw = 0, ph = 0;
    SDL_GetWindowSizeInPixels(w, &pw, &ph);
    width_ = pw;
    height_ = ph;
    SDL_StartTextInput(w);
    Windows().push_back(this);
    return true;
}

void Window::Destroy() {
    if (!hwnd_) return;
    auto& all = Windows();
    all.erase(std::remove(all.begin(), all.end(), this), all.end());
    SDL_DestroyWindow(reinterpret_cast<SDL_Window*>(hwnd_));
    hwnd_ = nullptr;
}

void Window::SetTitle(const std::string& title) {
    if (hwnd_) SDL_SetWindowTitle(reinterpret_cast<SDL_Window*>(hwnd_), title.c_str());
}

void Window::SetFullscreen(bool on) {
    if (!hwnd_ || on == fullscreen_) return;
    // No fullscreen mode set: SDL uses borderless desktop fullscreen on the display the window is on.
    SDL_SetWindowFullscreen(reinterpret_cast<SDL_Window*>(hwnd_), on);
    fullscreen_ = on;
}

void Window::SetClientSize(int width, int height) {
    if (!hwnd_ || fullscreen_ || width <= 0 || height <= 0) return;
    SDL_SetWindowSize(reinterpret_cast<SDL_Window*>(hwnd_), width, height);
}

void Window::WaitForMessages(double ms) {
    if (ms <= 0) return;
    if (g_sdlReady) {
        SDL_Event e;
        // The event that ends the wait is put back so PumpMessages sees it.
        if (SDL_WaitEventTimeout(&e, (Sint32)std::max(1.0, std::ceil(ms)))) SDL_PushEvent(&e);
    } else {
        std::this_thread::sleep_for(std::chrono::duration<double, std::milli>(ms));
    }
}

intptr_t Window::Handle(HWND hwnd, unsigned msg, uintptr_t wp, intptr_t lp) {
    if ((msg >= WM_KEYDOWN && msg <= WM_MOUSEHWHEEL) || msg == WM_MOUSELEAVE || msg == WM_SIZE || msg == WM_SETFOCUS ||
        msg == WM_KILLFOCUS || msg == WM_DROPFILES)
        ++inputCount_;
    Input::OnMessage(msg, wp, lp);
    if (hook_) {
        intptr_t result = 0;
        if (hook_(hwnd, msg, wp, lp, result)) return result;
    }
    switch (msg) {
        case WM_SIZE:
            if (wp == kSizeMinimized) {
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
        default: break;
    }
    return 0;
}

bool Window::PumpMessages() {
    SDL_Event e;
    detail::InputState& g = detail::g;
    while (SDL_PollEvent(&e)) {
        Window* w = nullptr;
        switch (e.type) {
            case SDL_EVENT_QUIT:
                closed_ = true;
                break;
            case SDL_EVENT_WINDOW_CLOSE_REQUESTED:
                if ((w = WindowFor(e.window.windowID))) w->Handle(w->hwnd_, WM_CLOSE, 0, 0);
                break;
            case SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED:
            case SDL_EVENT_WINDOW_RESIZED:
                if ((w = WindowFor(e.window.windowID))) {
                    int pw = 0, ph = 0;
                    SDL_GetWindowSizeInPixels(reinterpret_cast<SDL_Window*>(w->hwnd_), &pw, &ph);
                    w->Handle(w->hwnd_, WM_SIZE, 0, MAKELPARAM(pw, ph));
                }
                break;
            case SDL_EVENT_WINDOW_MINIMIZED:
                if ((w = WindowFor(e.window.windowID))) w->Handle(w->hwnd_, WM_SIZE, kSizeMinimized, 0);
                break;
            case SDL_EVENT_WINDOW_RESTORED:
            case SDL_EVENT_WINDOW_EXPOSED:
                if ((w = WindowFor(e.window.windowID))) {
                    int pw = 0, ph = 0;
                    SDL_GetWindowSizeInPixels(reinterpret_cast<SDL_Window*>(w->hwnd_), &pw, &ph);
                    w->Handle(w->hwnd_, WM_SIZE, 0, MAKELPARAM(pw, ph));
                }
                break;
            case SDL_EVENT_WINDOW_FOCUS_GAINED:
                if ((w = WindowFor(e.window.windowID))) w->Handle(w->hwnd_, WM_SETFOCUS, 0, 0);
                break;
            case SDL_EVENT_WINDOW_FOCUS_LOST:
                if ((w = WindowFor(e.window.windowID))) w->Handle(w->hwnd_, WM_KILLFOCUS, 0, 0);
                break;
            case SDL_EVENT_WINDOW_MOUSE_LEAVE:
                if ((w = WindowFor(e.window.windowID))) w->Handle(w->hwnd_, WM_MOUSELEAVE, 0, 0);
                break;

            case SDL_EVENT_KEY_DOWN:
            case SDL_EVENT_KEY_UP: {
                if (!(w = WindowFor(e.key.windowID))) break;
                const bool down = e.key.down;
                const int vk = VkFromScancode(e.key.scancode);
                if (!vk) break;
                const bool alt = (e.key.mod & SDL_KMOD_ALT) != 0 || vk == VK_LMENU || vk == VK_RMENU;
                const unsigned msg = down ? (alt ? WM_SYSKEYDOWN : WM_KEYDOWN) : (alt ? WM_SYSKEYUP : WM_KEYUP);
                intptr_t lp = 1 | (e.key.repeat ? 0x40000000 : 0) | (down ? 0 : (intptr_t)0xC0000000);
                if (int generic = GenericModifier(vk)) {
                    // Windows reports the generic modifier through messages; the left/right codes are state only.
                    g.keys[vk] = down;
                    int l = generic == VK_SHIFT ? VK_LSHIFT : generic == VK_CONTROL ? VK_LCONTROL : VK_LMENU;
                    bool any = g.keys[l] || g.keys[l + 1];
                    if (down || !any) w->Handle(w->hwnd_, msg, (uintptr_t)generic, lp);
                } else {
                    w->Handle(w->hwnd_, msg, (uintptr_t)vk, lp);
                }
                break;
            }
            case SDL_EVENT_TEXT_INPUT: {
                if (!(w = WindowFor(e.text.windowID)) || !e.text.text) break;
                for (char16_t u : Utf8ToUtf16(e.text.text)) w->Handle(w->hwnd_, WM_CHAR, (uintptr_t)u, 1);
                break;
            }

            case SDL_EVENT_MOUSE_MOTION: {
                if (!(w = WindowFor(e.motion.windowID))) break;
                if (e.motion.which == SDL_TOUCH_MOUSEID || e.motion.which == SDL_PEN_MOUSEID) {
                    // Touch and pen also come as pointer events; the synthetic mouse follows them.
                }
                if (g.lockMode == 1 && SDL_GetWindowRelativeMouseMode(reinterpret_cast<SDL_Window*>(w->hwnd_))) {
                    // Relative mouse mode reports motion as deltas; the position stays at the window centre.
                    g.mouseDelta.x += e.motion.xrel;
                    g.mouseDelta.y += e.motion.yrel;
                    ++w->inputCount_;
                    break;
                }
                w->Handle(w->hwnd_, WM_MOUSEMOVE, 0, MAKELPARAM((int)e.motion.x, (int)e.motion.y));
                // The window system has no WM_SETCURSOR: ask for the cursor shape after every motion.
                w->Handle(w->hwnd_, WM_SETCURSOR, (uintptr_t)w->hwnd_, MAKELPARAM(HTCLIENT, WM_MOUSEMOVE));
                break;
            }
            case SDL_EVENT_MOUSE_BUTTON_DOWN:
            case SDL_EVENT_MOUSE_BUTTON_UP: {
                if (!(w = WindowFor(e.button.windowID))) break;
                const bool down = e.button.down;
                unsigned msg = 0;
                switch (e.button.button) {
                    case SDL_BUTTON_LEFT: msg = down ? (e.button.clicks > 1 ? WM_LBUTTONDBLCLK : WM_LBUTTONDOWN) : WM_LBUTTONUP; break;
                    case SDL_BUTTON_RIGHT: msg = down ? (e.button.clicks > 1 ? WM_RBUTTONDBLCLK : WM_RBUTTONDOWN) : WM_RBUTTONUP; break;
                    case SDL_BUTTON_MIDDLE: msg = down ? (e.button.clicks > 1 ? WM_MBUTTONDBLCLK : WM_MBUTTONDOWN) : WM_MBUTTONUP; break;
                    default: break;
                }
                if (msg) w->Handle(w->hwnd_, msg, 0, MAKELPARAM((int)e.button.x, (int)e.button.y));
                break;
            }
            case SDL_EVENT_MOUSE_WHEEL: {
                if (!(w = WindowFor(e.wheel.windowID))) break;
                float dir = e.wheel.direction == SDL_MOUSEWHEEL_FLIPPED ? -1.0f : 1.0f;
                if (e.wheel.y != 0) {
                    int delta = (int)std::lround(e.wheel.y * dir * WHEEL_DELTA);
                    w->Handle(w->hwnd_, WM_MOUSEWHEEL, (uintptr_t)((uint32_t)(uint16_t)(int16_t)delta << 16), MAKELPARAM((int)e.wheel.mouse_x, (int)e.wheel.mouse_y));
                }
                if (e.wheel.x != 0) {
                    int delta = (int)std::lround(e.wheel.x * dir * WHEEL_DELTA);
                    w->Handle(w->hwnd_, WM_MOUSEHWHEEL, (uintptr_t)((uint32_t)(uint16_t)(int16_t)delta << 16), MAKELPARAM((int)e.wheel.mouse_x, (int)e.wheel.mouse_y));
                }
                break;
            }

            case SDL_EVENT_DROP_BEGIN:
                break;
            case SDL_EVENT_DROP_POSITION:
                if ((w = WindowFor(e.drop.windowID))) w->dropPoint_ = {e.drop.x, e.drop.y};
                break;
            case SDL_EVENT_DROP_FILE:
                if ((w = WindowFor(e.drop.windowID)) && e.drop.data) {
                    w->droppedFiles_.push_back(Widen(e.drop.data));
                    w->dropPoint_ = {e.drop.x, e.drop.y};
                    w->Handle(w->hwnd_, WM_DROPFILES, 0, 0);
                }
                break;

            case SDL_EVENT_FINGER_DOWN:
            case SDL_EVENT_FINGER_MOTION:
            case SDL_EVENT_FINGER_UP:
            case SDL_EVENT_FINGER_CANCELED: {
                g_touchSeen = true;
                w = WindowFor(e.tfinger.windowID);
                if (!w && !Windows().empty()) w = Windows().front();
                if (!w) break;
                PointerSample s;
                s.type = 0;
                s.id = (int)(e.tfinger.fingerID & 0x7FFFFFFF);
                s.position = {e.tfinger.x * (float)w->width_, e.tfinger.y * (float)w->height_};
                s.pressure = e.tfinger.pressure > 0 ? std::min(e.tfinger.pressure, 1.0f) : 1.0f;
                s.contact = e.type == SDL_EVENT_FINGER_DOWN || e.type == SDL_EVENT_FINGER_MOTION;
                s.canceled = e.type == SDL_EVENT_FINGER_CANCELED;
                if (s.canceled) s.contact = false;
                ++w->inputCount_;
                Input::OnPointer(s);
                break;
            }

            case SDL_EVENT_PEN_PROXIMITY_IN:
            case SDL_EVENT_PEN_PROXIMITY_OUT:
            case SDL_EVENT_PEN_DOWN:
            case SDL_EVENT_PEN_UP:
            case SDL_EVENT_PEN_MOTION:
            case SDL_EVENT_PEN_BUTTON_DOWN:
            case SDL_EVENT_PEN_BUTTON_UP:
            case SDL_EVENT_PEN_AXIS: {
                g_penSeen = true;
                PointerSample& s = g_pen.s;
                s.type = 1;
                s.id = 0;
                if (e.type == SDL_EVENT_PEN_PROXIMITY_IN) { s.inRange = true; }
                else if (e.type == SDL_EVENT_PEN_PROXIMITY_OUT) { s.inRange = false; s.contact = false; }
                else if (e.type == SDL_EVENT_PEN_DOWN || e.type == SDL_EVENT_PEN_UP) {
                    s.position = {e.ptouch.x, e.ptouch.y};
                    s.contact = e.ptouch.down;
                    s.inRange = true;
                    s.eraser = e.ptouch.eraser;
                } else if (e.type == SDL_EVENT_PEN_MOTION) {
                    s.position = {e.pmotion.x, e.pmotion.y};
                    s.inRange = true;
                } else if (e.type == SDL_EVENT_PEN_BUTTON_DOWN || e.type == SDL_EVENT_PEN_BUTTON_UP) {
                    s.barrel = e.pbutton.down;
                } else if (e.type == SDL_EVENT_PEN_AXIS) {
                    s.position = {e.paxis.x, e.paxis.y};
                    switch (e.paxis.axis) {
                        case SDL_PEN_AXIS_PRESSURE: s.pressure = e.paxis.value; break;
                        case SDL_PEN_AXIS_XTILT: s.tiltX = e.paxis.value; break;
                        case SDL_PEN_AXIS_YTILT: s.tiltY = e.paxis.value; break;
                        case SDL_PEN_AXIS_ROTATION: s.twist = e.paxis.value < 0 ? e.paxis.value + 360.0f : e.paxis.value; break;
                        default: break;
                    }
                }
                if (!s.contact) s.pressure = 0;
                if (!Windows().empty()) ++Windows().front()->inputCount_;
                Input::OnPointer(s);
                break;
            }
            default: break;
        }
    }
    return !closed_;
}

// ------------------------------- Input -------------------------------------

namespace {
SDL_Gamepad* g_pad = nullptr;
int g_padProbe = 0;

float StickValue(Sint16 v, Sint16 deadzone) {
    float f = (float)v / 32767.0f;
    float dz = (float)deadzone / 32767.0f;
    if (std::fabs(f) < dz) return 0.0f;
    float s = (std::fabs(f) - dz) / (1.0f - dz);
    return std::copysign(std::min(s, 1.0f), f);
}
}  // namespace

namespace detail {

void PollGamepadPlatform() {
    InputState& st = g;
    st.padConnected = false;
    if (!g_sdlReady || !SDL_WasInit(SDL_INIT_GAMEPAD)) return;
    if (g_pad && !SDL_GamepadConnected(g_pad)) { SDL_CloseGamepad(g_pad); g_pad = nullptr; }
    if (!g_pad) {
        // Looking for a controller is cheap but not free: re-check now and then.
        if ((g_padProbe++ % 60) != 0) return;
        int count = 0;
        SDL_JoystickID* ids = SDL_GetGamepads(&count);
        if (ids && count > 0) g_pad = SDL_OpenGamepad(ids[0]);
        SDL_free(ids);
        if (!g_pad) {
            for (bool& b : st.pad) b = false;
            for (float& a : st.padAxes) a = 0;
            return;
        }
    }
    st.padConnected = true;
    // Engine order: A B X Y LB RB Back Start L-stick R-stick, d-pad up/down/left/right.
    static const SDL_GamepadButton map[14] = {
        SDL_GAMEPAD_BUTTON_SOUTH, SDL_GAMEPAD_BUTTON_EAST, SDL_GAMEPAD_BUTTON_WEST, SDL_GAMEPAD_BUTTON_NORTH,
        SDL_GAMEPAD_BUTTON_LEFT_SHOULDER, SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER, SDL_GAMEPAD_BUTTON_BACK, SDL_GAMEPAD_BUTTON_START,
        SDL_GAMEPAD_BUTTON_LEFT_STICK, SDL_GAMEPAD_BUTTON_RIGHT_STICK,
        SDL_GAMEPAD_BUTTON_DPAD_UP, SDL_GAMEPAD_BUTTON_DPAD_DOWN, SDL_GAMEPAD_BUTTON_DPAD_LEFT, SDL_GAMEPAD_BUTTON_DPAD_RIGHT};
    for (int i = 0; i < 14; ++i) {
        bool down = SDL_GetGamepadButton(g_pad, map[i]);
        if (down && !st.pad[i]) st.padPressed[i] = true;
        st.pad[i] = down;
    }
    // SDL reports up as negative on the Y axes, XInput as positive.
    st.padAxes[0] = StickValue(SDL_GetGamepadAxis(g_pad, SDL_GAMEPAD_AXIS_LEFTX), 7849);
    st.padAxes[1] = -StickValue(SDL_GetGamepadAxis(g_pad, SDL_GAMEPAD_AXIS_LEFTY), 7849);
    st.padAxes[2] = StickValue(SDL_GetGamepadAxis(g_pad, SDL_GAMEPAD_AXIS_RIGHTX), 8689);
    st.padAxes[3] = -StickValue(SDL_GetGamepadAxis(g_pad, SDL_GAMEPAD_AXIS_RIGHTY), 8689);
    st.padAxes[4] = std::max(0, (int)SDL_GetGamepadAxis(g_pad, SDL_GAMEPAD_AXIS_LEFT_TRIGGER)) / 32767.0f;
    st.padAxes[5] = std::max(0, (int)SDL_GetGamepadAxis(g_pad, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER)) / 32767.0f;
}

void RecenterLockedCursor() {
    // Relative mouse mode keeps the pointer in place by itself; nothing to do per frame.
}

}  // namespace detail

void Input::SetCursorState(void* hwnd, bool visible, int lockMode) {
    detail::InputState& st = detail::g;
    SDL_Window* w = reinterpret_cast<SDL_Window*>(hwnd);
    if (st.cursorVisible != visible) {
        if (visible) SDL_ShowCursor(); else SDL_HideCursor();
        st.cursorVisible = visible;
    }
    st.lockMode = lockMode;
    st.lockWindow = hwnd;
    if (!w) return;
    // 1: locked to the window centre (relative motion); 2: confined to the window; 0: free.
    SDL_SetWindowRelativeMouseMode(w, lockMode == 1);
    SDL_SetWindowMouseGrab(w, lockMode == 2);
    if (lockMode == 1) st.haveLastMouse = false;
}

bool Input::TouchSupported() {
    if (g_touchSeen) return true;
    if (!g_sdlReady) return false;
    int n = 0;
    SDL_TouchID* ids = SDL_GetTouchDevices(&n);
    SDL_free(ids);
    return n > 0;
}

bool Input::PenSupported() { return g_penSeen; }

std::string GetClipboardText() {
    if (!g_sdlReady) return {};
    char* t = SDL_GetClipboardText();
    std::string s = t ? t : "";
    SDL_free(t);
    return s;
}

void SetClipboardText(const std::string& text) {
    if (g_sdlReady) SDL_SetClipboardText(text.c_str());
}

}  // namespace prism

#endif  // !_WIN32
