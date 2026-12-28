//! Checks MCP tool arguments against the tool's declared schema and reads typed values out of the
//! JSON object. An unknown argument is refused with the closest valid names.

use crate::mcp::schemas::{is_alias, validation_definitions};
use fes2_model::param_bounds::{rank_suggestions, unknown_argument_error};
use fes2_model::{ErrorCode, FesError, WhereClause};
use serde_json::{Map, Value};

pub(crate) type Obj = Map<String, Value>;

pub(crate) fn validate_mcp_args_against_schema(name: &str, obj: &Obj) -> Result<(), FesError> {
    let defs = validation_definitions();
    let Some(tool) = defs
        .iter()
        .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
    else {
        let tool_names: Vec<&str> = defs
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        let (best, ranked) = rank_suggestions(name, &tool_names);
        let msg = match best {
            Some(ref closest) => format!("unknown MCP tool '{name}'; did you mean '{closest}'?"),
            None => format!("unknown MCP tool '{name}'"),
        };
        return Err(FesError::new(ErrorCode::InvalidArgument, msg).with_did_you_mean(ranked));
    };
    let Some(props) = tool
        .get("inputSchema")
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    let allowed: Vec<&str> = props
        .iter()
        .filter(|(_, schema)| !is_alias(schema))
        .map(|(k, _)| k.as_str())
        .collect();
    for (key, val) in obj {
        let Some(prop_schema) = props.get(key) else {
            return Err(unknown_argument_error(key, &allowed));
        };
        if val.is_null() {
            continue;
        }
        validate_mcp_prop_value(key, val, prop_schema)?;
    }
    Ok(())
}

fn validate_mcp_prop_value(key: &str, val: &Value, prop_schema: &Value) -> Result<(), FesError> {
    let Some(expected_ty) = prop_schema.get("type").and_then(Value::as_str) else {
        return Ok(());
    };
    match expected_ty {
        "boolean" if !val.is_boolean() => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "argument '{key}' must be a JSON boolean (true or false), not coerced from {val}"
            ),
        )),
        "integer" => validate_int_prop(key, val, prop_schema),
        "string" if !val.is_string() => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a string"),
        )),
        "array" => validate_array_prop(key, val, prop_schema),
        "object" => validate_object_prop(key, val, prop_schema),
        _ => Ok(()),
    }
}

fn validate_int_prop(key: &str, val: &Value, prop_schema: &Value) -> Result<(), FesError> {
    let Some(n) = val.as_u64() else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a non-negative integer"),
        ));
    };
    if let Some(min) = prop_schema.get("minimum").and_then(Value::as_u64) {
        if n < min {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' must be >= {min}"),
            ));
        }
    }
    if let Some(max) = prop_schema.get("maximum").and_then(Value::as_u64) {
        if n > max {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' ({n}) exceeds maximum {max}"),
            ));
        }
    }
    Ok(())
}

fn validate_array_prop(key: &str, val: &Value, prop_schema: &Value) -> Result<(), FesError> {
    let Some(items) = val.as_array() else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be an array"),
        ));
    };
    if let Some(min_items) = prop_schema.get("minItems").and_then(Value::as_u64) {
        if (items.len() as u64) < min_items {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' must contain at least {min_items} item(s)"),
            ));
        }
    }
    if let Some(item_schema) = prop_schema.get("items") {
        for (idx, item) in items.iter().enumerate() {
            validate_mcp_prop_value(&format!("{key}[{idx}]"), item, item_schema)?;
        }
    }
    Ok(())
}

