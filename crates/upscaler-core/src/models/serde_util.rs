// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Serde helpers that reproduce System.Text.Json behaviour the C# models rely on
//! (Models/OptimizerContext.cs): enums written as numbers, and doubles that may be
//! the named literals "NaN" / "Infinity" / "-Infinity".

/// Declares a C# `enum` that System.Text.Json writes as its integer value.
///
/// Reading accepts the integer or the member name; an integer outside the known set
/// maps to the default member instead of failing, as a C# cast would not fail either.
macro_rules! int_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident { $($(#[$vmeta:meta])* $var:ident = $val:expr),+ $(,)? }
        default $def:ident
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        $vis enum $name { $($(#[$vmeta])* $var = $val),+ }

        impl Default for $name {
            fn default() -> Self { Self::$def }
        }

        impl $name {
            fn from_i64(value: i64) -> Self {
                match value {
                    $(v if v == $val => Self::$var,)+
                    _ => Self::$def,
                }
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_i64(*self as i64)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl serde::de::Visitor<'_> for V {
                    type Value = $name;
                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        f.write_str("an enum number or member name")
                    }
                    fn visit_i64<E>(self, v: i64) -> Result<$name, E> { Ok($name::from_i64(v)) }
                    fn visit_u64<E>(self, v: u64) -> Result<$name, E> {
                        Ok($name::from_i64(i64::try_from(v).unwrap_or(-1)))
                    }
                    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<$name, E> {
                        match v {
                            $(stringify!($var) => Ok($name::$var),)+
                            _ => Err(E::custom(format!("unknown {} '{}'", stringify!($name), v))),
                        }
                    }
                }
                d.deserialize_any(V)
            }
        }
    };
}
pub(crate) use int_enum;

/// `f64` as System.Text.Json writes it with `AllowNamedFloatingPointLiterals`.
pub mod named_f64 {
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        if v.is_nan() {
            s.serialize_str("NaN")
        } else if *v == f64::INFINITY {
            s.serialize_str("Infinity")
        } else if *v == f64::NEG_INFINITY {
            s.serialize_str("-Infinity")
        } else {
            s.serialize_f64(*v)
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Num(f64),
        Text(String),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        match Raw::deserialize(d)? {
            Raw::Num(n) => Ok(n),
            Raw::Text(t) => match t.as_str() {
                "NaN" => Ok(f64::NAN),
                "Infinity" => Ok(f64::INFINITY),
                "-Infinity" => Ok(f64::NEG_INFINITY),
                other => other.parse().map_err(|_| de::Error::custom("not a number")),
            },
        }
    }
}
