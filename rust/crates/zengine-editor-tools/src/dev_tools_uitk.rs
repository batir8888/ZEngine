//! Window contents on UI Toolkit for developer tools (C++ `DevToolsUITK.cpp`, 867 lines): Package Manager, Test
//! Runner, Version Control, Shortcuts. The windows and their state are in `package_manager_window`,
//! `test_runner_window`, `version_control` and `shortcuts.rs`.
//!
//! Lists and trees bind their rows while the panel draws, where the editor is not reachable: data they show is
//! copied into shared cells in `sync` (C++ captured `this`), and their callbacks queue work on the form.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use zengine_core::Json;
use zengine_project::{PackageInfo, PackageSource, VcsState, compare_sem_ver, vcs};
use zengine_ui::uitk::{
    Button, Element, EventType, Label, MenuItem, Owned, StyleSheet, TabView, Toggle, TreeView, VisualElement,
};

use zengine_editor_core::app::EditorApp;
use zengine_editor_core::form::{Form, Queue, row_index};
use zengine_editor_core::platform;

const DEV_TOOLS_USS: &str = r#"
.pkg-split { flex-direction: row; flex-grow: 1; }
.pkg-list { width: 300px; flex-shrink: 0; border-right-width: 1px; border-color: var(--line); }
.pkg-row { flex-direction: column; justify-content: center; padding: 0 6px; flex-grow: 1; }
.pkg-row__top, .pkg-row__bottom { flex-direction: row; }
.pkg-row__title { flex-grow: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pkg-row__name { flex-grow: 1; padding: 0; color: var(--text-muted); font-size: 90%; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pkg-row__version { padding: 0; color: var(--text-label); }
.pkg-row__state { padding: 0; font-size: 90%; color: var(--ok); }
.pkg-row__state--update { color: var(--accent-strong); }
.pkg-details { flex-grow: 1; }
.pkg-title { font-size: 140%; -unity-font-style: bold; padding: 6px 4px 0 4px; }
.pkg-changelog { height: 140px; flex-shrink: 0; margin: 4px; border-width: 1px; border-color: var(--line); background-color: var(--bg-chrome); }
.pkg-error { color: var(--error); padding: 1px 6px; }
.test-tree { flex-grow: 1; }
.test-row { flex-direction: row; align-items: center; flex-grow: 1; }
.test-dot { width: 9px; height: 9px; border-radius: 5px; margin: 0 6px 0 0; flex-shrink: 0; background-color: #6E6E78; }
.test-dot--Passed { background-color: #5FCB6A; }
.test-dot--Failed { background-color: #F05A54; }
.test-dot--Skipped, .test-dot--Inconclusive { background-color: #E8C04A; }
.test-dot--Running { background-color: #5AA0F0; }
.test-detail { height: 190px; flex-shrink: 0; border-top-width: 1px; border-color: var(--line); background-color: var(--bg-chrome); }
.test-link { color: var(--accent-strong); cursor: link; }
.test-link:hover { color: var(--accent-strong); }
.mono { white-space: pre; padding: 0 4px; }
.vcs-files { height: 40%; flex-shrink: 0; }
.vcs-diff { flex-grow: 1; margin: 4px 0; border-width: 1px; border-color: var(--line); background-color: var(--bg-chrome); }
.diff-add { color: var(--ok); }
.diff-del { color: var(--error); }
.diff-hunk { color: var(--accent-strong); }
.vcs-message .unity-text-input { min-height: 54px; }
.sc-key { width: 170px; flex-shrink: 0; margin: 0 4px; min-height: 18px; }
.sc-key--conflict { color: var(--error); }
.sc-key--capturing { border-color: var(--accent); background-color: var(--accent-tint); }
"#;

thread_local! {
    static DEV_TOOLS_SHEET: Rc<StyleSheet> = StyleSheet::parse(DEV_TOOLS_USS, "builtin:dev-tools.uss");
}

#[derive(Default)]
pub struct State {}

fn use_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(DEV_TOOLS_SHEET.with(|s| s.clone()));
}

/// The package rows shown in the Package Manager list.
#[derive(Clone, Debug, Default)]
struct PkgRow {
    name: String,
    display_name: String,
    version: String,
    latest: String,
    installed: bool,
    source: PackageSource,
}

fn registry_kind(s: PackageSource) -> bool {
    s == PackageSource::Registry || s == PackageSource::Builtin
}

/// Status of a group of tests from its members' statuses (C++ `AggregateStatus`).
pub fn aggregate_status(s: &[String]) -> String {
    let failed = s.iter().any(|x| x == "Failed");
    let skipped = s.iter().any(|x| x == "Skipped" || x == "Inconclusive");
    let any = s.iter().any(|x| !x.is_empty());
    let all = !s.is_empty() && s.iter().all(|x| !x.is_empty());
    if failed {
        "Failed".into()
    } else if !any {
        String::new()
    } else if skipped {
        "Skipped".into()
    } else if all {
        "Passed".into()
    } else {
        String::new()
    }
}

/// "Assets/....cs" and the line of a stack trace line (C++ regex `(Assets/[^\s(:]+\.cs):(\d+)`).
pub fn script_location(line: &str) -> Option<(String, i32)> {
    let mut from = 0;
    while let Some(i) = line[from..].find("Assets/") {
        let start = from + i;
        let rest = &line[start..];
        let end = rest.find(|c: char| c.is_whitespace() || c == '(' || c == ':').unwrap_or(rest.len());
        let path = &rest[..end];
        if path.ends_with(".cs") && path.len() > "Assets/".len() + 3 && rest[end..].starts_with(':') {
            let digits: String = rest[end + 1..].chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                return Some((path.to_string(), digits.parse().unwrap_or(0)));
            }
        }
        from = start + 1;
    }
    None
}

/// A node of the test tree: an assembly, a class ("asm::class") or a test.
#[derive(Clone, Debug, Default)]
struct TestNode {
    key: String,
    label: String,
    test_id: String,
    parent: u64,
    kids: Vec<u64>,
}

pub(crate) trait DevToolsExt {
    fn build_package_manager_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_package_details(&mut self, b: &mut Form<EditorApp>);
    fn build_test_runner_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_version_control_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_shortcuts_ui(&mut self, f: &mut Form<EditorApp>);
}

impl DevToolsExt for EditorApp {
    // ------------------------------------------------------------------ Package Manager

    fn build_package_manager_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let busy = |a: &mut EditorApp| a.packages_busy();
        let rows: Rc<RefCell<Vec<PkgRow>>> = Rc::new(RefCell::new(Vec::new()));

        // Toolbar.
        f.begin_toolbar();
        let add = f.btn_plain("+ Add", "");
        let q = f.queue();
        add.set_clicked(move || {
            let Some(panel) = add.el().panel() else { return };
            let wb = add.el().world_bound();
            let item = |text: &str, run: fn(&mut EditorApp)| {
                let q = q.clone();
                MenuItem::new(text, move || q.push(run))
            };
            zengine_ui::uitk::show_menu(
                &panel,
                zengine_math::Vec2::new(wb.x, wb.bottom()),
                vec![
                    item("Add package from disk...", |a| {
                        let Some(dir) = platform::pick_folder("Package folder (with package.json)") else { return };
                        match PackageInfo::load(&dir) {
                            Some(info) => {
                                let packages = a.project_root.join("Packages");
                                let rel = dir.strip_prefix(&packages).map(|r| r.to_path_buf()).unwrap_or(dir.clone());
                                let spec = format!("file:{}", rel.to_string_lossy().replace('\\', "/"));
                                a.engine.packages().borrow_mut().add_dependency(&info.name, &spec);
                                a.tools.package_manager_window.selected = info.name;
                                a.packages_resolve_async();
                            }
                            None => a.set_status("That folder has no valid package.json", 1),
                        }
                    }),
                    item("Add package from tarball...", |a| {
                        if let Some(file) = platform::pick_open_file("Package archive", "zip;*.tgz;*.tar.gz") {
                            let st = &mut a.tools.package_manager_window;
                            st.pending_archive = file.to_string_lossy().replace('\\', "/");
                            let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                            st.add_name = stem.split('-').next().unwrap_or("").to_string();
                            st.add_mode = 1;
                        }
                    }),
                    item("Add package from git URL...", |a| {
                        a.tools.package_manager_window.add_mode = 2;
                        a.tools.package_manager_window.add_spec.clear();
                    }),
                    item("Add package by name...", |a| {
                        a.tools.package_manager_window.add_mode = 3;
                        a.tools.package_manager_window.add_spec.clear();
                    }),
                ],
                0.0,
            );
        });
        f.choice_at(
            "",
            vec!["In Project".into(), "ZEngine Registry".into(), "Updates".into(), "My Packages".into()],
            |a| &mut a.tools.package_manager_window.filter,
        )
        .set_style("width", "140px");
        let search = f.text_in(
            "",
            |a| a.tools.package_manager_window.search.clone(),
            |a, v| a.tools.package_manager_window.search = v,
            false,
        );
        search.input().set_placeholder("Search");
        search.set_style("width", "180px");
        f.btn(
            "Refresh",
            |a| {
                if !a.packages_busy() {
                    a.engine.packages().borrow_mut().available(true);
                }
                a.packages_resolve_async();
            },
            "",
        );
        let undo = f.btn(
            "Undo Last Change",
            |a| {
                a.engine.packages().borrow_mut().undo_last_change();
                a.packages_resolve_async();
            },
            "",
        );
        f.enable_if(undo, |a| !a.packages_busy() && a.engine.packages().borrow().can_undo());
        let resolving = f.text("Resolving...", "ed-cell ed-cell--dim");
        f.show_if(resolving, busy);
        f.end();
        f.enable_if(add, move |a| !busy(a));

        // Add-by-spec row (archive name, Git URL, or name@version).
        let add_row = f.begin_row("");
        f.show_if(add_row, move |a| a.tools.package_manager_window.add_mode != 0 && !busy(a));
        let archive = f.dyn_text(
            |a| format!("Archive: {}", a.tools.package_manager_window.pending_archive),
            "ed-cell ed-cell--dim",
        );
        f.show_if(archive, |a| a.tools.package_manager_window.add_mode == 1);
        let spec = f.text_in(
            "",
            |a| {
                let st = &a.tools.package_manager_window;
                if st.add_mode == 1 { st.add_name.clone() } else { st.add_spec.clone() }
            },
            |a, v| {
                let st = &mut a.tools.package_manager_window;
                if st.add_mode == 1 {
                    st.add_name = v;
                } else {
                    st.add_spec = v;
                }
            },
            false,
        );
        spec.set_style("width", "420px");
        f.on_sync(move |a| {
            spec.input().set_placeholder(match a.tools.package_manager_window.add_mode {
                1 => "package name (com.company.package)",
                2 => "https://host/repo.git#tag (or ?path=folder)",
                _ => "com.company.package or com.company.package@1.2.3",
            });
        });
        f.btn(
            "Add",
            |a| {
                let st = &a.tools.package_manager_window;
                let (mode, name, spec, archive) =
                    (st.add_mode, st.add_name.clone(), st.add_spec.clone(), st.pending_archive.clone());
                let mut added = false;
                if mode == 1 && !name.is_empty() {
                    added = a.engine.packages().borrow_mut().add_dependency(&name, &format!("file:{archive}"));
                }
                if mode == 2 && !spec.is_empty() {
                    // The name comes from the repository's package.json after cloning; until then use the URL stem.
                    let base = &spec[..spec.find(['#', '?']).unwrap_or(spec.len())];
                    let mut stem = base[base.rfind(['/', ':']).map_or(0, |i| i + 1)..].to_string();
                    if stem.len() > 4 && stem.ends_with(".git") {
                        stem.truncate(stem.len() - 4);
                    }
                    added = a.engine.packages().borrow_mut().add_dependency(&stem, &spec);
                }
                if mode == 3 && !spec.is_empty() {
                    let (name, ver) = match spec.split_once('@') {
                        Some((n, v)) => (n.to_string(), v.to_string()),
                        None => {
                            let latest = a.engine.packages().borrow_mut().latest_version(&spec);
                            (spec.clone(), latest)
                        }
                    };
                    if ver.is_empty() {
                        a.set_status(&format!("No registry offers {name}"), 1);
                    } else {
                        added = a.engine.packages().borrow_mut().add_dependency(&name, &ver);
                        a.tools.package_manager_window.selected = name;
                    }
                }
                if added {
                    a.packages_resolve_async();
                    a.tools.package_manager_window.add_mode = 0;
                }
            },
            "",
        );
        f.btn("Cancel", |a| a.tools.package_manager_window.add_mode = 0, "");
        f.end();
        f.rebuilding(
            |a| a.tools.package_manager_window.errors.iter().map(|e| format!("{e}\n")).collect(),
            |b, a| {
                for e in &a.tools.package_manager_window.errors {
                    b.text(e, "pkg-error");
                }
            },
            "",
        );

        // Rows (recomputed every frame; the manager's lists change while resolving).
        {
            let rows = rows.clone();
            f.on_sync(move |a| {
                let mut out = Vec::new();
                if !a.packages_busy() {
                    let mut pm = a.engine.packages().borrow_mut();
                    let mut seen = std::collections::HashSet::new();
                    let resolved: Vec<_> = pm.resolved().iter().map(|r| (r.info.clone(), r.source)).collect();
                    for (info, source) in resolved {
                        seen.insert(info.name.clone());
                        let latest = pm.latest_version(&info.name);
                        out.push(PkgRow {
                            name: info.name,
                            display_name: info.display_name,
                            version: info.version,
                            latest,
                            installed: true,
                            source,
                        });
                    }
                    for p in pm.available(false) {
                        if !seen.insert(p.info.name.clone()) {
                            continue;
                        }
                        out.push(PkgRow {
                            latest: p.info.version.clone(),
                            name: p.info.name.clone(),
                            display_name: p.info.display_name.clone(),
                            version: p.info.version.clone(),
                            installed: false,
                            source: PackageSource::Registry,
                        });
                    }
                    let q = a.tools.package_manager_window.search.to_lowercase();
                    let filter = a.tools.package_manager_window.filter;
                    out.retain(|r| {
                        let reg = registry_kind(r.source);
                        let keep = match filter {
                            0 => r.installed,
                            1 => reg,
                            2 => {
                                r.installed && reg && !r.latest.is_empty() && compare_sem_ver(&r.latest, &r.version) > 0
                            }
                            3 => r.installed && !reg,
                            _ => true,
                        };
                        keep && (q.is_empty() || format!("{} {}", r.name, r.display_name).to_lowercase().contains(&q))
                    });
                }
                *rows.borrow_mut() = out;
            });
        }

        f.begin_box("pkg-split");
        f.begin_box("pkg-list");
        let none = f.dyn_text(
            |a| {
                if a.tools.package_manager_window.filter == 2 { "Everything is up to date." } else { "No packages." }
                    .into()
            },
            "ed-note",
        );
        {
            let rows = rows.clone();
            f.show_if(none, move |a| rows.borrow().is_empty() && !busy(a));
        }
        let list = {
            let (r1, r2) = (rows.clone(), rows.clone());
            f.list(
                move |_| r1.borrow().len() as i32,
                || {
                    let row = VisualElement::new();
                    row.add_class("pkg-row");
                    let top = row.add(VisualElement::new());
                    top.add_class("pkg-row__top");
                    top.add(Label::new("")).add_class("pkg-row__title");
                    top.add(Label::new("")).add_class("pkg-row__version");
                    let bottom = row.add(VisualElement::new());
                    bottom.add_class("pkg-row__bottom");
                    bottom.add(Label::new("")).add_class("pkg-row__name");
                    bottom.add(Label::new("")).add_class("pkg-row__state");
                    row.upcast()
                },
                move |a, row: Element, i| {
                    let rows = r2.borrow();
                    let Some(r) = rows.get(i as usize) else { return };
                    row.child_at(0).child_at(0).set_text(&r.display_name);
                    row.child_at(0).child_at(1).set_text(&r.version);
                    row.child_at(1).child_at(0).set_text(&r.name);
                    let update = r.installed
                        && !r.latest.is_empty()
                        && compare_sem_ver(&r.latest, &r.version) > 0
                        && registry_kind(r.source);
                    let state = row.child_at(1).child_at(1);
                    state.set_text(if update {
                        "update"
                    } else if r.installed {
                        r.source.name()
                    } else {
                        ""
                    });
                    state.enable_class("pkg-row__state--update", update);
                    if let Some(p) = row.parent() {
                        p.enable_class(
                            "unity-collection-view__item--selected",
                            a.tools.package_manager_window.selected == r.name,
                        );
                    }
                },
                "ed-list",
            )
        };
        list.set_fixed_item_height(38.0);
        {
            let (rows, q) = (rows.clone(), f.queue());
            list.set_on_selection_changed(move |sel: &[i32]| {
                if let Some(r) = sel.first().and_then(|&i| rows.borrow().get(i as usize).cloned()) {
                    q.push(move |a: &mut EditorApp| a.tools.package_manager_window.selected = r.name);
                }
            });
        }
        f.end();

        // Details of the selected package.
        f.begin_scroll("pkg-details");
        f.rebuilding(
            |a| {
                if a.packages_busy() {
                    return "busy".into();
                }
                let sel = a.tools.package_manager_window.selected.clone();
                let mut pm = a.engine.packages().borrow_mut();
                let rp = pm
                    .find(&sel)
                    .map(|rp| format!("{}{}{}", rp.info.version, rp.source.name(), if rp.direct { "d" } else { "" }));
                let n = pm.available(false).len();
                let deps = pm.manifest().get("dependencies").map(|d| d.to_string()).unwrap_or_default();
                format!("{sel}|{}|{n}|{deps}", rp.unwrap_or_else(|| "-".into()))
            },
            |b, a| a.build_package_details(b),
            "",
        );
        f.end();
        f.end();
    }

    /// The details pane of the selected package (rebuilt when it or the manifest changes).
    fn build_package_details(&mut self, b: &mut Form<EditorApp>) {
        if self.packages_busy() {
            return;
        }
        let name_sel = self.tools.package_manager_window.selected.clone();
        let (rp, info, registry, versions, latest, in_manifest, changelog) = {
            let mut pm = self.engine.packages().borrow_mut();
            let rp = pm.find(&name_sel).cloned();
            let mut registry = String::new();
            let info = match &rp {
                Some(rp) => Some(rp.info.clone()),
                None => pm.available(false).iter().find(|a| a.info.name == name_sel).map(|a| {
                    registry = a.registry.clone();
                    a.info.clone()
                }),
            };
            let versions = pm.versions_of(&name_sel);
            let latest = pm.latest_version(&name_sel);
            let in_manifest = pm.manifest().get("dependencies").and_then(|d| d.get(&name_sel)).is_some();
            let changelog = if rp.is_some() { pm.read_changelog(&name_sel) } else { String::new() };
            (rp, info, registry, versions, latest, in_manifest, changelog)
        };
        let Some(info) = info else {
            b.note("Select a package.");
            return;
        };
        let name = info.name.clone();
        b.text(&info.display_name, "pkg-title");
        b.note(&format!("{}  {}", info.name, info.version));
        match &rp {
            Some(rp) => {
                let mut line =
                    format!("{}{}", rp.source.name(), if rp.direct { "" } else { "  (installed as a dependency)" });
                if !rp.registry.is_empty() {
                    line += &format!("   from {}", rp.registry);
                }
                if !rp.git_hash.is_empty() {
                    line += &format!("   commit {}", &rp.git_hash[..rp.git_hash.len().min(10)]);
                }
                b.text(&line, "");
                if rp.spec != "dependency" && rp.spec != rp.info.version {
                    b.note(&rp.spec);
                }
            }
            None => {
                b.note(&format!("Not installed  ({registry})"));
            }
        }
        if !info.author.is_empty() {
            b.text(&format!("Author: {}", info.author), "");
        }
        if !info.license.is_empty() {
            b.text(&format!("License: {}", info.license), "");
        }
        if !info.min_editor.is_empty() {
            b.text(&format!("Requires ZEngine {}", info.min_editor), "");
        }
        if !info.description.is_empty() {
            b.text(&info.description, "").set_style("white-space", "normal");
        }
        b.begin_row("");
        if !info.documentation_url.is_empty() {
            let url = info.documentation_url.clone();
            b.btn(
                "Documentation",
                move |_| {
                    zengine_platform::os::open_with_default_app(&url);
                },
                "ed-mini",
            );
        }
        if rp.is_some() {
            let cl = b.btn(
                "Changelog",
                |a| a.tools.package_manager_window.show_changelog = !a.tools.package_manager_window.show_changelog,
                "ed-mini",
            );
            b.on_sync(move |a| {
                let t = if a.tools.package_manager_window.show_changelog { "Hide Changelog" } else { "Changelog" };
                if cl.text() != t {
                    cl.set_text(t);
                }
            });
            let n = name.clone();
            b.btn("Show Files", move |a| a.current_folder = format!("Packages/{n}"), "ed-mini");
        }
        b.end();
        if rp.is_some() {
            let log = b.begin_scroll("pkg-changelog");
            b.text(if changelog.is_empty() { "(no CHANGELOG.md)" } else { &changelog }, "")
                .set_style("white-space", "normal");
            b.end();
            b.show_if(log, |a| a.tools.package_manager_window.show_changelog);
        }

        // Versions and actions.
        b.header("Versions");
        let reg = rp.as_ref().is_none_or(|rp| registry_kind(rp.source));
        b.begin_row("");
        if reg && !versions.is_empty() {
            let installed = rp.as_ref().map(|rp| rp.info.version.clone()).unwrap_or_default();
            if self.tools.package_manager_window.version_for != name {
                self.tools.package_manager_window.version_for = name.clone();
                self.tools.package_manager_window.version =
                    if rp.is_some() { installed.clone() } else { latest.clone() };
            }
            let labels: Vec<String> = versions
                .iter()
                .map(|v| {
                    format!(
                        "{v}{}{}",
                        if *v == installed { "  (installed)" } else { "" },
                        if *v == latest { "  (latest)" } else { "" }
                    )
                })
                .collect();
            let (v1, v2) = (versions.clone(), versions.clone());
            let d = b.choice(
                "",
                move |_| labels.clone(),
                move |a| v1.iter().position(|v| *v == a.tools.package_manager_window.version).map_or(-1, |i| i as i32),
                move |a, i| {
                    if let Some(v) = v2.get(i.max(0) as usize).filter(|_| i >= 0) {
                        a.tools.package_manager_window.version = v.clone();
                    }
                },
            );
            d.set_style("width", "220px");
            d.set_style("flex-grow", "0");
            let n = name.clone();
            if rp.is_none() {
                b.btn(
                    "Install",
                    move |a| {
                        let v = a.tools.package_manager_window.version.clone();
                        a.engine.packages().borrow_mut().add_dependency(&n, &v);
                        a.packages_resolve_async();
                    },
                    "",
                );
            } else {
                let change = b.btn(
                    "Update",
                    move |a| {
                        let v = a.tools.package_manager_window.version.clone();
                        a.engine.packages().borrow_mut().add_dependency(&n, &v);
                        a.packages_resolve_async();
                    },
                    "",
                );
                let inst = installed.clone();
                b.show_if(change, move |a| a.tools.package_manager_window.version != inst);
                b.on_sync(move |a| {
                    let v = &a.tools.package_manager_window.version;
                    let t = format!(
                        "{}{v}",
                        if compare_sem_ver(v, &installed) > 0 { "Update to " } else { "Downgrade to " }
                    );
                    if change.text() != t {
                        change.set_text(&t);
                    }
                });
            }
        }
        if let Some(rp) = &rp {
            if rp.source == PackageSource::Embedded {
                b.note("Embedded in Packages/ — delete the folder to remove it.");
            } else if in_manifest {
                let n = name.clone();
                b.btn(
                    "Remove",
                    move |a| {
                        a.engine.packages().borrow_mut().remove_dependency(&n);
                        a.packages_resolve_async();
                    },
                    "",
                );
            } else if !rp.required_by.is_empty() {
                b.note("Installed because other packages need it; it goes away with them.");
            }
        }
        b.end();

        b.header("Dependencies");
        if info.dependencies.is_empty() {
            b.note("None");
        }
        for (dn, dv) in &info.dependencies {
            let resolved = self.engine.packages().borrow().find(dn).map(|d| d.info.version.clone());
            let extra = match resolved {
                Some(v) if v != *dv => format!("  (resolved {v})"),
                _ => String::new(),
            };
            b.text(&format!("• {dn} {dv}{extra}"), "");
        }
        if let Some(rp) = rp.as_ref().filter(|rp| !rp.required_by.is_empty()) {
            b.header("Required by");
            for r in &rp.required_by {
                b.text(&format!("• {r}"), "");
            }
        }
        if !info.samples.is_empty() {
            b.header("Samples");
            for (i, s) in info.samples.iter().enumerate() {
                b.begin_row("");
                b.text(&s.display_name, "ed-cell");
                if !s.description.is_empty() {
                    b.text(&s.description, "ed-cell ed-cell--dim ed-cell--grow");
                } else {
                    b.flex();
                }
                let n = name.clone();
                let imp = b.btn(
                    "Import",
                    move |a| {
                        let where_ = a.engine.packages().borrow().import_sample(&n, i);
                        if let Some(w) = where_.filter(|w| !w.is_empty()) {
                            a.db().refresh();
                            a.current_folder = w.clone();
                            a.set_status(&format!("Imported sample into {w}"), 0);
                        }
                    },
                    "ed-mini",
                );
                imp.set_enabled(rp.is_some());
                b.end();
            }
        }
        if !info.keywords.is_empty() {
            b.note(&format!("Keywords: {}", info.keywords.join(", ")));
        }
    }

    // ------------------------------------------------------------------ Test Runner

    fn build_test_runner_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let running = |a: &mut EditorApp| a.test_session_running();
        f.on_sync(|a| {
            if !a.test_session_running() && a.test_list_outdated() {
                a.refresh_test_list();
            }
        });

        f.begin_toolbar();
        for tab in 0..2 {
            let t = f.tool_toggle(
                if tab == 0 { "Edit Mode" } else { "Play Mode" },
                move |a| a.tools.test_runner_window.tab == tab,
                move |a, _| {
                    a.tools.test_runner_window.tab = tab;
                    a.tools.test_runner_window.selected.clear();
                },
            );
            f.enable_if(t, move |a| !running(a));
        }
        f.space(10.0);
        let run_all = f.btn("Run All", |a| a.start_tests(&[]), "");
        f.enable_if(run_all, move |a| !running(a));
        let run_sel = f.btn(
            "Run Selected",
            |a| {
                // A selected class or assembly runs every test below it.
                let mode = a.test_mode();
                let sel = a.tools.test_runner_window.selected.clone();
                let ids: Vec<String> = a
                    .tools
                    .test_runner_window
                    .list
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| t.get("mode").and_then(Json::as_str) == Some(mode))
                    .filter_map(|t| t.get("id").and_then(Json::as_str).map(str::to_string))
                    .filter(|id| {
                        *id == sel || id.starts_with(&format!("{sel}.")) || id.starts_with(&format!("{sel}::"))
                    })
                    .collect();
                if !ids.is_empty() {
                    a.start_tests(&ids);
                }
            },
            "",
        );
        f.enable_if(run_sel, move |a| !running(a) && !a.tools.test_runner_window.selected.is_empty());
        let failed = |a: &EditorApp| -> Vec<String> {
            a.tools
                .test_runner_window
                .results
                .iter()
                .filter(|(_, r)| r.status == "Failed")
                .map(|(id, _)| id.clone())
                .collect()
        };
        let run_failed = f.btn(
            "Run Failed",
            move |a| {
                let ids = failed(a);
                a.start_tests(&ids);
            },
            "",
        );
        f.enable_if(run_failed, move |a| !running(a) && !failed(a).is_empty());
        let refresh = f.btn("Refresh", |a| a.refresh_test_list(), "");
        f.enable_if(refresh, move |a| !running(a));
        let cancel = f.btn(
            "Cancel",
            |a| {
                let e = a.engine.clone();
                a.tools.test_runner_window.session.cancel(&e);
            },
            "",
        );
        f.show_if(cancel, running);
        let filter = f.text_in(
            "",
            |a| a.tools.test_runner_window.filter.clone(),
            |a, v| a.tools.test_runner_window.filter = v,
            true,
        );
        filter.input().set_placeholder("Filter tests...");
        filter.set_style("flex-grow", "1");
        f.end();
        let progress = f.progress(
            |a| {
                let s = &a.tools.test_runner_window.session;
                if s.total() > 0 { s.done() as f32 / s.total() as f32 } else { 0.0 }
            },
            Some(Box::new(|a: &mut EditorApp| {
                let s = &a.tools.test_runner_window.session;
                format!("{}/{}  {}", s.done(), s.total(), s.current())
            })),
        );
        f.show_if(progress, running);

        // Tree: assembly > class > test. Node ids index `nodes` (+1).
        let nodes: Rc<RefCell<Vec<TestNode>>> = Rc::new(RefCell::new(Vec::new()));
        let roots: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
        // (status, duration) per test id, copied from the results for the rows bound while drawing.
        let results: Rc<RefCell<BTreeMap<String, (String, f64)>>> = Rc::new(RefCell::new(BTreeMap::new()));
        let empty = f.dyn_text(
            |a| {
                let s = if a.tools.test_runner_window.tab == 0 {
                    "No Edit Mode tests. Put tests in an editor-only assembly: an .asmdef with \"includePlatforms\": [\"Editor\"]."
                } else {
                    "No Play Mode tests. Tests in other script assemblies run in Play Mode."
                };
                format!("{s}\nUse [Test], [TestCase], [ZEngineTest] from ZEngine.Testing.")
            },
            "ed-note",
        );
        {
            let nodes = nodes.clone();
            f.show_if(empty, move |_| nodes.borrow().is_empty());
        }
        let tree = f.add(TreeView::new());
        tree.add_class("test-tree");
        {
            let nodes = nodes.clone();
            f.show_if(tree, move |_| !nodes.borrow().is_empty());
        }
        {
            let (nodes, roots) = (nodes.clone(), roots.clone());
            tree.set_children(move |id| {
                if id == 0 {
                    return roots.borrow().clone();
                }
                nodes.borrow().get(id as usize - 1).map(|n| n.kids.clone()).unwrap_or_default()
            });
        }
        {
            let nodes = nodes.clone();
            tree.set_parent_of(
                move |id| {
                    if id == 0 { 0 } else { nodes.borrow().get(id as usize - 1).map_or(0, |n| n.parent) }
                },
            );
        }
        tree.set_make_item(|| {
            let row = VisualElement::new();
            row.add_class("test-row");
            row.add(VisualElement::new()).add_class("test-dot");
            row.add(Label::new("")).add_class("ed-cell");
            row.upcast()
        });
        {
            let (nodes, results) = (nodes.clone(), results.clone());
            tree.set_bind_item(move |row, id, _| {
                let nodes = nodes.borrow();
                let results = results.borrow();
                if id == 0 || id as usize > nodes.len() {
                    return;
                }
                fn status(nodes: &[TestNode], results: &BTreeMap<String, (String, f64)>, id: u64) -> String {
                    let n = &nodes[id as usize - 1];
                    if !n.test_id.is_empty() {
                        return results.get(&n.test_id).map(|r| r.0.clone()).unwrap_or_default();
                    }
                    let s: Vec<String> = n.kids.iter().map(|&k| status(nodes, results, k)).collect();
                    aggregate_status(&s)
                }
                let n = &nodes[id as usize - 1];
                let mut label = n.label.clone();
                if let Some(r) = results.get(&n.test_id).filter(|_| !n.test_id.is_empty()) {
                    label += &format!("  {:.3}s", r.1);
                }
                row.child_at(1).set_text(&label);
                let st = status(&nodes, &results, id);
                let dot = row.child_at(0);
                for s in ["Passed", "Failed", "Skipped", "Inconclusive"] {
                    dot.enable_class(&format!("test-dot--{s}"), st == s);
                }
            });
        }
        {
            let (nodes, q) = (nodes.clone(), f.queue());
            tree.set_on_selection_changed(move |ids: &[u64]| {
                if let Some(n) = ids.first().and_then(|&id| nodes.borrow().get((id as usize).wrapping_sub(1)).cloned())
                {
                    q.push(move |a: &mut EditorApp| a.tools.test_runner_window.selected = n.key);
                }
            });
        }
        {
            let (nodes, q) = (nodes.clone(), f.queue());
            tree.set_on_items_chosen(move |ids: &[u64]| {
                if let Some(n) = ids.first().and_then(|&id| nodes.borrow().get((id as usize).wrapping_sub(1)).cloned())
                    && !n.test_id.is_empty()
                {
                    q.push(move |a: &mut EditorApp| {
                        if !a.test_session_running() {
                            a.start_tests(&[n.test_id]);
                        }
                    });
                }
            });
        }
        {
            let mut tree_key = "~".to_string();
            f.on_sync(move |a| {
                *results.borrow_mut() = a
                    .tools
                    .test_runner_window
                    .results
                    .iter()
                    .map(|(id, r)| (id.clone(), (r.status.clone(), r.duration)))
                    .collect();
                let mode = a.test_mode();
                let list = &a.tools.test_runner_window.list;
                let k = format!(
                    "{mode}|{}|{}|{}",
                    a.tools.test_runner_window.filter,
                    list.as_array().map_or(0, |l| l.len()),
                    if list.is_array() { list.to_string().len() } else { 0 }
                );
                if k == tree_key {
                    tree.refresh_items();
                    return;
                }
                tree_key = k;
                let needle = a.tools.test_runner_window.filter.to_lowercase();
                let s = |t: &Json, k: &str| t.get(k).and_then(Json::as_str).unwrap_or("").to_string();
                let mut grouped: BTreeMap<String, BTreeMap<String, Vec<&Json>>> = BTreeMap::new();
                for t in list.as_array().into_iter().flatten() {
                    if s(t, "mode") != mode {
                        continue;
                    }
                    if !needle.is_empty() && !s(t, "fullName").to_lowercase().contains(&needle) {
                        continue;
                    }
                    grouped.entry(s(t, "assembly")).or_default().entry(s(t, "className")).or_default().push(t);
                }
                let mut ns = nodes.borrow_mut();
                let mut rs = roots.borrow_mut();
                ns.clear();
                rs.clear();
                for (asm, classes) in grouped {
                    ns.push(TestNode { key: asm.clone(), label: asm.clone(), ..Default::default() });
                    let asm_id = ns.len() as u64;
                    rs.push(asm_id);
                    for (cls, tests) in classes {
                        ns.push(TestNode {
                            key: format!("{asm}::{cls}"),
                            label: cls.clone(),
                            parent: asm_id,
                            ..Default::default()
                        });
                        let cls_id = ns.len() as u64;
                        ns[asm_id as usize - 1].kids.push(cls_id);
                        for t in tests {
                            let mut label = s(t, "name");
                            if t.get("ignored").is_some() {
                                label += "  (ignored)";
                            }
                            ns.push(TestNode {
                                key: s(t, "id"),
                                label,
                                test_id: s(t, "id"),
                                parent: cls_id,
                                kids: Vec::new(),
                            });
                            let id = ns.len() as u64;
                            ns[cls_id as usize - 1].kids.push(id);
                        }
                    }
                }
                drop(ns);
                drop(rs);
                tree.rebuild();
            });
        }

        // Details of the selected test.
        let detail = f.begin_scroll("test-detail");
        f.show_if(detail, |a| !a.tools.test_runner_window.selected.is_empty());
        f.rebuilding(
            |a| {
                let st = &a.tools.test_runner_window;
                let r = st.results.get(&st.selected);
                format!(
                    "{}|{}",
                    st.selected,
                    r.map(|r| format!("{}{}{}", r.status, r.duration, r.stack)).unwrap_or_default()
                )
            },
            |b, a| {
                let st = &a.tools.test_runner_window;
                if st.selected.is_empty() {
                    return;
                }
                b.text(&st.selected, "ed-header");
                let Some(r) = st.results.get(&st.selected).cloned() else {
                    b.note("Not run yet. Double-click a test to run it.");
                    return;
                };
                let cls = match r.status.as_str() {
                    "Passed" => "ed-ok",
                    "Failed" => "ed-error",
                    _ => "ed-warn",
                };
                b.text(&format!("{}  ({:.3} s)", r.status, r.duration), cls);
                if !r.message.is_empty() {
                    b.text(&r.message, "").set_style("white-space", "normal");
                }
                for line in r.stack.lines() {
                    if let Some((file, ln)) = script_location(line) {
                        let l = b.text(line, "mono test-link");
                        let path = a.project_root.join(&file);
                        l.register_callback(EventType::Click, b.callback(move |a, _| a.open_script(&path, ln)));
                    } else {
                        b.text(line, "mono");
                    }
                }
                for g in r.performance.as_array().into_iter().flatten() {
                    let n = |k: &str| g.get(k).and_then(Json::as_f64).unwrap_or(0.0);
                    let s = |k: &str| g.get(k).and_then(Json::as_str).unwrap_or("").to_string();
                    b.text(
                        &format!(
                            "{}: median {:.4}, min {:.4}, max {:.4}, avg {:.4} {} ({} samples)",
                            s("name"),
                            n("median"),
                            n("min"),
                            n("max"),
                            n("average"),
                            s("unit"),
                            g.get("samples").and_then(Json::as_i64).unwrap_or(0)
                        ),
                        "",
                    );
                }
                if !r.output.is_empty() {
                    b.header("Output");
                    b.text(&r.output, "mono");
                }
            },
            "",
        );
        f.end();
    }

    // ------------------------------------------------------------------ Version Control

    fn build_version_control_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let busy = |a: &mut EditorApp| a.tools.version_control.op.is_some();
        // 0 off, 1 tool missing, 2 not a repository, 3 ready
        let state = |a: &mut EditorApp| match a.vcs_active() {
            None => 0,
            Some(_) if !a.tools.version_control.available => 1,
            Some(_) if !a.tools.version_control.is_repo => 2,
            Some(_) => 3,
        };
        let provider_name = |a: &mut EditorApp| a.vcs_active().map(|p| p.name().to_string()).unwrap_or_default();

        f.begin_row("");
        let modes = || -> Vec<String> {
            let mut m = vec!["None".to_string()];
            m.extend(vcs::providers().iter().map(|p| p.name().to_string()));
            m
        };
        let mode = f.choice(
            "Mode",
            move |_| modes(),
            move |a| modes().iter().position(|m| *m == a.tools.version_control.mode).unwrap_or(0) as i32,
            move |a, i| {
                let m = modes();
                let Some(name) = m.get(i.max(0) as usize).filter(|_| i >= 0) else { return };
                a.tools.version_control.mode = name.clone();
                a.save_vcs_settings();
                if i > 0 {
                    a.vcs_refresh();
                }
            },
        );
        mode.set_style("width", "260px");
        mode.set_style("flex-grow", "0");
        f.note("Asset serialization: Force Text   Meta files: Visible");
        f.end();
        let off = f.note(
            "Version control is off. Choose a provider above; the project is stored as text with visible .meta files, so \
             any tool can version it.",
        );
        f.show_if(off, move |a| state(a) == 0);
        let missing = f.dyn_text(move |a| format!("{} is not installed or not on PATH.", provider_name(a)), "ed-warn");
        f.show_if(missing, move |a| state(a) == 1);
        let init = f.begin_row("");
        f.dyn_text(move |a| format!("The project folder is not in a {} repository.", provider_name(a)), "");
        f.btn("Create Repository Here", |a| a.vcs_run("Init", |p, r| p.init(r), Vec::new()), "");
        f.end();
        f.show_if(init, move |a| state(a) == 2);

        let main = f.begin_box("");
        main.set_style("flex-grow", "1");
        f.show_if(main, move |a| state(a) == 3);
        f.begin_toolbar();
        f.dyn_text(|a| format!("Branch: {}", a.tools.version_control.branch), "ed-cell");
        let refresh = f.btn(
            "Refresh",
            |a| {
                a.vcs_refresh();
                a.vcs_refresh_locks();
            },
            "",
        );
        f.enable_if(refresh, move |a| !busy(a));
        let pull = f.btn("Pull", |a| a.vcs_run("Pull", |p, r| p.pull(r), Vec::new()), "");
        f.enable_if(pull, move |a| !busy(a));
        let push = f.btn("Push", |a| a.vcs_run("Push", |p, r| p.push(r), Vec::new()), "");
        f.enable_if(push, move |a| !busy(a));
        let op = f.dyn_text(|a| format!("{}...", a.tools.version_control.op_label), "ed-cell ed-cell--dim");
        f.show_if(op, busy);
        f.end();

        let tabs = f.add(TabView::new());
        tabs.set_style("flex-grow", "1");
        f.on_sync(move |a| {
            if a.tools.version_control.tab >= 0 {
                tabs.select(a.tools.version_control.tab);
                a.tools.version_control.tab = -1;
            }
        });

        // Changes.
        f.push(tabs.add_tab("Changes").el());
        f.begin_row("");
        f.dyn_text(|a| format!("{} changed file(s)", a.tools.version_control.files.len()), "ed-cell");
        f.btn(
            "All",
            |a| {
                a.tools.version_control.selected =
                    a.tools.version_control.files.iter().map(|f| f.path.clone()).collect()
            },
            "ed-mini",
        );
        f.btn("None", |a| a.tools.version_control.selected.clear(), "ed-mini");
        f.end();
        f.begin_row("ed-table-header");
        f.text("", "ed-cell").set_style("width", "28px");
        f.text("Status", "ed-cell").set_style("width", "90px");
        f.text("Path", "ed-cell ed-cell--grow");
        f.end();
        let q = f.queue();
        let files = f.list(
            |a| a.tools.version_control.files.len() as i32,
            move || {
                let row = VisualElement::new();
                row.add_class("ed-list-row");
                row.add_class("ed-check-row");
                let t = row.add(Toggle::new(""));
                t.add_class("unity-toggle--no-label");
                t.set_style("width", "24px");
                let q: Queue<EditorApp> = q.clone();
                let te = t.el();
                t.register_callback(EventType::Change, move |e| {
                    if e.target != Some(te) {
                        return;
                    }
                    let (i, on) = (row_index(te), t.value());
                    q.push(move |a| {
                        let Some(p) = a.tools.version_control.files.get(i.max(0) as usize).filter(|_| i >= 0) else {
                            return;
                        };
                        let p = p.path.clone();
                        let sel = &mut a.tools.version_control.selected;
                        if on {
                            if !sel.contains(&p) {
                                sel.push(p);
                            }
                        } else {
                            sel.retain(|s| *s != p);
                        }
                    });
                });
                let st = row.add(Label::new(""));
                st.add_class("ed-cell");
                st.set_style("width", "90px");
                let path = row.add(Label::new(""));
                path.add_class("ed-cell");
                path.add_class("ed-cell--grow");
                row.upcast()
            },
            |a, row: Element, i| {
                let Some(file) = a.tools.version_control.files.get(i as usize) else { return };
                let on = a.tools.version_control.selected.contains(&file.path);
                if let Some(t) = row.child_at(0).downcast::<Toggle>() {
                    t.set_value(on, false);
                }
                row.child_at(1).set_text(file.state.name());
                row.child_at(2).set_text(&file.path);
                if let Some(p) = row.parent() {
                    p.enable_class(
                        "unity-collection-view__item--selected",
                        a.tools.version_control.diff_path == file.path,
                    );
                }
            },
            "vcs-files",
        );
        {
            let q = f.queue();
            files.set_on_selection_changed(move |sel: &[i32]| {
                let Some(&i) = sel.first() else { return };
                q.push(move |a: &mut EditorApp| {
                    let Some(file) = a.tools.version_control.files.get(i as usize).cloned() else { return };
                    a.tools.version_control.diff_path = file.path.clone();
                    a.tools.version_control.diff = if file.state == VcsState::Untracked {
                        "(new file)".into()
                    } else {
                        let root = a.db().project_root().to_path_buf();
                        a.vcs_active().map(|p| p.diff(&root, &file.path).output).unwrap_or_default()
                    };
                    if a.db().find_by_path(&file.path).is_some() {
                        a.selected_asset = file.path;
                    }
                });
            });
        }
        f.begin_scroll("vcs-diff");
        f.rebuilding(
            |a| format!("{}|{}", a.tools.version_control.diff_path, a.tools.version_control.diff.len()),
            |b, a| {
                if a.tools.version_control.diff_path.is_empty() {
                    b.note("Click a file to see its changes.");
                    return;
                }
                for line in a.tools.version_control.diff.split('\n').take(4000) {
                    let mut cls = "mono".to_string();
                    if line.starts_with('+') && !line.starts_with("+++") {
                        cls += " diff-add";
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        cls += " diff-del";
                    } else if line.starts_with("@@") {
                        cls += " diff-hunk";
                    }
                    b.text(line, &cls);
                }
            },
            "",
        );
        f.end();
        let msg = f.text_in(
            "",
            |a| a.tools.version_control.message.clone(),
            |a, v| a.tools.version_control.message = v,
            false,
        );
        msg.set_multiline(true);
        msg.input().set_placeholder("Commit message");
        msg.add_class("vcs-message");
        msg.add_class("unity-text-field--multiline");
        f.begin_row("");
        let can_act = move |a: &mut EditorApp| !busy(a) && !a.tools.version_control.selected.is_empty();
        let commit = f.btn(
            "Commit Selected",
            |a| {
                let root = a.db().project_root().to_path_buf();
                let list = vcs::with_meta_files(&root, &a.tools.version_control.selected);
                let m = a.tools.version_control.message.clone();
                a.vcs_run("Commit", move |p, r| p.commit(r, &list, &m), Vec::new());
                a.tools.version_control.message.clear();
                a.tools.version_control.selected.clear();
            },
            "",
        );
        f.enable_if(commit, move |a| can_act(a) && !a.tools.version_control.message.is_empty());
        let revert = f.btn(
            "Revert Selected",
            |a| {
                let sel = a.tools.version_control.selected.clone();
                a.vcs_request_revert(&sel);
            },
            "",
        );
        f.enable_if(revert, can_act);
        for (label, lock) in [("Lock", true), ("Unlock", false)] {
            let b = f.btn(
                label,
                move |a| {
                    let root = a.db().project_root().to_path_buf();
                    let list = vcs::with_meta_files(&root, &a.tools.version_control.selected);
                    a.vcs_run(label, move |p, r| p.lock(r, &list, lock), Vec::new());
                },
                "",
            );
            f.show_if(b, |a| a.tools.version_control.locks_supported);
            f.enable_if(b, can_act);
        }
        let need = f.note("Enter a commit message");
        f.show_if(need, |a| a.tools.version_control.message.is_empty() && !a.tools.version_control.selected.is_empty());
        f.end();
        f.end();

        // History.
        f.push(tabs.add_tab("History").el());
        f.on_sync(move |a| {
            let st = &a.tools.version_control;
            if tabs.selected_index() == 1
                && st.history.is_empty()
                && st.op.is_none()
                && st.is_repo
                && let Some(p) = a.vcs_active()
            {
                let root = a.db().project_root().to_path_buf();
                let path = a.tools.version_control.history_path.clone();
                a.tools.version_control.history = p.history(&root, &path, 200);
            }
        });
        f.begin_row("");
        f.dyn_text(
            |a| {
                let p = &a.tools.version_control.history_path;
                if p.is_empty() { "Whole project".into() } else { p.clone() }
            },
            "ed-cell",
        );
        let all = f.btn(
            "Show all",
            |a| {
                a.tools.version_control.history_path.clear();
                a.tools.version_control.history.clear();
            },
            "ed-mini",
        );
        f.show_if(all, |a| !a.tools.version_control.history_path.is_empty());
        f.end();
        f.begin_row("ed-table-header");
        f.text("Commit", "ed-cell").set_style("width", "80px");
        f.text("Date", "ed-cell").set_style("width", "95px");
        f.text("Author", "ed-cell").set_style("width", "130px");
        f.text("Message", "ed-cell ed-cell--grow");
        f.end();
        f.list(
            |a| a.tools.version_control.history.len() as i32,
            || {
                let row = VisualElement::new();
                row.add_class("ed-list-row");
                for w in [80, 95, 130] {
                    let l = row.add(Label::new(""));
                    l.add_class("ed-cell");
                    l.set_style("width", &format!("{w}px"));
                }
                let m = row.add(Label::new(""));
                m.add_class("ed-cell");
                m.add_class("ed-cell--grow");
                row.upcast()
            },
            |a, row: Element, i| {
                let Some(c) = a.tools.version_control.history.get(i as usize) else { return };
                row.child_at(0).set_text(&c.hash);
                row.child_at(1).set_text(&c.date);
                row.child_at(2).set_text(&c.author);
                row.child_at(3).set_text(&c.message);
            },
            "ed-list",
        );
        f.end();

        // Output.
        f.push(tabs.add_tab("Output").el());
        f.begin_scroll("");
        f.dyn_text(
            |a| {
                let o = &a.tools.version_control.output;
                if o.is_empty() { "(no operations yet)".into() } else { o.clone() }
            },
            "mono",
        );
        f.end();
        f.end();
        f.end();
    }

    // ------------------------------------------------------------------ Shortcuts

    /// The Shortcuts window's content: profiles, search, a row per command with its key (click to rebind).
    fn build_shortcuts_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let rows: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let rows = rows.clone();
            f.on_sync(move |a| {
                a.refresh_script_menus();
                a.shortcut_capture_tick();
                let needle = a.shortcuts.filter.to_lowercase();
                let mut out = Vec::new();
                let mut ids: Vec<(String, String)> =
                    a.shortcuts.commands.iter().map(|c| (c.id.clone(), c.context.clone())).collect();
                ids.extend(
                    a.script_menus
                        .iter()
                        .filter(|m| !m.path.starts_with("CONTEXT/"))
                        .map(|m| (format!("Menu/{}", m.path), "Global".to_string())),
                );
                for (id, ctx) in ids {
                    if a.shortcuts.conflicts_only && a.shortcut_conflicts(&id).is_empty() {
                        continue;
                    }
                    if !needle.is_empty()
                        && !id.to_lowercase().contains(&needle)
                        && !a.shortcut_binding(&id).to_text().to_lowercase().contains(&needle)
                    {
                        continue;
                    }
                    out.push((id, ctx));
                }
                *rows.borrow_mut() = out;
            });
        }

        f.begin_toolbar();
        f.text("Profile", "ed-cell");
        f.choice(
            "",
            |a| a.shortcut_profiles(),
            |a| a.shortcut_profiles().iter().position(|p| *p == a.shortcuts.profile).map_or(-1, |i| i as i32),
            |a, i| {
                let p = a.shortcut_profiles();
                if let Some(name) = p.get(i.max(0) as usize).filter(|_| i >= 0) {
                    a.load_shortcut_profile(name);
                    a.save_preferences();
                }
            },
        )
        .set_style("width", "200px");
        f.btn(
            "Duplicate",
            |a| {
                let profiles = a.shortcut_profiles();
                let base = a.shortcuts.profile.clone();
                let mut name = format!("{base} copy");
                let mut n = 2;
                while profiles.contains(&name) {
                    name = format!("{base} copy {n}");
                    n += 1;
                }
                a.shortcuts.profile = name;
                a.save_shortcut_profile();
                a.save_preferences();
            },
            "",
        );
        let editable = |a: &mut EditorApp| a.shortcuts.profile != "Default";
        let del = f.btn("Delete", |a| a.delete_shortcut_profile(), "");
        f.enable_if(del, editable);
        let reset = f.btn(
            "Reset All",
            |a| {
                a.shortcuts.overrides.clear();
                a.save_shortcut_profile();
            },
            "",
        );
        f.enable_if(reset, editable);
        let search = f.text_in("", |a| a.shortcuts.filter.clone(), |a, v| a.shortcuts.filter = v, true);
        search.input().set_placeholder("Search commands or keys");
        search.set_style("flex-grow", "1");
        f.bool_at("", |a| &mut a.shortcuts.conflicts_only).set_text("Only conflicts");
        f.end();

        f.begin_row("ed-table-header");
        f.text("Command", "ed-cell ed-cell--grow");
        f.text("Context", "ed-cell").set_style("width", "100px");
        f.text("Shortcut", "ed-cell").set_style("width", "178px");
        f.text("", "ed-cell").set_style("width", "60px");
        f.end();
        let q = f.queue();
        let (r1, r2, r3) = (rows.clone(), rows.clone(), rows.clone());
        f.list(
            move |_| r1.borrow().len() as i32,
            move || {
                let row = VisualElement::new();
                row.add_class("ed-list-row");
                let id = row.add(Label::new(""));
                id.add_class("ed-cell");
                id.add_class("ed-cell--grow");
                let ctx = row.add(Label::new(""));
                ctx.add_class("ed-cell");
                ctx.add_class("ed-cell--dim");
                ctx.set_style("width", "100px");
                let key: Owned<Button> = Button::new("");
                key.add_class("sc-key");
                let k = key.handle();
                {
                    let (rows, q) = (r2.clone(), q.clone());
                    k.set_clicked(move || {
                        let i = row_index(k.el());
                        let Some((id, _)) = rows.borrow().get(i.max(0) as usize).filter(|_| i >= 0).cloned() else {
                            return;
                        };
                        q.push(move |a: &mut EditorApp| {
                            a.shortcuts.capturing = true;
                            a.shortcuts.capture_id = id;
                        });
                    });
                }
                row.add(key);
                let reset: Owned<Button> = Button::new("Reset");
                reset.add_class("ed-mini");
                let rh = reset.handle();
                {
                    let (rows, q) = (r2.clone(), q.clone());
                    rh.set_clicked(move || {
                        let i = row_index(rh.el());
                        let Some((id, _)) = rows.borrow().get(i.max(0) as usize).filter(|_| i >= 0).cloned() else {
                            return;
                        };
                        q.push(move |a: &mut EditorApp| {
                            a.shortcuts.overrides.remove(&id);
                            a.save_shortcut_profile();
                        });
                    });
                }
                row.add(reset);
                row.upcast()
            },
            move |a, row: Element, i| {
                let Some((id, ctx)) = r3.borrow().get(i as usize).cloned() else { return };
                let key_text = a.shortcut_binding(&id).to_text();
                let conflicts = a.shortcut_conflicts(&id);
                let capturing = a.shortcuts.capturing && a.shortcuts.capture_id == id;
                row.child_at(0).set_text(&id);
                row.child_at(1).set_text(&ctx);
                let key = row.child_at(2);
                key.set_text(if capturing {
                    "Press a key..."
                } else if key_text.is_empty() {
                    "-"
                } else {
                    &key_text
                });
                key.enable_class("sc-key--conflict", !conflicts.is_empty());
                key.enable_class("sc-key--capturing", capturing);
                let tip = if conflicts.is_empty() {
                    String::new()
                } else {
                    let mut t = "Conflicts with:".to_string();
                    t.extend(conflicts.iter().map(|c| format!("\n  {c}")));
                    t
                };
                key.set_tooltip(&tip);
                row.child_at(3).set_enabled(a.shortcuts.overrides.contains_key(&id));
            },
            "ed-list",
        );
    }
}

pub fn build_package_manager_ui(app: &mut EditorApp, f: &mut Form<EditorApp>) {
    <EditorApp as DevToolsExt>::build_package_manager_ui(app, f);
}
pub fn build_test_runner_ui(app: &mut EditorApp, f: &mut Form<EditorApp>) {
    <EditorApp as DevToolsExt>::build_test_runner_ui(app, f);
}
pub fn build_version_control_ui(app: &mut EditorApp, f: &mut Form<EditorApp>) {
    <EditorApp as DevToolsExt>::build_version_control_ui(app, f);
}
pub fn build_shortcuts_ui(app: &mut EditorApp, f: &mut Form<EditorApp>) {
    <EditorApp as DevToolsExt>::build_shortcuts_ui(app, f);
}
