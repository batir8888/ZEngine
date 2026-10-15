// Prism Engine — state shared by the platform window layers (Platform.cpp: Win32, PlatformSDL.cpp: Linux) and the
// platform-independent input code in Platform.cpp.
#pragma once

#include "prism/Platform.h"

namespace prism::detail {

struct InputState {
    bool pad[16] = {};
    bool padPressed[16] = {};
    float padAxes[6] = {};
    bool padConnected = false;
    bool cursorVisible = true;
    int lockMode = 0;
    void* lockWindow = nullptr;   // native window handle (HWND, or the SDL_Window on Linux)
    bool keys[256] = {};
    bool keysPressed[256] = {};
    bool keysReleased[256] = {};
    bool mouse[5] = {};
    bool mousePressed[5] = {};
    bool mouseReleased[5] = {};
    Vec2 mousePos, mouseDelta, lastMousePos;
    bool haveLastMouse = false;
    float wheel = 0;
    std::u32string chars;
    char16_t highSurrogate = 0;
};
extern InputState g;

// Platform hooks called by Input::NewFrame.
void PollGamepadPlatform();       // refreshes g.pad / g.padAxes / g.padConnected
void RecenterLockedCursor();      // lock mode 1: moves the cursor back to the window centre

}  // namespace prism::detail
