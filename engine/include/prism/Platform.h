// Prism Engine — platform layer: native window (Win32, or SDL3 on Linux) and input state.
//
// The window layer reports input as Win32-style messages on every platform (prism/WinCompat.h defines the ids), so
// the message hook, the key codes (virtual-key codes) and Input::OnMessage are the same everywhere.
#pragma once

#include "prism/Core.h"
#include "prism/Math.h"

struct HWND__;
typedef HWND__* HWND;   // on Linux: the SDL_Window*, as an opaque handle

namespace prism {

class Window {
public:
    // Optional hook that sees every message first (editor UI backends use it).
    // Return true and set `result` to swallow the message.
    using MessageHook = std::function<bool(void* hwnd, unsigned msg, uintptr_t wparam, intptr_t lparam, intptr_t& result)>;

    bool Create(const std::string& title, int width, int height, bool visible = true);
    void Destroy();
    bool PumpMessages();  // false once the window was closed
    void SetTitle(const std::string& title);
    void SetMessageHook(MessageHook hook) { hook_ = std::move(hook); }

    HWND Handle() const { return hwnd_; }
    int Width() const { return width_; }
    int Height() const { return height_; }
    bool IsMinimized() const { return minimized_; }
    bool ConsumeResize() { bool r = resized_; resized_ = false; return r; }
    void RequestClose() { closed_ = true; }
    void CancelClose() { closed_ = false; }
    bool IsClosed() const { return closed_; }

    // Borderless fullscreen on the monitor the window is on; restores the previous placement when turned off.
    void SetFullscreen(bool on);
    bool IsFullscreen() const { return fullscreen_; }
    void SetClientSize(int width, int height);

    // Grows with every user input message (keyboard, mouse, pen/touch, resize, focus): tells an idle frame apart.
    uint64_t InputCount() const { return inputCount_; }
    // Sleeps up to `ms` milliseconds; returns early as soon as a message arrives for the thread.
    static void WaitForMessages(double ms);

    // Files dropped onto the window from Explorer since the last call (absolute paths), and where they landed
    // (client pixels). Drained by the editor, which imports them into the project.
    std::vector<std::wstring> TakeDroppedFiles() { return std::exchange(droppedFiles_, {}); }
    Vec2 LastDropPoint() const { return dropPoint_; }

private:
#ifdef _WIN32
    static intptr_t __stdcall WndProc(HWND, unsigned, uintptr_t, intptr_t);
#endif
    intptr_t Handle(HWND, unsigned, uintptr_t, intptr_t);

    HWND hwnd_ = nullptr;
    int width_ = 0, height_ = 0;
    bool resized_ = false, closed_ = false, minimized_ = false;
    bool fullscreen_ = false;
    long savedStyle_ = 0;
    int savedRect_[4] = {0, 0, 0, 0};
    uint64_t inputCount_ = 0;
    std::vector<std::wstring> droppedFiles_;
    Vec2 dropPoint_;
    MessageHook hook_;
};

// Text on the system clipboard (UTF-8). Empty when there is none.
std::string GetClipboardText();
void SetClipboardText(const std::string& text);

enum class TouchPhase { Began, Moved, Stationary, Ended, Canceled };

// One finger on a touch screen. Positions are client-space pixels (like the mouse).
struct TouchPoint {
    int fingerId = 0;          // small, stable while the finger stays down (0 = first finger)
    int pointerId = 0;         // system pointer id
    Vec2 position, delta;      // delta: movement since the previous frame
    TouchPhase phase = TouchPhase::Began;
    float pressure = 1.0f;     // 0..1 (1 when the screen does not report pressure)
    float radius = 0.0f;       // contact radius in pixels
    int tapCount = 1;
    double startTime = 0;
};

struct PenState {
    bool inRange = false, contact = false, eraser = false, barrel = false, inverted = false;
    bool tipPressed = false, tipReleased = false, barrelPressed = false;   // this frame
    Vec2 position, delta;
    float pressure = 0, tiltX = 0, tiltY = 0, twist = 0;   // pressure 0..1, tilt in degrees, twist 0..359
};

// What the window procedure extracts from WM_POINTER* (tests feed the same structure).
struct PointerSample {
    int type = 0;              // 0 touch, 1 pen
    int id = 0;
    Vec2 position;             // client pixels
    bool contact = true, inRange = true, canceled = false;
    float pressure = 1.0f, radius = 0.0f, tiltX = 0, tiltY = 0, twist = 0;
    bool eraser = false, barrel = false, inverted = false;
};

// Global input state, fed from the window procedure. Key codes are Win32 virtual-key codes.
// Frame-rate cap: frame slots sit on a fixed grid of deadlines, so time spent outside Wait does not stretch the period
// (after a long frame or a change of the rate the grid restarts). The wait sleeps on a high-resolution timer and spins
// only the last fraction of a millisecond, so the cap holds without the 15 ms granularity of Sleep.
class FrameLimiter {
public:
    FrameLimiter() = default;
    FrameLimiter(const FrameLimiter&) = delete;
    FrameLimiter& operator=(const FrameLimiter&) = delete;
    ~FrameLimiter();
    void Wait(double fps);   // fps <= 0: no cap
    void Reset() { deadline_ = {}; }

private:
    std::chrono::steady_clock::time_point deadline_{};
    void* timer_ = nullptr;
};

class Input {
public:
    static void NewFrame();  // clears per-frame edges / deltas
    static void OnMessage(unsigned msg, uintptr_t wparam, intptr_t lparam);

    static bool KeyDown(int vk);
    static bool KeyPressed(int vk);
    static bool KeyReleased(int vk);
    static bool MouseDown(int button);      // 0 left, 1 right, 2 middle
    static bool MousePressed(int button);
    static bool MouseReleased(int button);
    static Vec2 MousePosition();            // client-space pixels
    static Vec2 MouseDelta();
    static float Wheel();
    static const std::u32string& Chars();   // characters typed this frame (WM_CHAR)
    static void ResetAll();

    // Gamepad (XInput, first connected controller). Buttons: 0 A, 1 B, 2 X, 3 Y, 4 LB, 5 RB, 6 Back, 7 Start,
    // 8 left stick, 9 right stick, 10..13 d-pad up/down/left/right. Axes: 0 LX, 1 LY, 2 RX, 3 RY, 4 LT, 5 RT.
    static bool GamepadConnected();
    static bool GamepadButtonDown(int button);
    static bool GamepadButtonPressed(int button);
    static float GamepadAxis(int axis);

    // Touch screens and pens (Windows pointer messages). Touches that ended stay listed for one frame.
    static void OnPointer(const PointerSample& s);
    static const std::vector<TouchPoint>& Touches();
    static const PenState& Pen();
    static bool TouchSupported();
    static bool PenSupported();

    // Cursor control. lockMode: 0 free, 1 locked to the window centre (relative mouse motion), 2 confined.
    static void SetCursorState(void* hwnd, bool visible, int lockMode);
};

}  // namespace prism
