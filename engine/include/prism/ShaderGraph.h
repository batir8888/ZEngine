// Prism Engine — shader graphs (FR-GFX-06).
//
// A .shadergraph asset is a node graph (JSON) that generates a .shader program: materials use it like any other
// shader. Nodes have typed ports (float1..float4, or Texture2D); unconnected inputs use editable defaults or stage
// inputs (UV, position, normal, view direction). Properties of the graph become material properties, keywords
// become multi_compile variants. Custom Function nodes embed HLSL; Sub Graph nodes call .shadersubgraph assets.
// Targets: Lit (lighting, shadows) and Unlit of the built-in pipeline.
#pragma once

#include "prism/Core.h"
#include "prism/Shader.h"

namespace prism {

struct SGPort {
    std::string name;
    int dims = 1;              // 1..4 floats, 0 = Texture2D, -1 = dynamic (follows the connected values)
    float def[4] = {0, 0, 0, 0};
    std::string special;       // default from the stage: "uv", "wpos", "normal", "viewdir"
};

struct SGNode {
    int id = 0;
    std::string type;
    float x = 0, y = 0;
    Json params = Json::object();   // node settings and edited defaults of unconnected inputs ("in.<port>": [..])
};

struct SGEdge {
    int fromNode = 0, fromPort = 0, toNode = 0, toPort = 0;
};

struct SGProperty {
    std::string name, display;
    ShaderProperty::Type type = ShaderProperty::Float;
    float value[4] = {0, 0, 0, 0};
    float min = 0, max = 1;
    std::string texture = "white";
};

struct SGKeyword {
    std::string name;      // e.g. GLOW_ON (Boolean keyword: on / off)
    bool shaderFeature = false;
};

struct SGNodeType {
    std::string type, category;
    std::string description;
};

struct ShaderGraph {
    bool subgraph = false;
    std::string target = "Lit";   // Lit | Unlit
    int cull = 2;                 // 0 off, 1 front, 2 back
    bool transparent = false, alphaClip = false;
    std::vector<SGProperty> properties;   // subgraphs: their inputs
    std::vector<SGKeyword> keywords;
    std::vector<SGNode> nodes;
    std::vector<SGEdge> edges;
    int nextId = 1;

    Json ToJson() const;
    static bool FromJson(const Json& j, ShaderGraph& out);
    static ShaderGraph NewGraph(bool subgraph);   // with an output node

    SGNode* Find(int id);
    const SGNode* Find(int id) const;
    int AddNode(const std::string& type, float x, float y);
    void RemoveNode(int id);
    // Inputs and outputs of a node (they depend on its settings for properties, custom functions and sub graphs).
    std::vector<SGPort> Inputs(const SGNode& n) const;
    std::vector<SGPort> Outputs(const SGNode& n) const;
    // Connects from -> to (replacing what was connected to that input). False for cycles or texture/value mismatches.
    bool Connect(int fromNode, int fromPort, int toNode, int toPort);
    const SGEdge* InputEdge(int node, int port) const;
};

const std::vector<SGNodeType>& ShaderGraphNodeTypes();

struct ShaderGraphOutput {
    std::string shaderText;      // a complete .shader file
    std::vector<std::string> errors;
};

// `previewNode` >= 0 generates an unlit shader showing that node's output port instead of the graph's result.
ShaderGraphOutput GenerateShader(const ShaderGraph& graph, const std::string& name, const std::string& path, int previewNode = -1,
                                 int previewPort = 0);

}  // namespace prism
