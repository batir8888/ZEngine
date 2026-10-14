// Prism Engine editor — window docking on UI Toolkit. A dock tree (splits and tab groups) is drawn by a toolkit panel
// (tab bars, splitters, drop-zone overlay); window contents stay in their ImGui windows, which DockBegin() places in
// the tree's cells (an inactive tab is a collapsed window off-screen, so its Begin returns false). Tabs are dragged to
// other groups, to a group's side (split) or onto their own content (floating). A floating window is a toolkit frame
// (title bar, close button, resize edges) in a window drawn right behind the window's content; dragged by the title
// over the dock area it docks the same way.
#pragma once

#include <imgui.h>

#include <map>
#include <memory>
#include <string>
#include <vector>

#include "prism/Core.h"

namespace prism {
class Renderer;
}

namespace prism::editor {

class UIToolkitHost;

class DockManager {
public:
    struct Node {
        bool split = false, vertical = false;   // vertical: a above b
        float ratio = 0.5f;
        std::unique_ptr<Node> a, b;
        std::vector<std::string> tabs;          // window keys (leaf)
        std::string active;
        Node* parent = nullptr;
        // Layout of this frame (dock-area coordinates).
        float x = 0, y = 0, w = 0, h = 0;
        bool visible = false;
    };
    enum Zone { Center, Left, Right, Top, Bottom, Float, None };

    // Builds a tree from a description: {"split":"h"|"v","ratio":r,"a":{...},"b":{...}} or {"tabs":[...],"active":k}.
    void Load(const Json& j);
    Json Save() const;
    bool Empty() const { return !root_; }
    // Windows docked next to an existing one when they first open (e.g. Animation next to Project).
    std::map<std::string, std::string> defaultNextTo;

    // Frame: Begin lays out and draws the chrome in the given screen rectangle; End handles drags and drops.
    void BeginFrame(Renderer& renderer, ImVec2 pos, ImVec2 size);
    void EndFrame();
    // Use instead of ImGui::Begin for dockable windows (same arguments and result).
    bool Begin(const char* name, bool* open, ImGuiWindowFlags flags);
    // Shows the window's tab (docked) or brings it to the front (floating).
    void Focus(const std::string& name);
    bool IsDocked(const std::string& name) const;
    // Docks `name` relative to the group holding `target` (Float: undocks it at the mouse).
    void Dock(const std::string& name, const std::string& target, Zone zone);
    // Set when the layout changed by the user (saved by the editor).
    bool dirty = false;

    static std::string KeyOf(const std::string& name);    // "Title###id" -> "###id", else the name
    static std::string TitleOf(const std::string& name);  // text before "##"

private:
    struct WindowInfo {
        std::string name, title;
        bool* open = nullptr;
        int lastFrame = -10;
        ImVec2 lastSize{480, 360};
        bool floatRequest = false, placed = false;
        ImVec2 floatPos{0, 0};
        // Floating frame (screen rectangle of the whole frame, title bar included).
        bool hasFrame = false, focused = false;
        ImVec2 framePos{0, 0}, frameSize{0, 0};
        std::shared_ptr<UIToolkitHost> frame;
        std::string frameSig;
    };
    void BeginFloatFrame(const std::string& key, WindowInfo& info);
    void BuildFrame(const std::string& key, WindowInfo& info);
    Node* FindLeaf(Node* n, const std::string& key) const;
    Node* LeafAt(Node* n, float x, float y) const;
    void Remove(const std::string& key);
    void Layout(Node* n, float x, float y, float w, float h);
    bool Visible(const std::string& key) const;
    void BuildChrome();
    std::string Signature() const;
    std::unique_ptr<Node> FromJson(const Json& j, Node* parent) const;
    Json ToJson(const Node* n) const;
    void ComputeDrop(ImVec2 mouse);
    std::string TargetIn(const Node* leaf) const;

    std::unique_ptr<Node> root_;
    std::map<std::string, WindowInfo> windows_;
    std::unique_ptr<UIToolkitHost> chrome_, overlay_;
    Renderer* renderer_ = nullptr;
    std::string chromeSig_;
    ImVec2 pos_{0, 0}, size_{0, 0};
    int frame_ = 0;
    // Interaction.
    Node* splitDrag_ = nullptr;
    std::string tabPress_;          // tab pressed (a drag starts after a few pixels)
    ImVec2 pressAt_{0, 0};
    std::string dragging_;          // window being dragged (tab or floating title)
    bool draggingFloating_ = false;
    Zone dropZone_ = None;
    Node* dropLeaf_ = nullptr;
    float dropRect_[4] = {0, 0, 0, 0};
    // Floating frames: moved by the title, resized by the edges (L=1 R=2 T=4 B=8).
    std::string moveDrag_, resizeDrag_;
    ImVec2 moveOffset_{0, 0}, resizeMouse_{0, 0}, resizePos_{0, 0}, resizeSize_{0, 0};
    int resizeEdges_ = 0;
};

DockManager& Dock();
// ImGui::Begin for dockable editor windows (docking on UI Toolkit, or plain ImGui when it is off).
bool DockBegin(const char* name, bool* open = nullptr, ImGuiWindowFlags flags = 0);
// Turns UI Toolkit docking on or off (off: windows use ImGui's own docking).
void SetToolkitDocking(bool on);
bool ToolkitDocking();

}  // namespace prism::editor
