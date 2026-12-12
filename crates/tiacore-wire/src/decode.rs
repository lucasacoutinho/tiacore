use std::{collections::BTreeMap, fmt, marker::PhantomData};

use serde::{de, Deserialize, Deserializer};

/// Serde also accepts positional arrays for structs. Wire records are objects.
pub(crate) struct Object<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

pub(crate) fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    Object::deserialize(deserializer).map(|Object(value)| value)
}

/// Apply with `default` to permit omission while rejecting explicit nulls.
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

pub(crate) fn optional_object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    object(deserializer).map(Some)
}

pub(crate) fn objects<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    Vec::<Object<T>>::deserialize(deserializer)
        .map(|items| items.into_iter().map(|Object(value)| value).collect())
}

pub(crate) fn records<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    BTreeMap::<String, Object<T>>::deserialize(deserializer).map(|records| {
        records
            .into_iter()
            .map(|(key, Object(value))| (key, value))
            .collect()
    })
}

pub(crate) fn version<'de, const VERSION: u8, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u8, D::Error> {
    if f64::deserialize(deserializer)? == f64::from(VERSION) {
        Ok(VERSION)
    } else {
        Err(de::Error::custom(format!("expected version {VERSION}")))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SafeInteger(pub i64);

impl<'de> Deserialize<'de> for SafeInteger {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(deserializer)?;
        const MAX: f64 = 9_007_199_254_740_991.0;
        if value.fract() == 0.0 && (-MAX..=MAX).contains(&value) {
            Ok(Self(value as i64))
        } else {
            Err(de::Error::custom("expected a safe integer"))
        }
    }
}

pub(crate) fn safe_integer<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    SafeInteger::deserialize(deserializer).map(|value| value.0)
}
