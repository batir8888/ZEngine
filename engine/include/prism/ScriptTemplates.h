// Prism Engine — templates for new script files (FR-SCR-08).
#pragma once

#include "prism/Core.h"

namespace prism {

struct ScriptTemplate {
    std::string menu;          // menu label, e.g. "MonoBehaviour Script"
    std::string defaultName;   // file name without extension
    std::string extension;     // ".cs", ".asmdef", ...
    std::string body;          // text with #SCRIPTNAME#, #SCRIPTNAME_LOWER#, #ROOTNAMESPACE#, #NOTRIM# placeholders
    bool custom = false;       // from Assets/ScriptTemplates
};

// Built-in templates followed by the project's own: Assets/ScriptTemplates/<order>-<Menu>-<DefaultName>.<ext>.txt
// (for example "80-Component-NewComponent.cs.txt"), sorted by order.
std::vector<ScriptTemplate> ScriptTemplates(const fs::path& projectRoot);

// Fills a template for `name` (spaces and other invalid identifier characters become '_').
std::string ExpandScriptTemplate(const ScriptTemplate& t, const std::string& name);

// Writes a new file from the template into `folder` (project-relative) with a unique name and returns its path.
std::string CreateFromTemplate(const ScriptTemplate& t, const std::string& folder, const std::string& name = {});

}  // namespace prism
