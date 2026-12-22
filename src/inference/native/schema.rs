//! Moonshot's service checks the schemas of tools against a stricter JSON Schema of its
//! own, and refuses every request that offers a tool it finds fault with. The tools of MCP
//! servers often leave out what it insists on, which other services do without.
use serde_json::{Map, Value, json};

/// Adds to the schema of a tool's parameters what Moonshot's service insists on: a `type`
/// for every field, given in the shapes of an `anyOf` rather than beside them, and one
/// schema for all the items of a list, also where each place has its own.
pub(super) fn complete(schema: &mut Value) {
    if let Value::Object(schema) = schema {
        within(schema);
    }
}

fn within(schema: &mut Map<String, Value>) {
    for key in ["properties", "patternProperties", "$defs", "definitions"] {
        if let Some(Value::Object(named)) = schema.get_mut(key) {
            named.values_mut().for_each(field);
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(Value::Array(shapes)) = schema.get_mut(key) {
            shapes.iter_mut().for_each(field);
        }
    }
    for key in ["items", "additionalProperties"] {
        if let Some(schema) = schema.get_mut(key) {
            field(schema);
        }
    }
}

/// Whether a schema says what it takes by way of other schemas, and needs no type.
fn refers(schema: &Map<String, Value>) -> bool {
    ["anyOf", "oneOf", "allOf", "not", "if", "$ref"]
        .iter()
        .any(|key| schema.contains_key(*key))
}

fn field(schema: &mut Value) {
    let Value::Object(schema) = schema else {
        return;
    };
    if let Some(items) = items_of_places(schema) {
        schema.insert("items".into(), items);
    }
    if schema.contains_key("anyOf")
        && let Some(kind) = schema.remove("type")
        && let Some(Value::Array(shapes)) = schema.get_mut("anyOf")
    {
        for shape in shapes.iter_mut().filter_map(Value::as_object_mut) {
            if !refers(shape) {
                shape.entry("type").or_insert_with(|| kind.clone());
            }
        }
    }
    if !schema.contains_key("type") && !refers(schema) {
        let kind = kind(schema);
        schema.insert("type".into(), json!(kind));
    }
    within(schema);
}

/// What any item may be of a list that says it for each place, in either of the ways JSON
/// Schema has had for that.
fn items_of_places(schema: &mut Map<String, Value>) -> Option<Value> {
    if !["prefixItems", "items"]
        .iter()
        .any(|key| schema.get(*key).is_some_and(Value::is_array))
    {
        return None;
    }
    let mut shapes = Vec::new();
    for key in ["prefixItems", "items"] {
        let places = match schema.remove(key) {
            Some(Value::Array(places)) => places,
            // What follows the places.
            Some(rest @ Value::Object(_)) => vec![rest],
            _ => Vec::new(),
        };
        for place in places {
            if !shapes.contains(&place) {
                shapes.push(place);
            }
        }
    }
    Some(match shapes.len() {
        0 | 1 => shapes.pop().unwrap_or_else(|| json!({})),
        _ => json!({ "anyOf": shapes }),
    })
}

/// The type of a field that says none: that of the values it lists, or the one its other
/// words are about. Text where nothing tells, as Moonshot's own client has it.
fn kind(schema: &Map<String, Value>) -> &'static str {
    const WORDS: [(&str, &[&str]); 4] = [
        (
            "object",
            &[
                "properties",
                "additionalProperties",
                "patternProperties",
                "propertyNames",
                "required",
                "minProperties",
                "maxProperties",
            ],
        ),
        (
            "array",
            &["items", "minItems", "maxItems", "uniqueItems", "contains"],
        ),
        ("string", &["minLength", "maxLength", "pattern", "format"]),
        (
            "number",
            &[
                "minimum",
                "maximum",
                "multipleOf",
                "exclusiveMinimum",
                "exclusiveMaximum",
            ],
        ),
    ];
    let listed = match (schema.get("enum"), schema.get("const")) {
        (Some(Value::Array(values)), _) => values.as_slice(),
        (_, Some(value)) => std::slice::from_ref(value),
        _ => &[],
    };
    let mut kinds = listed.iter().map(kind_of);
    if let Some(first) = kinds.next() {
        return kinds.fold(first, |kind, other| match (kind, other) {
            _ if kind == other => kind,
            ("integer" | "number", "integer" | "number") => "number",
            _ => "string",
        });
    }
    let word = WORDS
        .iter()
        .find(|(_, words)| words.iter().any(|word| schema.contains_key(*word)));
    if let Some((kind, _)) = word {
        return kind;
    }
    match schema.get("default").map(kind_of) {
        // A whole number given for a start says nothing against a fraction.
        Some("integer") => "number",
        Some("null") | None => "string",
        Some(kind) => kind,
    }
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_of_a_tool_says_its_type() {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "mode": {"enum": ["smart", "full"]},
                "kind": {"const": true},
                "level": {"enum": [1, 2.5]},
                "mixed": {"enum": ["a", 1, null]},
                "note": {"description": "Anything."},
                "limit": {"default": 20},
                "nothing": {"default": null},
                "size": {"minimum": 0},
                "filter": {"properties": {"type": {"description": "A tag."}}},
                "labels": {"additionalProperties": {}},
                "list": {"type": "array", "items": {}},
                "pair": {"type": "array", "items": [{"type": "string"}, {"minimum": 1}]},
                "point": {"prefixItems": [{"type": "number"}, {"type": "number"}], "items": false},
                "empty": {"type": "array", "items": []},
                "either": {"type": "string", "anyOf": [{"enum": ["a"]}, {"type": "null"}]},
                "shape": {"$ref": "#/$defs/Shape"},
                "perhaps": {"type": "object", "anyOf": [{"$ref": "#/$defs/Shape"}, {"required": ["a"]}]},
                "free": true,
                "plain": {"type": ["string", "null"], "default": {"items": []}}
            },
            "required": ["mode"],
            "$defs": {"Shape": {"properties": {"width": {"type": "number"}}}}
        });
        complete(&mut schema);
        assert_eq!(
            schema,
            json!({
                "type": "object",
                "properties": {
                    "mode": {"type": "string", "enum": ["smart", "full"]},
                    "kind": {"type": "boolean", "const": true},
                    "level": {"type": "number", "enum": [1, 2.5]},
                    "mixed": {"type": "string", "enum": ["a", 1, null]},
                    "note": {"type": "string", "description": "Anything."},
                    "limit": {"type": "number", "default": 20},
                    "nothing": {"type": "string", "default": null},
                    "size": {"type": "number", "minimum": 0},
                    "filter": {
                        "type": "object",
                        "properties": {"type": {"type": "string", "description": "A tag."}}
                    },
                    "labels": {"type": "object", "additionalProperties": {"type": "string"}},
                    "list": {"type": "array", "items": {"type": "string"}},
                    "pair": {
                        "type": "array",
                        "items": {"anyOf": [{"type": "string"}, {"type": "number", "minimum": 1}]}
                    },
                    "point": {"type": "array", "items": {"type": "number"}},
                    "empty": {"type": "array", "items": {"type": "string"}},
                    "either": {"anyOf": [{"type": "string", "enum": ["a"]}, {"type": "null"}]},
                    "shape": {"$ref": "#/$defs/Shape"},
                    "perhaps": {
                        "anyOf": [{"$ref": "#/$defs/Shape"}, {"type": "object", "required": ["a"]}]
                    },
                    "free": true,
                    "plain": {"type": ["string", "null"], "default": {"items": []}}
                },
                "required": ["mode"],
                "$defs": {
                    "Shape": {"type": "object", "properties": {"width": {"type": "number"}}}
                }
            })
        );
        // Done again, it changes nothing.
        let once = schema.clone();
        complete(&mut schema);
        assert_eq!(schema, once);
    }
}
