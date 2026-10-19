//! Results of the methods on the project's C# code (`scripts.compile`, `scripts.eval`, `cmd.list`, `cmd.run`,
//! `schema.script`), built from what the managed side answers. The editor runs these methods for a live call and for
//! a batch run (`zengine-editor --rpc`), so both answer the same.

use serde_json::{Map, json};
use zengine_core::Json;
use zengine_script::ScriptFieldInfo;

use crate::error::{CliError, CliResult, Diag, Kind, err};
use crate::report::Report;

fn severity(d: &Json) -> &str {
    d.get("severity").and_then(Json::as_str).unwrap_or("")
}

/// `scripts.compile`: `COMPILE_ERRORS` when the scripts do not compile, or with `strict` when they have warnings.
pub fn compile_report(platform: &str, ok: bool, diagnostics: Vec<Json>, strict: bool) -> CliResult<Report> {
    let errors = diagnostics.iter().filter(|d| severity(d) == "error").count();
    let warnings = diagnostics.len() - errors;
    let data = json!({
        "platform": platform,
        "ok": ok,
        "errors": errors,
        "warnings": warnings,
        "diagnostics": diagnostics,
    });
    let text = |d: &Json| {
        let s = |k: &str| d.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
        let n = |k: &str| d.get(k).and_then(Json::as_u64).unwrap_or(0);
        let place = if n("line") > 0 {
            format!("{}({},{})", s("file"), n("line"), n("col"))
        } else if !s("file").is_empty() {
            s("file")
        } else {
            s("assembly")
        };
        format!("{place}: {} {}: {}", s("severity"), s("id"), s("message"))
    };
    if !ok || (strict && warnings > 0) {
        let diags: Vec<Diag> = diagnostics.iter().map(Diag::from_json).collect();
        let message = if ok {
            format!("The scripts compile, but with {warnings} warning(s) (--strict)")
        } else {
            format!("The scripts do not compile ({errors} error(s), {warnings} warning(s))")
        };
        // Strict: the warnings are the errors of the envelope.
        let diags = if ok {
            diags
                .into_iter()
                .map(|mut d| {
                    d.severity = "error".into();
                    d
                })
                .collect()
        } else {
            diags
        };
        return Err(CliError::new(Kind::CompileErrors, message).with_data(data).with_diagnostics(diags).with_human(""));
    }
    let mut human = format!("Scripts compile ({platform})");
    if warnings > 0 {
        human += &format!(", {warnings} warning(s):");
        for d in &diagnostics {
            human += &format!("\n{}", text(d));
        }
    }
    Ok(Report::new(data).human(human))
}

/// A managed reply `{"ok": false, "kind", "error", "exception"?, "diagnostics"?}` as an error.
fn managed_error(reply: &Json, what: &str) -> CliError {
    if !reply.is_object() {
        return CliError::new(Kind::Internal, format!("{what}: no answer from the script runtime"));
    }
    let kind = reply.get("kind").and_then(Json::as_str).map(Kind::from_token).unwrap_or(Kind::Internal);
    let message = reply.get("error").and_then(Json::as_str).unwrap_or("failed").to_owned();
    let mut data = Map::new();
    if let Some(x) = reply.get("exception") {
        data.insert("exception".into(), x.clone());
    }
    let mut e = CliError::new(kind, message);
    if let Some(ds) = reply.get("diagnostics").and_then(Json::as_array) {
        data.insert("diagnostics".into(), Json::Array(ds.clone()));
        // The diagnostics are the human output.
        e = e.with_diagnostics(ds.iter().map(Diag::from_json).collect()).with_human("");
    }
    if !data.is_empty() {
        e = e.with_data(Json::Object(data));
    }
    e
}

/// `scripts.eval`.
pub fn eval_report(reply: &Json) -> CliResult<Report> {
    if reply.get("ok").and_then(Json::as_bool) != Some(true) {
        return Err(managed_error(reply, "eval"));
    }
    let result = reply.get("result").cloned().unwrap_or(Json::Null);
    let human = match &result {
        Json::String(s) => s.clone(),
        Json::Null => "null".into(),
        Json::Object(_) | Json::Array(_) => serde_json::to_string_pretty(&result).unwrap_or_default(),
        other => other.to_string(),
    };
    let warnings = reply
        .get("warnings")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|w| w.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    Ok(Report::new(json!({
        "result": result,
        "type": reply.get("type").cloned().unwrap_or(Json::Null),
        "text": reply.get("text").cloned().unwrap_or(Json::Null),
    }))
    .human(human)
    .warnings(warnings))
}