fn validate_object_prop(key: &str, val: &Value, prop_schema: &Value) -> Result<(), FesError> {
    let Some(map) = val.as_object() else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a JSON object"),
        ));
    };
    if let Some(sub_props) = prop_schema.get("properties").and_then(Value::as_object) {
        if prop_schema
            .get("additionalProperties")
            .and_then(Value::as_bool)
            == Some(false)
        {
            let allowed: Vec<&str> = sub_props.keys().map(String::as_str).collect();
            for sub_key in map.keys() {
                if !sub_props.contains_key(sub_key) {
                    return Err(unknown_argument_error(sub_key, &allowed));
                }
            }
        }
        for (sub_key, sub_val) in map {
            if let Some(sub_schema) = sub_props.get(sub_key) {
                if !sub_val.is_null() {
                    validate_mcp_prop_value(&format!("{key}.{sub_key}"), sub_val, sub_schema)?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn reject_unknown(obj: &Obj, allowed: &[&str]) -> Result<(), FesError> {
    for key in obj.keys() {
        if !allowed.iter().any(|a| a == key) {
            return Err(unknown_argument_error(key, allowed));
        }
    }
    Ok(())
}

/// Rejects any non-null parameter not permitted for a specific sub-action or mode,
/// returning `INVALID_ARGUMENT` with ranked `did_you_mean` suggestions for that action.
pub(crate) fn reject_unknown_for_action(
    obj: &Obj,
    tool: &str,
    action: &str,
    allowed: &[&str],
) -> Result<(), FesError> {
    for (key, val) in obj {
        if val.is_null() {
            continue;
        }
        if !allowed.iter().any(|a| a == key) {
            let (best, ranked) = rank_suggestions(key, allowed);
            let msg = match best {
                Some(ref closest) => format!(
                    "argument '{key}' is not valid for {tool} action '{action}'; did you mean '{closest}'?"
                ),
                None => format!("argument '{key}' is not valid for {tool} action '{action}'"),
            };
            return Err(FesError::new(ErrorCode::InvalidArgument, msg).with_did_you_mean(ranked));
        }
    }
    Ok(())
}

pub(crate) fn merge_single_and_list(
    obj: &Obj,
    single_key: &str,
    list_key: &str,
) -> Result<(Option<String>, Vec<String>), FesError> {
    let single = opt_str(obj, single_key)?;
    let mut list = opt_str_list(obj, list_key)?;
    if let Some(s) = &single {
        if !list.iter().any(|x| x == s) {
            list.push(s.clone());
        }
    }
    let resolved = single.or_else(|| (list.len() == 1).then(|| list[0].clone()));
    Ok((resolved, list))
}

pub(crate) fn req_str(obj: &Obj, key: &str) -> Result<String, FesError> {
    opt_str(obj, key)?.ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("missing required string argument '{key}'"),
        )
    })
}

pub(crate) fn opt_str(obj: &Obj, key: &str) -> Result<Option<String>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a string"),
        )),
    }
}

pub(crate) fn opt_bool(obj: &Obj, key: &str) -> Result<Option<bool>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a boolean"),
        )),
    }
}

pub(crate) fn opt_u64(obj: &Obj, key: &str) -> Result<Option<u64>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_u64().map(Some).ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' must be a non-negative integer"),
            )
        }),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be an integer"),
        )),
    }
}

pub(crate) fn opt_f64(obj: &Obj, key: &str) -> Result<Option<f64>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_f64().map(Some).ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' must be a finite number"),
            )
        }),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a number"),
        )),
    }
}

pub(crate) fn opt_usize(obj: &Obj, key: &str) -> Result<Option<usize>, FesError> {
    opt_u64(obj, key)?
        .map(|v| {
            usize::try_from(v).map_err(|_| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("argument '{key}' overflows usize"),
                )
            })
        })
        .transpose()
}

pub(crate) fn opt_str_list(obj: &Obj, key: &str) -> Result<Vec<String>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|v| {
                v.as_str().map(str::to_owned).ok_or_else(|| {
                    FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("array '{key}' elements must be strings"),
                    )
                })
            })
            .collect(),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be an array of strings"),
        )),
    }
}

pub(crate) fn parse_mcp_where_clauses(obj: &Obj) -> Result<Vec<WhereClause>, FesError> {
    match obj.get("where") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                serde_json::from_value::<WhereClause>(item.clone()).map_err(|err| {
                    FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("invalid 'where' clause: {err}"),
                    )
                })
            })
            .collect(),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "argument 'where' must be an array of filter expressions or {target, op, value} objects",
        )),
    }
}
