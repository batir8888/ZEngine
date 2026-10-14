// Prism Engine editor — the window layer under the editor's UI Toolkit panels.
//
// The editor is drawn as UI Toolkit panels; this layer gives them a place on screen. It keeps a list of windows
// (rectangles in z-order that code fills every frame between Begin and End), routes Win32 input to them (hover, focus,
// mouse capture, keys, text, wheel, cursor shapes), tracks one pressed item at a time, carries drag & drop payloads
// between panels and turns the windows' triangle lists into one UI draw for the Renderer. The API is immediate-mode:
// windows that are not begun in a frame are not shown.
#pragma once

#include <cstdint>
#include <string>
#include <vector>

#include "prism/Math.h"

namespace prism {
class Renderer;
class Texture;
}

namespace prism::editor::gui {

// 32-bit colours (RGBA, R in the low byte).
using Col32 = uint32_t;
constexpr Col32 Rgba(int r, int g, int b, int a = 255) { return (Col32)r | ((Col32)g << 8) | ((Col32)b << 16) | ((Col32)a << 24); }
constexpr Col32 kWhite = 0xFFFFFFFFu;
Color ToColor(Col32 c);
Col32 FromColor(const Color& c);

// Keys (Win32 virtual-key codes).
enum Key : int {
    KeyNone = 0, KeyBackspace = 0x08, KeyTab = 0x09, KeyEnter = 0x0D, KeyEscape = 0x1B, KeySpace = 0x20, KeyPageUp = 0x21,
    KeyPageDown = 0x22, KeyEnd = 0x23, KeyHome = 0x24, KeyLeft = 0x25, KeyUp = 0x26, KeyRight = 0x27, KeyDown = 0x28,
    KeyInsert = 0x2D, KeyDelete = 0x2E, Key0 = 0x30, KeyA = 0x41, KeyF1 = 0x70, KeyMinus = 0xBD, KeyEqual = 0xBB,
    KeyComma = 0xBC, KeyPeriod = 0xBE, KeySlash = 0xBF, KeySemicolon = 0xBA, KeyApostrophe = 0xDE, KeyBackslash = 0xDC,
    KeyGrave = 0xC0, KeyLeftBracket = 0xDB, KeyRightBracket = 0xDD, KeyCount = 256
};
inline Key Letter(char c) { return (Key)(KeyA + (c - 'A')); }
inline Key Digit(int d) { return (Key)(Key0 + d); }
inline Key Function(int n) { return (Key)(KeyF1 + n - 1); }   // F1..F12
std::string KeyName(int key);

enum class Cursor { Arrow, Text, ResizeEW, ResizeNS, ResizeNWSE, ResizeNESW, ResizeAll, Hand, NotAllowed };

struct IO {
    Vec2 DisplaySize{0, 0};
    float DeltaTime = 1.0f / 60.0f;
    Vec2 MousePos{-1e6f, -1e6f}, MouseDelta{0, 0};
    bool MouseDown[3] = {false, false, false};
    int MouseClickedCount[3] = {0, 0, 0};   // 1 click, 2 double click, ... (on the frame of the click)
    float MouseWheel = 0, MouseWheelH = 0;
    bool KeyCtrl = false, KeyShift = false, KeyAlt = false;
    std::vector<uint32_t> InputQueueCharacters;   // text typed this frame (taken by the focused text field)
    bool WantTextInput = false;              // a text field has the keyboard (set during the frame, read by shortcuts)
};
IO& GetIO();

// Input events (from the window procedure, or scripted input in automation).
void AddMousePosEvent(float x, float y);
void AddMouseButtonEvent(int button, bool down);
void AddMouseWheelEvent(float wheelH, float wheel);
void AddKeyEvent(int key, bool down);
void AddInputCharacter(uint32_t c);
void AddFocusEvent(bool focused);
// Win32 messages: returns true when consumed (result in `result`).
bool ProcessMessage(void* hwnd, unsigned msg, uintptr_t wparam, intptr_t lparam, intptr_t& result);

// UI scale: the editor is laid out in units that are `scale` back-buffer pixels each. NewFrame takes the size of the
// back buffer in device pixels; IO.DisplaySize, mouse positions and everything drawn are in UI units. Takes effect
// at the next NewFrame. GetUIScale / GetPixelRatio: device pixels per UI unit of the current frame.
void SetUIScale(float scale);
float GetUIScale();
Vec2 GetPixelRatio();
void NewFrame(float DeltaTime, Vec2 DisplaySize);
// Draws the windows of this frame (back to front) into the back buffer.
void Render(Renderer& renderer);
double GetTime();
int GetFrameCount();

bool IsMouseDown(int button);
bool IsMouseClicked(int button);
bool IsMouseReleased(int button);
bool IsMouseDoubleClicked(int button);
bool IsMouseDragging(int button, float threshold = -1.0f);
bool IsKeyDown(int key);
bool IsKeyPressed(int key, bool repeat = true);
bool IsKeyReleased(int key);
void SetMouseCursor(Cursor c);
void SetClipboardText(const std::string& text);
std::string GetClipboardText();

// ---- windows
enum WindowFlags : int {
    WindowNone = 0,
    WindowNoInputs = 1 << 0,                // never hovered, never focused (overlays, tooltips)
    WindowNoBringToFrontOnFocus = 1 << 1,   // focusing does not raise it (backgrounds, docked windows)
    WindowNoFocusOnAppearing = 1 << 2,
    WindowModal = 1 << 3,                   // windows below it and non-topmost windows get no input
    WindowTopmost = 1 << 4,                 // drawn above every other window (popups, tooltips)
    WindowHidden = 1 << 5,                  // laid out but not shown (inactive tabs)
};
struct Window;
void SetNextWindowPos(Vec2 pos);
void SetNextWindowSize(Vec2 size);
void SetNextWindowFocus();
bool PeekNextWindowSize(Vec2& out);   // the size requested for the next window, if any
// Begins a window (create on first use). Returns false when hidden; End() must be called either way.
bool Begin(const std::string& name, int flags = 0);
void End();
Window* GetCurrentWindow();
Window* FindWindowByName(const std::string& name);
Vec2 GetWindowPos();
Vec2 GetWindowSize();
bool IsWindowFocused();   // the current window (or a window begun inside it) has the focus
bool IsWindowHovered();
bool IsWindowFocused(Window* w);
void SetWindowFocus(const std::string& name);
void FocusWindow(Window* w);
void BringWindowToDisplayFront(Window* w);
void BringWindowToDisplayBack(Window* w);
void BringWindowToDisplayBehind(Window* w, Window* above);
Vec2 WindowPos(Window* w);
Vec2 WindowSize(Window* w);
// The client rectangle of the main window, and its work area (without the menu bar and the status bar).
struct Viewport {
    Vec2 Pos{0, 0}, Size{0, 0}, WorkPos{0, 0}, WorkSize{0, 0};
    Vec2 GetCenter() const { return {Pos.x + Size.x * 0.5f, Pos.y + Size.y * 0.5f}; }
};
const Viewport* GetMainViewport();
void SetWorkInsets(float top, float bottom);
Vec2 ViewportPos();
Vec2 ViewportSize();

// ---- layout inside the current window (screen pixels)
Vec2 GetCursorScreenPos();
void SetCursorScreenPos(Vec2 p);
Vec2 GetContentRegionAvail();
void Dummy(Vec2 size);   // advances the cursor below an item of that size

// ---- items: one pressed item at a time keeps the mouse until release
struct ItemState { bool hovered = false, active = false, activated = false, deactivated = false; };
ItemState Item(const std::string& id, Vec2 pos, Vec2 size);
bool IsAnyItemActive();

// ---- drawing into the current window (screen pixels)
struct Vertex { float x, y, u, v; Col32 col; };
// A triangle list with one texture (null: solid) or GPU view, clipped to the window's clip rectangle.
void AddTriangles(const Vertex* v, size_t count, const Texture* texture = nullptr, void* view = nullptr);
void AddRectFilled(Vec2 a, Vec2 b, Col32 col);
void AddRect(Vec2 a, Vec2 b, Col32 col, float thickness = 1.0f);
void AddLine(Vec2 a, Vec2 b, Col32 col, float thickness = 1.0f);
void PushClipRect(Vec2 a, Vec2 b);   // intersected with the current clip
void PopClipRect();
// Drawing above every window this frame.
void BeginForeground();
void EndForeground();

// ---- drag & drop between panels
struct Payload {
    std::string type;               // "PRISM_ASSET" (path, NUL-terminated), "PRISM_GO" (ObjectId), "SG_PROPERTY" (name)
    std::vector<uint8_t> data;
    std::string label;
};
void SetDragPayload(const Payload& p);   // starts (or keeps) a drag while the mouse is down
const Payload* GetDragPayload();          // the payload while dragging, and on the frame it is dropped
bool IsDragDropped();                     // the payload was released this frame

}  // namespace prism::editor::gui