/// `cmd.list`.
pub fn cmd_list_report(reply: &Json) -> CliResult<Report> {
    let Some(commands) = reply.get("commands").and_then(Json::as_array) else {
        return Err(managed_error(reply, "cmd list"));
    };
    let mut human = String::new();
    for c in commands {
        let s = |k: &str| c.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
        let args: Vec<String> = c
            .get("args")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .map(|a| {
                let n = a.get("name").and_then(Json::as_str).unwrap_or("");
                let ty = a.pointer("/schema/csharpType").and_then(Json::as_str).unwrap_or("");
                if a.get("required").and_then(Json::as_bool) == Some(false) {
                    format!("[{n}: {ty}]")
                } else {
                    format!("{n}: {ty}")
                }
            })
            .collect();
        human += &format!("{}({})", s("name"), args.join(", "));
        if !s("description").is_empty() {
            human += &format!("  {}", s("description"));
        }
        human.push('\n');
    }
    if commands.is_empty() {
        human = "No [CliCommand] methods in the project's editor code".into();
    }
    let problems: Vec<String> = reply
        .get("problems")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|w| w.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    Ok(Report::new(json!({"commands": commands})).human(human.trim_end()).warnings(problems))
}

/// `cmd.run`.
pub fn cmd_run_report(reply: &Json) -> CliResult<Report> {
    if reply.get("ok").and_then(Json::as_bool) != Some(true) {
        return Err(managed_error(reply, "cmd run"));
    }
    let result = reply.get("result").cloned().unwrap_or(Json::Null);
    let human = match &result {
        Json::String(s) => s.clone(),
        Json::Null => format!("{} finished", reply.get("name").and_then(Json::as_str).unwrap_or("")),
        Json::Object(_) | Json::Array(_) => serde_json::to_string_pretty(&result).unwrap_or_default(),
        other => other.to_string(),
    };
    Ok(Report::new(json!({
        "name": reply.get("name").cloned().unwrap_or(Json::Null),
        "method": reply.get("method").cloned().unwrap_or(Json::Null),
        "result": result,
    }))
    .human(human))
}

/// The JSON Schema of one serialized field of a C# script.
pub fn field_schema(f: &ScriptFieldInfo) -> Json {
    let mut s = Map::new();
    let num_array =
        |n: usize, min: usize| json!({"type": "array", "items": {"type": "number"}, "minItems": min, "maxItems": n});
    match f.ty.as_str() {
        "int" => {
            s.insert("type".into(), json!("integer"));
        }
        "float" => {
            s.insert("type".into(), json!("number"));
        }
        "bool" => {
            s.insert("type".into(), json!("boolean"));
        }
        "string" => {
            s.insert("type".into(), json!("string"));
        }
        "Vector2" => s = num_array(2, 2).as_object().cloned().unwrap_or_default(),
        "Vector3" => s = num_array(3, 3).as_object().cloned().unwrap_or_default(),
        "Vector4" => s = num_array(4, 4).as_object().cloned().unwrap_or_default(),
        "Color" => s = num_array(4, 3).as_object().cloned().unwrap_or_default(),
        "enum" => {
            s.insert("enum".into(), json!(f.enum_names));
        }
        "ref" => {
            s.insert(
                "description".into(),
                json!(format!("Reference to a {} in the scene: {{\"$ref\": id}}", f.ref_type)),
            );
            s.insert(
                "oneOf".into(),
                json!([{"type": "null"}, {"type": "object", "properties": {"$ref": {"type": "integer"}}}]),
            );
            s.insert("x-refType".into(), json!(f.ref_type));
        }
        "asset" => {
            s.insert("type".into(), json!(["string", "null"]));
            s.insert("description".into(), json!(format!("GUID of a {} asset (or an Assets/... path)", f.asset_type)));
            s.insert("x-assetType".into(), json!(f.asset_type));
            if !f.asset_class.is_empty() {
                s.insert("x-assetClass".into(), json!(f.asset_class));
            }
        }
        "list" => {
            s.insert("type".into(), json!("array"));
            if let Some(e) = f.element.first() {
                s.insert("items".into(), field_schema(e));
            }
        }
        "struct" => {
            s.insert("type".into(), json!("object"));
            let props: Map<String, Json> = f.fields.iter().map(|x| (x.name.clone(), field_schema(x))).collect();
            s.insert("properties".into(), Json::Object(props));
        }
        _ => {}
    }
    s.insert("x-fieldType".into(), json!(f.ty));
    if !f.value.is_null() && f.ty != "ref" {
        s.insert("default".into(), f.value.clone());
    }
    if f.has_range {
        s.insert("minimum".into(), json!(f.range_min));
        s.insert("maximum".into(), json!(f.range_max));
    } else if f.has_min {
        s.insert("minimum".into(), json!(f.min_value));
    }
    if !f.tooltip.is_empty() {
        s.insert("description".into(), json!(f.tooltip));
    }
    if !f.header.is_empty() {
        s.insert("x-header".into(), json!(f.header));
    }
    Json::Object(s)
}

