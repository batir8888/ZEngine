//! `zengine skill ...`: the built-in guide for AI agents (`skill.md`): print it, or install it into a project as a
//! Claude Code skill (`.claude/skills/zengine/SKILL.md`) or as a section of `AGENTS.md` (read by Codex, Cursor and
//! other agents).

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::cli::{Global, SkillCmd, SkillTarget};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::Report;
use crate::project;

/// The guide (Markdown).
pub const GUIDE: &str = include_str!("../skill.md");

const BEGIN: &str = "<!-- zengine-cli:begin (written by `zengine skill install`; edits inside are replaced) -->";
const END: &str = "<!-- zengine-cli:end -->";

const DESCRIPTION: &str = "Work on a ZEngine game project with the zengine CLI: inspect and change scenes, objects, \
    components, prefabs, assets and C# scripts, compile and test, run the game headless with screenshots, drive a \
    running editor or game, benchmark. Use it for any task in a project with ProjectSettings/ProjectSettings.json and \
    Assets/.";

/// The Claude Code skill file: frontmatter and the guide.
pub fn skill_file() -> String {
    // Quoted: the description has ": " in it, which plain YAML scalars may not.
    format!("---\nname: zengine\ndescription: \"{DESCRIPTION}\"\n---\n\n{GUIDE}")
}

/// `text` (an AGENTS.md, possibly empty) with the guide's section put in or replaced.
pub fn with_section(text: &str) -> String {
    let section = format!("{BEGIN}\n{}\n{END}\n", GUIDE.trim_end());
    if let (Some(b), Some(e)) = (text.find(BEGIN), text.find(END))
        && b < e
    {
        let after = text[e + END.len()..].trim_start_matches(['\r', '\n']);
        let mut out = format!("{}{section}", &text[..b]);
        if !after.is_empty() {
            out.push('\n');
            out.push_str(after);
        }
        return out;
    }
    if text.trim().is_empty() {
        return format!("# Agents\n\n{section}");
    }
    format!("{}\n\n{section}", text.trim_end())
}

pub fn run(g: &Global, cmd: &SkillCmd) -> CliResult<Report> {
    match cmd {
        SkillCmd::Show => Ok(Report::new(json!({"text": GUIDE, "version": env!("CARGO_PKG_VERSION")})).human(GUIDE)),
        SkillCmd::Install { target, dir, force, dry_run } => {
            let base = match dir {
                Some(d) => std::path::absolute(d).unwrap_or_else(|_| d.clone()),
                None => project::find(g.project.as_deref())?,
            };
            install(&base, *target, *force, *dry_run)
        }
    }
}

fn install(base: &Path, target: SkillTarget, force: bool, dry_run: bool) -> CliResult<Report> {
    let (file, new): (PathBuf, String) = match target {
        SkillTarget::Claude => (base.join(".claude").join("skills").join("zengine").join("SKILL.md"), skill_file()),
        SkillTarget::AgentsMd => {
            let f = base.join("AGENTS.md");
            let old = zengine_core::files::read_text_file(&f).unwrap_or_default();
            // Edited as LF; written back with the file's own line endings.
            let text = with_section(&old.replace("\r\n", "\n"));
            (f, if old.contains("\r\n") { text.replace('\n', "\r\n") } else { text })
        }
    };
    let old = zengine_core::files::read_text_file(&file).ok();
    let rel = file.strip_prefix(base).unwrap_or(&file).to_string_lossy().replace('\\', "/");
    let state = match &old {
        Some(o) if o.replace("\r\n", "\n") == new.replace("\r\n", "\n") => "unchanged",
        // Our own file, changed by hand: only replaced on request (AGENTS.md: only our section is touched).
        Some(_) if target == SkillTarget::Claude && !force => {
            return err(
                Kind::AlreadyExists,
                format!("{rel} exists and differs from this version's guide; --force replaces it"),
            );
        }
        Some(_) => "updated",
        None => "created",
    };
    if state != "unchanged" && !dry_run {
        zengine_core::files::write_text_file(&file, &new)
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write {}: {e}", file.display())))?;
    }
    let human = format!("{}{rel}: {state}", if dry_run { "(dry run) " } else { "" });
    Ok(Report::new(json!({"file": file.display().to_string(), "state": state, "dryRun": dry_run})).human(human))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_md_section() {
        let fresh = with_section("");
        assert!(fresh.starts_with("# Agents\n\n<!-- zengine-cli:begin"));
        // Replacing keeps what is around the section and is stable.
        let mine = "# Our rules\n\nBe nice.\n";
        let once = with_section(mine);
        assert!(once.starts_with(mine.trim_end()));
        assert_eq!(with_section(&once), once);
        let edited = once.replace("## Rules", "## Rules (old)") + "\n## After\n";
        let again = with_section(&edited);
        assert!(!again.contains("(old)"));
        assert!(again.ends_with("## After\n"));
        assert!(skill_file().starts_with("---\nname: zengine\n"));
    }
}
