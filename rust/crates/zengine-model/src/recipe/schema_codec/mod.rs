use schemars::transform::Transform;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::{Map, Value, json};

mod authoring;
mod edit;
mod pipeline;

#[inline(never)]
pub(super) fn recipe_step_schema(generator: &mut SchemaGenerator) -> Schema {
    let mut one_of = Vec::with_capacity(126);
    authoring::push_authoring(generator, &mut one_of);
    edit::push_edit(generator, &mut one_of);
    pipeline::push_pipeline(generator, &mut one_of);
    json_schema!({ "oneOf": one_of })
}

fn transform_immediate_subschemas<T: Transform + ?Sized>(t: &mut T, schema: &mut Schema) {
    for (key, value) in schema.as_object_mut().into_iter().flatten() {
        match key.as_str() {
            "if" | "then" | "else" => {
                if let Ok(subschema) = value.try_into() {
                    t.transform(subschema);
                }
            }
            "allOf" | "anyOf" | "oneOf" => {
                if let Some(array) = value.as_array_mut() {
                    for value in array {
                        if let Ok(subschema) = value.try_into() {
                            t.transform(subschema);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct AllowUnknownProperties {
    did_modify: bool,
}

impl Transform for AllowUnknownProperties {
    fn transform(&mut self, schema: &mut Schema) {
        if schema.get("additionalProperties").and_then(Value::as_bool) == Some(false) {
            schema.remove("additionalProperties");
            self.did_modify = true;
        }
        if schema.get("unevaluatedProperties").and_then(Value::as_bool) == Some(false) {
            schema.remove("unevaluatedProperties");
            self.did_modify = true;
        }
        transform_immediate_subschemas(self, schema);
    }
}

#[inline(never)]
fn apply_internal_tag(schema: &mut Schema, variant: &str) {
    let obj = schema.ensure_object();
    obj.insert("type".to_owned(), Value::String("object".to_owned()));

    if let Some(properties) = obj.entry("properties").or_insert_with(|| Value::Object(Map::new())).as_object_mut() {
        let fields = std::mem::take(properties);
        properties.insert("op".to_owned(), json!({ "type": "string", "const": variant }));
        properties.extend(fields.into_iter().filter(|(key, _)| key != "op"));
    }

    if let Some(required) = obj.entry("required").or_insert_with(|| Value::Array(Vec::new())).as_array_mut() {
        required.insert(0, Value::String("op".to_owned()));
    }
}

#[inline(never)]
fn push_tagged_newtype<T: ?Sized + JsonSchema>(generator: &mut SchemaGenerator, out: &mut Vec<Value>, variant: &str) {
    let mut schema = T::json_schema(generator);
    let mut transform = AllowUnknownProperties::default();
    transform_immediate_subschemas(&mut transform, &mut schema);

    let inline = T::inline_schema()
        || generator.settings().inline_subschemas
        || schema.get("type").and_then(Value::as_str) == Some("null")
        || schema.get("additionalProperties").and_then(Value::as_bool) == Some(false)
        || schema.get("unevaluatedProperties").and_then(Value::as_bool) == Some(false)
        || transform.did_modify;

    let mut tagged = if inline { schema } else { generator.subschema_for::<T>() };
    apply_internal_tag(&mut tagged, variant);
    out.push(tagged.into());
}

#[inline(never)]
fn push_tagged_inline<T: ?Sized + JsonSchema>(generator: &mut SchemaGenerator, out: &mut Vec<Value>, variant: &str) {
    let mut tagged = T::json_schema(generator);
    apply_internal_tag(&mut tagged, variant);
    out.push(tagged.into());
}