/// The full name of a script class of `known`: the full name, or a short name only one class has.
pub fn resolve_script_class(class: &str, known: &[String]) -> CliResult<String> {
    if known.iter().any(|k| k == class) {
        return Ok(class.to_owned());
    }
    let short: Vec<&String> = known.iter().filter(|k| k.rsplit(['.', '+']).next() == Some(class)).collect();
    if short.len() == 1 {
        return Ok(short[0].clone());
    }
    let list = if known.is_empty() { "the loaded code has none".to_owned() } else { known.join(", ") };
    err(Kind::NotFound, format!("No script class '{class}' (MonoBehaviour and ScriptableObject classes: {list})"))
}

/// `schema.script`: the serialized fields of a script class as a JSON Schema (the `props` of its Script component).
pub fn script_schema(class: &str, fields: &[ScriptFieldInfo]) -> CliResult<Report> {
    let props: Map<String, Json> = fields.iter().map(|f| (f.name.clone(), field_schema(f))).collect();
    let mut human = format!("{class}\n");
    for f in fields {
        human += &format!("  {:<24} {:<10} = {}\n", f.name, f.ty, f.value);
    }
    let schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": class,
        "type": "object",
        "properties": props,
    });
    Ok(Report::new(json!({"class": class, "fields": fields.len(), "schema": schema})).human(human))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diag(sev: &str, line: u64) -> Json {
        json!({"file": "Assets/A.cs", "line": line, "col": 2, "severity": sev, "id": "CS0001", "message": "m", "assembly": "Assembly-CSharp"})
    }

    #[test]
    fn compile_results() {
        let r = compile_report("editor", true, vec![], false).unwrap();
        assert_eq!(r.data["errors"], 0);
        let w = compile_report("editor", true, vec![diag("warning", 3)], false).unwrap();
        assert_eq!(w.data["warnings"], 1);
        let strict = compile_report("editor", true, vec![diag("warning", 3)], true).unwrap_err();
        assert_eq!(strict.kind, Kind::CompileErrors);
        assert_eq!(strict.errors_json().as_array().unwrap().len(), 2);
        let e = compile_report("editor", false, vec![diag("error", 1), diag("warning", 3)], false).unwrap_err();
        assert_eq!(e.kind, Kind::CompileErrors);
        assert_eq!(e.diagnostics.len(), 2);
        assert_eq!(e.data.unwrap()["errors"], 1);
    }

    #[test]
    fn managed_replies() {
        let ok = eval_report(&json!({"ok": true, "result": 3, "type": "int", "text": "3"})).unwrap();
        assert_eq!(ok.data["result"], 3);
        assert_eq!(ok.human.as_deref(), Some("3"));
        let e = eval_report(&json!({"ok": false, "kind": "COMPILE_ERRORS", "error": "x",
            "diagnostics": [{"file": "eval", "line": 1, "col": 3, "severity": "error", "id": "CS0103", "message": "m"}]}))
        .unwrap_err();
        assert_eq!(e.kind, Kind::CompileErrors);
        assert_eq!(e.diagnostics[0].file, "eval");
        assert_eq!(
            cmd_run_report(&json!({"ok": false, "kind": "USAGE", "error": "bad"})).unwrap_err().kind,
            Kind::Usage
        );
        assert_eq!(cmd_run_report(&Json::Null).unwrap_err().kind, Kind::Internal);
        let l = cmd_list_report(&json!({"commands": [{"name": "a.b", "args": [{"name": "n", "required": false,
            "schema": {"csharpType": "int"}}]}], "problems": ["p"]}))
        .unwrap();
        assert_eq!(l.human.as_deref(), Some("a.b([n: int])"));
        assert_eq!(l.warnings, vec!["p".to_string()]);
    }

    #[test]
    fn schemas() {
        let f = ScriptFieldInfo {
            name: "speed".into(),
            ty: "float".into(),
            value: json!(2.5),
            has_range: true,
            range_min: 0.0,
            range_max: 10.0,
            ..Default::default()
        };
        let r = script_schema("Game.Mover", std::slice::from_ref(&f)).unwrap();
        assert_eq!(r.data["schema"]["properties"]["speed"]["type"], "number");
        assert_eq!(r.data["schema"]["properties"]["speed"]["maximum"], 10.0);
        let known = ["Game.Mover".to_string(), "Other.Mover2".to_string()];
        assert_eq!(resolve_script_class("Mover", &known).unwrap(), "Game.Mover");
        assert_eq!(resolve_script_class("Nope", &known).unwrap_err().kind, Kind::NotFound);
    }
}
