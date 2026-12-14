use std::fmt::Write as _;

use serde_json::{Map, Value};
use serde_path_to_error::{Path, Segment};

/// A node in a generated command schema. This walks the wire shape for
/// normalization, diagnostics and redaction. Serde remains the typed decoder.
#[derive(Clone, Copy)]
pub(super) struct WireSchema<'a> {
    root: &'a Map<String, Value>,
    node: Option<&'a Value>,
}

impl<'a> WireSchema<'a> {
    pub fn new(root: &'a Map<String, Value>) -> Self {
        Self { root, node: None }
    }

    fn at(self, node: &'a Value) -> Self {
        Self {
            node: Some(node),
            ..self
        }
    }

    fn get(self, key: &str) -> &'a Value {
        match self.node {
            Some(node) => &node[key],
            None => self.root.get(key).unwrap_or(&Value::Null),
        }
    }

    fn resolve(self) -> Self {
        let Some(reference) = self.get("$ref").as_str() else {
            return self;
        };
        let name = reference
            .strip_prefix("#/$defs/")
            .expect("local schema reference");
        self.at(&self.root["$defs"][name]).resolve()
    }

    pub fn select(self, value: &Value) -> Self {
        let schema = self.resolve();
        if let Some(variants) = schema.get("oneOf").as_array() {
            if let Some(variant) = variants.iter().find(|variant| {
                let tag = &variant["properties"]["type"]["const"];
                schema.at(variant).is_discriminant(value)
                    || (!tag.is_null() && tag == &value["type"])
            }) {
                return schema.at(variant).select(value);
            }
        }
        if let Some(variants) = schema.get("anyOf").as_array() {
            if let Some(branch) = variants
                .iter()
                .map(|branch| schema.at(branch).select(value))
                .find(|branch| {
                    branch.matches(value) || (value.is_number() && branch.has_type("integer"))
                })
            {
                return branch;
            }
        }
        schema
    }

    fn has_type(self, name: &str) -> bool {
        let types = self.get("type");
        types == name
            || types
                .as_array()
                .is_some_and(|types| types.iter().any(|ty| ty == name))
    }

    fn matches(self, value: &Value) -> bool {
        let ty = match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) if self.has_type("integer") => "integer",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        (self.get("type").is_null() || self.has_type(ty))
            && (!self.has_type("integer") || !value.is_number() || value.is_i64() || value.is_u64())
            && (self.get("const").is_null() || self.get("const") == value)
            && self
                .get("enum")
                .as_array()
                .map_or(true, |values| values.contains(value))
    }

    fn property(self, key: &str) -> Option<Self> {
        self.get("properties").get(key).map(|child| self.at(child))
    }

    pub fn field(self, key: &str) -> Self {
        self.property(key)
            .unwrap_or_else(|| self.at(self.get("additionalProperties")))
    }

    fn item(self, index: usize) -> Self {
        self.at(self
            .get("prefixItems")
            .get(index)
            .unwrap_or_else(|| self.get("items")))
    }

    pub fn element(self) -> Self {
        self.at(self.get("items"))
    }

    pub fn is_discriminant(self, value: &Value) -> bool {
        value.is_string()
            && (self.get("const") == value
                || self
                    .get("enum")
                    .as_array()
                    .is_some_and(|values| values.contains(value)))
    }

    pub fn normalize_integers(self, value: &mut Value) {
        let schema = self.select(value);
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if let Some(child) = schema.property(key) {
                        child.normalize_integers(value);
                    }
                }
            }
            Value::Array(values) => {
                for (index, value) in values.iter_mut().enumerate() {
                    schema.item(index).normalize_integers(value);
                }
            }
            Value::Number(number) if schema.has_type("integer") && number.is_f64() => {
                let n = number.as_f64().expect("floating-point number");
                if n.fract() == 0.0 {
                    // The upper integer bounds round up as floats. Compare with
                    // exclusive bounds before casting so values never saturate.
                    if (0.0..(u64::MAX as f64)).contains(&n) {
                        *number = (n as u64).into();
                    } else if ((i64::MIN as f64)..0.0).contains(&n) {
                        *number = (n as i64).into();
                    }
                }
            }
            _ => {}
        }
    }

    pub fn decode_path(self, value: &Value, path: &Path) -> String {
        let mut field = String::new();
        let mut schema = self.select(value);
        let mut value = value;
        for segment in path {
            match segment {
                Segment::Map { key } => {
                    let Some(child) = schema.property(key) else {
                        break;
                    };
                    let Some(entry) = value.get(key) else { break };
                    push_field(&mut field, key);
                    schema = child.select(entry);
                    value = entry;
                }
                Segment::Seq { index } => {
                    let Some(entry) = value.get(*index) else {
                        break;
                    };
                    write!(&mut field, "[{index}]").expect("write to string");
                    schema = schema.item(*index).select(entry);
                    value = entry;
                }
                _ => break,
            }
        }
        // Internally tagged enums are buffered by Serde. When the tracker
        // stops at the enum, inspect only fields declared in the selected variant.
        schema.bad_child(value, &mut field);
        if field.is_empty() {
            field.push('$');
        }
        field
    }

    fn bad_child(self, value: &Value, field: &mut String) -> bool {
        if !self.matches(value) {
            return true;
        }
        if value.is_object()
            && self.get("oneOf").as_array().is_some_and(|variants| {
                variants
                    .iter()
                    .all(|variant| variant["properties"]["type"]["const"].is_string())
            })
        {
            // A known tagged variant would already have been selected.
            push_field(field, "type");
            return true;
        }
        if let Some(properties) = self
            .get("properties")
            .as_object()
            .filter(|_| value.is_object())
        {
            for (name, child) in properties {
                let mark = field.len();
                push_field(field, name);
                match value.get(name) {
                    Some(entry) if self.at(child).select(entry).bad_child(entry, field) => {
                        return true
                    }
                    None if self
                        .get("required")
                        .as_array()
                        .is_some_and(|fields| fields.iter().any(|required| required == name)) =>
                    {
                        return true
                    }
                    _ => field.truncate(mark),
                }
            }
        }
        if let Some(entries) = value.as_array() {
            for (index, entry) in entries.iter().enumerate() {
                let mark = field.len();
                write!(field, "[{index}]").expect("write to string");
                if self.item(index).select(entry).bad_child(entry, field) {
                    return true;
                }
                field.truncate(mark);
            }
        }
        false
    }
}

fn push_field(path: &mut String, field: &str) {
    if !path.is_empty() {
        path.push('.');
    }
    path.push_str(field);
}
