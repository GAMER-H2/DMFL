//! Values of the language. They are immutable and cheap to copy.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Num(f64),
    Str(Arc<str>),
    List(Arc<Vec<Value>>),
    Map(Arc<Vec<(Arc<str>, Value)>>),
}

impl Value {
    pub fn list(v: impl IntoIterator<Item = Value>) -> Self {
        Value::List(Arc::new(v.into_iter().collect()))
    }

    pub fn map<K: Into<Arc<str>>, V: Into<Value>>(v: impl IntoIterator<Item = (K, V)>) -> Self {
        Value::Map(Arc::new(v.into_iter().map(|(k, v)| (k.into(), v.into())).collect()))
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Num(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
            Value::List(_) | Value::Map(_) => true,
        }
    }

    /// A field of a map, or `Null`. Missing fields are not an error, so an interface survives incomplete data.
    pub fn get(&self, key: &str) -> Value {
        match self {
            Value::Map(m) => m.iter().find(|(k, _)| &**k == key).map(|(_, v)| v.clone()).unwrap_or_default(),
            Value::List(l) if key == "length" => Value::Num(l.len() as f64),
            Value::Str(s) if key == "length" => Value::Num(s.chars().count() as f64),
            _ => Value::Null,
        }
    }

    pub fn at(&self, i: usize) -> Value {
        match self {
            Value::List(l) => l.get(i).cloned().unwrap_or_default(),
            _ => Value::Null,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Value::List(l) => l.len(),
            Value::Map(m) => m.len(),
            Value::Str(s) => s.chars().count(),
            _ => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn num(&self) -> f64 {
        match self {
            Value::Num(n) => *n,
            Value::Bool(b) => *b as u8 as f64,
            Value::Str(s) => s.trim().parse().unwrap_or(f64::NAN),
            Value::Null => 0.0,
            _ => f64::NAN,
        }
    }

    /// As shown on screen.
    pub fn text(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Num(n) => n.to_string(),
            Value::Str(s) => s.to_string(),
            Value::List(l) => l.iter().map(Value::text).collect::<Vec<_>>().join(", "),
            Value::Map(_) => "[object]".into(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

macro_rules! from {
    ($($t:ty => |$x:ident| $e:expr),* $(,)?) => {
        $(impl From<$t> for Value { fn from($x: $t) -> Self { $e } })*
    };
}
from! {
    bool => |x| Value::Bool(x),
    f64 => |x| Value::Num(x),
    f32 => |x| Value::Num(x as f64),
    i32 => |x| Value::Num(x as f64),
    u32 => |x| Value::Num(x as f64),
    i64 => |x| Value::Num(x as f64),
    u64 => |x| Value::Num(x as f64),
    usize => |x| Value::Num(x as f64),
    &str => |x| Value::Str(x.into()),
    String => |x| Value::Str(x.into()),
    &String => |x| Value::Str(x.as_str().into()),
    Vec<Value> => |x| Value::list(x),
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(x: Option<T>) -> Self {
        x.map(Into::into).unwrap_or_default()
    }
}
