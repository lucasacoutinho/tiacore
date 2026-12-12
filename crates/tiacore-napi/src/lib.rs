pub mod artifacts;
pub mod assurance;
pub mod cli;
pub mod core;
pub mod engine;
pub mod observe;
pub mod parsers;
pub mod store;
pub mod wire;

use napi::{
    bindgen_prelude::{block_on, Promise},
    threadsafe_function::ThreadsafeFunction,
    Error, Result, Status,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use tiacore_wire::TiaError;

fn native_error(error: TiaError) -> Error {
    let kind = match error {
        TiaError::Invalid(_) => "TiaInvalid",
        TiaError::Io { .. } => "TiaIo",
        TiaError::Untrusted(_) => "TiaUntrusted",
        TiaError::Failed { .. } => "TiaFailed",
    };
    let status = match error {
        TiaError::Invalid(_) => Status::InvalidArg,
        _ => Status::GenericFailure,
    };
    Error::new(status, format!("{kind}: {error}"))
}

type JsonCallback = ThreadsafeFunction<Value, Promise<Value>, Value, Status, false>;

fn call_json(callback: &JsonCallback, value: Value) -> std::result::Result<Value, TiaError> {
    block_on(async { callback.call_async(value).await?.await }).map_err(|error| TiaError::Io {
        message: error.reason,
    })
}

fn invalid(message: impl Into<String>) -> Error {
    native_error(TiaError::Invalid(message.into()))
}

fn io_error(error: impl std::fmt::Display) -> Error {
    native_error(TiaError::Io {
        message: error.to_string(),
    })
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    napi::bindgen_prelude::spawn_blocking(task)
        .await
        .map_err(|error| Error::new(Status::GenericFailure, error.to_string()))?
}

fn decode<T: DeserializeOwned>(value: Value, label: &str) -> Result<T> {
    serde_json::from_value(value).map_err(|error| invalid(format!("{label}: {error}")))
}

fn encode(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| {
        native_error(TiaError::Failed {
            message: format!("Could not serialize native result: {error}"),
            silent: false,
        })
    })
}

fn encode_json(value: impl Serialize) -> Result<String> {
    serde_json::to_string(&value).map_err(|error| {
        native_error(TiaError::Failed {
            message: format!("Could not serialize native result: {error}"),
            silent: false,
        })
    })
}

fn encode_optional<T: Serialize>(value: Option<T>) -> Result<Option<Value>> {
    value.map(encode).transpose()
}

fn encode_js<'env>(env: &napi::Env, value: impl Serialize) -> Result<napi::Unknown<'env>> {
    json_to_js(env, encode(value)?)
}

fn encode_optional_js<'env, T: Serialize>(
    env: &napi::Env,
    value: Option<T>,
) -> Result<Option<napi::Unknown<'env>>> {
    value.map(|value| encode_js(env, value)).transpose()
}

fn json_to_js<'env>(env: &napi::Env, value: Value) -> Result<napi::Unknown<'env>> {
    json_to_js_sorted(env, value, usize::MAX)
}

fn json_to_js_sorted<'env>(
    env: &napi::Env,
    value: Value,
    sorted_levels: usize,
) -> Result<napi::Unknown<'env>> {
    use napi::{
        bindgen_prelude::{Array, JsObjectValue, Object},
        JsValue, Property,
    };

    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.into_iter().collect();
            if sorted_levels > 0 {
                fields.sort_by(|(left, _), (right, _)| {
                    tiacore_core::canonical::cmp_utf16(left, right)
                });
            }
            let mut object = Object::new(env)?;
            for (key, value) in fields {
                let value = json_to_js_sorted(env, value, sorted_levels.saturating_sub(1))?;
                // napi-rs writes JSON fields by assignment, which invokes the
                // inherited __proto__ setter instead of defining an own key.
                if key == "__proto__" {
                    object.define_properties(&[Property::new()
                        .with_utf8_name(&key)?
                        .with_value(&value)])?;
                } else {
                    object.set(key, value)?;
                }
            }
            Ok(object.to_unknown())
        }
        Value::Array(items) => {
            let items = items
                .into_iter()
                .map(|item| json_to_js_sorted(env, item, sorted_levels.saturating_sub(1)))
                .collect::<Result<Vec<_>>>()?;
            Ok(Array::from_vec(env, items)?.to_unknown())
        }
        Value::Number(number) => env.to_js_value(&number.as_f64()),
        value => env.to_js_value(&value),
    }
}

#[cfg(test)]
mod tests;
